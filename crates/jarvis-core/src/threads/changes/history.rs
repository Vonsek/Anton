//! The time machine: how the thread's files looked earlier, and the way back there.
//!
//! After every turn Anton keeps the files under a Git reference of their own, also what nobody has
//! committed. Going back changes the files only. The branch, and so every commit, stays where it is,
//! and what the files were is kept first, so going back can itself be undone. Keeping happens
//! without a click, so like a look it runs no program that the repository names. Very large files,
//! files that look like passwords and files with a filter are never kept, and never touched.
use super::*;

/// Older automatic points go away. What the owner went back from never does.
const POINTS: usize = 200;
// Only the old format inferred a title from the conversation. A missing local ID on a new
// point must never select unrelated words, even if Anton closed just after publishing the ref.
const LEGACY_SUBJECT: &str = "Kept by Anton";
const TURN_SUBJECT: &str = "Turn kept by Anton";
const COMMITS: &str = "--max-count=200";
/// The version before the first commit. Git knows it without having it.
const NOTHING: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
/// How long one Git command may take at the end of a turn. The next turn waits meanwhile.
const PATIENCE: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointKind {
    /// Saved in Git by the thread or somebody else.
    Commit,
    /// Kept by Anton when a turn ended.
    Turn,
    /// Kept by Anton before the owner went back.
    Before,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Point {
    pub commit: String,
    pub tree: String,
    /// Milliseconds.
    pub at: i64,
    pub kind: PointKind,
    /// The commit's own title, or what the owner had asked for.
    pub title: String,
    /// The thread began here.
    pub start: bool,
}

fn points_under(id: &str) -> String {
    format!("refs/anton/points/{id}/")
}

/// The last owner request in what this turn actually received.
pub(crate) fn owner_request(inbox: &[Message]) -> Option<String> {
    inbox.iter().rev().find(|m| m.from == USER).map(|m| m.id.clone())
}

// Local only. Promoting turn-* to kept-* preserves both the time and the object.
fn request_key(id: &str, at: i64, commit: &str) -> String {
    format!("point_request:{id}:{at}:{commit}")
}

fn turn_title(store: &Store, id: &str, at: i64, commit: &str, subject: &str) -> Result<String> {
    let text = match store.read_meta(&request_key(id, at, commit))? {
        Some(request) if request.is_empty() => None,
        Some(request) => store.message(&request)?.filter(|m| m.team_id == id && m.from == USER).map(|m| m.text),
        None if subject != LEGACY_SUBJECT => None,
        // Old points had no request ID. Don't guess when the last visible message was still
        // queued or has since been redelivered. Display-only messages never had an inbox row.
        None => store.conn().prepare_cached(
            "SELECT CASE WHEN i.message_id IS NULL OR i.delivered_at < ?3 THEN m.text ELSE '' END
             FROM messages m LEFT JOIN inbox i ON i.message_id=m.id
             WHERE m.team_id=?1 AND m.sender=?2 AND m.created_at<=?3
             ORDER BY m.created_at DESC, m.rowid DESC LIMIT 1"
        )?.query_row(params![id, USER, at], |r| r.get(0)).optional()?,
    };
    Ok(text.map_or(String::new(), |text| crate::supervisor::one_line(&text, 120)))
}

/// Keeps the files as they are now, when they differ from what is already kept. For the end of a
/// turn, while nothing else can start in the checkout. False when there was nothing to keep.
pub(super) fn keep(store: &Store, data_dir: &Path, id: &str, run: Option<&str>, request: Option<&str>) -> Result<bool> {
    if !is_thread(id) { return Ok(false); }
    // One that works directly in the project folder has no files of its own.
    let Ok((team, me)) = anton(store, id) else { return Ok(false) };
    let Some(_lock) = workspace::try_lock(data_dir, &team, &me)? else { return Ok(false) };
    // A stop frees the slot before its watcher gets here. Under the checkout lock no new turn
    // can start. Compare identities, since the next turn may already be done or our close delayed.
    let latest_run: Option<String> = store.conn().query_row(
        "SELECT id FROM org_runs WHERE team_id=?1 AND member=?2 ORDER BY rowid DESC LIMIT 1",
        [id, &me.name], |r| r.get(0),
    ).optional()?;
    if latest_run.as_deref() != run { return Ok(false); }
    // Half of a change that was cut off is nothing to go back to.
    if is_cut_off(data_dir, id) { return Ok(false); }
    let Some(own) = workspace::checkout(store, &team, &me)? else { return Ok(false) };
    let mut git = Git::within(Some(PATIENCE), &own.dir, true)?;
    // Unlike a look this stays, so it has to reach the disk. A later setting wins over an earlier.
    git.config.push(("core.fsync".into(), "all".into()));
    git.config.push(("core.looseCompression".into(), "1".into()));
    let scratch = tempfile::tempdir()?;
    let copy = git.with_index_in(scratch.path())?;
    let base = start(&copy, &project_head(Path::new(&team.project_path))?.0, &own);
    let tree = copy.stage(scratch.path(), How::Keep, &base)?.tree;
    let under = points_under(id);
    let latest = git.text(&["for-each-ref", "--sort=-creatordate", "--count=1", "--format=%(tree)", &under])?;
    if tree == latest || tree == git.text(&["rev-parse", "HEAD^{tree}"])? { return Ok(false); }
    let subject = if run.is_some() { TURN_SUBJECT } else { LEGACY_SUBJECT };
    let (commit, at) = save_point(&git, id, "turn", &tree, subject)?;
    if run.is_some() {
        // Never wait for a database writer under the checkout lock or let it stop Git pruning.
        match store.try_set_meta(&request_key(id, at, &commit), request.unwrap_or_default()) {
            Ok(true) => {}
            Ok(false) => eprintln!("Database busy, kept the files without a title"),
            Err(why) => eprintln!("Kept the files without a title: {why:#}"),
        }
    }
    let old = git.text(&["for-each-ref", "--sort=-refname", "--format=%(refname) %(objectname)", &format!("{under}turn-*")])?;
    for (name, commit) in old.lines().skip(POINTS).filter_map(|l| l.split_once(' ')) {
        git.run(&["update-ref", "-d", name, commit], b"")?;
        if let Some(at) = name.strip_prefix(&format!("{under}turn-")).and_then(|n| n.parse().ok()) {
            match store.try_write_now(|| Ok(store.conn().execute("DELETE FROM meta WHERE key=?1", [request_key(id, at, commit)])?)) {
                Ok(Some(_)) => {}
                Ok(None) => eprintln!("Database busy, could not remove a pruned point's title"),
                Err(why) => eprintln!("Could not remove a pruned point's title: {why:#}"),
            }
        }
    }
    Ok(true)
}

/// The same for the end of a turn, which it must never stop.
pub(crate) fn keep_or_say(store: &Store, data_dir: &Path, id: &str, run: &str, request: Option<&str>) {
    if let Err(why) = keep(store, data_dir, id, Some(run), request) { eprintln!("Could not keep the files for the time machine: {why:#}"); }
}

fn save_point(git: &Git, id: &str, kind: &str, tree: &str, subject: &str) -> Result<(String, i64)> {
    // Nothing about the conversation: whoever copies the repository can read this.
    let commit = git.commit(tree, &["HEAD"], subject)?;
    let at = now_ms();
    git.move_ref(&format!("{}{kind}-{at}", points_under(id)), &commit, "")?;
    Ok((commit, at))
}

/// Reuse a permanent point if possible. Otherwise protect the matching turn before files move.
fn protect_existing(git: &Git, id: &str, tree: &str) -> Result<Option<String>> {
    if git.text(&["rev-parse", "HEAD^{tree}"])? == tree { return git.text(&["rev-parse", "HEAD"]).map(Some); }
    let under = points_under(id);
    // Both before-* and kept-* sort ahead of the automatic turn-* points.
    let all = git.text(&["for-each-ref", "--sort=refname", "--format=%(tree) %(objectname) %(refname)", &under])?;
    for line in all.lines() {
        let mut parts = line.splitn(3, ' ');
        let (Some(t), Some(commit), Some(name)) = (parts.next(), parts.next(), parts.next()) else { continue };
        if t != tree { continue; }
        let Some((kind, at)) = name.strip_prefix(&under).and_then(|n| n.split_once('-')) else { continue };
        if !matches!(kind, "before" | "kept" | "turn") || at.parse::<i64>().is_err() { continue; }
        if kind == "turn" {
            // Keep its original time and title, but remove it from the pruning pool atomically.
            let rename = format!("create {under}kept-{at} {commit}\ndelete {name} {commit}\n");
            git.run(&["update-ref", "--stdin"], rename.as_bytes())?;
        }
        return Ok(Some(commit.to_owned()));
    }
    Ok(None)
}

impl Changes {
    /// The versions to choose between, the oldest first. What the files are now is not one of them.
    pub fn history(&self, store: &Store, id: &str) -> Result<Vec<Point>> {
        let mut all = Vec::new();
        let log = self.git.text(&["log", "--first-parent", COMMITS, "--no-show-signature", "--format=%H%x00%T%x00%ct%x00%s", "HEAD"])?;
        for line in log.lines().rev() {
            let mut parts = line.splitn(4, '\0');
            let (Some(commit), Some(tree), Some(at)) = (parts.next(), parts.next(), parts.next()) else { continue };
            all.push(Point {
                commit: commit.into(), tree: tree.into(), at: at.parse::<i64>().unwrap_or(0) * 1000, kind: PointKind::Commit,
                title: parts.next().unwrap_or("").into(), start: commit == self.base,
            });
        }
        let under = points_under(id);
        let kept = self.git.text(&["for-each-ref", "--sort=refname", "--format=%(objectname) %(tree) %(refname) %(subject)", &under])?;
        for line in kept.lines() {
            let mut parts = line.splitn(4, ' ');
            let (Some(commit), Some(tree), Some(name)) = (parts.next(), parts.next(), parts.next()) else { continue };
            let Some((kind, at)) = name.strip_prefix(&under).and_then(|n| n.split_once('-')) else { continue };
            let Ok(at) = at.parse::<i64>() else { continue };
            let kind = if kind == "before" { PointKind::Before } else { PointKind::Turn };
            // A title is optional. Its lookup must not hide a recoverable file tree.
            let title = if kind == PointKind::Turn {
                turn_title(store, id, at, commit, parts.next().unwrap_or_default()).unwrap_or_else(|why| {
                    eprintln!("Could not read the title of a saved turn at {at}: {why:#}");
                    String::new()
                })
            } else {
                String::new()
            };
            all.push(Point { commit: commit.into(), tree: tree.into(), at, kind, title, start: false });
        }
        all.sort_by_key(|p| p.at);
        // The same files twice in a row is one stop. A commit says more than what Anton kept.
        let mut out: Vec<Point> = Vec::new();
        for point in all {
            match out.last_mut().filter(|last| last.tree == point.tree) {
                Some(last) if last.kind != PointKind::Commit => *last = point,
                Some(last) => last.start |= point.start,
                None => out.push(point),
            }
        }
        if out.last().is_some_and(|last| last.tree == self.tree && !last.start) { out.pop(); }
        Ok(out)
    }

    /// Which files differ between two versions. None is the time before the first commit.
    pub fn between(&self, from: Option<&str>, to: &str) -> Result<Vec<FileChange>> {
        Ok(list(&self.git.run(&["diff-tree", "-r", "-z", "-M", "--raw", "--numstat", from.unwrap_or(NOTHING), to], b"")?))
    }

    /// The lines that differ in one of those files.
    pub fn compare(&self, from: Option<&str>, to: &str, file: &FileChange) -> Result<Diff> {
        self.git.diff(from.unwrap_or(NOTHING), to, file)
    }

    /// A whole file as it was, such as a picture. None when it is not there or is too large to show.
    pub fn file_at(&self, version: &str, path: &str) -> Result<Option<Vec<u8>>> {
        let name = format!("{version}:{path}");
        let size = self.git.out(&["cat-file", "-s", &name], b"")?;
        if !size.status.success() || String::from_utf8_lossy(&size.stdout).trim().parse::<u64>().map_or(true, |n| n > COPY) { return Ok(None); }
        self.git.run(&["cat-file", "blob", &name], b"").map(Some)
    }
}

/// Makes the thread's files what they were in `version`. The branch stays, so the difference is
/// ordinary work that is not committed. Returns the version to go back to for undo.
pub fn go_back(store: &Store, data_dir: &Path, id: &str, looked: &Looked, version: &str) -> Result<String> {
    ensure!(version.len() >= 40 && version.bytes().all(|b| b.is_ascii_hexdigit()), "Versionen finns inte längre");
    let work = open(store, data_dir, id)?;
    work.unlocked()?;
    let git = &work.git;
    ensure!(git.ok(&["cat-file", "-e", &format!("{version}^{{commit}}")]), "Versionen finns inte längre");
    let (head, into) = project_head(Path::new(&work.team.project_path))?;
    ensure!(start(git, &head, &work.own) == looked.base && into == looked.into, CHANGED);
    let copy = git.with_index_in(work.scratch.path())?;
    let staged = copy.stage(work.scratch.path(), How::Keep, &looked.base)?;
    // As in `everything`: the same name means the same files, and otherwise it takes one more look.
    if staged.tree != looked.tree { work.same(looked)?; }
    work.told.now(Doing::Comparing);
    if !staged.linked.is_empty() { return Err(linked(&staged.linked)); }
    // What Git is told to ignore stays ignored. Otherwise passwords and downloaded libraries would
    // suddenly look like new work, and the next step in time would move them.
    let steps: Vec<Step> = copy.steps(&staged.tree, version)?.into_iter()
        .filter(|s| s.path.rsplit('/').next() != Some(".gitignore")).collect();
    ensure!(!steps.is_empty(), "Filerna är redan så.");
    let own: Vec<&String> = steps.iter().map(|s| &s.path).filter(|p| staged.skipped.contains(*p)).collect();
    ensure!(own.is_empty(), "{} har ändringar som Anton inte kan spara undan, eftersom filen är mycket stor, ser ut som lösenord eller har ett filter. Spara den i git eller flytta den först. Ingenting har ändrats.", names(own));
    git.check(&steps)?;
    let letters = copy.letters(&steps)?;
    let way = git.in_the_way(&steps)?;
    ensure!(way.is_empty(), "{} är i vägen och är inte sparat i git. Flytta det först. Ingenting har ändrats.", names(&way));
    // Before anything moves. If the change is refused this is only one more point to choose.
    let saved = match protect_existing(git, id, &staged.tree)? {
        Some(commit) => commit,
        None => save_point(git, id, "before", &staged.tree, LEGACY_SUBJECT)?.0,
    };
    let mut swap = Swap::begin(&work.group, now_ms(), None, git)?;
    let ready = (|| {
        let coming: Vec<&str> = steps.iter().filter(|s| s.what != 'D').map(|s| s.path.as_str()).collect();
        let ready = write_files(git, version, &coming, &swap.j.room.join("new"))?;
        swap.j.moves = git.moves(&steps, ready, &swap.j.room)?;
        // What is moved aside must be what was kept.
        ensure!(git.edited(&steps, work.scratch.path())?.is_empty(), CHANGED);
        git.with_index_in(&swap.folder)?;
        let j = &mut swap.j;
        (j.from, j.branch, j.old, j.new) = (staged.tree.clone(), work.branch(), work.tip.clone(), work.tip.clone());
        (j.letters, j.title) = (letters, assistant::chat_name(store, &work.team).to_owned());
        Ok(())
    })();
    if let Err(why) = ready { return swap.give_up(why); }
    work.told.now(Doing::Moving);
    // It is done, whether this can be saved or not.
    if let Some(said) = swap.run(|_| Ok(()))? { store.set_meta(&note_key(id), &said).ok(); }
    Ok(saved)
}
