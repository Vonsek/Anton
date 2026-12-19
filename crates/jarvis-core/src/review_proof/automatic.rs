//! A reviewer may request one fixed offline Cargo check for a trusted project.
//! The owner grants permission in the desktop app. The tool accepts no paths,
//! commands or provider choices. The grant applies to one team and directory.
use super::marker;
use crate::{
    adaptive, archive, control, delegation,
    model::{new_id, Member, Provider, TaskStatus},
    store::Store,
};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize)]
struct Grant {
    id: String,
    source: PathBuf,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct Job {
    pub task: String,
    pub reviewer: String,
    provider: Provider,
    grant: String,
    pub round: String,
    pub digest: String,
}

fn trust_key(team: &str) -> String {
    format!("lab:trust:{team}")
}
fn queue_key(team: &str) -> String {
    format!("lab:queued:{team}")
}

fn value(s: &Store, key: &str) -> Result<Option<String>> {
    Ok(s.conn()
        .query_row("SELECT value FROM meta WHERE key=?1", [key], |r| r.get(0))
        .optional()?)
}

pub fn enabled(s: &Store, team: &str) -> Result<bool> {
    Ok(value(s, &trust_key(team))?.is_some())
}

fn cargo_source(path: &Path) -> Result<PathBuf> {
    ensure!(
        path.is_absolute()
            && path.join("Cargo.toml").is_file()
            && path.join("Cargo.lock").is_file(),
        "Välj en projektmapp med Cargo.toml och Cargo.lock."
    );
    let dir = path.canonicalize()?;
    ensure!(dir.parent().is_some(), "Välj en projektmapp.");
    Ok(dir)
}

pub fn permission(s: &Store, team: &str, source: &Path, allow: bool) -> Result<()> {
    let grant = if allow {
        Some(serde_json::to_string(&Grant {
            id: new_id(),
            source: cargo_source(source)?,
        })?)
    } else {
        None
    };
    s.try_interactive_write(|| {
        if let Some(grant) = grant {
            ensure!(
                Path::new(&s.team(team)?.project_path) == source
                    && adaptive::managed(&s.lead(team)?.prompt),
                "Projektet eller granskaren har ändrats."
            );
            s.set_meta(&trust_key(team), &grant)?;
        } else {
            s.conn().execute(
                "DELETE FROM meta WHERE key IN (?1,?2)",
                params![trust_key(team), queue_key(team)],
            )?;
        }
        Ok(())
    })
}

pub(crate) fn selected(s: &Store, caller: &Member) -> Result<bool> {
    if caller.name != "reviewer"
        || caller.is_lead
        || !adaptive::SERVICES.contains(&caller.provider)
        || caller.team_id == crate::assistant::ID
    {
        return Ok(false);
    }
    let lead = s.lead(&caller.team_id)?;
    Ok(adaptive::managed(&lead.prompt)
        && caller.provider == lead.provider
        && control::state(s, &caller.id)? == "active")
}

pub(crate) fn schema() -> Value {
    json!({"name":"request_review_tests",
        "description":"Ask the local lab to run cargo test --workspace --locked --offline on a copy of this review. The owner must have enabled testing for this project. Wait for the lab inbox result, inspect the diff independently and only then report TEST PASS or request changes.",
        "inputSchema":{"type":"object","additionalProperties":false,
          "properties":{"number":{"type":"integer","minimum":1}},"required":["number"]}})
}

fn grant(s: &Store, team: &str) -> Result<Grant> {
    let raw = value(s, &trust_key(team))?
        .context("Automatic tests are disabled. The owner can run the lab manually.")?;
    Ok(serde_json::from_str(&raw)?)
}

pub(crate) fn queued(s: &Store, team: &str) -> Result<Option<Job>> {
    value(s, &queue_key(team))?
        .map(|v| serde_json::from_str(&v).map_err(Into::into))
        .transpose()
}

impl Job {
    fn last_key(&self) -> String {
        format!("lab:last:{}", self.task)
    }

    /// Cheap checks can be repeated inside a write transaction. No disk walks.
    pub(super) fn validate(&self, s: &Store, team: &str) -> Result<()> {
        ensure!(
            delegation::can_auto_start(s, team)?,
            "The owner paused this team."
        );
        ensure!(grant(s, team)?.id == self.grant, "Test permission changed.");
        let reviewer = s.member(&self.reviewer)?;
        ensure!(
            reviewer.team_id == team
                && reviewer.provider == self.provider
                && selected(s, &reviewer)?,
            "The selected reviewer changed."
        );
        let task = s.task(&self.task)?;
        ensure!(
            task.team_id == team
                && task.status == TaskStatus::Review
                && marker(s, &self.task)?.as_ref() == Some(&self.round),
            "This review is no longer current."
        );
        Ok(())
    }
}

pub(crate) fn request(s: &Store, caller: &Member, args: &Value) -> Result<String> {
    ensure!(
        selected(s, caller)?,
        "Only the selected reviewer can request a test."
    );
    let team = &caller.team_id;
    ensure!(
        args.as_object().is_some_and(|o| o.len() == 1),
        "Specify only the task number."
    );
    let n = args["number"]
        .as_i64()
        .filter(|n| *n > 0)
        .context("A positive task number is required.")?;
    let task = s.task_by_number(team, n)?;
    let source = PathBuf::from(s.team(team)?.project_path);
    let permit = grant(s, team)?;
    ensure!(
        cargo_source(&source)? == permit.source,
        "Project folder changed. Request new permission."
    );
    let mut job = Job {
        task: task.id.clone(),
        reviewer: caller.id.clone(),
        provider: caller.provider,
        grant: permit.id,
        round: marker(s, &task.id)?.context("No active review.")?,
        digest: String::new(),
    };
    job.validate(s, team)?;
    // The source may be large. Hash it without holding a SQLite write lock.
    job.digest = archive::source_digest(&source)?;
    let tx = Transaction::new_unchecked(s.conn(), TransactionBehavior::Immediate)?;
    job.validate(s, team)?;
    ensure!(
        Path::new(&s.team(team)?.project_path) == source,
        "The project folder changed."
    );
    let raw = serde_json::to_string(&job)?;
    let reply = if let Some(other) = queued(s, team)? {
        ensure!(
            other == job,
            "The project lab is busy. Wait for the current review to finish."
        );
        "This test is already queued. Wait for the lab result."
    } else if value(s, &job.last_key())?.as_deref() == Some(raw.as_str()) {
        "This revision was already requested. Check the lab result or begin a new review."
    } else {
        s.set_meta(&queue_key(team), &raw)?;
        "Tests queued. Wait for a separate result and inspect the diff before approving."
    };
    tx.commit()?;
    Ok(reply.into())
}
