//! What is on the disk when the power goes, and a change so small that it can be run many times.
use super::*;
use std::cell::RefCell;
use std::collections::HashMap;

/// Playing back follows the rules of NTFS.
#[cfg(windows)]
mod cuts;

pub(super) const OLD: &str = "ägarens\n";
pub(super) const NEW: &str = "trådens\n";

/// A file with its text before and after the change.
pub(super) type Texts = (&'static str, Option<&'static str>, Option<&'static str>);

/// One removed, one new and two changed, in the order Git gives them.
pub(super) const FOUR: &[Texts] = &[("bort.txt", Some(OLD), None), ("ny.txt", None, Some(NEW)), ("också.txt", Some(OLD), Some(NEW)), ("ändrad.txt", Some(OLD), Some(NEW))];

/// One thing that Anton or Git did to a file. The bytes of a flushed file are on the disk, and so are
/// all names from before that.
#[derive(Clone, Debug)]
#[cfg_attr(unix, allow(dead_code))]
pub(in crate::threads::changes) enum Did {
    Folder(PathBuf),
    NoFolder(PathBuf),
    Wrote(PathBuf, Vec<u8>),
    Moved(PathBuf, PathBuf),
    Removed(PathBuf),
    Flushed(&'static str, PathBuf),
}

thread_local! {
    /// What was done, while somebody wants to know.
    static TAPE: RefCell<Option<Vec<Did>>> = const { RefCell::new(None) };
}

pub(in crate::threads::changes) fn push(did: Did) {
    TAPE.with_borrow_mut(|tape| if let Some(tape) = tape { tape.push(did); });
}

/// A folder and everything in it, and whether each is a folder.
pub(in crate::threads::changes) fn tree(path: &Path) -> Vec<(PathBuf, bool)> {
    let mut all = Vec::new();
    let Ok(entries) = fs::read_dir(path) else { return all };
    all.push((path.to_owned(), true));
    for entry in entries.flatten() {
        if entry.path().is_dir() { all.extend(tree(&entry.path())); } else { all.push((entry.path(), false)); }
    }
    all
}

type Snapshot = BTreeMap<PathBuf, Vec<u8>>;

/// The branches and indexes that a Git command can change. Git makes the disk write its objects down
/// before it names them, and never its logs.
pub(in crate::threads::changes) fn git_files(git: &Git) -> Option<Snapshot> {
    if !TAPE.with_borrow(|tape| tape.is_some()) { return None; }
    let named = |key: &str| git.env.iter().rev().find(|e| e.0 == key).map(|e| PathBuf::from(&e.1));
    let meta = named("GIT_DIR").unwrap_or_else(|| git.dir.join(".git"));
    let mut paths: Vec<PathBuf> = tree(&meta.join("refs")).into_iter().filter(|(_, folder)| !folder).map(|(path, _)| path).collect();
    paths.extend([meta.join("packed-refs"), meta.join("index")]);
    paths.extend(named("GIT_INDEX_FILE"));
    Some(paths.into_iter().filter_map(|path| fs::read(&path).ok().map(|bytes| (path, bytes))).collect())
}

/// Git writes to a file with the name of its lock, and then gives it the right name.
pub(in crate::threads::changes) fn git_wrote(git: &Git, before: Option<Snapshot>) {
    let Some(before) = before else { return };
    let after = git_files(git).unwrap();
    let flushes = git.config.iter().any(|c| c.0 == "core.fsync" && c.1 == "all");
    for (path, bytes) in &after {
        if before.get(path) == Some(bytes) { continue; }
        let lock = PathBuf::from(format!("{}.lock", path.display()));
        push(Did::Wrote(lock.clone(), bytes.clone()));
        if flushes { push(Did::Flushed("git", lock.clone())); }
        push(Did::Moved(lock, path.clone()));
    }
    for path in before.into_keys().filter(|path| !after.contains_key(path)) { push(Did::Removed(path)); }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(unix, allow(dead_code))]
enum What {
    Merge,
    Discard,
    Undo,
}

/// A project and a change that is ready to run in it, without a thread and a look at what it did.
pub(super) struct Small {
    pub repo: PathBuf,
    pub group: PathBuf,
    /// The folder of both, as Git writes it.
    root: PathBuf,
    old: String,
    new: String,
    /// What a discard saves: the parents are the branch and what was staged.
    all: String,
    journal: Vec<u8>,
    _tmp: tempfile::TempDir,
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        let to = to.join(path.file_name().unwrap());
        if path.is_dir() { copy(&path, &to); } else { fs::copy(&path, &to).unwrap(); }
    }
}

impl Small {
    pub fn new(files: &[Texts]) -> Small {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("nu/Projekt åäö");
        fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "--template=", "-b", "main"]);
        // Git can have another name for the same folder, and what Git and Anton do must fit together.
        let repo = PathBuf::from(git(&repo, &["rev-parse", "--path-format=absolute", "--show-toplevel"]));
        let root = repo.ancestors().nth(2).unwrap().to_owned();
        let group = root.join("nu/grupp");
        fs::create_dir(&group).unwrap();
        put(&repo, ".git/info/exclude", "node_modules/\n");
        for (key, value) in [("user.name", "Ägaren"), ("user.email", "owner@example.invalid"), ("core.autocrlf", "false"), ("commit.gpgsign", "false")] {
            git(&repo, &["config", key, value]);
        }
        let commit = |after: bool| {
            for (path, old, new) in files {
                let now = if after { new } else { old };
                if let Some(now) = now { put(&repo, path, now); } else { fs::remove_file(repo.join(path)).ok(); }
            }
            git(&repo, &["add", "-A"]);
            git(&repo, &["commit", "-q", "-m", if after { "after" } else { "before" }]);
            git(&repo, &["rev-parse", "HEAD"])
        };
        let (old, new) = (commit(false), commit(true));
        let tree = format!("{new}^{{tree}}");
        let staged = git(&repo, &["commit-tree", &tree, "-p", &new, "-m", "staged"]);
        let all = git(&repo, &["commit-tree", &tree, "-p", &new, "-p", &staged, "-m", "all"]);
        git(&repo, &["config", "core.autocrlf", "true"]);
        git(&repo, &["reset", "-q", "--hard", &old]);
        let mut small = Small { repo, group, root, old, new, all, journal: Vec::new(), _tmp: tmp };
        small.keep_as("start");
        small.journal = serde_json::to_vec(&small.ready(What::Merge).j).unwrap();
        small.keep_as("mall");
        small
    }

    fn keep_as(&self, name: &str) {
        copy(&self.root.join("nu"), &self.root.join(name));
    }

    /// Every path that is written down has the folder's name in it, so it is always the same folder.
    fn back_to(&self, name: &str) {
        fs::remove_dir_all(self.root.join("nu")).unwrap();
        copy(&self.root.join(name), &self.root.join("nu"));
    }

    /// What `merge`, `discard` and `undo` do before they run the change.
    fn ready(&self, what: What) -> Swap {
        let ours = Git::new(&self.repo, false).unwrap();
        let (from, to) = if what == What::Discard { (self.new.as_str(), self.old.as_str()) } else { (self.old.as_str(), self.new.as_str()) };
        let steps = ours.steps(from, to).unwrap();
        let room = (what == What::Merge).then(|| self.repo.join(".git").join(format!("{ID}-liten-1")));
        let mut swap = Swap::begin(&self.group, if what == What::Undo { 2 } else { 1 }, room, &ours).unwrap();
        let done = self.group.join(".change-1");
        let (ignored, kept): (Vec<Move>, Vec<Move>) = Swap::of_undo(&done).unwrap_or_default().into_iter().partition(|m| m.oid.is_empty());
        let mut ready: HashMap<String, Held> = kept.into_iter().filter_map(|m| Some((m.path, m.keep?))).collect();
        let missing: Vec<&str> = steps.iter().filter(|s| s.what != 'D' && !ready.contains_key(&s.path)).map(|s| s.path.as_str()).collect();
        ready.extend(write_files(&ours, to, &missing, &swap.j.room.join("new")).unwrap());
        swap.j.moves = ignored.into_iter().map(|m| Move { put: m.keep, keep: None, ..m }).collect();
        swap.j.moves.extend(ours.moves(&steps, ready, &swap.j.room).unwrap());
        let read = if what == What::Merge { vec!["read-tree", "-i", "-m", from, to] } else { vec!["read-tree", "--reset", to] };
        ours.with_index_in(&swap.folder).unwrap().run(&read, b"").unwrap();
        let saved = saved_under("liten") + "1";
        let j = &mut swap.j;
        (j.from, j.branch, j.old, j.new) = (from.to_owned(), "refs/heads/main".to_owned(), from.to_owned(), to.to_owned());
        match what {
            What::Merge => {}
            What::Discard => (j.keep, j.saved) = (true, Some((saved, self.all.clone()))),
            What::Undo => j.undone = Some((saved, self.all.clone(), done)),
        }
        swap
    }

    /// The change, ready to run. Everything on disk is as it was the first time.
    pub fn swap(&self) -> Swap {
        self.back_to("mall");
        Swap { folder: self.group.join(".change-1"), git: None, held: Vec::new(), moving: false, j: serde_json::from_slice(&self.journal).unwrap() }
    }

    /// Git cannot move the branch then, so the change goes back when every file is in its new place.
    pub fn stop_at_the_end(&self) {
        File::create(self.repo.join(".git/refs/heads/main.lock")).unwrap();
    }
}

/// How many times Git made the disk write everything down.
fn flushes(git: &Git, args: &[&str]) -> u64 {
    let told = tempfile::tempdir().unwrap();
    let file = told.path().join("git.json");
    let mut git = git.clone();
    git.env.push(("GIT_TRACE2_EVENT", file.clone().into()));
    git.run(args, b"").unwrap();
    fs::read_to_string(&file).unwrap().lines().map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|e| e["category"] == "fsync" && e["name"] == "hardware-flush").filter_map(|e| e["count"].as_u64()).sum()
}

/// After a power cut a branch or an index that was not forced to disk can be all zeros.
#[test]
fn git_forces_branches_and_the_index_to_disk() {
    let small = Small::new(FOUR);
    let ours = Git::new(&small.repo, false).unwrap();
    for args in [&["update-ref", "refs/heads/annan", "main"][..], &["read-tree", "--reset", "main"]] {
        assert!(flushes(&ours, args) > 0, "{args:?} only hopes that it reaches the disk");
    }
}
