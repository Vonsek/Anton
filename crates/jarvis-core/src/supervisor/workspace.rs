//! Isolated edits must never fall back to the owner's working directory.
//! Persist intent before Git touches a checkout and verify it after interruption.
use super::{sanitize, Member, Store, Team};
use crate::storage::{git_text, is_link_like};
use anyhow::{bail, ensure, Context, Result};
use rusqlite::{params, OptionalExtension};
use std::fs::{self, File, TryLockError};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

struct Plan {
    path: String,
    branch: String,
    base: String,
    status: String,
}

fn regular_entry(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                !is_link_like(&meta),
                "Isolated checkout cannot follow a link at {}",
                path.display()
            );
            Ok(true)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn directory(path: &Path) -> Result<()> {
    if !regular_entry(path)? {
        match fs::create_dir(path) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
    }
    ensure!(
        regular_entry(path)? && path.is_dir(),
        "Not a directory: {}",
        path.display()
    );
    Ok(())
}

fn location(root: &Path, team: &Team, member: &Member) -> Result<(PathBuf, File)> {
    crate::portable::validate_member_name(&member.name)?;
    ensure!(
        member.team_id == team.id
            && !team.id.is_empty()
            && member.name == member.name.trim()
            && team
                .id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')),
        "Invalid checkout owner"
    );
    let parent = root.join("worktrees");
    let group = parent.join(&team.id);
    directory(&parent)?;
    directory(&group)?;
    let lock_path = group.join(format!(".{}.lock", member.name));
    regular_entry(&lock_path)?;
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    let start = Instant::now();
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok((group.join(&member.name), lock)),
            Err(TryLockError::WouldBlock) if start.elapsed() < Duration::from_secs(8) => {
                std::thread::sleep(Duration::from_millis(20))
            }
            Err(TryLockError::WouldBlock) => bail!("Another operation is using this checkout."),
            Err(TryLockError::Error(e)) => return Err(e.into()),
        }
    }
}

fn text(path: &Path) -> Result<&str> {
    path.to_str().context("Unsupported checkout path")
}

fn load(store: &Store, team: &Team, member: &Member) -> Result<Option<Plan>> {
    Ok(store.conn().query_row(
        "SELECT path,branch,base_commit,status FROM org_workspaces WHERE team_id=?1 AND member_id=?2",
        params![team.id, member.id],
        |r| Ok(Plan { path:r.get(0)?,branch:r.get(1)?,base:r.get(2)?,status:r.get(3)? })
    ).optional()?)
}

fn record(store: &Store, team: &str, member: &str, status: &str, reason: &str) -> Result<()> {
    store.retry_write(|| {
        let changed=store.conn().execute(
            "UPDATE org_workspaces SET status=?3, reason=?4, updated_at=?5 WHERE team_id=?1 AND member_id=?2",
            params![team, member, status, reason, crate::model::now_ms()]
        )?;
        ensure!(changed == 1, "Missing workspace record");
        Ok(())
    })
}

fn create(store: &Store, team: &Team, member: &Member, dir: &Path) -> Result<Plan> {
    let source = Path::new(&team.project_path);
    ensure!(
        regular_entry(&source.join(".git"))?,
        "The project must be a Git repository."
    );
    let plan = Plan {
        path: text(dir)?.to_owned(),
        branch: format!("jarvis/{}/{}", sanitize(&team.name), member.name),
        base: git_text(source, &["rev-parse", "--verify", "HEAD^{commit}"])?,
        status: "accepted".into(),
    };
    store.retry_write(|| {
        store.conn().execute(
            "INSERT INTO org_workspaces(team_id,member_id,path,branch,base_commit,status,updated_at)
             VALUES(?1,?2,?3,?4,?5,'accepted',?6)",
            params![team.id,member.id,plan.path,plan.branch,plan.base,crate::model::now_ms()]
        )?;
        Ok(())
    })?;
    Ok(plan)
}

fn git_path(dir: &Path, arg: &str) -> Result<PathBuf> {
    Ok(fs::canonicalize(git_text(
        dir,
        &["rev-parse", "--path-format=absolute", arg],
    )?)?)
}

fn verify(source: &Path, dir: &Path, plan: &Plan) -> Result<()> {
    ensure!(
        regular_entry(dir)? && regular_entry(&dir.join(".git"))?,
        "Missing checkout"
    );
    ensure!(
        git_path(dir, "--show-toplevel")? == fs::canonicalize(dir)?,
        "Unexpected worktree root"
    );
    let common = git_path(source, "--git-common-dir")?;
    ensure!(
        git_path(dir, "--git-common-dir")? == common,
        "Checkout belongs to another repository"
    );
    let meta = git_path(dir, "--git-dir")?;
    ensure!(
        meta.parent() == Some(common.join("worktrees").as_path()),
        "Directory is not a linked worktree"
    );
    let registration = fs::read_to_string(meta.join("gitdir"))?;
    ensure!(
        fs::canonicalize(registration.trim())? == fs::canonicalize(dir.join(".git"))?,
        "Git links to a different worktree"
    );
    let branch = format!("refs/heads/{}", plan.branch);
    ensure!(
        git_text(dir, &["symbolic-ref", "HEAD"])? == branch,
        "Unexpected checkout branch"
    );
    let current = git_text(dir, &["rev-parse", "--verify", "HEAD"])?;
    ensure!(
        current == git_text(source, &["rev-parse", "--verify", &branch])?,
        "Branch changed during verification"
    );
    if plan.status == "accepted" {
        ensure!(
            current == plan.base,
            "Branch has already advanced. No branch was reset."
        );
    } else {
        git_text(dir, &["merge-base", "--is-ancestor", &plan.base, &current])
            .context("The checkout no longer contains its registered base")?;
    }
    Ok(())
}

fn apply(team: &Team, member: &Member, dir: &Path, plan: &Plan) -> Result<()> {
    let source = Path::new(&team.project_path);
    ensure!(dir == Path::new(&plan.path), "Checkout path changed");
    ensure!(
        plan.branch == format!("jarvis/{}/{}", sanitize(&team.name), member.name),
        "Different planned branch"
    );
    ensure!(
        matches!(plan.base.len(), 40 | 64) && plan.base.bytes().all(|x| x.is_ascii_hexdigit()),
        "Invalid commit"
    );
    ensure!(
        regular_entry(&source.join(".git"))?
            && git_path(source, "--show-toplevel")? == fs::canonicalize(source)?,
        "The project must be a Git root"
    );
    if !regular_entry(dir)? {
        ensure!(
            plan.status == "accepted",
            "Registered checkout is missing. No replacement was created."
        );
        let branch = format!("refs/heads/{}", plan.branch);
        let tip = git_text(source, &["for-each-ref", "--format=%(objectname)", &branch])?;
        if tip.is_empty() {
            git_text(
                source,
                &[
                    "worktree",
                    "add",
                    "-b",
                    &plan.branch,
                    &plan.path,
                    &plan.base,
                ],
            )?;
        } else {
            ensure!(
                tip == plan.base,
                "An existing branch points to another commit."
            );
            git_text(source, &["worktree", "add", &plan.path, &plan.branch])?;
        }
    }
    verify(source, dir, plan)
}

pub(super) fn acquire(
    store: &Store,
    root: &Path,
    team: &Team,
    member: &Member,
) -> Result<(PathBuf, File)> {
    let (dir, guard) = location(root, team, member)?;
    let plan = match load(store, team, member)? {
        Some(plan) => plan,
        None => create(store, team, member, &dir)?,
    };
    ensure!(
        matches!(plan.status.as_str(), "accepted" | "ready"),
        "The isolated checkout for {} requires review",
        member.name
    );
    if let Err(e) = apply(team, member, &dir, &plan) {
        record(
            store,
            &team.id,
            &member.id,
            "indeterminate",
            &format!("{e:#}"),
        )?;
        return Err(e.context(format!("Could not verify the checkout for {}", member.name)));
    }
    if plan.status == "accepted" {
        record(store, &team.id, &member.id, "ready", "")?;
    }
    Ok((dir, guard))
}

pub(super) fn recover(store: &Store, root: &Path) -> Result<()> {
    let plans = {
        let mut stmt = store
            .conn()
            .prepare("SELECT team_id, member_id FROM org_workspaces WHERE status='accepted'")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (team_id, member_id) in plans {
        let result = (|| -> Result<()> {
            let team = store.team(&team_id)?;
            let member = store
                .members(&team_id)?
                .into_iter()
                .find(|m| m.id == member_id && m.worktree)
                .context("Checkout owner is no longer configured")?;
            acquire(store, root, &team, &member)?;
            Ok(())
        })();
        if let Err(e) = result {
            // Other owners may have finished the same recovery while we waited.
            store.retry_write(|| {
                store.conn().execute(
                    "UPDATE org_workspaces SET status='indeterminate',reason=?3,updated_at=?4
                     WHERE team_id=?1 AND member_id=?2 AND status='accepted'",
                    params![team_id, member_id, format!("{e:#}"), crate::model::now_ms()],
                )?;
                Ok(())
            })?;
        }
    }
    Ok(())
}
