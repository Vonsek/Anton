//! Evidence for managed projects with a supported test suite. Test results are scoped to one review round
//! and the exact filtered file set. Where the owner lets Anton run the project's tests, a report
//! alone never counts as a test run. In other projects the reviewer's own report decides, and the
//! task says that the lab did not confirm it.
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

/// The owner lets Anton run this project's tests, so an approval needs a passing run. Without that
/// the lab can never answer, and a required answer would keep the task in review for ever.
/// Anton's own source always needs one: a report alone may never change the program itself.
fn lab_required(s: &Store, task: &Task) -> Result<bool> {
    Ok(crate::selfbuild::changes::by_task(s, &task.id)?.is_some()
        || matches!(automatic::access(s, &task.team_id)?, automatic::Access::Allowed(_))
        || crate::selfbuild::is_source(Path::new(&s.team(&task.team_id)?.project_path)))
}

fn saved(s: &Store, task: &str) -> Result<Option<String>> {
    Ok(s.conn().query_row("SELECT value FROM meta WHERE key=?1", [key(task)], |r| r.get(0)).optional()?)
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
    // Anton tests a change to himself in its own checkout. See `accept`.
    if crate::selfbuild::changes::by_task(s, &task.id)?.is_some() {
        return s.set_meta(&key(&task.id), "pending");
    }
    let source = PathBuf::from(s.team(&task.team_id)?.project_path);
    if lab::Check::project(&source)?.is_some() || lab_required(s, task)? {
        s.set_meta(&key(&task.id), "pending")?;
    }
    automatic::ask(s, &task.team_id, &source)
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
    if let Some(change) = crate::selfbuild::changes::by_task(s, &t.id)? {
        let round = marker(s, &t.id)?.context("Ny granskning krävs")?;
        return Ok(Some(evidence(&round, &change.commit, None)));
    }
    let source = PathBuf::from(s.team(&current.team_id)?.project_path);
    // Reading every source file is only needed when there is a lab answer to compare with.
    if !lab_required(s, &current)? && saved(s, &t.id)?.is_none_or(|v| v == "pending") {
        return Ok(None);
    }
    let round = marker(s, &t.id)?.context("Ny granskning krävs")?;
    let head = revision::head(&source)?;
    let hash = archive::source_digest(&source)?;
    ensure!(revision::head(&source)? == head, "Revision changed during approval.");
    Ok(Some(evidence(&round, &hash, head.as_deref())))
}

/// Refuses an approval that the lab contradicts, or has not answered yet when it must.
/// True when only the reviewer vouches for a project that has tests.
pub(crate) fn require(s: &Store, t: &Task, candidate: Option<&str>) -> Result<bool> {
    let saved = saved(s, &t.id)?;
    let required = lab_required(s, &s.task(&t.id)?)?;
    if !required && saved.as_deref().is_none_or(|v| v == "pending") {
        return Ok(saved.is_some());
    }
    let round = marker(s, &t.id)?.context("Granskningsrunda saknas")?;
    ensure!(candidate.is_some_and(|c| c.starts_with(&format!("{round}:")) && Some(c)==saved.as_deref()),
        "This review needs a passing test of the current source copy in the project lab.");
    if let Some(change) = crate::selfbuild::changes::by_task(s, &t.id)? {
        s.set_meta(&crate::selfbuild::changes::reviewed_key(&t.id), &change.commit)?;
    }
    Ok(false)
}

/// All tests passed on this revision of a change to Anton. The reviewer may now approve it.
pub(crate) fn accept(s: &Store, task: &str, commit: &str, branch: &str, log: &Path) -> Result<()> {
    let task = s.task(task)?;
    let round = marker(s, &task.id)?.context("Ny granskning krävs")?;
    retire_results(s, &task)?;
    s.conn().execute(
        "INSERT INTO org_verified_results(id,team_id,task_id,kind,commit_sha,branch,status,summary,artifact_path,verified_by,verified_at,origin)
         VALUES(?1,?2,?3,'test',?4,?5,'pass','cargo test --workspace',?6,'runner',?7,'runner')",
        rusqlite::params![crate::model::new_id(), task.team_id, task.id, commit, branch, log.to_string_lossy(), crate::model::now_ms()],
    )?;
    s.set_meta(&key(&task.id), &evidence(&round, commit, None))?;
    s.add_comment(&task.id, "[lab]", &format!("cargo test --workspace · godkänd {commit}"))?;
    Ok(())
}

/// Whether the present round of a change to Anton has its passing tests. Another reviewer or an
/// edited task starts a new round.
pub(crate) fn accepted(s: &Store, task: &str, commit: &str) -> Result<bool> {
    let (round, saved) = (marker(s, task)?, saved(s, task)?);
    Ok(round.is_some_and(|round| saved == Some(evidence(&round, commit, None))))
}

/// Anton was closed during these tests, so they never said anything about the review.
pub(crate) fn forget_unfinished(s: &Store) -> Result<()> {
    let running = "key>=?1 AND key<?1||'~' AND value LIKE 'running:%'";
    // The start waits for this, and nearly always there is nothing to write.
    if s.conn().query_row(&format!("SELECT EXISTS(SELECT 1 FROM meta WHERE {running})"), [key("")], |r| r.get(0))? {
        s.write(|| Ok(s.conn().execute(&format!("UPDATE meta SET value='pending' WHERE {running}"), [key("")])?))?;
    }
    Ok(())
}

/// Tests that end without a verdict leave the reviews as they were.
struct Attempt<'a> {
    s: &'a Store,
    id: String,
    tasks: Vec<Before>,
}

struct Before {
    task: String,
    value: String,
    /// The passed or failed runs that this attempt set aside.
    results: Vec<String>,
}

impl Before {
    fn of(s: &Store, task: &Task) -> Result<Self> {
        let value = saved(s, &task.id)?.filter(|v| !v.starts_with("running:")).unwrap_or_else(|| "pending".into());
        let results = s.conn().prepare("SELECT id FROM org_verified_results r WHERE team_id=?1 AND task_id=?2 AND kind='test' AND origin='runner'
             AND NOT EXISTS(SELECT 1 FROM org_retired_tests WHERE result_id=r.id)")?
            .query_map([&task.team_id, &task.id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        Ok(Self { task: task.id.clone(), value, results })
    }
}

/// Another test of the same review started before this one was done.
#[derive(Debug)]
struct Overtaken;

impl std::fmt::Display for Overtaken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("This review changed during testing.") }
}

impl std::error::Error for Overtaken {}

/// The lab has neither passed nor failed the task in this round.
fn unanswered(s: &Store, task: &str) -> Result<bool> {
    Ok(saved(s, task)?.is_none_or(|v| v == "pending"))
}

impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        for before in &self.tasks {
            let put_back = self.s.conn().execute(
                "UPDATE meta SET value=?3 WHERE key=?1 AND value=?2", rusqlite::params![key(&before.task), self.id, before.value]);
            // A new review, another reviewer or another folder has replaced the value.
            if !put_back.is_ok_and(|n| n == 1) { continue; }
            for id in &before.results {
                let _ = self.s.conn().execute("DELETE FROM org_retired_tests WHERE result_id=?1", [id]);
            }
        }
    }
}

pub(crate) fn mark_unconfirmed(s: &Store, t: &Task) -> Result<()> {
    s.add_comment(&t.id, "[lab]", "Godkänd på granskarens rapport. Inte bekräftad av labbet.")?;
    Ok(())
}

pub mod automatic;
mod revision;
pub(crate) mod roster;

/// A test the owner started. `running` turns false when the owner stops it.
pub fn verify_for_owner(
    s: &Store, team: &str, snapshot: &Path, run: &Path, check: lab::Check, running: impl Fn() -> bool,
) -> Result<PathBuf> {
    verify_scoped(s, team, snapshot, run, (check, None), None, running)
}

pub fn verify_rust(s: &Store, team: &str, snapshot: &Path, run: &Path) -> Result<PathBuf> {
    verify_scoped(s, team, snapshot, run, (lab::Check::Rust, None), None, || true)
}

pub fn verify_python(s: &Store, team: &str, snapshot: &Path, run: &Path) -> Result<PathBuf> {
    verify_scoped(s, team, snapshot, run, (lab::Check::Python, None), None, || true)
}

pub fn verify_node(s: &Store, team: &str, snapshot: &Path, run: &Path) -> Result<PathBuf> {
    verify_scoped(s, team, snapshot, run, (lab::Check::Node, None), None, || true)
}

fn verify_scoped(
    s: &Store,
    team: &str,
    snapshot: &Path,
    run: &Path,
    (check, command): (lab::Check, Option<&str>),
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
    let mut before = Vec::new();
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
            // A change to Anton is tested in its own checkout. See `accept`.
            if crate::selfbuild::changes::by_task(s, &task.id)?.is_some() {
                continue;
            }
            before.push(Before::of(s, &task)?);
            retire_results(s, &task)?;
            s.set_meta(&key(&task.id), &attempt)?;
            pending.push((task, round));
        }
        tx.commit()?;
    }
    let _attempt = Attempt { s, id: attempt.clone(), tasks: before };
    if pending.is_empty() {
        ensure!(scope.is_none(), "This review changed before testing.");
        return lab::verify_while(snapshot, run, check, command, &|| lab::go_on(&running));
    }
    ensure!(
        archive::source_digest(&source)? == digest,
        "Testkopian är inaktuell."
    );
    let revision = revision::Revision::clean(&source, entries)?;
    ensure!(!run.try_exists()?, "Välj en ny mapp för testresultatet.");
    let permitted = || {
        if let Some((job, _)) = scope {
            ensure!(running(), "Review interrupted by team shutdown.");
            job.ensure_current(s, team)?;
        }
        lab::go_on(&running)
    };
    let result = lab::verify_while(snapshot, run, check, command, &permitted);
    permitted()?;
    let run_log = run.join("test.log");
    if result.is_err() && !run_log.is_file() {
        return result;
    }
    let log = if let Some((job, durable)) = scope {
        job.ensure_current(s, team)?;
        lab::copy_log(&run_log, durable)?;
        durable.to_owned()
    } else {
        run_log
    };
    ensure!(lab::source_kept(&run.join("project"), check, entries, &digest)?, "Testerna ändrade sin egen kopia. Kör om dem.");
    let unchanged = archive::source_digest(&source)? == digest
        && revision::Revision::clean(&source, entries)? == revision
        && revision::head(&source)? == head;
    if !unchanged {
        // It proves nothing about the code as it is now, but the outcome is still worth knowing.
        let outcome = if result.is_ok() { "godkändes" } else { "underkändes" };
        anyhow::bail!("Testerna {outcome} för kopian, men källkoden ändrades under tiden. Kör om dem för den nya koden. Logg: {}", log.display());
    }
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
            ensure!(scope.is_none(), Overtaken);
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
