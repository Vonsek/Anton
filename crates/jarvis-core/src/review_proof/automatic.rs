//! A reviewer may request one fixed project check for a trusted project.
//! The owner grants permission in the desktop app. The tool accepts no paths,
//! commands or provider choices. The grant applies to one team and directory.
use super::marker;
use crate::{
    adaptive, archive, control, delegation,
    lab::Check,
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
    // Existing grants were only for locked, offline Cargo tests.
    #[serde(default)]
    suite: Check,
    /// Written by the owner for `Check::Own`. Agents can neither set nor see it here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    command: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct Job {
    pub task: String,
    pub reviewer: String,
    provider: Provider,
    grant: String,
    pub round: String,
    pub digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
}

fn ask_key(team: &str) -> String {
    format!("lab:ask:{team}")
}
fn trust_key(team: &str) -> String {
    format!("lab:trust:{team}")
}
pub(super) fn queue_key(team: &str) -> String {
    format!("lab:queued:{team}")
}

/// A computer that is busy this long may stay busy. The reviewer goes on without waiting.
pub(crate) const MAX_WAIT_MS: i64 = 2 * 3_600_000;

fn value(s: &Store, key: &str) -> Result<Option<String>> {
    Ok(s.conn()
        .query_row("SELECT value FROM meta WHERE key=?1", [key], |r| r.get(0))
        .optional()?)
}

impl Grant {
    fn parse(raw: &str) -> Result<Self> {
        let grant: Self = serde_json::from_str(raw)?;
        ensure!(
            !grant.id.trim().is_empty()
                && grant.source.is_absolute() && grant.source.parent().is_some()
                && match grant.suite {
                    Check::Rust | Check::Python | Check::Node => grant.command.is_none(),
                    Check::Own => grant.command.as_deref().is_some_and(|c| !c.trim().is_empty()),
                    Check::AntonUi => false,
                },
            "Invalid automatic test permission."
        );
        Ok(grant)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Access {
    #[default]
    Disabled,
    Allowed(Check),
    Invalid,
}

/// Reading the dashboard must not parse a damaged permission as active or
/// prevent other projects from loading. Leave it intact for an explicit reset.
pub fn access(s: &Store, team: &str) -> Result<Access> {
    let Some(raw) = value(s, &trust_key(team))? else {
        return Ok(Access::Disabled);
    };
    Ok(match Grant::parse(&raw) {
        Ok(grant) => Access::Allowed(grant.suite),
        Err(_) => Access::Invalid,
    })
}

/// The owner's own test command, where that is what Anton may run.
pub fn own_command(s: &Store, team: &str) -> Option<String> {
    value(s, &trust_key(team)).ok().flatten().and_then(|raw| Grant::parse(&raw).ok())?.command
}

/// Asks the owner once per project folder whether Anton may run its tests.
pub(crate) fn ask(s: &Store, team: &str, source: &Path) -> Result<()> {
    let asked = asked(source);
    if access(s, team)? != Access::Disabled
        || value(s, &ask_key(team))?.is_some_and(|v| v.starts_with(&asked) || v == answered(source))
    {
        return Ok(());
    }
    if let Some(command) = crate::lab::suggest(source) {
        s.set_meta(&ask_key(team), &format!("{asked}{command}"))?;
    }
    Ok(())
}

/// The question names its folder, so it ends when the project gets another one.
fn asked(source: &Path) -> String {
    format!("ask:{}\n", source.display())
}

fn answered(source: &Path) -> String {
    format!("answered:{}", source.display())
}

/// The question that waits for the owner, with a suggested command. The command is empty when
/// Anton's own test runner can run the project as it is.
pub fn question(s: &Store, team: &str) -> Result<Option<String>> {
    if access(s, team)? != Access::Disabled {
        return Ok(None);
    }
    let Some(saved) = value(s, &ask_key(team))? else {
        return Ok(None);
    };
    let asked = asked(Path::new(&s.team(team)?.project_path));
    Ok(saved.strip_prefix(&asked).map(str::to_owned))
}

/// The owner said no. The reviewer's own report then decides.
pub fn decline(s: &Store, team: &str) -> Result<()> {
    s.try_interactive_write(|| s.set_meta(&ask_key(team), &answered(Path::new(&s.team(team)?.project_path))))
}

fn project_source(path: &Path, suite: Check) -> Result<PathBuf> {
    ensure!(path.is_absolute(), "Select a project folder.");
    ensure!(suite != Check::AntonUi, "Unsupported review suite.");
    suite.require_layout(path)?;
    let dir = path.canonicalize()?;
    ensure!(dir.parent().is_some(), "Välj en projektmapp.");
    Ok(dir)
}

pub fn permission(s: &Store, team: &str, source: &Path, allow: bool) -> Result<()> {
    let selected = if allow {
        Some(Check::project(source)?.context("No supported test suite found.")?)
    } else {
        None
    };
    permission_for(s, team, source, selected)
}

/// Grant exactly the suite shown by the selected control. The location and
/// layout are checked again before an automatic test starts.
pub fn permission_for(s: &Store, team: &str, source: &Path, choice: Option<Check>) -> Result<()> {
    ensure!(choice != Some(Check::Own), "Write the test command first.");
    save_permission(s, team, source, choice.map(|suite| (suite, None)))
}

/// Allow a command that the owner wrote, for projects the built-in test runners cannot run.
pub fn permission_command(s: &Store, team: &str, source: &Path, command: &str) -> Result<()> {
    let command = command.trim();
    ensure!(!command.is_empty() && command.chars().count() <= 500 && !command.contains(['\n', '\r']),
        "Skriv testkommandot på en rad.");
    save_permission(s, team, source, Some((Check::Own, Some(command.to_owned()))))
}

fn save_permission(s: &Store, team: &str, source: &Path, choice: Option<(Check, Option<String>)>) -> Result<()> {
    let grant = if let Some((suite, command)) = choice {
        Some(serde_json::to_string(&Grant {
            id: new_id(),
            source: project_source(source, suite)?,
            suite,
            command,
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
            s.set_meta(&ask_key(team), &answered(source))?;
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
        || crate::assistant::is_direct(&caller.team_id)
    {
        return Ok(false);
    }
    let lead = s.lead(&caller.team_id)?;
    let team = s.team(&caller.team_id)?;
    Ok(adaptive::managed(&lead.prompt)
        && caller.provider == lead.provider
        && adaptive::service_allowed(&team.name, &team.project_path, caller.provider)
        && control::state(s, &caller.id)? == "active")
}

pub(crate) fn schema() -> Value {
    json!({"name":"request_review_tests",
        "description":"Ask the local lab to run the permitted suite (offline Cargo, Python unittest, node:test or the owner's own test command) on a copy of this review. If the owner has not enabled testing for this project, run the tests yourself and report TEST PASS with the command and result. Otherwise wait for the lab inbox result, inspect the diff independently and only then report TEST PASS or request changes.",
        "inputSchema":{"type":"object","additionalProperties":false,
          "properties":{"number":{"type":"integer","minimum":1}},"required":["number"]}})
}

fn grant(s: &Store, team: &str) -> Result<Grant> {
    let raw = value(s, &trust_key(team))?;
    // A report is not enough there, see `lab_required`.
    ensure!(raw.is_some() || !crate::selfbuild::is_source(Path::new(&s.team(team)?.project_path)),
        "This is Anton's own source, so the approval needs a passing test in the project lab, and the owner has not allowed tests here. \
         Keep the task in review and ask the owner to allow them on the project's page.");
    let raw = raw
        .context("Automatic tests are off for this project. Run the tests yourself, then comment TEST PASS: <command and result> and approve, or request changes.")?;
    Grant::parse(&raw).context("Reset test permission in Project tools.")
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
        self.still_asked(s, team)
    }

    /// The same review, reviewer and permission, also while the team is paused.
    fn still_asked(&self, s: &Store, team: &str) -> Result<()> {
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
    ensure!(crate::selfbuild::changes::by_task(s, &task.id)?.is_none(),
        "Anton already runs the tests for this change. Wait for his message.");
    let source = PathBuf::from(s.team(team)?.project_path);
    let permit = grant(s, team)?;
    ensure!(
        project_source(&source, permit.suite)? == permit.source,
        "Project folder changed. Request new permission."
    );
    let mut job = Job {
        task: task.id.clone(),
        reviewer: caller.id.clone(),
        provider: caller.provider,
        grant: permit.id,
        round: marker(s, &task.id)?.context("No active review.")?,
        digest: String::new(),
        head: super::revision::head(&source)?,
    };
    job.validate(s, team)?;
    // The source may be large. Hash it without holding a SQLite write lock.
    job.digest = archive::source_digest(&source)?;
    ensure!(
        job.head == super::revision::head(&source)?,
        "The project revision changed while preparing this test."
    );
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
        // Approval must wait for the newly requested evidence even while
        // the worker is waiting for resources.
        super::retire_results(s, &task)?;
        s.set_meta(&super::key(&task.id), "pending")?;
        s.set_meta(&queue_key(team), &raw)?;
        "Tests queued. Wait for a separate result and inspect the diff before approving."
    };
    tx.commit()?;
    Ok(reply.into())
}

impl Job {
    pub(super) fn ensure_current(&self, s: &Store, team: &str) -> Result<()> {
        self.validate(s, team)?;
        ensure!(
            queued(s, team)?.as_ref() == Some(self),
            "Test request withdrawn."
        );
        Ok(())
    }

    fn execute(
        &self,
        s: &Store,
        team: &str,
        root: &Path,
        log: &Path,
        running: impl Fn() -> bool,
    ) -> Result<Option<PathBuf>> {
        {
            // Reserve before doing any work. A restart may report an interrupted
            // attempt, but cannot repeat a command just because the queue survived.
            let tx = Transaction::new_unchecked(s.conn(), TransactionBehavior::Immediate)?;
            // A pause can arrive between dispatch and reservation. Only an
            // unstarted job may stay queued for the next launch.
            if !running() || !delegation::can_auto_start(s, team)? {
                return Ok(None);
            }
            self.ensure_current(s, team)?;
            let raw = serde_json::to_string(self)?;
            ensure!(
                value(s, &self.last_key())?.as_deref() != Some(raw.as_str()),
                "Previous test interrupted."
            );
            s.set_meta(&self.last_key(), &raw)?;
            tx.commit()?;
        }
        let permit = grant(s, team)?;
        ensure!(permit.id == self.grant, "Test permission changed.");
        let source = project_source(Path::new(&s.team(team)?.project_path), permit.suite)?;
        ensure!(source == permit.source, "Project folder changed.");
        std::fs::create_dir_all(root)?;
        crate::lab::tidy_copies(root, value(s, &format!("source_snapshot:{team}"))?.as_deref());
        let temp = tempfile::tempdir_in(root)?;
        let snapshot = temp.path().join("archive");
        let copy = archive::snapshot_source(&source, &snapshot)?;
        ensure!(
            copy.verified && copy.files > 0,
            "Could not verify the source copy."
        );
        super::verify_scoped(
            s,
            team,
            &snapshot,
            &temp.path().join("run"),
            (permit.suite, permit.command.as_deref()),
            Some((self, log)),
            running,
        )
        .map(Some)
    }

    pub(crate) fn run(
        &self,
        s: &Store,
        team: &str,
        home: &Path,
        running: impl Fn() -> bool,
    ) -> Result<()> {
        let root = home.join("lab").join(archive::sha256_hex(team.as_bytes()));
        let log = root.join(format!("auto-{}.log", new_id()));
        let Some(result) = self.execute(s, team, &root, &log, running).transpose() else {
            return Ok(());
        };
        self.finish(s, team, result, &log)
    }

    /// The tests never got a place to run.
    pub(crate) fn give_up(&self, s: &Store, team: &str) -> Result<()> {
        let hours = MAX_WAIT_MS / 3_600_000;
        self.finish(s, team, Err(anyhow::anyhow!("Datorn var upptagen i {hours} timmar. Begär testerna igen senare.")), Path::new(""))
    }

    fn finish(&self, s: &Store, team: &str, result: Result<PathBuf>, log: &Path) -> Result<()> {
        let hint = if log.is_file() {
            format!(" · {}", log.display())
        } else {
            String::new()
        };
        let tx = Transaction::new_unchecked(s.conn(), TransactionBehavior::Immediate)?;
        if queued(s, team)?.as_ref() != Some(self) {
            return Ok(());
        }
        s.conn()
            .execute("DELETE FROM meta WHERE key=?1", [queue_key(team)])?;
        // Tests that were cut off can be asked for once more. The same tests that ran to the end
        // without a verdict, for example because they changed their own files, would only do it again.
        let cut_off = result.as_ref().is_err_and(|e| e.is::<super::Overtaken>())
            || result.is_err() && !log.is_file() && super::unanswered(s, &self.task)?;
        if cut_off {
            s.conn().execute("DELETE FROM meta WHERE key=?1", [self.last_key()])?;
        }
        // Never send an old result to a replacement reviewer or into the personal chat.
        if let Err(e) = self.still_asked(s, team) {
            s.set_meta(
                &format!("lab_result:{team}"),
                &format!("Kontrollen avbröts · {e}"),
            )?;
        } else {
            let number = s.task(&self.task)?.number;
            let (summary, action) = match result {
                Ok(_) => ("Tester godkända".to_string(),
                    "Tests passed. Inspect the diff independently before reporting TEST PASS or requesting changes."),
                Err(e) => {
                    let failed = log.is_file() && !super::unanswered(s, &self.task)?;
                    let why = if failed { "Se testloggen".into() } else { e.to_string() };
                    (format!("Kontrollen misslyckades · {why}"), if cut_off {
                        "The tests gave no verdict. You can request them again."
                    } else {
                        "No approval. Inspect the failure, request corrections or begin a fresh review."
                    })
                }
            };
            s.set_meta(
                &format!("lab_result:{team}"),
                &format!("#{number} · {summary}{hint}"),
            )?;
            let id = new_id();
            s.conn().execute(
                "INSERT INTO messages(id,team_id,sender,recipient,text,created_at)
                 VALUES(?1,?2,'[lab]','reviewer',?3,?4)",
                params![
                    id,
                    team,
                    format!("Review #{number} · {summary}{hint}. {action}"),
                    crate::model::now_ms()
                ],
            )?;
            s.conn().execute(
                "INSERT INTO inbox(message_id,member_id,delivered_at) VALUES(?1,?2,NULL)",
                params![id, self.reviewer],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}
