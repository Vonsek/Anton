//! Anton's own copy of his source. His branches, tests and builds never touch a folder
//! that someone else works in, and nothing here can push.
use super::{is_builders_name, is_source, SOURCE_KEY};
use crate::{model::Team, store::Store};
use anyhow::{bail, ensure, Context, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

const OWNED: &str = "anton.owned";
/// The revision of the main line that the owner has chosen or installed. Only a finished
/// installation, a finished undo and the owner's own answer move it.
pub(super) const LINE: &str = "self_line";
/// Lies in the .git folder of the copies that Anton makes, tests and removes himself.
const COPY: &str = "anton-copy";

/// A whole checkout on a slow disk fits. Git that hangs must not hold the window or an update for ever.
const LIMIT: std::time::Duration = std::time::Duration::from_secs(600);

/// Git without hooks, monitors or stand-ins for objects that an agent could have left behind.
pub(super) fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let mut c = Command::new("git");
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().to_uppercase().starts_with("GIT_") { c.env_remove(name); }
    }
    c.args(["--no-replace-objects", "-c", "core.hooksPath=/dev/null", "-c", "core.fsmonitor=false", "-c", "core.longpaths=true",
        "-c", "core.commitGraph=false"])
        .args(args).current_dir(dir).env("GIT_TERMINAL_PROMPT", "0").env("GIT_GRAFT_FILE", "/dev/null");
    let command = *args.first().unwrap_or(&"");
    let out = crate::launch::finished(&mut c, LIMIT).map_err(|e| match e.kind() {
        std::io::ErrorKind::TimedOut => anyhow::anyhow!("git {command}: {e}"),
        _ => anyhow::Error::from(e).context("Git is missing"),
    })?;
    ensure!(out.ok(), "git {command}: {}", out.error());
    Ok(out.text().trim_end().to_owned())
}

/// The revision and everything before it.
pub(super) fn contains(dir: &Path, commit: &str, earlier: &str) -> bool {
    !earlier.is_empty() && ok(dir, &["merge-base", "--is-ancestor", earlier, commit])
}

pub(super) fn ok(dir: &Path, args: &[&str]) -> bool {
    git(dir, args).is_ok()
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Source {
    #[default]
    /// No folder has been chosen.
    Unset,
    Missing(PathBuf),
    /// Chosen, but not safe to work in. The code is translated by the app.
    Unusable(PathBuf, &'static str),
    Ready(PathBuf, String),
}

/// Why a folder cannot be Anton's own checkout, as a short code.
fn problem(dir: &Path) -> Option<&'static str> {
    if !is_source(dir) { return Some("not_anton"); }
    // A linked worktree shares its repository with whoever made it.
    if !dir.join(".git").is_dir() || dir.join(".git/objects/info/alternates").exists() { return Some("shared"); }
    let top = git(dir, &["rev-parse", "--show-toplevel"]).ok().and_then(|p| Path::new(&p).canonicalize().ok());
    if top.is_none() || top != dir.canonicalize().ok() { return Some("not_anton"); }
    if !ok(dir, &["symbolic-ref", "--short", "HEAD"]) { return Some("no_branch"); }
    for entry in std::fs::read_dir(dir.join(".git/worktrees")).into_iter().flatten().flatten() {
        let link = std::fs::read_to_string(entry.path().join("gitdir")).unwrap_or_default();
        let folder = Path::new(link.trim()).parent().map(Path::to_owned).unwrap_or_default();
        let ours = folder.file_name().is_some_and(|n| n.to_string_lossy().starts_with("change-"))
            && folder.parent().and_then(|p| p.canonicalize().ok()) == dir.parent().and_then(|p| p.canonicalize().ok());
        if !ours && folder.exists() { return Some("shared"); }
    }
    None
}

/// The folder that `status` looks at.
pub fn folder(store: &Store) -> Option<PathBuf> {
    store.get_meta(SOURCE_KEY).filter(|p| !p.trim().is_empty())
        .or_else(|| std::env::var("JARVIS_SOURCE").ok().filter(|p| !p.trim().is_empty())).map(PathBuf::from)
}

pub fn status(store: &Store) -> Source {
    look(folder(store))
}

/// The slow part of `status`: Git reads the folder.
pub fn look(dir: Option<PathBuf>) -> Source {
    let Some(dir) = dir else { return Source::Unset };
    if !dir.is_dir() { return Source::Missing(dir); }
    if let Some(why) = problem(&dir) { return Source::Unusable(dir, why); }
    if git(&dir, &["config", "--local", "--get", OWNED]).ok().as_deref() != Some("true") {
        return Source::Unusable(dir, "not_chosen");
    }
    let branch = git(&dir, &["symbolic-ref", "--short", "HEAD"]).unwrap_or_default();
    Source::Ready(dir, branch)
}

/// The checkout a change may start from, or the reason in plain words.
pub(super) fn ready(store: &Store) -> Result<(PathBuf, String)> {
    match status(store) {
        Source::Ready(dir, branch) => Ok((dir, branch)),
        Source::Unset => bail!("no_source"),
        Source::Missing(_) => bail!("source_missing"),
        Source::Unusable(_, why) => bail!("source_{why}"),
    }
}

fn never_push(dir: &Path) -> Result<()> {
    for remote in git(dir, &["remote"])?.lines() {
        git(dir, &["config", "--local", &format!("remote.{remote}.pushurl"), "disabled://anton-never-pushes"])?;
    }
    Ok(())
}

/// The owner chose this folder. Moves the team that builds Anton to it.
pub fn connect(store: &mut Store, dir: &Path) -> Result<Team> {
    ensure!(dir.is_absolute() && dir.is_dir(), "source_missing");
    if let Some(why) = problem(dir) { bail!("source_{why}"); }
    let path = dir.to_str().context("source_not_anton")?.to_owned();
    ensure!(super::changes::current(store)?.is_none(), "source_busy");
    let teams = store.teams()?;
    let saved = store.get_meta(SOURCE_KEY).unwrap_or_default();
    let old = teams.iter().find(|t| t.project_path.eq_ignore_ascii_case(&path))
        .or_else(|| teams.iter().find(|t| is_builders_name(&t.name)
            && (t.project_path == saved || !Path::new(&t.project_path).is_dir())));
    git(dir, &["config", "--local", OWNED, "true"])?;
    never_push(dir)?;
    let line = git(dir, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    if let Some(mut team) = old.cloned() {
        let roles = crate::adaptive::managed(&store.lead(&team.id)?.prompt)
            && store.member_by_name(&team.id, "developer")?.is_some()
            && store.member_by_name(&team.id, "reviewer")?.is_some();
        if roles {
            team.project_path = path.clone();
            store.update_team(&team)?;
            for m in store.members(&team.id)? { store.update_runtime(&m.id, |r| r.session_id = None)?; }
        } else {
            // Without an independent reviewer it cannot build Anton. Keep its history.
            team.name = format!("{} (tidigare)", team.name);
            store.update_team(&team)?;
        }
    }
    store.set_meta(SOURCE_KEY, &path)?;
    store.set_meta(LINE, &line)?;
    super::ensure_team(store, dir)
}

/// A new branch and folder from the main line. A crash halfway can be repeated.
pub(super) fn branch_off(source: &Path, name: &str) -> Result<(PathBuf, String, String)> {
    never_push(source)?;
    ensure!(git(source, &["status", "--porcelain"])?.is_empty(), "source_dirty");
    let base = git(source, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    let folder = source.parent().context("source_not_anton")?.join(name);
    // Flat, because a main line called "anton" would block every "anton/..." branch.
    let branch = format!("anton-{name}");
    let path = folder.to_str().context("source_not_anton")?;
    if folder.join(".git").is_file() && git(&folder, &["symbolic-ref", "--short", "HEAD"]).ok().as_deref() == Some(&branch) {
        ensure!(git(&folder, &["rev-parse", "HEAD"])? == base, "checkout_used");
    } else {
        ensure!(!folder.exists(), "checkout_used");
        git(source, &["worktree", "prune"])?;
        if ok(source, &["rev-parse", "--verify", &format!("refs/heads/{branch}")]) {
            ensure!(git(source, &["rev-parse", &format!("refs/heads/{branch}")])? == base, "checkout_used");
            git(source, &["worktree", "add", path, &branch])?;
        } else {
            git(source, &["worktree", "add", "-b", &branch, path, &base])?;
        }
    }
    Ok((folder, branch, base))
}

/// One revision in a new repository of its own. Nothing that an agent has set, hidden or left
/// in his folder or in the shared repository follows along, and the tests cannot change what
/// is built afterwards.
pub(super) fn copy(source: &Path, name: &str, commit: &str) -> Result<PathBuf> {
    let folder = source.parent().context("source_not_anton")?.join(name);
    discard(&folder)?;
    // The mark comes first, so that a copy that was cut off can be removed.
    std::fs::create_dir_all(folder.join(".git"))?;
    std::fs::write(folder.join(".git").join(COPY), "")?;
    // An empty template brings no hooks or attributes.
    git(&folder, &["init", "-q", "--template="])?;
    for (key, value) in [("core.autocrlf", "false"), ("core.longpaths", "true"), ("core.symlinks", "false")] {
        git(&folder, &["config", "--local", key, value])?;
    }
    git(&folder, &["fetch", "-q", "--no-tags", "--upload-pack=git -c 'safe.directory=*' -c uploadpack.allowAnySHA1InWant=true upload-pack",
        source.to_str().context("source_not_anton")?, commit])?;
    git(&folder, &["checkout", "-q", "--detach", commit])?;
    ensure!(git(&folder, &["rev-parse", "HEAD"])? == commit && git(&folder, &["status", "--porcelain", "--ignored"])?.is_empty(),
        "The copy is not the reviewed revision.");
    Ok(folder)
}

/// Removes such a copy, and never anything else.
pub(super) fn discard(folder: &Path) -> Result<()> {
    if !folder.exists() { return Ok(()); }
    // "remove_dir" takes only empty folders, which is what is left if the mark was never written.
    let _ = std::fs::remove_dir(folder.join(".git"));
    if std::fs::remove_dir(folder).is_ok() { return Ok(()); }
    ensure!(folder.join(".git").join(COPY).is_file(), "checkout_used");
    // The mark goes last, so that a removal that was cut off can be repeated.
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        if path.file_name().is_some_and(|n| n != ".git") {
            if path.is_dir() { std::fs::remove_dir_all(&path)? } else { std::fs::remove_file(&path)? }
        }
    }
    Ok(std::fs::remove_dir_all(folder)?)
}

/// Removes the folder of a finished change and its build output. The branch stays.
pub(super) fn clean(source: &Path, folder: &Path) {
    let ours = folder.parent() == source.parent()
        && folder.file_name().is_some_and(|n| n.to_string_lossy().starts_with("change-"));
    let Some((parent, name)) = folder.parent().zip(folder.file_name()).filter(|_| ours) else { return };
    // Git refuses if there are uncommitted files. Then everything is kept.
    if folder.exists() && !ok(source, &["worktree", "remove", &folder.to_string_lossy()]) { return; }
    let output = parent.join(format!("target-{}", name.to_string_lossy()));
    if std::fs::symlink_metadata(&output).is_ok_and(|m| m.is_dir() && !crate::storage::is_link_like(&m)) {
        let _ = std::fs::remove_dir_all(output);
    }
}
