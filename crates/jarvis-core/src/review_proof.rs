//! Evidence for managed projects with a supported test suite. Test results are scoped to one review round
//! and the exact filtered file set. Reports alone never count as a test run.
use crate::{
    archive, lab,
    model::{Task, TaskStatus},
    store::Store,
};
use anyhow::{ensure, Context, Result};
use rusqlite::OptionalExtension;
use std::path::{Path, PathBuf};

fn marker(s: &Store, id: &str) -> Result<Option<String>> {
    Ok(s.conn().query_row("SELECT id FROM task_comments WHERE task_id=?1 AND author='[review]' ORDER BY rowid DESC LIMIT 1",[id],|r|r.get(0)).optional()?)
}

fn key(id: &str) -> String {
    // Reuse the original key so an upgrade cannot discard a pending review.
    format!("review:cargo:{id}")
}

fn retire_results(s: &Store, task: &Task) -> Result<()> {
    s.conn().execute(
        "INSERT OR IGNORE INTO org_retired_tests(result_id)
         SELECT id FROM org_verified_results WHERE team_id=?1 AND task_id=?2
         AND kind='test' AND origin='runner'",
        rusqlite::params![task.team_id, task.id],
    )?;
    Ok(())
}

/// A new reviewer must start from a clean round even when the task itself
/// hasn't changed. The previous evidence stays available for auditing.
pub(crate) fn reviewer_changed(s: &Store, task: &Task) -> Result<()> {
    retire_results(s, task)?;
    s.conn().execute(
        "UPDATE meta SET value='pending' WHERE key=?1",
        [key(&task.id)],
    )?;
    Ok(())
}

pub(crate) fn begin(s: &Store, task: &Task) -> Result<()> {
    // A previous attempt for this task must not occupy the project's only
    // slot after a new review starts. An unrelated review keeps its place.
    if automatic::queued(s, &task.team_id)?.is_some_and(|job| job.task == task.id) {
        s.conn().execute(
            "DELETE FROM meta WHERE key=?1",
            [automatic::queue_key(&task.team_id)],
        )?;
    }
    let source = PathBuf::from(s.team(&task.team_id)?.project_path);
    if lab::Check::project(&source)?.is_some() {
        s.set_meta(&key(&task.id), "pending")?;
    }
    Ok(())
}

fn evidence(round: &str, digest: &str, head: Option<&str>) -> String {
    match head {
        Some(oid) => format!("{round}:{digest}:{oid}"),
        None => format!("{round}:{digest}"),
    }
}

pub(crate) fn candidate(s: &Store, t: &Task, actor: &str) -> Result<Option<String>> {
    if t.status != TaskStatus::Done || actor != "reviewer" {
        return Ok(None);
    }
    let current = s.task(&t.id)?;
    if current.status != TaskStatus::Review || !crate::adaptive::managed(&s.lead(&current.team_id)?.prompt)
    {
        return Ok(None);
    }
    let source = PathBuf::from(s.team(&current.team_id)?.project_path);
    if lab::Check::project(&source)?.is_none() {
        return Ok(None);
    }
    let round = marker(s, &t.id)?.context("Ny granskning krävs")?;
    let head = revision::head(&source)?;
    let hash = archive::source_digest(&source)?;
    ensure!(revision::head(&source)? == head, "Revision changed during approval.");
    Ok(Some(evidence(&round, &hash, head.as_deref())))
}

pub(crate) fn require(s: &Store, t: &Task, candidate: Option<&str>) -> Result<()> {
    let saved: Option<String> = s
        .conn()
        .query_row("SELECT value FROM meta WHERE key=?1", [key(&t.id)], |r| r.get(0))
        .optional()?;
    if saved.is_none() && candidate.is_none() {
        return Ok(());
    }
    let round = marker(s, &t.id)?.context("Granskningsrunda saknas")?;
    ensure!(candidate.is_some_and(|c| c.starts_with(&format!("{round}:")) && Some(c)==saved.as_deref()),
        "This review needs a passing test of the current source copy in the project lab.");
    Ok(())
}

pub mod automatic;
mod revision;
pub(crate) mod roster;

pub fn verify_rust(s: &Store, team: &str, snapshot: &Path, run: &Path) -> Result<PathBuf> {
    verify_scoped(s, team, snapshot, run, lab::Check::Rust, None, || true)
}

pub fn verify_python(s: &Store, team: &str, snapshot: &Path, run: &Path) -> Result<PathBuf> {
    verify_scoped(s, team, snapshot, run, lab::Check::Python, None, || true)
}

pub fn verify_node(s: &Store, team: &str, snapshot: &Path, run: &Path) -> Result<PathBuf> {
    verify_scoped(s, team, snapshot, run, lab::Check::Node, None, || true)
}

fn verify_scoped(
    s: &Store,
    team: &str,
    snapshot: &Path,
    run: &Path,
    check: lab::Check,
    scope: Option<(&automatic::Job, &Path)>,
    running: impl Fn() -> bool,
) -> Result<PathBuf> {
    let source = PathBuf::from(s.team(team)?.project_path);
    check.require_layout(&source)?;
    let report = archive::verify_archive(snapshot)?;
    ensure!(report.ok, "Testkopian är ändrad");
    let entries = &report.manifest.entries;
    let digest = archive::sha256_hex(&serde_json::to_vec(entries)?);
    let head = revision::head(&source)?;
    let mut pending = Vec::new();
    let attempt = format!("running:{}", crate::model::new_id());
    {
        // Invalidate the previous digest before releasing the DB lock. A late
        // result from an earlier attempt may not approve the current round.
        let tx = rusqlite::Transaction::new_unchecked(s.conn(), rusqlite::TransactionBehavior::Immediate)?;
        let managed = crate::adaptive::managed(&s.lead(team)?.prompt);
        let tasks = if let Some((job, _)) = scope {
            job.ensure_current(s, team)?;
            ensure!(
                digest == job.digest && head == job.head,
                "Source changed after the test was requested."
            );
            vec![s.task(&job.task)?]
        } else {
            s.tasks(team)?
        };
        for task in tasks {
            if task.status != TaskStatus::Review {
                continue;
            }
            let round = marker(s, &task.id)?;
            if managed && round.is_none() {
                continue;
            }
            retire_results(s, &task)?;
            s.set_meta(&key(&task.id), &attempt)?;
            pending.push((task, round));
        }
        tx.commit()?;
    }
    if pending.is_empty() {
        ensure!(scope.is_none(), "This review changed before testing.");
        return lab::verify(snapshot, run, check);
    }
    ensure!(
        archive::source_digest(&source)? == digest,
        "Testkopian är inaktuell."
    );
    let revision = revision::Revision::clean(&source, entries)?;
    ensure!(!run.try_exists()?, "Välj en ny mapp för testresultatet.");
    let permitted = || {
        ensure!(running(), "Review interrupted by team shutdown.");
        if let Some((job, _)) = scope {
            job.ensure_current(s, team)?;
        }
        Ok(())
    };
    let result = if scope.is_some() {
        lab::verify_while(snapshot, run, check, Some(&permitted))
    } else {
        lab::verify(snapshot, run, check)
    };
    permitted()?;
    let run_log = run.join("test.log");
    if result.is_err() && !run_log.is_file() {
        return result;
    }
    let log = if let Some((job, durable)) = scope {
        job.ensure_current(s, team)?;
        std::fs::copy(&run_log, durable)?;
        durable.to_owned()
    } else {
        run_log
    };
    ensure!(
        archive::source_digest(&source)? == digest
            && archive::source_digest(&run.join("project"))? == digest
            && revision::Revision::clean(&source, entries)? == revision
            && revision::head(&source)? == head,
        "Källkoden ändrades under kontrollen. Kör om testerna."
    );
    let tx = rusqlite::Transaction::new_unchecked(s.conn(), rusqlite::TransactionBehavior::Immediate)?;
    ensure!(
        Path::new(&s.team(team)?.project_path) == source,
        "Projektmappen har ändrats"
    );
    permitted()?;
    for (before, round) in pending {
        let task = s.task(&before.id)?;
        let current: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM meta WHERE key=?1 AND value=?2)",
            rusqlite::params![key(&task.id), attempt],
            |r| r.get(0),
        )?;
        if !current
            || task.team_id != team
            || task.status != TaskStatus::Review
            || task.updated_at != before.updated_at
            || marker(s, &task.id)? != round
        {
            ensure!(scope.is_none(), "This review changed during testing.");
            continue;
        }
        if let Some(rev) = &revision {
            rev.record(s, &task, &log, result.is_ok(), check)?;
        }
        let verdict = if result.is_ok() {
            if let Some(round) = round {
                s.set_meta(&key(&task.id), &evidence(&round, &digest, head.as_deref()))?;
            }
            "godkänd"
        } else {
            s.set_meta(&key(&task.id), "failed")?;
            "underkänd"
        };
        s.add_comment(
            &task.id,
            "[lab]",
            &format!("{} · {verdict} källkopia {digest}", check.command_label()),
        )?;
    }
    tx.commit()?;
    result.map(|_| log)
}

#[cfg(test)]
mod tests;
