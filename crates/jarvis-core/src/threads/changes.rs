//! What a thread changed in its own checkout, and the owner's merge, discard and undo.
//!
//! Looking runs no program that the repository names (hooks, filters, diff tools, file monitors)
//! and writes nothing to it. The other three are the owner's own clicks. They read files the way
//! Git does, filters such as Git LFS included, but never run hooks, push or force. Git never gets
//! to touch the files in a folder: `swap` does, and it can always go back. When in doubt, refuse.
use super::*;
use crate::paths::path_within;
use crate::supervisor::workspace::{self, Checkout};
use anyhow::Context;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

mod disk;
pub mod history;
mod letters;
mod swap;
use letters::{alike, loose, upwards, Disk};
use swap::{aside::{aged, tidy, Shelf}, away, busy, exists, half_changed, is_link, is_unfinished, linked, settle, stays_inside, write_files, Half, Held, Move, Swap};
pub use swap::CHANGED;

const WORKING: &str = "Tråden arbetar. Vänta tills den är klar eller stoppa den först.";
const CHANGING: &str = "En ändring i tråden görs eller lagas just nu. Vänta en stund och försök igen.";
pub(crate) const MENDING: &str = "Anton lagar en ändring som blev avbruten. Tråden fortsätter av sig själv när det är klart.";
/// Longer diffs and lines are cut. Nobody reads them, and the window must stay fast.
const MAX_BYTES: u64 = 8 * 1024 * 1024;
const MAX_LINES: usize = 50_000;
const MAX_CHARS: usize = 2_000;
/// Looking copies files into a temporary folder. Larger ones are only named, so a video never
/// fills the disk.
const COPY: u64 = 20 * 1024 * 1024;
const COPY_ALL: u64 = 300 * 1024 * 1024;
/// What is once in the history of a project stays there, so ask before something this large.
const LARGE: u64 = 50 * 1024 * 1024;
/// More new files than this is something downloaded that Git should have been told to ignore.
const MANY: usize = 5_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    New,
    Deleted,
    Renamed,
    Changed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    /// The earlier name of a renamed file.
    pub old: Option<String>,
    pub kind: Kind,
    pub added: usize,
    pub removed: usize,
    pub binary: bool,
    /// Too large to be copied and compared.
    pub large: bool,
}

/// What the owner was looking at. Merge and discard refuse when it is no longer so.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Looked {
    pub tree: String,
    pub into: Option<String>,
    /// The commit the files are compared with. It moves when the owner takes back an earlier merge,
    /// and then a merge would bring that along as well.
    pub base: String,
    /// The changed files, so that a merge can say no at once when the owner has not saved one of them.
    pub files: Vec<String>,
}

/// What a merge, a discard or an undo is doing. That takes seconds, and longer on a busy computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doing {
    Reading,
    Comparing,
    Moving,
}

static DOING: Mutex<BTreeMap<String, Doing>> = Mutex::new(BTreeMap::new());

/// What goes on in the thread right now, if anything does.
pub fn doing(id: &str) -> Option<Doing> {
    DOING.lock().unwrap_or_else(|e| e.into_inner()).get(id).copied()
}

/// Tells what goes on until it is dropped.
struct Told(String);

impl Told {
    fn now(&self, doing: Doing) {
        DOING.lock().unwrap_or_else(|e| e.into_inner()).insert(self.0.clone(), doing);
    }
}

impl Drop for Told {
    fn drop(&mut self) {
        DOING.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
    }
}

pub struct Changes {
    pub files: Vec<FileChange>,
    pub added: usize,
    pub removed: usize,
    /// The branch the project folder is on, where a merge ends up.
    pub into: Option<String>,
    /// Some of it is not committed yet.
    pub uncommitted: bool,
    /// The latest discarded work, when it can still be put back.
    pub undo: Option<String>,
    /// Links and repositories of their own, which are never part of the changes.
    pub left_out: Vec<String>,
    /// Files that are not committed and so large that merging them needs a yes.
    pub large: Vec<String>,
    /// New files that are not committed and look like passwords or keys.
    secret: Vec<String>,
    /// Names exactly this version of the files.
    pub tree: String,
    base: String,
    /// The commit that the project folder is on.
    project: String,
    git: Git,
    // The files as Git objects. They live here, not in the owner's repository.
    _scratch: tempfile::TempDir,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Same,
    Added,
    Removed,
    /// Lines are left out here. The text says where the next part belongs.
    Gap,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub kind: LineKind,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Diff {
    pub lines: Vec<Line>,
    /// Characters in the longest line.
    pub widest: usize,
    /// The rest was left out.
    pub cut: bool,
}

#[derive(Clone)]
struct Git {
    dir: PathBuf,
    config: Vec<(String, String)>,
    env: Vec<(&'static str, OsString)>,
    /// Everything stops when nobody holds the other end any more. Without one it always finishes.
    wanted: Option<Weak<()>>,
    /// How long one command may take, for whoever keeps others waiting.
    limit: Option<Duration>,
    /// The filters that the configuration names.
    filters: Vec<String>,
    /// Asked for once. Starting Git costs more than most of what it does here, above all on a busy computer.
    places: Arc<OnceLock<Places>>,
}

/// Where Git keeps things for a checkout.
#[derive(Clone)]
struct Places {
    meta: PathBuf,
    index: PathBuf,
    objects: PathBuf,
}

/// The project folder as its owner has left it.
struct Standing {
    /// None in the middle of a rebase, for example.
    branch: Option<String>,
    commit: String,
    /// Files that Git takes for changed since the latest commit, staged or not. New ones are not among them,
    /// and one with other line endings only can be there although Git would save the same.
    edited: Vec<Step>,
    /// The files that are staged in another version than the commit has.
    staged: HashSet<String>,
    /// A merge has left files that the owner must decide about.
    unmerged: bool,
}

/// A large project on a slow disk stays well under this.
const LIMIT: Duration = Duration::from_secs(600);

#[derive(Debug)]
struct TooSlow;

impl std::fmt::Display for TooSlow {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Git blev inte klart på 10 minuter och stoppades.")
    }
}

impl std::error::Error for TooSlow {}

fn fields(raw: &[u8]) -> impl Iterator<Item = String> + '_ {
    raw.split(|b| *b == 0).filter(|f| !f.is_empty()).map(|f| String::from_utf8_lossy(f).into_owned())
}

/// "a.txt, b.txt, c.txt +4"
pub fn names<'a>(all: impl IntoIterator<Item = &'a String>) -> String {
    let all: Vec<&str> = all.into_iter().map(String::as_str).collect();
    let rest = all.len().saturating_sub(3);
    all[..all.len() - rest].join(", ") + &if rest > 0 { format!(" +{rest}") } else { String::new() }
}

impl Git {
    fn new(dir: &Path, looking: bool) -> Result<Self> {
        Self::within(None, dir, looking)
    }

    fn within(limit: Option<Duration>, dir: &Path, looking: bool) -> Result<Self> {
        let mut git = Git { dir: dir.to_owned(), config: Vec::new(), env: Vec::new(), wanted: None, limit, filters: Vec::new(), places: Arc::default() };
        for (key, value) in [("core.hooksPath", "/dev/null"), ("core.fsmonitor", "false"), ("submodule.recurse", "false"),
            ("core.safecrlf", "false"), ("core.longpaths", "true"), ("core.splitIndex", "false"), ("gc.auto", "0"), ("maintenance.auto", "false"),
            // Advice looks like a fault to `listed`.
            ("advice.sparseIndexExpanded", "false")] {
            git.config.push((key.into(), value.into()));
        }
        // One test makes Git hang with a hook.
        if cfg!(test) && dir.join(".git/test-hooks").exists() { git.config.retain(|(key, _)| key != "core.hooksPath"); }
        // Git also takes hooks and filters from any name in the configuration, so turn off each one.
        let found = git.out(&["config", "--name-only", "-z", "--get-regexp", r"^(filter|hook)\."], b"")?.stdout;
        for key in String::from_utf8(found)?.split_terminator('\0') {
            let Some((name, _)) = key.rsplit_once('.') else { continue };
            if name.starts_with("hook.") {
                git.config.push((format!("{name}.enabled"), "false".into()));
            } else if !git.filters.iter().any(|known| known == name) {
                git.filters.push(name.to_owned());
            }
        }
        // Git by itself only waits for the disk with objects. After a power cut a branch or the index could
        // be all zeros.
        git.config.push(("core.fsync".into(), "all".into()));
        Ok(if looking { git.looking() } else { git })
    }

    /// The same without the owner's filters. When Git writes an index it reads each file that is as new as the
    /// index again, and a filter that never ends would hold it.
    fn unfiltered(&self) -> Git {
        let mut git = self.clone();
        for name in &self.filters {
            for (what, value) in [("clean", ""), ("process", ""), ("required", "false")] {
                git.config.push((format!("{name}.{what}"), value.into()));
            }
        }
        git
    }

    /// The same for a look, which runs no filters and keeps nothing.
    fn looking(&self) -> Git {
        let mut git = self.unfiltered();
        for (key, value) in &mut git.config {
            if key == "core.fsync" { *value = "none".into(); }
        }
        git.config.push(("core.looseCompression".into(), "0".into()));
        // Never fetch missing files from a server.
        git.env.push(("GIT_NO_LAZY_FETCH", "1".into()));
        git
    }

    fn places(&self) -> Result<Places> {
        if let Some(places) = self.places.get() { return Ok(places.clone()); }
        let said = self.text(&["rev-parse", "--path-format=absolute", "--git-dir", "--git-path", "index", "--git-path", "objects"])?;
        let [meta, index, objects] = said.lines().map(PathBuf::from).collect::<Vec<_>>().try_into()
            .map_err(|_| anyhow!("Git kunde inte göra klart det: {}", crate::supervisor::one_line(&said, 300)))?;
        Ok(self.places.get_or_init(|| Places { meta, index, objects }).clone())
    }

    /// The same checkout with another index.
    fn indexed(&self, index: PathBuf) -> Git {
        let mut git = Git { places: Arc::default(), ..self.clone() };
        git.env.push(("GIT_INDEX_FILE", index.into()));
        git
    }

    /// One question instead of four, so that what the owner has to do first is said at once.
    fn standing(&self) -> Result<Standing> {
        let said = self.run(&["status", "--porcelain=v2", "-z", "--branch", "--no-ahead-behind", "--no-renames", "--untracked-files=no", "--ignore-submodules=dirty"], b"")?;
        let mut now = Standing { branch: None, commit: String::new(), edited: Vec::new(), staged: HashSet::new(), unmerged: false };
        for line in fields(&said) {
            if let Some(name) = line.strip_prefix("# branch.head ") {
                now.branch = Some(name.to_owned()).filter(|name| name != "(detached)");
            }
            if let Some(commit) = line.strip_prefix("# branch.oid ") { now.commit = commit.to_owned(); }
            now.unmerged |= line.starts_with("u ");
            // "1 .M N... 100644 100644 100644 <commit> <index>", and then the path, which can have spaces in it.
            let parts: Vec<&str> = line.splitn(9, ' ').collect();
            let ["1", what, _, mode, _, new_mode, oid, new_oid, path] = parts[..] else { continue };
            if !what.starts_with('.') { now.staged.insert(path.to_owned()); }
            now.edited.push(Step {
                what: if mode.trim_matches('0').is_empty() { 'A' } else { 'M' }, path: path.to_owned(),
                mode: mode.to_owned(), new_mode: new_mode.to_owned(), oid: oid.to_owned(), new_oid: new_oid.to_owned(),
            });
        }
        Ok(now)
    }

    /// Commits these files. The name is Anton's when the owner has not told Git theirs.
    fn commit(&self, tree: &str, parents: &[&str], title: &str) -> Result<String> {
        let mut args = vec!["commit-tree", tree];
        for parent in parents { args.extend(["-p", parent]); }
        args.extend(["-m", title]);
        self.text(&args).or_else(|why| {
            if self.ok(&["var", "GIT_COMMITTER_IDENT"]) && self.ok(&["var", "GIT_AUTHOR_IDENT"]) { return Err(why); }
            let mut anton = self.clone();
            anton.config.push(("user.name".into(), "Anton".into()));
            anton.config.push(("user.email".into(), "anton@localhost".into()));
            anton.text(&args)
        })
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new("git");
        c.args(["--no-optional-locks", "--literal-pathspecs"]).args(args).current_dir(&self.dir)
            .env("GIT_TERMINAL_PROMPT", "0").env("GIT_CONFIG_COUNT", self.config.len().to_string());
        for (i, (key, value)) in self.config.iter().enumerate() {
            c.env(format!("GIT_CONFIG_KEY_{i}"), key).env(format!("GIT_CONFIG_VALUE_{i}"), value);
        }
        c.envs(self.env.iter().map(|(k, v)| (k, v)));
        crate::providers::hide_window(&mut c);
        c
    }

    fn still_wanted(&self) -> Result<()> {
        ensure!(self.wanted.as_ref().is_none_or(|w| w.strong_count() > 0), "nobody waits for this any more");
        Ok(())
    }

    fn in_time(&self, began: Instant) -> Result<()> {
        // A test does not wait ten minutes. Its hook or filter says when Git hangs.
        let hangs = cfg!(test) && self.limit.is_some() && fs::remove_file(self.dir.join("../hangs")).is_ok();
        ensure!(!hangs && self.limit.is_none_or(|limit| began.elapsed() < limit), TooSlow);
        Ok(())
    }

    /// What Git writes, until it has ended. A program that it started can keep the pipe open for longer.
    fn read(&self, child: &mut std::process::Child, began: Instant, pipe: &Receiver<std::io::Result<Vec<u8>>>) -> Result<Vec<u8>> {
        loop {
            match pipe.recv_timeout(Duration::from_millis(50)) {
                Err(RecvTimeoutError::Timeout) => if let Err(stop) = self.still_wanted().and_then(|()| self.in_time(began)) {
                    crate::supervisor::kill_tree(child.id());
                    child.kill().ok();
                    child.wait()?;
                    return Err(stop);
                },
                read => return Ok(read??),
            }
        }
    }

    fn out(&self, args: &[&str], input: &[u8]) -> Result<Output> {
        // On threads that are used again: a look runs some twenty commands, and there are many looks.
        fn all(pipe: Option<impl Read + Send + 'static>) -> std::io::Result<Receiver<std::io::Result<Vec<u8>>>> {
            crate::background::result(move || {
                let mut all = Vec::new();
                pipe.map_or(Ok(0), |mut p| p.read_to_end(&mut all)).map(|_| all)
            })
        }
        self.still_wanted()?;
        #[cfg(test)]
        crate::storage::GIT_STARTS.with(|n| n.set(n.get() + 1));
        #[cfg(test)]
        let before = tests::power::git_files(self);
        let began = Instant::now();
        let mut child = self.command(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().map_err(|e| if self.dir.is_dir() { anyhow!("git saknas: {e}") } else { away(&self.dir) })?;
        let (stdout, stderr) = (all(child.stdout.take())?, all(child.stderr.take())?);
        if let Some(mut pipe) = child.stdin.take().filter(|_| !input.is_empty()) {
            let input = input.to_vec();
            // Git may stop reading early. Its exit code says so.
            crate::background::run(move || { pipe.write_all(&input).ok(); })?;
        }
        let stdout = self.read(&mut child, began, &stdout)?;
        let stderr = self.read(&mut child, began, &stderr)?;
        let done = Output { stdout, stderr, status: child.wait()? };
        #[cfg(test)]
        tests::power::git_wrote(self, before);
        Ok(done)
    }

    fn run(&self, args: &[&str], input: &[u8]) -> Result<Vec<u8>> {
        let out = self.out(args, input)?;
        if !out.status.success() { return Err(Self::failed(&out)); }
        Ok(out.stdout)
    }

    fn failed(out: &Output) -> anyhow::Error {
        let said = String::from_utf8_lossy(&out.stderr);
        let why: Vec<&str> = said.lines().filter(|l| !l.starts_with("hint:") && !l.starts_with("warning:")).collect();
        anyhow!("Git kunde inte göra klart det: {}", crate::supervisor::one_line(&why.join(" "), 300))
    }

    fn text(&self, args: &[&str]) -> Result<String> {
        Ok(String::from_utf8_lossy(&self.run(args, b"")?).trim_end().to_owned())
    }

    /// The answer to a question, or None when Git says no. A Git that cannot answer has not said no.
    fn asks(&self, args: &[&str]) -> Result<Option<String>> {
        let out = self.out(args, b"")?;
        match out.status.code() {
            Some(0) => Ok(Some(String::from_utf8_lossy(&out.stdout).trim_end().to_owned())),
            Some(1) => Ok(None),
            _ => Err(Self::failed(&out)),
        }
    }

    fn ok(&self, args: &[&str]) -> bool {
        self.out(args, b"").is_ok_and(|o| o.status.success())
    }

    /// The same checkout with a copy of its index, so the real one stays as it is.
    fn with_index_in(&self, folder: &Path) -> Result<Git> {
        let (from, to) = (self.places()?.index, folder.join("index"));
        let written = fs::metadata(&from)?.modified()?;
        // Read it in one go. The thread's own Git must be able to replace it at any time.
        disk::write(&to, fs::read(&from)?)?;
        // Nobody else uses this one, so a lock is left from a Git that was cut off.
        disk::remove_file(folder.join("index.lock")).ok();
        // Git compares this time with the files to notice an edit made just after the index.
        File::options().write(true).open(&to)?.set_modified(written)?;
        Ok(self.indexed(to))
    }

    /// Git only warns about a folder it cannot read. Nothing may be skipped without a word.
    fn listed(&self, args: &[&str]) -> Result<Vec<String>> {
        let out = self.out(args, b"")?;
        let said = String::from_utf8_lossy(&out.stderr);
        ensure!(out.status.success() && said.trim().is_empty(), "Git kunde inte läsa alla filer. Ingenting har ändrats: {}", crate::supervisor::one_line(&said, 300));
        Ok(fields(&out.stdout).collect())
    }

    /// New files and folders, folders as one name with a slash at the end.
    fn new_roots(&self) -> Result<Vec<String>> {
        self.listed(&["ls-files", "-z", "--others", "--directory", "--exclude-standard"])
    }

    /// Makes Git skip these files and folders.
    fn except(paths: &[String], scratch: &Path) -> Result<String> {
        let mut rules = String::new();
        for path in paths {
            rules.push('/');
            for c in path.trim_end_matches('/').chars() {
                if matches!(c, '\\' | '*' | '?' | '[' | ' ' | '!' | '#') { rules.push('\\'); }
                rules.push(c);
            }
            rules.push('\n');
        }
        let file = scratch.join("left-out");
        fs::write(&file, rules)?;
        Ok(format!("--exclude-from={}", file.display()))
    }

    /// Like `new_roots`, but without folders where nothing is new: empty ones, and those with only ignored files.
    fn new_things(&self, scratch: &Path) -> Result<Vec<String>> {
        fn links(dir: &Path) -> bool {
            fs::read_dir(dir).into_iter().flatten().flatten()
                .any(|e| e.metadata().is_ok_and(|m| crate::storage::is_link_like(&m) || m.is_dir() && links(&e.path())))
        }
        // To tell, Git has to look inside, and it never gets out of a link that leads back to itself. So a
        // folder with a link in it counts as new.
        let (mut found, rest): (Vec<String>, Vec<String>) = self.new_roots()?.into_iter().partition(|root| {
            let at = self.dir.join(root.trim_end_matches('/'));
            is_link(&at) || links(&at)
        });
        if rest.is_empty() { return Ok(found); }
        let except = Self::except(&found, scratch)?;
        for path in self.listed(&["ls-files", "-z", "--others", "--directory", "--no-empty-directory", "--exclude-standard", &except])? {
            // A rule in the project can say that Git must not skip it.
            if !found.contains(&path) { found.push(path); }
        }
        Ok(found)
    }

    /// Links and other repositories among the new files. Git for Windows walks into a junction as
    /// if it were a folder, also one that leads back to itself, so find them before it does. `turned` are
    /// files that are folders now. Returns the new files and folders as well.
    fn strangers(&self, turned: &BTreeSet<&String>) -> Result<(Vec<String>, Vec<String>)> {
        fn walk(git: &Git, path: &str, out: &mut Vec<String>) -> Result<()> {
            let at = git.dir.join(path);
            if is_link(&at) || at.join(".git").exists() { out.push(path.to_owned()); return Ok(()); }
            let Ok(entries) = fs::read_dir(&at) else { return Ok(()) };
            for entry in entries.flatten() {
                git.still_wanted()?;
                let name = format!("{path}/{}", entry.file_name().to_string_lossy());
                if is_link(&entry.path()) { out.push(name); } else if entry.path().is_dir() { walk(git, &name, out)?; }
            }
            Ok(())
        }
        let (mut found, roots) = (Vec::new(), self.new_roots()?);
        for root in roots.iter().chain(turned.iter().copied()) {
            walk(self, root.trim_end_matches('/'), &mut found)?;
        }
        Ok((found, roots))
    }

    /// Files that Git has and that are changed or gone, and the projects of their own that it has. An agent can have
    /// told Git to stop looking at a file, and then Git says nothing about it. This index is a copy, so that is
    /// taken back first. A file that Git was told to skip and that is not there was never fetched.
    fn known(&self) -> Result<(Vec<String>, HashSet<String>)> {
        // "H 100644 <object> 0", a tab and the path.
        fn parts(row: &str) -> Option<(char, &str, &str)> {
            let (about, path) = row.split_once('\t')?;
            let mut about = about.split(' ');
            Some((about.next()?.chars().next()?, about.next()?, path))
        }
        let ask = || self.listed(&["ls-files", "-z", "-v", "--stage", "--modified", "--deleted"]);
        let mut rows = ask()?;
        let marked = |rows: &[String], is: fn(char) -> bool| rows.iter().filter_map(|row| parts(row))
            .filter(|(tag, _, path)| is(*tag) && exists(&self.dir.join(path))).map(|(.., path)| format!("{path}\0")).collect::<String>();
        let (unlooked, skipped) = (marked(&rows, |tag| tag.is_ascii_lowercase()), marked(&rows, |tag| matches!(tag, 'S' | 's')));
        for (flag, paths) in [("--no-assume-unchanged", &unlooked), ("--no-skip-worktree", &skipped)] {
            if !paths.is_empty() { self.run(&["update-index", "-z", flag, "--stdin"], paths.as_bytes())?; }
        }
        if !unlooked.is_empty() || !skipped.is_empty() { rows = ask()?; }
        let (mut changed, mut modules) = (Vec::new(), HashSet::new());
        for (tag, mode, path) in rows.iter().filter_map(|row| parts(row)) {
            if matches!(tag.to_ascii_uppercase(), 'C' | 'R') { changed.push(path.to_owned()); }
            if mode == "160000" { modules.insert(path.to_owned()); }
        }
        Ok((changed, modules))
    }

    /// Files in a project of its own that do not come along: any at all when it was never fetched, which Git says
    /// nothing about, and otherwise what is not committed there.
    fn has_more_inside(&self, module: &str) -> Result<bool> {
        let at = self.dir.join(module);
        if !at.is_dir() || !stays_inside(&self.dir, module) { return Ok(false); }
        if !at.join(".git").exists() { return Ok(fs::read_dir(&at)?.next().is_some()); }
        let look = || -> Result<bool> {
            let git = Git { wanted: self.wanted.clone(), ..Git::within(self.limit, &at, true)? };
            if !git.text(&["status", "--porcelain", "--no-renames", "--untracked-files=normal", "--ignore-submodules=dirty"])?.is_empty() { return Ok(true); }
            // Git would look into the projects in it with the hooks and filters of their own settings.
            for row in git.listed(&["ls-files", "-z", "--stage"])? {
                let Some((_, inner)) = row.split_once('\t').filter(|(about, _)| about.starts_with("160000 ")) else { continue };
                if git.has_more_inside(inner)? { return Ok(true); }
            }
            Ok(false)
        };
        let inside = look();
        self.still_wanted()?;
        Ok(inside.unwrap_or(true))
    }

    /// Puts every file in the folder in the index, new and deleted ones too, and names the result.
    /// Links and other repositories are not part of it. `how` says what happens to very
    /// large files. `base` is the commit where the work began.
    fn stage(&self, scratch: &Path, how: How, base: &str) -> Result<Staged> {
        let (mut known, modules) = self.known()?;
        // Git says nothing about what is new in a folder that has taken the name of a file, and names the file twice.
        let (own, turned): (BTreeSet<&String>, BTreeSet<&String>) = known.iter()
            .filter(|path| self.dir.join(path).is_dir() && !modules.contains(*path)).partition(|path| self.dir.join(path).join(".git").exists());
        let mut unseen: Vec<String> = own.into_iter().filter(|path| !is_link(&self.dir.join(path))).cloned().collect();
        for module in &modules {
            if self.has_more_inside(module)? { unseen.push(module.clone()); }
        }
        unseen.sort();
        let (mut left_out, roots) = self.strangers(&turned)?;
        // Otherwise, when nothing new is a folder, Git has already named every new file.
        let mut new: Vec<String> = if !turned.is_empty() || roots.iter().any(|root| root.ends_with('/')) {
            self.listed(&["ls-files", "-z", "--others", "--exclude-standard", &Self::except(&left_out, scratch)?])?
        } else {
            roots.into_iter().filter(|path| !left_out.contains(path)).collect()
        };
        let (renamed, same) = self.respelled(&new, base)?;
        new.retain(|path| !same.contains(path));
        ensure!(how != How::Keep || new.len() <= MANY, "Mappen har mer än {MANY} nya filer som git inte känner till. Lägg till dem i .gitignore först. Ingenting har ändrats.");
        if !renamed.is_empty() {
            let old: String = renamed.iter().map(|r| format!("{}\0", r.old)).collect();
            self.run(&["update-index", "-z", "--force-remove", "--stdin"], old.as_bytes())?;
            let now: String = renamed.iter().filter(|r| !r.both).map(|r| format!("{}\t{}\0", r.entry, r.now)).collect();
            self.run(&["update-index", "-z", "--index-info"], now.as_bytes())?;
            let names: std::collections::HashMap<&str, &str> = renamed.iter().map(|r| (r.old.as_str(), r.now.as_str())).collect();
            for path in &mut known {
                if let Some(now) = names.get(path.as_str()) { *path = (*now).to_owned(); }
            }
        }
        // Links that Git was told to ignore are nobody's surprise.
        if !left_out.is_empty() {
            let ignored: HashSet<String> = fields(&self.out(&["check-ignore", "-z", "--stdin"], (left_out.join("\0") + "\0").as_bytes())?.stdout).collect();
            left_out.retain(|p| !ignored.contains(p));
        }
        for path in unseen {
            if !left_out.iter().any(|known| known.trim_end_matches('/') == path) { left_out.push(path); }
        }
        let filtered = if how == How::Keep { self.filtered(known.iter().chain(&new))? } else { HashSet::new() };
        let unknown: HashSet<String> = if how == How::Keep { new.iter().cloned().collect() } else { HashSet::new() };
        let (mut described, mut copied, mut linked, mut skipped, mut add) = (Vec::new(), 0, Vec::new(), HashSet::new(), Vec::new());
        // First what Git knows: a file must be gone from the index before a folder can take its name.
        for paths in [known, new] {
            let mut seen = HashSet::new();
            for path in paths {
                self.still_wanted()?;
                if path.ends_with('/') || !seen.insert(path.clone()) { continue; }
                if exists(&self.dir.join(&path)) && !stays_inside(&self.dir, &path) { linked.push(path); continue; }
                let meta = fs::symlink_metadata(self.dir.join(&path)).ok().filter(|m| m.is_file());
                let size = meta.as_ref().map_or(0, |m| m.len());
                let large = size > COPY || copied + size > COPY_ALL;
                if how == How::Keep && (large || filtered.contains(&path) || unknown.contains(&path) && looks_secret(&path)) {
                    skipped.insert(path);
                    continue;
                }
                if how == How::Look && large {
                    let time = meta.and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).unwrap_or_default();
                    described.push((path, format!("{size} {}", time.as_nanos())));
                    continue;
                }
                copied += size;
                add.push(path);
            }
        }
        if !add.is_empty() {
            self.run(&["update-index", "-z", "--add", "--remove", "--replace", "--stdin"], (add.join("\0") + "\0").as_bytes())?;
        }
        for (path, text) in &described {
            let oid = String::from_utf8(self.run(&["hash-object", "-w", "--stdin"], text.as_bytes())?)?;
            self.run(&["update-index", "-z", "--add", "--replace", "--index-info"], format!("100644 {}\t{path}\0", oid.trim()).as_bytes())?;
        }
        // A link in the place of a file that Git has is told of as that.
        left_out.retain(|path| !linked.contains(path));
        Ok(Staged { tree: self.text(&["write-tree"])?, left_out, linked, skipped, described: described.into_iter().map(|d| d.0).collect() })
    }

    /// The files that the repository wants a program to change on their way in and out of Git.
    fn filtered<'a>(&self, paths: impl Iterator<Item = &'a String>) -> Result<HashSet<String>> {
        let paths: String = paths.map(|p| format!("{p}\0")).collect();
        if paths.is_empty() { return Ok(HashSet::new()); }
        let all: Vec<String> = fields(&self.run(&["check-attr", "-z", "--stdin", "filter"], paths.as_bytes())?).collect();
        // The path, "filter", and the name of the filter.
        Ok(all.chunks_exact(3).filter(|c| !matches!(c[2].as_str(), "unspecified" | "unset")).map(|c| c[0].clone()).collect())
    }

    /// Notice files that only look changed, such as one saved again with the same content.
    fn refresh(&self) -> Result<()> {
        self.out(&["update-index", "-q", "--refresh"], b"").map(|_| ())
    }

    fn move_ref(&self, name: &str, to: &str, from: &str) -> Result<()> {
        self.run(&["update-ref", "-m", "anton", name, to, from], b"").map(|_| ())
    }

    /// Files to add, remove or change to get from one version to another.
    fn steps(&self, from: &str, to: &str) -> Result<Vec<Step>> {
        let raw = self.run(&["diff-tree", "-r", "-z", "--no-renames", "--raw", from, to], b"")?;
        let all: Vec<String> = fields(&raw).collect();
        // ":100644 100644 <old> <new> M", and then the path.
        all.chunks_exact(2).map(|pair| {
            let mut head = pair[0].trim_start_matches(':').split(' ');
            let mut next = || head.next().map(str::to_owned).ok_or_else(|| anyhow!("Git kunde inte göra klart det: {}", pair[0]));
            let (mode, new_mode, oid, new_oid, what) = (next()?, next()?, next()?, next()?, next()?);
            Ok(Step { path: pair[1].clone(), mode, new_mode, oid, new_oid, what: what.chars().next().unwrap_or('M') })
        }).collect()
    }

    /// Refuses steps that Anton cannot take safely, wherever the links came from.
    fn check(&self, steps: &[Step]) -> Result<()> {
        let modules: Vec<&String> = steps.iter().filter(|s| s.mode == "160000" || s.new_mode == "160000").map(|s| &s.path).collect();
        ensure!(modules.is_empty(), "{} är ett eget git-projekt i projektet. Gör den ändringen i git. Ingenting har ändrats.", names(modules));
        let links: Vec<&String> = steps.iter()
            .filter(|s| s.mode == "120000" || s.new_mode == "120000" || !stays_inside(&self.dir, &s.path)).map(|s| &s.path).collect();
        if !links.is_empty() { return Err(linked(links)); }
        Ok(())
    }

    /// Files that Git does not know, ignored ones too, where the steps need room.
    fn in_the_way(&self, steps: &[Step]) -> Result<Vec<String>> {
        fn strays(root: &Path, path: &str, gone: &dyn Fn(&str) -> bool, out: &mut Vec<String>) {
            let Ok(entries) = fs::read_dir(root.join(path)) else { return out.push(path.to_owned()) };
            for entry in entries {
                let Ok(entry) = entry else { return out.push(path.to_owned()) };
                let name = format!("{path}/{}", entry.file_name().to_string_lossy());
                if entry.path().is_dir() && !is_link(&entry.path()) {
                    strays(root, &name, gone, out);
                } else if !gone(&name) {
                    out.push(name);
                }
            }
        }
        // A renamed file can differ in upper and lower case only, and is the same file then.
        let disk = Disk::new(&self.dir)?;
        let going = disk.going(steps);
        let gone = |path: &str| disk.name(path).is_some_and(|name| going.contains(&name));
        let mut out = Vec::new();
        for s in steps.iter().filter(|s| s.what != 'D') {
            let at = self.dir.join(&s.path);
            if at.is_dir() {
                strays(&self.dir, &s.path, &gone, &mut out);
            } else if s.what == 'A' && exists(&at) && !gone(&s.path) {
                out.push(s.path.clone());
            }
            for above in Path::new(&s.path).ancestors().skip(1) {
                let above = above.to_string_lossy().replace('\\', "/");
                if self.dir.join(&above).is_file() && !gone(&above) { out.push(above); }
            }
        }
        Ok(out)
    }

    /// Which of the files differ from what Git had, by their content. The owner can have told Git
    /// to stop looking at a file, so its own list of changes is not enough.
    fn edited(&self, steps: &[Step], scratch: &Path) -> Result<HashSet<String>> {
        let (mut git, index) = (self.clone(), scratch.join("compare"));
        // A merge asks twice, and the first time about other files.
        if index.exists() { fs::remove_file(&index)?; }
        git.env.push(("GIT_INDEX_FILE", index.into()));
        let known: String = steps.iter().filter(|s| s.what != 'A').map(|s| format!("{} {}\t{}\0", s.mode, s.oid, s.path)).collect();
        let mut out = HashSet::new();
        if !known.is_empty() {
            git.run(&["update-index", "-z", "--index-info"], known.as_bytes())?;
            out.extend(git.listed(&["ls-files", "-z", "--modified", "--deleted"])?);
        }
        Ok(out)
    }

    /// The moves for these steps. `ready` holds the files that come in.
    fn moves(&self, steps: &[Step], mut ready: std::collections::HashMap<String, Held>, room: &Path) -> Result<Vec<Move>> {
        let mut shelf = Shelf::default();
        steps.iter().map(|s| {
            let at = self.dir.join(&s.path);
            let keep = if s.what != 'A' && at.is_file() {
                Some(Held { file: room.join("old").join(shelf.place(&s.path)), sha: crate::archive::hash_file(&at)? })
            } else { None };
            let put = if s.what == 'D' { None } else {
                Some(ready.remove(&s.path).ok_or_else(|| anyhow!("Git kunde inte göra klart det: {}", s.path))?)
            };
            let oid = if s.what == 'A' { String::new() } else { s.oid.clone() };
            Ok(Move { path: s.path.clone(), oid, put, keep })
        }).collect()
    }

    /// The files that are staged in another version than this commit has.
    fn staged(&self, commit: &str) -> Result<HashSet<String>> {
        Ok(fields(&self.run(&["diff", "--cached", "--name-only", "-z", "--no-renames", "--no-ext-diff", "--no-textconv", "--ignore-submodules=dirty", commit], b"")?).collect())
    }

    /// In the middle of something in Git that takes more than one command.
    fn is_midway(&self) -> Result<bool> {
        let meta = self.places()?.meta;
        Ok(["MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD", "rebase-merge", "rebase-apply"].iter().any(|f| meta.join(f).exists()))
    }
}

/// Why the files are read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum How {
    /// To show them. A very large file is only described by its size and time.
    Look,
    /// To save every one of them, as the owner asked.
    Save,
    /// To keep them for the time machine. Some are left as Git has them.
    Keep,
}

struct Staged {
    tree: String,
    /// Files that `Keep` left as Git has them, or out.
    skipped: HashSet<String>,
    left_out: Vec<String>,
    /// Files that Git reads through a link.
    linked: Vec<String>,
    described: Vec<String>,
}

struct Step {
    what: char,
    path: String,
    mode: String,
    new_mode: String,
    /// The object that was there.
    oid: String,
    /// The one that comes, only zeros for none.
    new_oid: String,
}

/// Names that usually hold passwords or keys. In doubt it counts as one: the owner can have it committed.
pub(crate) fn looks_secret(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    let end = name.rsplit_once('.').map_or("", |n| n.1);
    if [".example", ".sample", ".template", ".dist", ".pub"].iter().any(|e| name.ends_with(e)) { return false; }
    name.starts_with(".env") || name.ends_with(".env")
        || matches!(end, "pem" | "key" | "pfx" | "p12" | "ppk" | "jks" | "keystore" | "kdbx" | "ovpn" | "mobileprovision")
        || ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"].iter().any(|k| name.starts_with(k)) || name.starts_with("id_") && end.is_empty()
        || matches!(name.as_str(), ".npmrc" | ".pypirc" | ".netrc" | "_netrc" | ".htpasswd" | ".git-credentials" | ".pgpass" | "credentials" | "credentials.json" | "client_secret.json")
        || (name.starts_with("secrets.") || name.starts_with("service-account")) && matches!(end, "json" | "yml" | "yaml" | "toml" | "txt")
}

fn anton(store: &Store, id: &str) -> Result<(Team, Member)> {
    let team = thread(store, id)?;
    let me = store.member_by_name(id, NAME)?.ok_or_else(|| anyhow!("Anton saknas"))?;
    ensure!(me.worktree, "Arbetar direkt i projektmappen");
    Ok((team, me))
}

/// Where the thread's own work begins: the last commit it shares with the project, which is on `head`.
fn start(git: &Git, head: &str, own: &Checkout) -> String {
    let shared = git.text(&["merge-base", head, "HEAD"]).unwrap_or_default();
    // The project may be on an older branch. What was there before the thread is not its work.
    let known = !shared.is_empty() && (shared == own.base || git.ok(&["merge-base", "--is-ancestor", &own.base, &shared]));
    if known { shared } else { own.base.clone() }
}

/// The commit and the branch that the project folder is on.
fn project_head(dir: &Path) -> Result<(String, Option<String>)> {
    // With the warning on, Git gives no name for HEAD in a project that also has a tag called HEAD.
    let said = crate::storage::git_text(dir, &["-c", "core.warnAmbiguousRefs=false", "rev-parse", "HEAD^{commit}", "--symbolic-full-name", "HEAD"])?;
    let (head, name) = said.split_once('\n').unwrap_or((&said, ""));
    Ok((head.trim().to_owned(), name.trim().strip_prefix("refs/heads/").map(str::to_owned)))
}

fn saved_under(id: &str) -> String {
    format!("refs/anton/discarded/{id}/")
}

/// The files of a folder that Git would show, new ones too, with names from that folder. None outside Git.
/// Looks the same careful way as the rest, so a project never gets to start a program of its own.
pub(crate) fn files(dir: &Path, wanted: Weak<()>) -> Result<Option<Vec<String>>> {
    let mut git = Git::new(dir, true)?;
    git.wanted = Some(wanted);
    if !git.ok(&["rev-parse", "--is-inside-work-tree"]) { return Ok(None); }
    let out = git.run(&["ls-files", "-z", "--cached", "--others", "--exclude-standard"], b"")?;
    let mut seen = HashSet::new();
    // A folder at the end is a repository of its own. A conflict has the same name several times.
    Ok(Some(fields(&out).filter(|p| !p.ends_with('/') && seen.insert(p.clone())).collect()))
}

/// The thread's work so far, committed or not. None before its first turn.
pub fn load(store: &Store, id: &str) -> Result<Option<Changes>> {
    read(store, id, None)
}

/// The same for a window. Stops, and leaves nothing behind, when nobody holds the other end of
/// `wanted` any more: a large project takes longer to read than Anton takes to close.
pub fn look(store: &Store, id: &str, wanted: Weak<()>) -> Result<Option<Changes>> {
    read(store, id, Some(wanted))
}

fn read(store: &Store, id: &str, wanted: Option<Weak<()>>) -> Result<Option<Changes>> {
    let (team, me) = anton(store, id)?;
    let Some(own) = workspace::checkout(store, &team, &me)? else { return Ok(None) };
    let git = Git { wanted, ..Git::new(&own.dir, true)? };
    read_in(Path::new(&team.project_path), id, &own, git).map(Some)
}

fn read_in(project: &Path, id: &str, own: &Checkout, mut git: Git) -> Result<Changes> {
    let scratch = tempfile::tempdir()?;
    let objects = git.places()?.objects.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");
    fs::create_dir(scratch.path().join("objects"))?;
    git.env.push(("GIT_OBJECT_DIRECTORY", scratch.path().join("objects").into()));
    git.env.push(("GIT_ALTERNATE_OBJECT_DIRECTORIES", format!("\"{objects}\"").into()));
    // ponytail: hashes every new and edited file each time. Keep the index between looks if that is ever slow.
    let (head, into) = project_head(project)?;
    let base = start(&git, &head, own);
    let staged = git.with_index_in(scratch.path())?.stage(scratch.path(), How::Look, &base)?;
    let (tree, mut left_out) = (staged.tree, staged.left_out);
    left_out.extend(staged.linked);
    let mut files = list(&git.run(&["diff-tree", "-r", "-z", "-M", "--raw", "--numstat", &base, &tree], b"")?);
    let fresh = git.steps("HEAD", &tree)?;
    let large: Vec<String> = fresh.iter().filter(|s| own.dir.join(&s.path).metadata().is_ok_and(|m| m.is_file() && m.len() > LARGE)).map(|s| s.path.clone()).collect();
    for file in files.iter_mut().filter(|f| staged.described.contains(&f.path) || large.contains(&f.path)) {
        (file.large, file.added, file.removed) = (true, 0, 0);
    }
    let undo = if !files.is_empty() { String::new() } else {
        git.text(&["for-each-ref", "--sort=-refname", "--count=1", "--format=%(refname)", &saved_under(id)])?
    };
    let undo = (!undo.is_empty() && git.ok(&["merge-base", "--is-ancestor", "HEAD", &format!("{undo}^1")])).then_some(undo);
    // Only the look is over. Its files can still be read.
    git.wanted = None;
    Ok(Changes {
        added: files.iter().map(|f| f.added).sum(),
        removed: files.iter().map(|f| f.removed).sum(),
        files,
        uncommitted: !fresh.is_empty(),
        secret: fresh.iter().filter(|s| s.what == 'A' && looks_secret(&s.path)).map(|s| s.path.clone()).collect(),
        project: head,
        into, undo, tree, base, git, left_out,
        large,
        _scratch: scratch,
    })
}

/// `diff-tree -z --raw --numstat`: first a record per file, then the line counts in the same order.
fn list(raw: &[u8]) -> Vec<FileChange> {
    let mut parts = raw.split(|b| *b == 0).map(|p| String::from_utf8_lossy(p).into_owned()).peekable();
    let mut files = Vec::new();
    while let Some(head) = parts.next_if(|p| p.starts_with(':')) {
        let kind = match head.rsplit(' ').next().and_then(|s| s.chars().next()) {
            Some('A') => Kind::New,
            Some('D') => Kind::Deleted,
            Some('R') => Kind::Renamed,
            _ => Kind::Changed,
        };
        let old = (kind == Kind::Renamed).then(|| parts.next()).flatten();
        let Some(path) = parts.next() else { break };
        files.push(FileChange { path, old, kind, added: 0, removed: 0, binary: false, large: false });
    }
    for file in &mut files {
        let Some(counts) = parts.next() else { break };
        let mut counts = counts.splitn(3, '\t');
        let (added, removed) = (counts.next().unwrap_or(""), counts.next().unwrap_or(""));
        file.binary = added == "-";
        file.added = added.parse().unwrap_or(0);
        file.removed = removed.parse().unwrap_or(0);
        if counts.next() == Some("") {
            // A renamed file has its two names after the counts.
            parts.nth(1);
        }
    }
    files
}

impl Changes {
    pub fn looked(&self) -> Looked {
        let files = self.files.iter().flat_map(|f| [Some(&f.path), f.old.as_ref()]).flatten().cloned().collect();
        Looked { tree: self.tree.clone(), into: self.into.clone(), base: self.base.clone(), files }
    }

    pub fn diff(&self, file: &FileChange) -> Result<Diff> {
        self.git.diff(&self.base, &self.tree, file)
    }
}

impl Git {
    fn diff(&self, from: &str, to: &str, file: &FileChange) -> Result<Diff> {
        if file.large { return Ok(Diff::default()); }
        let mut args = vec!["diff-tree", "-r", "-p", "-M", "-U3", "--no-color", "--no-ext-diff", "--no-textconv",
            "--submodule=short", from, to, "--", &file.path];
        args.extend(file.old.as_deref());
        let mut child = self.command(&args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let mut raw = Vec::new();
        let read = child.stdout.take().ok_or_else(|| anyhow!("git saknas"))?.take(MAX_BYTES).read_to_end(&mut raw);
        let cut = raw.len() as u64 == MAX_BYTES;
        if cut || read.is_err() {
            child.kill().ok();
        }
        let status = child.wait()?;
        read?;
        ensure!(cut || status.success(), "Git kunde inte visa filen");
        Ok(parse(&String::from_utf8_lossy(&raw), cut))
    }
}

fn parse(patch: &str, cut: bool) -> Diff {
    let mut diff = Diff { cut, ..Default::default() };
    let (mut old, mut new, mut inside) = (0, 0, false);
    for raw in patch.lines() {
        if diff.lines.len() == MAX_LINES {
            diff.cut = true;
            break;
        }
        let (kind, text) = if let Some(at) = raw.strip_prefix("@@ -") {
            // "@@ -12,3 +14,5 @@ fn main() {"
            let first = |s: &str| s.split([',', ' ']).next().and_then(|n| n.parse().ok()).unwrap_or(0);
            let (from, rest) = at.split_once(" +").unwrap_or((at, ""));
            (old, new, inside) = (first(from), first(rest), true);
            (LineKind::Gap, rest.split_once(" @@").map_or("", |r| r.1).trim())
        } else {
            match raw.chars().next() {
                _ if !inside => continue,
                Some('+') => (LineKind::Added, &raw[1..]),
                Some('-') => (LineKind::Removed, &raw[1..]),
                Some(' ') => (LineKind::Same, &raw[1..]),
                Some('\\') => continue,
                _ => { inside = false; continue }
            }
        };
        let mut shown: String = text.chars().take(MAX_CHARS).collect::<String>().replace('\t', "    ");
        if text.len() > MAX_CHARS && text.chars().nth(MAX_CHARS).is_some() { shown.push('…'); }
        diff.widest = diff.widest.max(shown.chars().count());
        let line = Line {
            kind,
            old: matches!(kind, LineKind::Same | LineKind::Removed).then_some(old),
            new: matches!(kind, LineKind::Same | LineKind::Added).then_some(new),
            text: shown,
        };
        old += line.old.is_some() as u32;
        new += line.new.is_some() as u32;
        diff.lines.push(line);
    }
    diff
}

/// The thread's checkout while the owner changes it. No turn can start in it meanwhile.
struct Work {
    team: Team,
    own: Checkout,
    git: Git,
    /// The commit the thread's branch is on.
    tip: String,
    /// Room for changes to this thread, on the same disk as its checkout.
    group: PathBuf,
    scratch: tempfile::TempDir,
    told: Told,
    _lock: File,
}

/// Why the owner does not get the thread's checkout when somebody else has its lock.
fn taken(data_dir: &Path, id: &str) -> anyhow::Error {
    anyhow!(if is_cut_off(data_dir, id) { CHANGING } else { WORKING })
}

fn open(store: &Store, data_dir: &Path, id: &str) -> Result<Work> {
    let (team, me) = anton(store, id)?;
    let idle = || !store.runtime(&me.id).status.is_busy();
    ensure!(idle(), WORKING);
    let lock = workspace::lock(data_dir, &team, &me).map_err(|_| taken(data_dir, id))?;
    ensure!(idle(), WORKING);
    let told = Told(id.to_owned());
    told.now(Doing::Reading);
    let group = data_dir.join("worktrees").join(id);
    take_up(store, id, &group)?;
    let left = settle_for(store, id, &group)?;
    ensure!(left.is_empty(), "{}", left.join("\n"));
    let own = workspace::checkout(store, &team, &me).context("Trådens gren är inte som Anton lämnade den. Ingenting har ändrats")?
        .ok_or_else(|| anyhow!("Tråden har inga ändringar"))?;
    let git = Git::new(&own.dir, false)?;
    ensure!(!git.is_midway()? && git.run(&["ls-files", "-z", "--unmerged"], b"")?.is_empty(), "Tråden är mitt i en sammanslagning i git. Be den avsluta den först.");
    let tip = own.head.clone();
    Ok(Work { team, own, git, tip, group, scratch: tempfile::tempdir()?, told, _lock: lock })
}

impl Work {
    fn branch(&self) -> String {
        format!("refs/heads/{}", self.own.branch)
    }

    /// Refuses while another Git uses the thread's checkout, or left its lock there.
    fn unlocked(&self) -> Result<()> {
        let lock = self.git.places()?.index.with_extension("lock");
        if exists(&lock) { return Err(busy(&lock)); }
        Ok(())
    }

    /// Refuses when the files or the project's branch are no longer what the owner looked at.
    fn same(&self, looked: &Looked) -> Result<Changes> {
        let now = read_in(Path::new(&self.team.project_path), &self.team.id, &self.own, self.git.looking())?;
        ensure!(now.looked() == *looked, CHANGED);
        Ok(now)
    }

    /// Everything in the folder as Git saves it. The caller has compared where it begins.
    fn everything(&self, looked: &Looked) -> Result<(String, Git)> {
        let git = self.git.with_index_in(self.scratch.path())?;
        let staged = git.stage(self.scratch.path(), How::Save, &looked.base)?;
        // Git names files by what is in them, so an edit since the owner looked gives another name. A filter
        // and a very large file do as well. Then look once more, now that the files are read.
        if staged.tree != looked.tree { self.same(looked)?; }
        if !staged.linked.is_empty() { return Err(linked(&staged.linked)); }
        Ok((staged.tree, git))
    }
}

fn unsaved(files: &[String]) -> anyhow::Error {
    anyhow!("Projektmappen har osparade ändringar i {}. Spara dem i git eller flytta undan dem först. Ingenting har ändrats.", names(files))
}

/// The same for files that Git knows. An editor can have written nothing but other line endings, and then the
/// owner sees no change in the file at all. `staged` are the files that are staged in another version.
fn unsaved_in(project: &Git, files: &[String], staged: &HashSet<String>) -> anyhow::Error {
    // Compared as bytes, since not every file is UTF-8. He may throw away what this is said about.
    let plain = |bytes: &[u8]| {
        let mut kept = Vec::with_capacity(bytes.len());
        for (i, byte) in bytes.iter().enumerate() {
            if *byte != b'\r' || bytes.get(i + 1) != Some(&b'\n') { kept.push(*byte); }
        }
        kept
    };
    // What is staged is one more version, and that one can be another text.
    let only_endings = files.len() <= 3 && files.iter().all(|path| !staged.contains(path)) && files.iter().all(|path| {
        let Ok(now) = fs::read(project.dir.join(path)) else { return false };
        project.run(&["cat-file", "blob", &format!("HEAD:{path}")], b"").is_ok_and(|was| was != now && plain(&was) == plain(&now))
    });
    if !only_endings { return unsaved(files); }
    anyhow!("Bara radsluten skiljer i {}, men git ser det som osparade ändringar i projektmappen. Spara dem i git eller flytta undan dem först. Ingenting har ändrats.", names(files))
}

/// Merges the thread's work, committed or not, into the branch the project folder is on.
/// Returns the name of that branch. A refusal leaves both folders as they were.
pub fn merge(store: &Store, data_dir: &Path, id: &str, looked: &Looked, large: bool) -> Result<String> {
    let work = open(store, data_dir, id)?;
    // Another thread's change that was cut off here would stop this one with a lock that is Anton's own.
    for other in changed_in(store, data_dir, Path::new(&work.team.project_path), true).iter().filter(|other| *other != id) {
        repair(store, data_dir, other);
    }
    let git = &work.git;
    let project = Git::new(Path::new(&work.team.project_path), false)?;
    // First what the owner can do something about, before all files are read.
    let standing = project.standing()?;
    let into = standing.branch.ok_or_else(|| anyhow!("Projektmappen är inte på någon gren. Byt till en gren först."))?;
    ensure!(!standing.unmerged && !project.is_midway()?, "Projektmappen är mitt i en sammanslagning i git. Avsluta den först.");
    // A project that has gone on can have some of the changes already, and then their files are not touched.
    let shown: HashSet<&String> = looked.files.iter().filter(|_| standing.commit == looked.base).collect();
    let mut mine: Vec<Step> = standing.edited.into_iter().filter(|s| shown.contains(&s.path)).collect();
    if !mine.is_empty() {
        // A file with nothing new in it for Git is in nobody's way, so ask as below, before anything is moved.
        let edited = project.edited(&mine, work.scratch.path())?;
        mine.retain(|s| edited.contains(&s.path) || standing.staged.contains(&s.path));
        let blocked: Vec<String> = mine.iter().map(|s| s.path.clone()).collect();
        // New letters that the owner has staged only wait for a commit.
        mine.retain(|s| !standing.staged.contains(&s.path));
        project.letters(&mine)?;
        if !blocked.is_empty() { return Err(unsaved_in(&project, &blocked, &standing.staged)); }
    }
    swap::step();
    // Ask before anything is copied into Git, where it would stay for a while also after a no.
    let seen = work.same(looked)?;
    // A merge takes everything the project lacks. Without the thread's start in it, that is more than was shown.
    ensure!(seen.base == seen.project || project.ok(&["merge-base", "--is-ancestor", &seen.base, &seen.project]), "Tråden började på en version som inte finns i {into}, så sammanslagningen skulle också ta med annat arbete som inte visas här. Byt till grenen där tråden började, eller be en ny tråd göra samma ändring. Ingenting har ändrats.");
    // The thread's branch comes along afterwards. A lock that an interrupted Git left would stop that halfway.
    if seen.uncommitted { work.unlocked()?; }
    ensure!(seen.secret.is_empty(), "{} ser ut att innehålla lösenord eller nycklar och skulle hamna i projektets historik. Lägg till det i .gitignore, flytta det eller be tråden spara det i git om det ska med. Ingenting har ändrats.", names(&seen.secret));
    ensure!(large || seen.large.is_empty(), "{} är mycket stort och blir kvar i projektets historik. Ingenting har ändrats.", names(&seen.large));
    let (tree, _) = work.everything(looked)?;
    work.told.now(Doing::Comparing);
    let head = seen.project;
    ensure!(project_head(&project.dir)? == (head.clone(), Some(into.clone())), CHANGED);
    let title = assistant::chat_name(store, &work.team);
    // Not HEAD: somebody can have committed in the thread's folder since its commit was read.
    let committed = git.text(&["rev-parse", &format!("{}^{{tree}}", work.tip)])? == tree;
    let tip = if committed { work.tip.clone() } else { git.commit(&tree, &[&work.tip], title)? };
    let shared = project.text(&["merge-base", &head, &tip]).unwrap_or_default();
    ensure!(shared != tip, "Tråden har inga ändringar");
    // Without anything new in the project there is nothing to join.
    let forward = shared == head;
    let result = if forward { tree } else {
        let merged = project.out(&["merge-tree", "--write-tree", "--name-only", "--no-messages", "-z", &head, &tip], b"")?;
        let mut said = fields(&merged.stdout);
        let result = said.next().unwrap_or_default();
        if merged.status.code() == Some(1) {
            let files: Vec<String> = said.collect();
            bail!("Projektet och tråden har ändrat samma ställen i {}. Be tråden hämta in projektets ändringar i sin gren först. Ingenting har ändrats.", names(&files));
        }
        ensure!(merged.status.success(), "Git kunde inte göra klart det: {}", crate::supervisor::one_line(&String::from_utf8_lossy(&merged.stderr), 300));
        result
    };

    let steps = project.steps(&head, &result)?;
    project.check(&steps)?;
    let letters = match project.letters(&steps) {
        Ok(letters) => letters,
        // New letters that the owner has staged only wait for a commit.
        Err(why) => {
            let staged = project.staged(&head)?;
            let blocked: Vec<String> = steps.iter().map(|s| &s.path).filter(|p| staged.contains(*p)).cloned().collect();
            return Err(if blocked.is_empty() { why } else { unsaved_in(&project, &blocked, &staged) });
        }
    };
    let way = project.in_the_way(&steps)?;
    if !way.is_empty() { return Err(unsaved(&way)); }
    let stamp = now_ms();
    let mut swap = Swap::begin(&work.group, stamp, Some(project.places()?.meta.join(format!("{id}-{stamp}"))), &project)?;
    let ready = (|| {
        let coming: Vec<&str> = steps.iter().filter(|s| s.what != 'D').map(|s| s.path.as_str()).collect();
        let ready = write_files(&project, &result, &coming, &swap.j.room.join("new"))?;
        // The files are read before they are compared, and read again when they are moved.
        swap.j.moves = project.moves(&steps, ready, &swap.j.room)?;
        let (mine, staged) = (project.edited(&steps, work.scratch.path())?, project.staged(&head)?);
        let blocked: Vec<String> = steps.iter().map(|s| &s.path).filter(|p| mine.contains(*p) || staged.contains(*p)).cloned().collect();
        if !blocked.is_empty() { return Err(unsaved_in(&project, &blocked, &staged)); }
        project.with_index_in(&swap.folder)?.run(&["read-tree", "-i", "-m", &head, &result], b"")?;
        let new = if forward { tip.clone() } else { project.commit(&result, &[&head, &tip], &format!("Merge: {title}"))? };
        let j = &mut swap.j;
        (j.from, j.branch, j.old, j.new) = (head.clone(), format!("refs/heads/{into}"), head.clone(), new);
        (j.letters, j.title) = (letters, title.to_owned());
        j.follow = (tip != work.tip).then(|| (work.own.dir.clone(), work.branch(), work.tip.clone(), tip.clone()));
        Ok(())
    })();
    if let Err(why) = ready { return swap.give_up(why); }
    work.told.now(Doing::Moving);
    // The merge is done, whether this can be saved or not.
    if let Some(said) = swap.run(|_| Ok(()))? { store.set_meta(&note_key(id), &said).ok(); }
    Ok(into)
}

/// Puts the thread's files and branch back to where its work began. Everything is first saved
/// under a Git reference of its own, whose name is returned for `undo`, and the files themselves
/// are kept beside the checkout.
pub fn discard(store: &Store, data_dir: &Path, id: &str, looked: &Looked) -> Result<String> {
    let work = open(store, data_dir, id)?;
    work.unlocked()?;
    let git = &work.git;
    let (head, into) = project_head(Path::new(&work.team.project_path))?;
    let base = start(git, &head, &work.own);
    ensure!(base == looked.base && into == looked.into, CHANGED);
    let index = git.text(&["write-tree"])?;
    let (mut tree, copy) = work.everything(looked)?;
    work.told.now(Doing::Comparing);
    ensure!(git.text(&["rev-parse", &format!("{base}^{{tree}}")])? != tree, "Tråden har inga ändringar");
    // A file the thread took out of Git but kept on disk is in the way of the old one. Save it too.
    // With a new name in other letters only, what is on disk is the renamed file itself.
    let steps = copy.steps(&tree, &base)?;
    let disk = Disk::new(&git.dir)?;
    let going = disk.going(&steps);
    let hidden: Vec<String> = steps.iter()
        .filter(|s| s.what == 'A' && stays_inside(&git.dir, &s.path) && git.dir.join(&s.path).is_file())
        .filter_map(|s| disk.name(&s.path)).filter(|name| !going.contains(name)).collect();
    if !hidden.is_empty() {
        copy.run(&["update-index", "-z", "--add", "--stdin"], (hidden.join("\0") + "\0").as_bytes())?;
        tree = copy.text(&["write-tree"])?;
    }
    let steps = git.steps(&tree, &base)?;
    git.check(&steps)?;
    let letters = copy.letters(&steps)?;
    let way = git.in_the_way(&steps)?;
    ensure!(way.is_empty(), "{} är i vägen och är inte sparat i git. Flytta det först. Ingenting har ändrats.", names(&way));
    // Like a stash: the first parent is the branch, the second what was staged.
    let title = assistant::chat_name(store, &work.team);
    let index = git.commit(&index, &[&work.tip], title)?;
    let all = git.commit(&tree, &[&work.tip, &index], title)?;
    let stamp = now_ms();
    let saved = format!("{}{stamp}", saved_under(id));
    let mut swap = Swap::begin(&work.group, stamp, None, git)?;
    let ready = (|| {
        let coming: Vec<&str> = steps.iter().filter(|s| s.what != 'D').map(|s| s.path.as_str()).collect();
        let ready = write_files(git, &base, &coming, &swap.j.room.join("new"))?;
        swap.j.moves = git.moves(&steps, ready, &swap.j.room)?;
        // What is moved aside must be what was saved.
        ensure!(git.edited(&steps, work.scratch.path())?.is_empty(), CHANGED);
        let new = git.with_index_in(&swap.folder)?;
        new.run(&["read-tree", "--reset", &base], b"")?;
        let j = &mut swap.j;
        (j.from, j.branch, j.old, j.new, j.keep) = (tree.clone(), work.branch(), work.tip.clone(), base.clone(), true);
        j.saved = Some((saved.clone(), all.clone()));
        (j.letters, j.title) = (letters, title.to_owned());
        Ok(())
    })();
    if let Err(why) = ready { return swap.give_up(why); }
    let mut ignored: Vec<String> = Vec::new();
    work.told.now(Doing::Moving);
    swap.run(|swap| {
        // Files the thread had told Git to ignore, such as node_modules, would now look like new work. What
        // the project ignores as well does not, and stays.
        let first = swap.j.moves.len();
        let index = swap.new_index()?;
        let roots = index.new_things(work.scratch.path())?;
        let mut shelf = Shelf::of(&swap.j);
        let known: Vec<(String, String)> = if roots.is_empty() { Vec::new() } else {
            index.listed(&["ls-files", "-z"])?.into_iter().map(|path| (loose(&path), path)).collect()
        };
        for path in roots {
            let path = path.trim_end_matches('/').to_owned();
            let at = work.own.dir.join(&path);
            // A link stays. A repository inside the checkout moves as a whole, like any folder.
            if is_link(&at) { continue; }
            // Never the only copy of a file that Git has under other letters.
            let (key, under) = (loose(&path), loose(&path) + "/");
            if known.iter().filter(|(k, _)| *k == key || k.starts_with(&under))
                .any(|(_, file)| disk.name(file).is_some_and(|name| upwards(&name).any(|n| n == path))) { continue; }
            let sha = if at.is_dir() { String::new() } else { crate::archive::hash_file(&at)? };
            let file = swap.j.room.join("old").join(shelf.place(&path));
            swap.j.moves.push(Move { path, oid: String::new(), put: None, keep: Some(Held { file, sha }) });
        }
        ignored = swap.j.moves[first..].iter().map(|m| m.path.clone()).collect();
        (first..swap.j.moves.len()).try_for_each(|i| swap.hold(i))?;
        swap.save()?;
        (first..swap.j.moves.len()).try_for_each(|i| swap.take(i))
    })?;
    // Somebody can remove the folder with all of it. Then undo still knows what was there.
    store.set_meta(&kept_key(id, stamp), &json!(ignored).to_string()).ok();
    tidy(&work.group);
    Ok(saved)
}

/// Whether anything is there. Empty folders are in nobody's way.
fn holds_something(at: &Path) -> bool {
    if is_link(at) || !at.is_dir() { return exists(at); }
    fs::read_dir(at).map_or(true, |mut all| all.any(|e| e.map_or(true, |e| holds_something(&e.path()))))
}

/// Puts discarded work back, as long as the thread has not done anything new.
pub fn undo(store: &Store, data_dir: &Path, id: &str, saved: &str) -> Result<()> {
    let stamp = saved.strip_prefix(&saved_under(id)).filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .ok_or_else(|| anyhow!("Det finns inget att ångra"))?;
    let work = open(store, data_dir, id)?;
    work.unlocked()?;
    let git = &work.git;
    let all = git.text(&["rev-parse", "--verify", &format!("{saved}^{{commit}}")]).map_err(|_| anyhow!("Det finns inget att ångra"))?;
    let tip = git.text(&["rev-parse", "--verify", &format!("{all}^1")])?;
    let steps = git.steps(&work.tip, &all)?;
    git.check(&steps)?;
    let copy = git.with_index_in(work.scratch.path())?;
    let now = copy.stage(work.scratch.path(), How::Save, &work.tip)?;
    work.told.now(Doing::Comparing);
    // The files themselves, with the exact bytes they had. Without them Git's own copies must do.
    let folder = work.group.join(format!(".change-{stamp}"));
    let kept = Swap::of_undo(&folder);
    // Git never had the ignored ones, so what somebody has removed there cannot come back.
    let (ignored, gone): (Vec<Move>, Vec<Move>) = kept.iter().flatten().filter(|m| m.oid.is_empty()).cloned()
        .partition(|m| m.keep.as_ref().is_some_and(|k| exists(&k.file)));
    let gone: Option<Vec<String>> = match kept {
        Some(_) => Some(gone.into_iter().map(|m| m.path).collect()),
        None => store.get_meta(&kept_key(id, stamp)).and_then(|all| serde_json::from_str(&all).ok()),
    };
    // One that is there has been made again.
    let gone = gone.map(|gone| gone.into_iter().filter(|path| !holds_something(&git.dir.join(path))).collect::<Vec<_>>());
    let clean = now.linked.is_empty() && now.tree == git.text(&["rev-parse", "HEAD^{tree}"])?
        && git.in_the_way(&steps)?.is_empty() && git.edited(&steps, work.scratch.path())?.is_empty()
        && git.ok(&["merge-base", "--is-ancestor", &work.tip, &tip]);
    ensure!(clean, "Tråden har nya ändringar sedan dess, så ingenting har ändrats. Det borttagna finns kvar i git som {saved}.");
    // Git ignores these, so the owner does not see them among what has changed.
    let back: Vec<String> = ignored.iter().filter(|m| holds_something(&git.dir.join(&m.path))).map(|m| m.path.clone()).collect();
    ensure!(back.is_empty(), "{} är i vägen och är inte sparat i git. Flytta det först. Ingenting har ändrats.", names(&back));
    let letters = copy.letters(&steps)?;
    let mut swap = Swap::begin(&work.group, now_ms(), None, git)?;
    let ready = (|| {
        let mut ready: std::collections::HashMap<String, Held> = kept.into_iter().flatten().filter(|m| !m.oid.is_empty())
            .filter_map(|m| Some((m.path, m.keep.filter(|k| crate::archive::hash_file(&k.file).is_ok_and(|sha| sha == k.sha))?))).collect();
        let missing: Vec<&str> = steps.iter().filter(|s| s.what != 'D' && !ready.contains_key(&s.path)).map(|s| s.path.as_str()).collect();
        if !missing.is_empty() { ready.extend(write_files(git, &all, &missing, &swap.j.room.join("new"))?); }
        // A folder that was moved aside as a whole needs a free place, so it comes before its other files.
        swap.j.moves = ignored.into_iter().map(|m| Move { put: m.keep, keep: None, ..m }).collect();
        swap.j.moves.extend(git.moves(&steps, ready, &swap.j.room)?);
        let new = git.with_index_in(&swap.folder)?;
        new.run(&["read-tree", "--reset", &format!("{all}^2")], b"")?;
        let j = &mut swap.j;
        (j.from, j.branch, j.old, j.new) = (work.tip.clone(), work.branch(), work.tip.clone(), tip.clone());
        j.undone = Some((saved.to_owned(), all.clone(), folder.clone()));
        (j.letters, j.title) = (letters, assistant::chat_name(store, &work.team).to_owned());
        written_again(&swap, &steps)
    })();
    let again = match ready {
        Ok(again) if again.is_empty() => None,
        Ok(again) => Some(format!("{} sparades igen medan ändringarna togs bort. Den senare versionen finns i {}", names(&again), swap.j.room.join("old").display())),
        Err(why) => return swap.give_up(why),
    };
    // It has moved already, also when the undo fails.
    if let Some(again) = &again { store.set_meta(&note_key(id), again).ok(); }
    work.told.now(Doing::Moving);
    let theirs = swap.run(|_| Ok(()))?;
    let missing = match gone {
        Some(gone) if gone.is_empty() => None,
        Some(gone) => Some(format!("Ändringarna är tillbaka, men inte {}. Git sparar inte de filerna, och Antons kopia av dem finns inte kvar.", names(&gone))),
        None => Some("Ändringarna är tillbaka, men Anton hittar inte kopiorna av filer som git inte sparar. Därför kan något saknas, till exempel installerade paket eller lokala inställningar.".to_owned()),
    };
    // The undo is done, whether this can be saved or not.
    let told: Vec<String> = again.into_iter().chain(theirs).chain(missing).collect();
    if !told.is_empty() { store.set_meta(&note_key(id), &told.join("\n")).ok(); }
    store.conn().execute("DELETE FROM meta WHERE key=?1", [kept_key(id, stamp)]).ok();
    Ok(())
}

/// During a discard a program can write a file again that has just been moved aside. It then goes along
/// with the rest of its folder, and there would be two of it. The later one stays in `old`. Returns which.
fn written_again(swap: &Swap, steps: &[Step]) -> Result<Vec<String>> {
    let (mut shelf, mut again) = (Shelf::of(&swap.j), Vec::new());
    for (folder, put) in swap.j.moves.iter().filter_map(|m| Some((&m.path, m.put.as_ref().filter(|p| p.sha.is_empty())?))) {
        for step in steps.iter().filter(|s| s.what != 'D') {
            let Some(rest) = step.path.strip_prefix(folder.as_str()).and_then(|rest| rest.strip_prefix('/')) else { continue };
            let from = put.file.join(rest);
            if !exists(&from) || !stays_inside(&put.file, rest) { continue; }
            let to = swap.j.room.join("old").join(shelf.place(&step.path));
            if let Some(parent) = to.parent() { disk::create_dir_all(parent)?; }
            disk::rename(from, to)?;
            again.push(step.path.clone());
        }
    }
    Ok(again)
}

fn note_key(id: &str) -> String {
    format!("changes_note:{id}")
}

/// The ignored files that a discard moved aside.
fn kept_key(id: &str, stamp: impl std::fmt::Display) -> String {
    format!("changes_kept:{id}:{stamp}")
}

/// Why the thread has to wait. It is there for as long as that is so.
fn waits_key(id: &str) -> String {
    format!("changes_waits:{id}")
}

/// What the owner should know about a change, such as one that was cut off when Anton closed.
pub fn note(store: &Store, id: &str) -> Option<String> {
    if id != ID { return [waits_key(id), note_key(id)].iter().find_map(|key| store.get_meta(key).filter(|n| !n.is_empty())); }
    let mut ids = [unseen(store, waits_key), unseen(store, note_key)].concat();
    ids.sort();
    ids.dedup();
    let all: Vec<String> = ids.iter().filter_map(|id| {
        let who = store.team(id).map_or_else(|_| "En tråd som inte längre finns i Anton:".to_owned(),
            |team| format!("Den arkiverade tråden \"{}\":", assistant::chat_name(store, &team)));
        Some(format!("{who}\n{}", note(store, id)?))
    }).collect();
    (!all.is_empty()).then(|| all.join("\n"))
}

/// Threads that the owner does not see, because they are archived or gone, and that have something saved
/// under `key`. The main chat shows it instead. It is asked often, so only the database is.
fn unseen(store: &Store, key: fn(&str) -> String) -> Vec<String> {
    let saved = || -> Result<Vec<String>> {
        let mut all = store.conn().prepare("SELECT substr(key,length(?1)+1) FROM meta WHERE key>?1 AND key<?1||'~' AND value<>''")?;
        let ids = all.query_map([key("")], |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
        Ok(ids)
    };
    let is_unseen = |id: &String| is_thread(id) && (super::archived(store, id) || matches!(store.workspace(id), Ok(None)));
    saved().unwrap_or_default().into_iter().filter(is_unseen).collect()
}

/// The changes that were left half made. Not saved with their threads: the files stay when a thread is removed.
const HALF: &str = "changes_half";

fn halves(store: &Store, change: impl FnOnce(&mut Vec<Half>)) -> Result<()> {
    store.with_meta(HALF, |all| {
        let mut all: Vec<Half> = all.and_then(|all| serde_json::from_str(&all).ok()).unwrap_or_default();
        change(&mut all);
        (serde_json::to_string(&all).ok(), ())
    })
}

/// What a member should know before it works in this folder: some files there can be from a change that was
/// left half made, and a commit could take half of it along. Also which ones these are, for `told`.
pub(crate) fn half_in(store: &Store, member: &str, folder: &Path) -> (String, Vec<i64>) {
    let all: Vec<Half> = store.get_meta(HALF).and_then(|all| serde_json::from_str(&all).ok()).unwrap_or_default();
    all.iter().filter(|half| !half.told.contains(member) && overlap(&half.root, folder) && half.counts())
        .map(|half| (half.for_agent() + "\n\n", half.at)).unzip()
}

pub(crate) fn told(store: &Store, member: &str, which: &[i64]) -> Result<()> {
    if which.is_empty() { return Ok(()); }
    halves(store, |all| for half in all.iter_mut().filter(|half| which.contains(&half.at)) { half.told.insert(member.to_owned()); })
}

/// Saves what the owner and whoever works there should know about a change before the step that ends it, and
/// takes that back when the change goes on after all.
fn end_noted(store: &Store, id: &str, said: &str, half: Option<Half>, end: &dyn Fn() -> Result<()>) -> Result<()> {
    let key = note_key(id);
    let before = store.read_meta(&key)?.unwrap_or_default();
    // One that the owner has not closed yet stays, and a second try says the same.
    let mut all: Vec<&str> = before.lines().collect();
    if !all.contains(&said) { all.push(said); }
    // Otherwise a power cut can take what was saved last, and leave the change ended.
    store.conn().pragma_update(None, "synchronous", "FULL")?;
    let at = half.as_ref().map(|half| half.at);
    let saved = store.write(|| {
        store.set_meta(&key, &all.join("\n"))?;
        let Some(half) = half else { return Ok(()) };
        halves(store, |all| {
            all.retain(|other| other.old != half.old && other.counts());
            all.push(half);
        })
    });
    store.conn().pragma_update(None, "synchronous", "NORMAL")?;
    saved?;
    swap::step();
    end().inspect_err(|_| {
        store.set_meta(&key, &before).ok();
        if at.is_some() { halves(store, |all| all.retain(|half| Some(half.at) != at)).ok(); }
    })
}

pub fn forget_note(store: &Store, id: &str) -> Result<()> {
    if id == ID { return unseen(store, note_key).iter().try_for_each(|id| forget_note(store, id)); }
    store.set_meta(&waits_key(id), "")?;
    store.set_meta(&note_key(id), "")
}

fn project_of(store: &Store, id: &str) -> Option<PathBuf> {
    Some(store.team(id).ok()?.project_path.into())
}

/// A change that the owner has let go of while its folder was away is repaired like any other when the folder
/// is back. For whoever has the thread's lock and can wait for a disk.
fn take_up(store: &Store, id: &str, group: &Path) -> Result<()> {
    strike(store, id, &swap::take_up(group, project_of(store, id).as_deref()))
}

/// Takes these lines out of the note.
fn strike(store: &Store, id: &str, said: &[String]) -> Result<()> {
    if said.is_empty() { return Ok(()); }
    let note = store.read_meta(&note_key(id))?.unwrap_or_default();
    let left: Vec<&str> = note.lines().filter(|line| !said.iter().any(|said| said == line)).collect();
    store.set_meta(&note_key(id), &left.join("\n"))
}

/// Finishes or reverses what was cut off, and notes for the owner why when that is not possible yet.
fn settle_for(store: &Store, id: &str, group: &Path) -> Result<Vec<String>> {
    // A large project takes minutes. A reason from an earlier try stays, or the two would take turns.
    if is_unfinished(group) && !waits(store, id) { set_waits(store, id, MENDING).ok(); }
    let said = settle(group, &|said, half, end| end_noted(store, id, said, half, end));
    set_waits(store, id, &said.as_ref().err().map_or(String::new(), |why| format!("{WAITS} det här är löst. Sedan fortsätter den av sig själv: {why:#}")))?;
    said
}

/// How the text of a thread that has to wait begins.
pub(crate) const WAITS: &str = "Tråden kan inte arbeta förrän";

/// What a thread waits for, when it has to.
pub(crate) fn why_it_waits(store: &Store, id: &str) -> Option<String> {
    store.get_meta(&waits_key(id)).filter(|why| !why.is_empty())
}

fn set_waits(store: &Store, id: &str, why: &str) -> Result<()> {
    if store.get_meta(&waits_key(id)).unwrap_or_default() == why { return Ok(()); }
    store.set_meta(&waits_key(id), why)
}

/// Finishes or reverses what was cut off. False while a change is only half made.
pub(crate) fn mend(store: &Store, data_dir: &Path, id: &str) -> bool {
    let group = data_dir.join("worktrees").join(id);
    let unfinished = is_unfinished(&group) || swap::is_put_off(&group);
    swap::step();
    // Nothing is repaired without the lock: a merge that began a moment ago is not cut off.
    if !unfinished { return set_waits(store, id, "").is_ok(); }
    let Ok(_lock) = anton(store, id).and_then(|(team, me)| workspace::lock(data_dir, &team, &me)) else { return false };
    take_up(store, id, &group).is_ok() && mend_locked(store, data_dir, id)
}

/// The same for whoever has the thread's lock. Runs before a thread works in its checkout: in a half
/// made one the files would move under the agent, and a later repair would go over what it had done.
pub(crate) fn mend_locked(store: &Store, data_dir: &Path, id: &str) -> bool {
    settle_for(store, id, &data_dir.join("worktrees").join(id)).is_ok()
}

/// For whoever removes the thread. Its last change is whole, and no new one can begin meanwhile.
pub(crate) fn hold(store: &Store, data_dir: &Path, id: &str) -> Result<Option<File>> {
    // It can have worked in a checkout before.
    let Some(me) = store.member_by_name(id, NAME)?.filter(|me| me.worktree || is_cut_off(data_dir, id)) else { return Ok(None) };
    let lock = workspace::lock(data_dir, &thread(store, id)?, &me).map_err(|_| taken(data_dir, id))?;
    // When the owner has deleted the project folder there is nothing left to repair. A disk that is away comes back.
    let is_deleted = project_of(store, id).is_some_and(|dir| matches!(dir.try_exists(), Ok(false)) && dir.ancestors().last().is_some_and(Path::exists));
    ensure!(is_deleted || take_up(store, id, &data_dir.join("worktrees").join(id)).is_ok() && mend_locked(store, data_dir, id),
        "En ändring i samtalet avbröts halvvägs och är inte lagad än. Samtalet är kvar. Försök ta bort det igen om en stund.");
    Ok(Some(lock))
}

/// A merge, discard or undo of the thread is only half made.
pub(crate) fn is_cut_off(data_dir: &Path, id: &str) -> bool {
    is_unfinished(&data_dir.join("worktrees").join(id))
}

/// Everyone who has a folder here, also when the database does not know the thread.
fn everyone(store: &Store, data_dir: &Path) -> Vec<String> {
    let mut ids: Vec<String> = super::list(store).unwrap_or_default().into_iter().map(|team| team.id).collect();
    let folders = fs::read_dir(data_dir.join("worktrees")).into_iter().flatten().flatten();
    for id in folders.filter_map(|e| e.file_name().into_string().ok()) {
        if is_thread(&id) && !ids.contains(&id) { ids.push(id); }
    }
    ids
}

/// Whether one of the folders is the other, or holds it.
fn overlap(a: &Path, b: &Path) -> bool {
    path_within(a, b) || path_within(b, a)
}

/// Threads with a change under way or cut off in this folder, in one above it or inside it. The files
/// there can be half of each version. Every conversation waits for the answer, so it never asks for the
/// folder itself: a network share that is away takes many seconds to say so.
pub(crate) fn cut_off_in(store: &Store, data_dir: &Path, folder: &Path) -> Vec<String> {
    changed_in(store, data_dir, folder, false)
}

fn changed_in(store: &Store, data_dir: &Path, folder: &Path, later: bool) -> Vec<String> {
    everyone(store, data_dir).into_iter().filter(|id| {
        swap::places(&data_dir.join("worktrees").join(id), later).into_iter().any(|place| {
            // A journal that cannot be read does not tell where it was.
            place.or_else(|| project_of(store, id)).is_some_and(|place| overlap(&place, folder))
        })
    }).collect()
}

/// What a team says while it waits for a thread in `cut_off_in`, and where the owner can read why.
pub(crate) fn waits_for(store: &Store, id: &str) -> String {
    match store.team(id).ok().filter(|_| !super::archived(store, id)) {
        Some(team) => format!("Väntar tills en ändring i projektmappen är klar eller lagad. Tar det lång tid står orsaken i tråden \"{}\".", assistant::chat_name(store, &team)),
        None => "Väntar tills en ändring i projektmappen är klar eller lagad. Tar det lång tid står orsaken i huvudchatten.".into(),
    }
}

/// Finishes or reverses what was cut off in a thread, also one that the database does not have.
pub(crate) fn repair(store: &Store, data_dir: &Path, id: &str) -> bool {
    // Only a database that answers can say that it does not know the thread.
    if !matches!(store.workspace(id), Ok(None)) { return mend(store, data_dir, id); }
    if let Err(why) = mend_unknown(store, data_dir, id) {
        eprintln!("Could not repair the change of an unknown thread {id}: {why:#}");
    }
    !is_cut_off(data_dir, id)
}

/// The owner does not want to wait for a repair that does not succeed. Nothing is moved.
pub fn leave_as_it_is(store: &Store, data_dir: &Path, id: &str) -> Result<()> {
    if id == ID {
        // One that has to stay does not stop the others.
        let all: Vec<Result<()>> = unseen(store, waits_key).iter().map(|id| leave_as_it_is(store, data_dir, id)).collect();
        return all.into_iter().collect();
    }
    let group = data_dir.join("worktrees").join(id);
    // Somebody has removed the folder, and the change with it.
    if !group.is_dir() { return set_waits(store, id, ""); }
    let _lock = workspace::lock_in(&group, NAME).map_err(|_| taken(data_dir, id))?;
    swap::leave_all(&group, project_of(store, id).as_deref(), &|said, half, end| end_noted(store, id, said, half, end))?;
    set_waits(store, id, "")
}

/// The thread waits for a repair, and the owner can choose to go on without it.
pub fn waits(store: &Store, id: &str) -> bool {
    if id == ID { return !unseen(store, waits_key).is_empty(); }
    why_it_waits(store, id).is_some()
}

/// The same for every thread when Anton starts. What is left when it is `over` waits for the next start.
pub(crate) fn recover(store: &Store, data_dir: &Path, over: impl Fn() -> bool) {
    for id in &everyone(store, data_dir) {
        if over() { return; }
        repair(store, data_dir, id);
    }
}

/// Repairs merges that only their project knows of, because Anton's data is gone. Asking every project
/// can take a while, and nobody waits for it.
pub(crate) fn recover_projects(store: &Store, data_dir: &Path, over: impl Fn() -> bool) {
    for project in store.projects().unwrap_or_default() {
        if over() { return; }
        for id in swap::adopt(Path::new(&project.path), &data_dir.join("worktrees")) { repair(store, data_dir, &id); }
    }
}

/// Makes old discards small. Can take a while, and nobody waits for it.
pub(crate) fn tidy_old(store: &Store, data_dir: &Path, over: impl Fn() -> bool) {
    for group in everyone(store, data_dir).iter().map(|id| data_dir.join("worktrees").join(id)) {
        if over() { return; }
        if aged(&group).is_empty() { continue; }
        // A turn that has begun already goes first.
        if let Ok(Some(_lock)) = workspace::try_lock_in(&group, NAME) { tidy(&group); }
    }
}

/// The same for a thread that the database does not have, for example because an older copy of it was
/// put back. Nobody else would ever let go of the project. The owner is told in the main chat.
fn mend_unknown(store: &Store, data_dir: &Path, id: &str) -> Result<()> {
    let group = data_dir.join("worktrees").join(id);
    if !is_unfinished(&group) && !swap::is_put_off(&group) { return Ok(()); }
    let Some(_lock) = workspace::try_lock_in(&group, NAME)? else { return Ok(()) };
    take_up(store, id, &group)?;
    if !is_unfinished(&group) { return Ok(()); }
    let folders = half_changed(&group);
    let done = settle(&group, &|said, half, end| end_noted(store, id, said, half, end));
    let failed = done.as_ref().err().map_or(String::new(), |why| format!("{why:#}"));
    // Once is enough for the same trouble.
    if !failed.is_empty() && store.get_meta(&waits_key(id)).is_some_and(|told| told == failed) { return Ok(()); }
    let language = crate::prefs::Prefs::load(store).ui_language;
    let words = |text: &str| crate::supervisor::recover::TRANSLATE.get().map_or_else(|| text.to_owned(), |tr| tr(&language, text));
    let mut text = vec![words(&format!("En ändring i {} blev avbruten, och tråden som gjorde den finns inte längre i Anton.", names(&folders)))];
    match &done {
        Ok(said) if said.is_empty() => text.push(words("Nu är den antingen helt klar eller helt tillbakatagen, och git går att använda där igen.")),
        Ok(said) => text.extend(said.iter().map(|line| words(line))),
        Err(_) => text.extend([words(&failed), words("Anton försöker igen vid nästa start.")]),
    }
    store.post_display_message(ID, NAME, USER, &text.join("\n\n"))?;
    strike(store, id, &done.unwrap_or_default())?;
    set_waits(store, id, &failed)
}

#[cfg(test)]
mod tests;
