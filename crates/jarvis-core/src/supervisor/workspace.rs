//! Isolated edits must never fall back to the owner's working directory.
//! Persist intent before Git touches a checkout and verify it after interruption.
use super::{sanitize, Member, Store, Team};
use crate::storage::{git_text, is_link_like};
use anyhow::{anyhow, bail, ensure, Context, Result};
use rusqlite::{params, OptionalExtension};
use std::fs::{self, File, TryLockError};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub(super) const UNVERIFIED: &str = "Could not verify the checkout for ";
/// How long a start waits for somebody else in the same checkout.
const PATIENCE: Duration = Duration::from_secs(8);
const IN_USE: &str = "Another operation is using this checkout.";

/// The start only met somebody else in the checkout, such as a Git from before an update. That
/// passes, so the start is left to the scheduler and nobody has to hear about it.
pub(super) fn in_use(why: &anyhow::Error) -> bool {
    format!("{why:#}").contains(IN_USE)
}

/// A checkout that was found in order. Nobody else touches it while the lock is held.
pub(crate) struct Taken {
    pub dir: PathBuf,
    pub head: String,
    #[allow(dead_code)] // Only held.
    pub lock: File,
}

struct Plan {
    path: String,
    branch: String,
    base: String,
    /// `accepted` until Git has made the checkout, then `ready`. Earlier versions locked a checkout
    /// with `indeterminate` after any error. It is checked like a ready one.
    status: String,
    reason: String,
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

/// Where the checkouts of a team are.
fn group(root: &Path, team: &Team) -> PathBuf {
    root.join("worktrees").join(&team.id)
}

fn lock_file(root: &Path, team: &Team, member: &Member) -> Result<File> {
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
    let group = group(root, team);
    directory(&root.join("worktrees"))?;
    directory(&group)?;
    open_lock(&group, &member.name)
}

fn open_lock(group: &Path, name: &str) -> Result<File> {
    let lock_path = group.join(format!(".{name}.lock"));
    regular_entry(&lock_path)?;
    Ok(File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?)
}

fn text(path: &Path) -> Result<&str> {
    path.to_str().context("Unsupported checkout path")
}

fn load(store: &Store, team: &Team, member: &Member) -> Result<Option<Plan>> {
    Ok(store.conn().query_row(
        "SELECT path,branch,base_commit,status,reason FROM org_workspaces WHERE team_id=?1 AND member_id=?2",
        params![team.id, member.id],
        |r| Ok(Plan { path:r.get(0)?,branch:r.get(1)?,base:r.get(2)?,status:r.get(3)?,reason:r.get(4)? })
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

/// Checkouts stay on disk after their members, so a name that comes back gets a folder and a
/// branch with a number after it.
fn free_place(store: &Store, source: &Path, team: &Team, member: &Member, group: &Path) -> Result<(PathBuf, String)> {
    for n in 1..100 {
        let name = if n == 1 { member.name.clone() } else { format!("{}-{n}", member.name) };
        let dir = group.join(&name);
        let branch = format!("jarvis/{}/{name}", sanitize(&team.name));
        let taken: bool = store.conn().query_row(
            "SELECT EXISTS(SELECT 1 FROM org_workspaces WHERE path=?1 OR branch=?2 COLLATE NOCASE)",
            params![text(&dir)?, branch], |r| r.get(0),
        )?;
        // The first choice is checked again before Git runs, and refused if it is not ours.
        if !taken && (n == 1 || !regular_entry(&dir)? && tip_of(source, &branch)?.is_empty()) {
            return Ok((dir, branch));
        }
    }
    bail!("No free name for the checkout of {}", member.name)
}

/// The commit of a local branch, or nothing.
fn tip_of(source: &Path, branch: &str) -> Result<String> {
    git_text(source, &["for-each-ref", "--format=%(objectname)", &format!("refs/heads/{branch}")])
}

fn head(source: &Path) -> Result<String> {
    git_text(source, &["rev-parse", "--verify", "HEAD^{commit}"])
}

fn create(store: &Store, team: &Team, member: &Member, group: &Path) -> Result<Plan> {
    let source = Path::new(&team.project_path);
    ensure!(
        regular_entry(&source.join(".git"))?,
        "The project must be a Git repository."
    );
    // Two projects can get the same branch name, and the first one must be saved before the next is chosen.
    static CHOOSING: Mutex<()> = Mutex::new(());
    let _choosing = CHOOSING.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, branch) = free_place(store, source, team, member, group)?;
    let mut plan = Plan {
        path: text(&dir)?.to_owned(),
        branch,
        base: head(source)?,
        status: "accepted".into(),
        reason: String::new(),
    };
    if regular_entry(&dir)? {
        // The record can be lost when older data is put back. An agent may have worked in the
        // checkout, so it is taken as it is, unless Git was stopped before its files were there.
        verify(&git_path(source, "--git-common-dir")?, &dir, &plan)?;
        plan.status = "ready".into();
    }
    store.retry_write(|| {
        store.conn().execute(
            "INSERT INTO org_workspaces(team_id,member_id,path,branch,base_commit,status,updated_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![team.id,member.id,plan.path,plan.branch,plan.base,plan.status,crate::model::now_ms()]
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

/// One line for each question. Every turn asks, and each start of Git takes a while on Windows.
fn answers<const N: usize>(dir: &Path, questions: &[&str]) -> Result<[String; N]> {
    // With the warning on, Git gives no name for HEAD in a project that also has a tag called HEAD.
    let ask = ["-c", "core.warnAmbiguousRefs=false", "rev-parse", "--path-format=absolute"];
    let text = git_text(dir, &[&ask[..], questions].concat())?;
    text.lines().map(str::to_owned).collect::<Vec<_>>().try_into()
        .map_err(|_| anyhow!("Unexpected answer from Git"))
}

struct Verified {
    /// The commit that is checked out.
    head: String,
    /// Git's own folder for the checkout.
    meta: PathBuf,
    /// False in the middle of a rebase of the member's own.
    on_branch: bool,
}

/// Everything about the checkout is as planned.
fn verify(common: &Path, dir: &Path, plan: &Plan) -> Result<Verified> {
    ensure!(
        regular_entry(dir)? && regular_entry(&dir.join(".git"))?,
        "Missing checkout"
    );
    let branch = format!("refs/heads/{}", plan.branch);
    let [root, repository, meta, head, tip, name] = answers(dir, &[
        "--show-toplevel", "--git-common-dir", "--git-dir", "HEAD", &branch, "--symbolic-full-name", "HEAD",
    ])?;
    ensure!(
        fs::canonicalize(root)? == fs::canonicalize(dir)?,
        "Unexpected worktree root"
    );
    ensure!(
        fs::canonicalize(repository)? == common,
        "Checkout belongs to another repository"
    );
    let meta = fs::canonicalize(meta)?;
    ensure!(
        meta.parent() == Some(common.join("worktrees").as_path()),
        "Directory is not a linked worktree"
    );
    let registration = fs::read_to_string(meta.join("gitdir"))?;
    ensure!(
        fs::canonicalize(registration.trim())? == fs::canonicalize(dir.join(".git"))?,
        "Git links to a different worktree"
    );
    // The member's own unfinished rebase leaves HEAD off the branch until it is done.
    let rebasing = plan.status != "accepted" && ["rebase-merge", "rebase-apply"].iter()
        .any(|kind| fs::read_to_string(meta.join(kind).join("head-name")).is_ok_and(|name| name.trim() == branch));
    if !rebasing {
        ensure!(name == branch, "Unexpected checkout branch");
        ensure!(head == tip, "Branch changed during verification");
    }
    if plan.status == "accepted" {
        ensure!(
            tip == plan.base,
            "Branch has already advanced. No branch was reset."
        );
    } else if tip != plan.base {
        git_text(dir, &["merge-base", "--is-ancestor", &plan.base, &tip])
            .context("The checkout no longer contains its registered base")?;
    }
    Ok(Verified { head, meta, on_branch: name == branch })
}

/// Both the folder and the branch are gone, so no work is left to protect. Begin again.
fn renew(store: &Store, team: &Team, member: &Member, dir: &Path, plan: &mut Plan) -> Result<()> {
    let source = Path::new(&team.project_path);
    if plan.status == "accepted" || regular_entry(dir)? || !tip_of(source, &plan.branch)?.is_empty() {
        return Ok(());
    }
    let base = head(source)?;
    store.retry_write(|| {
        store.conn().execute(
            "UPDATE org_workspaces SET status='accepted', base_commit=?3, reason='', updated_at=?4 WHERE team_id=?1 AND member_id=?2",
            params![team.id, member.id, base, crate::model::now_ms()],
        )?;
        Ok(())
    })?;
    plan.base = base;
    plan.status = "accepted".into();
    store.add_log(&team.id, &member.name, crate::model::LogKind::System,
        "Arbetskopian och dess gren var borta. En ny skapas från projektets senaste version.")
}

/// Files that are in the commit but not on disk. A checkout that was cut off has them.
fn lacks_files(dir: &Path) -> Result<bool> {
    let status = git_text(dir, &["status", "--porcelain", "--untracked-files=no"])?;
    Ok(status.lines().any(|line| line.chars().take(2).any(|c| c == 'D')))
}

/// Git was stopped while it made the checkout. Only what Git leaves then shows that no agent has
/// been in it. The row can be from an older copy of the data, and the files somebody's work.
fn finish_files(source: &Path, dir: &Path, meta: &Path, plan: &Plan) -> Result<()> {
    match fs::read_to_string(meta.join("locked")) {
        Ok(why) if why.trim() == "initializing" => {}
        Ok(_) => return Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    }
    // Git writes the index when every file is there. With one the files are complete, or an agent
    // has worked with them since.
    if !regular_entry(&meta.join("index"))? {
        // A Git from before a restart can still work here, and then Windows keeps its lock.
        let (lock, start) = (meta.join("index.lock"), Instant::now());
        while regular_entry(&lock)? {
            match fs::remove_file(&lock) {
                Err(e) if e.kind() != ErrorKind::NotFound && start.elapsed() >= PATIENCE => return Err(e).context(IN_USE),
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
                Ok(()) => {}
            }
        }
        if !regular_entry(&meta.join("index"))? {
            git_text(dir, &["reset", "--hard"])?;
        }
        ensure!(!lacks_files(dir)?, "The checkout is still incomplete");
    }
    // Last. An agent must never work in a checkout that still looks unfinished.
    if regular_entry(&meta.join("locked"))? {
        git_text(source, &["worktree", "unlock", &plan.path])?;
    }
    Ok(())
}

/// Where another worktree has the branch checked out.
fn used_elsewhere(source: &Path, branch: &str, path: &str) -> Result<bool> {
    let same = |a: &str, b: &str| a.replace('\\', "/").eq_ignore_ascii_case(&b.replace('\\', "/"));
    let list = git_text(source, &["worktree", "list", "--porcelain"])?;
    Ok(list.replace("\r\n", "\n").split("\n\n").any(|entry| {
        let field = |name: &str| entry.lines().find_map(|l| l.strip_prefix(name)).map(str::trim);
        field("branch ") == Some(branch) && !field("worktree ").is_some_and(|at| same(at, path))
    }))
}

fn apply(team: &Team, group: &Path, dir: &Path, plan: &Plan) -> Result<String> {
    let source = Path::new(&team.project_path);
    // The recorded names count. The member or the team can have a new name since.
    ensure!(dir.parent() == Some(group), "Checkout path changed");
    ensure!(plan.branch.starts_with("jarvis/"), "Different planned branch");
    ensure!(
        matches!(plan.base.len(), 40 | 64) && plan.base.bytes().all(|x| x.is_ascii_hexdigit()),
        "Invalid commit"
    );
    let not_root = "The project must be a Git root";
    ensure!(regular_entry(&source.join(".git"))?, not_root);
    let [root, common] = answers(source, &["--show-toplevel", "--git-common-dir"])?;
    ensure!(fs::canonicalize(root)? == fs::canonicalize(source)?, not_root);
    let found = regular_entry(dir)?;
    if !found {
        let branch = format!("refs/heads/{}", plan.branch);
        let tip = tip_of(source, &plan.branch)?;
        if plan.status != "accepted" {
            // Somebody removed the folder. The commits are still on the member's own branch.
            ensure!(!tip.is_empty(), "Both the checkout and its branch are missing. No replacement was created.");
            ensure!(!used_elsewhere(source, &branch, &plan.path)?, "The branch is checked out somewhere else.");
            git_text(source, &["worktree", "add", "--force", &plan.path, &plan.branch])?;
        } else if tip.is_empty() {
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
    let Verified { head, meta, .. } = verify(&fs::canonicalize(common)?, dir, plan)?;
    if found {
        finish_files(source, dir, &meta, plan)?;
    }
    Ok(head)
}

pub(crate) struct Checkout {
    pub dir: PathBuf,
    pub branch: String,
    /// The commit it started from.
    pub base: String,
    /// The commit that is checked out.
    pub head: String,
}

/// The checkout as the last turn left it, or None before the first turn. Changes nothing.
pub(crate) fn checkout(store: &Store, team: &Team, member: &Member) -> Result<Option<Checkout>> {
    let Some(plan) = load(store, team, member)?.filter(|p| p.status != "accepted") else { return Ok(None) };
    let dir = PathBuf::from(&plan.path);
    let Verified { head, on_branch, .. } = verify(&git_path(Path::new(&team.project_path), "--git-common-dir")?, &dir, &plan)?;
    // An agent may go on with its own rebase. Nobody else may build on a half done one.
    ensure!(on_branch, "Tråden är mitt i en sammanslagning i git. Be den avsluta den först.");
    Ok(Some(Checkout { dir, branch: plan.branch, base: plan.base, head }))
}

/// The lock a turn holds for as long as it works in the checkout.
pub(crate) fn lock(root: &Path, team: &Team, member: &Member) -> Result<File> {
    when_free(|| try_lock(root, team, member))
}

/// The same for a checkout that the database does not know any more. `group` is the folder it is in.
pub(crate) fn lock_in(group: &Path, name: &str) -> Result<File> {
    when_free(|| try_lock_in(group, name))
}

fn when_free(take: impl Fn() -> Result<Option<File>>) -> Result<File> {
    let start = Instant::now();
    loop {
        if let Some(lock) = take()? {
            return Ok(lock);
        }
        ensure!(start.elapsed() < PATIENCE, IN_USE);
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The same without waiting. None while somebody else has it, such as a merge or a discard.
pub(crate) fn try_lock(root: &Path, team: &Team, member: &Member) -> Result<Option<File>> {
    if_free(lock_file(root, team, member)?)
}

/// `lock_in` without waiting.
pub(crate) fn try_lock_in(group: &Path, name: &str) -> Result<Option<File>> {
    if_free(open_lock(group, name)?)
}

fn if_free(lock: File) -> Result<Option<File>> {
    match lock.try_lock() {
        Ok(()) => Ok(Some(lock)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}

pub(crate) fn acquire(
    store: &Store,
    root: &Path,
    team: &Team,
    member: &Member,
) -> Result<Taken> {
    let lock = lock(root, team, member).with_context(|| format!("{UNVERIFIED}{}", member.name))?;
    acquire_locked(store, root, team, member, lock)
}

/// For whoever already has the lock.
pub(crate) fn acquire_locked(store: &Store, root: &Path, team: &Team, member: &Member, lock: File) -> Result<Taken> {
    let (dir, head) = prepare(store, &group(root, team), team, member).with_context(|| format!("{UNVERIFIED}{}", member.name))?;
    Ok(Taken { dir, head, lock })
}

fn prepare(store: &Store, group: &Path, team: &Team, member: &Member) -> Result<(PathBuf, String)> {
    let mut plan = match load(store, team, member)? {
        Some(plan) => plan,
        None => create(store, team, member, group)?,
    };
    ensure!(plan.status != "archived", "The isolated checkout for {} is archived", member.name);
    let dir = PathBuf::from(&plan.path);
    let head = match renew(store, team, member, &dir, &mut plan).and_then(|()| apply(team, group, &dir, &plan)) {
        Ok(head) => head,
        Err(e) => {
            // Keep the reason, not a lock. The next start checks everything again, just as strictly.
            record(store, &team.id, &member.id, &plan.status, &format!("{e:#}"))?;
            return Err(e);
        }
    };
    if plan.status != "ready" || !plan.reason.is_empty() {
        record(store, &team.id, &member.id, "ready", "")?;
    }
    Ok((dir, head))
}

pub(super) fn recover(store: &Store, root: &Path, over: impl Fn() -> bool) -> Result<()> {
    let plans = {
        let mut stmt = store
            .conn()
            .prepare("SELECT team_id, member_id FROM org_workspaces WHERE status='accepted'")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (team_id, member_id) in plans {
        // The next start goes on from here.
        if over() {
            return Ok(());
        }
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
                    "UPDATE org_workspaces SET reason=?3,updated_at=?4
                     WHERE team_id=?1 AND member_id=?2 AND status='accepted'",
                    params![team_id, member_id, format!("{e:#}"), crate::model::now_ms()],
                )?;
                Ok(())
            })?;
        }
    }
    Ok(())
}
