//! Evidence for managed Cargo projects. Test results are scoped to one review round
//! and the exact filtered file set. Reports alone never count as a Cargo run.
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
    format!("review:cargo:{id}")
}

pub(crate) fn begin(s: &Store, task: &Task) -> Result<()> {
    let source = PathBuf::from(s.team(&task.team_id)?.project_path);
    if !source.as_os_str().is_empty() && source.join("Cargo.toml").try_exists()? {
        s.set_meta(&key(&task.id), "pending")?;
    }
    Ok(())
}

pub(crate) fn candidate(s: &Store, t: &Task, actor: &str) -> Result<Option<String>> {
    if t.status != TaskStatus::Done || actor != "reviewer" {
        return Ok(None);
    }
    let current = s.task(&t.id)?;
    if current.status != TaskStatus::Review
        || !crate::adaptive::managed(&s.lead(&current.team_id)?.prompt)
    {
        return Ok(None);
    }
    let source = PathBuf::from(s.team(&current.team_id)?.project_path);
    if source.as_os_str().is_empty() || !source.join("Cargo.toml").try_exists()? {
        return Ok(None);
    }
    let round = marker(s, &t.id)?.context("Ny granskning krävs")?;
    let hash = archive::source_digest(&source)?;
    Ok(Some(format!("{round}:{hash}")))
}

pub(crate) fn require(s: &Store, t: &Task, candidate: Option<&str>) -> Result<()> {
    let saved: Option<String> = s
        .conn()
        .query_row("SELECT value FROM meta WHERE key=?1", [key(&t.id)], |r| {
            r.get(0)
        })
        .optional()?;
    if saved.is_none() && candidate.is_none() {
        return Ok(());
    }
    let round = marker(s, &t.id)?.context("Granskningsrunda saknas")?;
    ensure!(candidate.is_some_and(|c| c.starts_with(&format!("{round}:")) && Some(c)==saved.as_deref()),
        "Rust-projektet saknar ett godkänt test av aktuell källkod i denna granskning. Kör Testa Rust-kopia i projektets testlaboratorium.");
    Ok(())
}

pub fn verify_rust(s: &Store, team: &str, snapshot: &Path, run: &Path) -> Result<PathBuf> {
    let source = PathBuf::from(s.team(team)?.project_path);
    let mut pending = Vec::new();
    if crate::adaptive::managed(&s.lead(team)?.prompt) {
        for task in s.tasks(team)? {
            if task.status == TaskStatus::Review {
                if let Some(round) = marker(s, &task.id)? {
                    pending.push((task.id, round));
                }
            }
        }
    }
    let report = archive::verify_archive(snapshot)?;
    ensure!(report.ok, "Testkopian är ändrad");
    let digest = archive::sha256_hex(&serde_json::to_vec(&report.manifest.entries)?);
    let log = lab::verify(snapshot, run, lab::Check::Rust)?;
    if pending.is_empty() {
        return Ok(log);
    }
    ensure!(
        archive::source_digest(&source)? == digest
            && archive::source_digest(&run.join("project"))? == digest,
        "Källkoden ändrades under kontrollen. Kör om testerna."
    );
    let tx =
        rusqlite::Transaction::new_unchecked(s.conn(), rusqlite::TransactionBehavior::Immediate)?;
    ensure!(
        Path::new(&s.team(team)?.project_path) == source,
        "Projektmappen har ändrats"
    );
    for (id, round) in pending {
        let task = s.task(&id)?;
        if task.status == TaskStatus::Review && marker(s, &id)?.as_ref() == Some(&round) {
            s.set_meta(&key(&id), &format!("{round}:{digest}"))?;
            s.add_comment(
                &id,
                "[lab]",
                &format!("cargo test --workspace --locked --offline · godkänd källkopia {digest}"),
            )?;
        }
    }
    tx.commit()?;
    Ok(log)
}
