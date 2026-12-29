//! Changes the files in a folder completely or not at all.
//!
//! Git writes the new files to a folder of our own and never touches the owner's. What goes away is
//! moved aside with a rename, so its exact bytes still exist, and what comes in only takes a name
//! that is free. A journal, written before the first move, tells how to go back after a crash.
//! Once the branch in it has moved the change is done, and only tidying is left.
use super::*;
use crate::archive::hash_file;
use crate::storage::is_link_like;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::ErrorKind;

pub(super) mod aside;

/// In Git's folder, with one folder for each merge under way.
const LIST: &str = "jarvis-changes";

/// The journal of a change that the owner has let go of while its folder was away. Nobody waits for it under
/// this name.
const LATER: &str = "later.json";

/// No Git has a branch locked for this long.
const STALE: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 60 });

pub const CHANGED: &str = "Något har ändrats sedan du tittade. Titta igen och försök en gång till. Ingenting har ändrats.";

/// A program goes on using a file that Anton needs.
#[derive(Debug)]
struct InUse(String);

impl std::fmt::Display for InUse {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Ett annat program använder filer i mappen ({}). Ingenting har ändrats", self.0)
    }
}

impl std::error::Error for InUse {}

/// Saves what the owner should know, and only then takes the step that ends a change. The other way round
/// nobody would know after a cut in between.
pub(super) type Tell<'a> = &'a dyn Fn(&str, Option<Half>, &dyn Fn() -> Result<()>) -> Result<()>;

/// For a change that the owner waits for: they get the answer at once.
pub(super) fn answered(_: &str, _: Option<Half>, end: &dyn Fn() -> Result<()>) -> Result<()> {
    end()
}

/// Files that a change left half made, for whoever works in the folder next.
#[derive(Serialize, Deserialize)]
pub(super) struct Half {
    pub root: PathBuf,
    /// The first of them. None when the journal does not say.
    files: Vec<String>,
    count: usize,
    /// Where the earlier versions are. Every change has its own.
    pub old: PathBuf,
    /// The change, while it waits for its folder. Anton repairs it later.
    waits: Option<PathBuf>,
    pub at: i64,
    /// Members who know.
    pub told: HashSet<String>,
}

impl Half {
    /// One that waits counts until it is taken up, and the others for a month.
    pub fn counts(&self) -> bool {
        self.waits.as_ref().map_or(now_ms() - self.at < aside::MONTH_MS, |change| exists(&change.join(LATER)))
    }

    pub fn for_agent(&self) -> String {
        let files = match self.count {
            0 => "It is not known which files.".to_owned(),
            n => format!("Check these files:\n- {}{}", self.files.join("\n- "), if n > self.files.len() { format!("\n({} more)", n - self.files.len()) } else { String::new() }),
        };
        let now = if self.waits.is_some() {
            "Anton repairs it by himself the next time he starts. Until then do not change, stage or commit these files, \
             and leave Git's index.lock where it is: it protects them."
        } else {
            "Before you build on these files or commit any of them, compare them with Git and with that folder, and make \
             them fit together. Never commit only a part of the change. Somebody may have put it right already."
        };
        format!("[Interrupted change in {}]\nA change that Anton made in this folder was cut off, and since {} it is left as it was. \
            Files here can be a mix of the versions from before and after it. {files}\nThe versions from before are in {}\n{now}",
            self.root.display(), crate::store::short_time(self.at), self.old.display())
    }
}

/// Nobody but the owner can know whether the lock is still in use. Git itself says the same.
pub(super) fn busy(lock: &Path) -> anyhow::Error {
    anyhow!("Git används redan i mappen. Försök igen om en stund. Om det inte hjälper är låset kvar från ett avbrott. Stäng då alla program som använder git och ta bort {}. Ingenting har ändrats.", lock.display())
}

/// A project that was moved, or a disk that is not connected.
pub(super) fn away(path: &Path) -> anyhow::Error {
    anyhow!("{} går inte att nå just nu. Anslut disken eller flytta tillbaka mappen.", path.display())
}

/// `old` is where the earlier versions are.
fn left_as_it_was(old: &Path) -> String {
    format!("Den avbrutna ändringen är lämnad som den var, så filerna kan vara en blandning av gammalt och nytt. Det som var flyttat undan finns i {}", old.display())
}

/// What the owner is told when the change waits for a folder that is away.
fn put_off(gone: &Path) -> String {
    format!("{} gick inte att nå, så den avbrutna ändringen där är inte lagad än. Anton lagar den första gången han startar efter att mappen är tillbaka.", gone.display())
}

/// The journal stays, so it is tried again before the next change and at the next start.
fn stuck(why: anyhow::Error) -> anyhow::Error {
    anyhow!("En ändring blev avbruten och kan inte läggas tillbaka än. Stäng program som använder mappen och försök igen. Inga filer är borttagna: {why:#}")
}

#[cfg(test)]
thread_local! {
    /// Called before and after every step, so tests can interrupt or disturb it anywhere.
    pub(super) static STEP: std::cell::RefCell<Option<Box<dyn FnMut()>>> = const { std::cell::RefCell::new(None) };
}

pub(super) fn step() {
    #[cfg(test)]
    STEP.with_borrow_mut(|s| if let Some(s) = s { s() });
}

/// A file or folder of ours, or one that was moved aside.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Held {
    pub file: PathBuf,
    /// Empty for a folder.
    pub sha: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Move {
    /// In the folder, with forward slashes.
    pub path: String,
    /// The Git object that was there, when Git has one.
    pub oid: String,
    pub put: Option<Held>,
    pub keep: Option<Held>,
}

/// A branch to bring along afterwards: folder, name, old and new commit.
type Follow = (PathBuf, String, String, String);

#[derive(Serialize, Deserialize)]
pub(super) struct Journal {
    pub root: PathBuf,
    /// Room on the same disk as `root`: `new` for what comes in and `old` for what goes away.
    pub room: PathBuf,
    /// The version the files had.
    pub from: String,
    pub moves: Vec<Move>,
    /// Folders that get other letters, such as Öl for öl: as they are and as they will be.
    pub letters: Vec<(String, String)>,
    pub index: PathBuf,
    pub index_was: String,
    pub branch: String,
    pub old: String,
    pub new: String,
    /// A reference that must exist before anything moves, and what it points to.
    pub saved: Option<(String, String)>,
    pub follow: Option<Follow>,
    /// A reference that is no longer needed afterwards, and the folder that belongs to it.
    pub undone: Option<(String, String, PathBuf)>,
    /// Keep what was moved aside, for undo.
    pub keep: bool,
    pub done: bool,
    /// What the owner calls the thread.
    #[serde(default)]
    pub title: String,
    /// What can be had again was removed after a month.
    #[serde(default)]
    pub tidied: bool,
    /// The folder of this change when it came on the project's own list. Its lock names the same one.
    #[serde(default)]
    pub listed: Option<PathBuf>,
}

impl Journal {
    /// The same merge, with its paths in the project where that is now. `folder` is where the journal will
    /// be. None for anything else: the list lies in the project, so anybody can have written it.
    fn found_in(mut self, root: &Path, room: &Path, index: &Path, folder: &Path) -> Option<Self> {
        let inside = |path: &str| !path.is_empty() && Path::new(path).components()
            .all(|part| matches!(part, std::path::Component::Normal(name) if !name.eq_ignore_ascii_case(".git")));
        let commit = |id: &String| id.len() >= 40 && id.bytes().all(|b| b.is_ascii_hexdigit());
        let branch = |name: &String| name.starts_with("refs/heads/") && !name.contains("..");
        let merge = !self.keep && self.saved.is_none() && self.undone.is_none() && branch(&self.branch)
            && [&self.from, &self.old, &self.new].into_iter().all(commit)
            && self.letters.iter().all(|(now, then)| inside(now) && inside(then));
        if !merge { return None; }
        for m in &mut self.moves {
            if !inside(&m.path) { return None; }
            for held in [&mut m.put, &mut m.keep].into_iter().flatten() {
                let rest = held.file.strip_prefix(&self.room).ok()?.to_str().filter(|rest| inside(rest) && !held.sha.is_empty())?;
                held.file = room.join(rest);
            }
        }
        if let Some((dir, name, old, new)) = &mut self.follow {
            if !branch(name) || !commit(old) || !commit(new) { return None; }
            // The checkout was beside the change.
            *dir = folder.with_file_name(dir.file_name()?);
        }
        (self.root, self.room, self.index) = (root.to_owned(), room.to_owned(), index.to_owned());
        Some(self)
    }
}

pub(super) struct Swap {
    pub folder: PathBuf,
    pub j: Journal,
    /// For the change that is made now. A repair asks Git anew.
    pub git: Option<Git>,
    /// What goes away, open so that nobody writes to it.
    pub held: Vec<Hold>,
    /// Git has been asked to move the branch.
    pub moving: bool,
}

/// Anything at all, links included. Something that cannot be read counts too.
pub(super) fn exists(path: &Path) -> bool {
    !matches!(fs::symlink_metadata(path), Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory))
}

pub(super) fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| is_link_like(&m))
}

pub(super) fn is_folder(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && !is_link_like(&m))
}

/// What the disk itself calls a file, the same for every hard link to it.
#[cfg(windows)]
fn identity(path: &Path) -> Option<(u64, [u8; 16])> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{FileIdInfo, GetFileInformationByHandleEx, FILE_ID_INFO};
    // It asks for no rights, so a program that has the file open is not in the way.
    let file = File::options().access_mode(0).open(path).ok()?;
    let mut id = FILE_ID_INFO::default();
    let size = std::mem::size_of::<FILE_ID_INFO>() as u32;
    // SAFETY: the handle is open for the whole call, and `id` is what `FileIdInfo` fills in, `size` bytes long.
    let read = unsafe { GetFileInformationByHandleEx(file.as_raw_handle(), FileIdInfo, (&raw mut id).cast(), size) };
    (read != 0).then_some((id.VolumeSerialNumber, id.FileId.Identifier))
}

#[cfg(unix)]
fn identity(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(path).ok().map(|m| (m.dev(), m.ino()))
}

/// One file under two names. A disk that cannot tell has no hard links either.
fn same_file(a: &Path, b: &Path) -> bool {
    identity(a).is_some_and(|id| identity(b) == Some(id))
}

/// Whether the path stays inside `root`: no part of it is a link, a junction or "..".
pub(super) fn stays_inside(root: &Path, path: &str) -> bool {
    let mut at = root.to_owned();
    for part in Path::new(path).components() {
        let std::path::Component::Normal(name) = part else { return false };
        if name.eq_ignore_ascii_case(".git") { return false; }
        at.push(name);
        match fs::symlink_metadata(&at) {
            Ok(m) if is_link_like(&m) => return false,
            Ok(_) => {}
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {}
            Err(_) => return false,
        }
    }
    true
}

pub(super) fn linked<'a>(paths: impl IntoIterator<Item = &'a String>) -> anyhow::Error {
    anyhow!("{} är en länk eller ligger bakom en länk till en annan mapp. Ingenting har ändrats.", names(paths))
}

/// Windows lets a virus scanner or an indexer hold a file for a moment, and on a computer that works hard
/// that can be seconds. So it tries for about four of them. `file` is what the owner calls it.
fn patient<T>(file: impl std::fmt::Display, what: impl Fn() -> std::io::Result<T>) -> Result<T> {
    for pause in [20, 40, 80, 160, 320, 500, 500, 500, 500, 500, 500, 500, 0] {
        match what() {
            Err(e) if cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32 | 33)) => std::thread::sleep(std::time::Duration::from_millis(pause)),
            done => return Ok(done?),
        }
    }
    Err(InUse(file.to_string()).into())
}

/// While it is there nobody can write to the file, but it can be read, moved and removed. Only Windows
/// has such a lock.
#[cfg(windows)]
type Hold = File;
#[cfg(unix)]
type Hold = ();

/// Fails when a program already has the file open for writing. What that writes later would follow the
/// file out of the folder.
#[cfg(windows)]
fn hold(path: &Path) -> std::io::Result<Hold> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};
    File::options().read(true).share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE).open(path)
}

#[cfg(unix)]
fn hold(_: &Path) -> std::io::Result<Hold> {
    Ok(())
}

/// None when a program writes to it. Then it is not ours to remove.
fn try_hold(file: &str, path: &Path) -> Result<Option<Hold>> {
    match patient(file, || hold(path)) {
        Err(e) if e.is::<InUse>() => Ok(None),
        held => held.map(Some),
    }
}

/// False when somebody else has the name.
fn take_name(file: impl std::fmt::Display, from: &Path, to: &Path) -> Result<bool> {
    match patient(file, || disk::move_free(from, to)) {
        Err(e) if e.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == ErrorKind::AlreadyExists) => Ok(false),
        moved => moved.map(|()| true),
    }
}

/// Removes a folder that holds nothing but empty folders. Links count as content.
fn remove_empty(dir: &Path) -> bool {
    if !is_folder(dir) { return false; }
    let Ok(entries) = fs::read_dir(dir) else { return false };
    let mut empty = true;
    for entry in entries {
        empty &= entry.is_ok_and(|e| remove_empty(&e.path()));
    }
    empty && disk::remove_dir(dir).is_ok()
}

/// After a power cut the file is as it was before or as it is now, and once this returns it is as it is now.
fn write_whole(path: &Path, bytes: &[u8]) -> Result<()> {
    let part = path.with_extension("part");
    disk::write(&part, bytes)?;
    patient(path.display(), || disk::flush("journal", &part))?;
    patient(path.display(), || disk::rename(&part, path))?;
    patient(path.display(), || disk::flush("journal name", path))
}

/// Lets Git write these files of a version into `to`, with the line endings and filters they
/// would get in the project.
pub(super) fn write_files(git: &Git, version: &str, paths: &[&str], to: &Path) -> Result<HashMap<String, Held>> {
    if paths.is_empty() { return Ok(HashMap::new()); }
    disk::create_dir_all(to)?;
    let mut ours = git.clone();
    let meta = git.places()?.meta;
    ours.dir = to.to_owned();
    ours.env.push(("GIT_DIR", meta.into()));
    ours.env.push(("GIT_WORK_TREE", to.into()));
    ours.env.push(("GIT_INDEX_FILE", to.with_extension("index").into()));
    // Only we use this index, so a lock is left from a Git that was cut off. The repair comes here too.
    disk::remove_file(to.with_extension("index.lock")).ok();
    ours.run(&["read-tree", version], b"")?;
    ours.run(&["checkout-index", "-f", "-z", "--stdin"], (paths.join("\0") + "\0").as_bytes())?;
    let (disk, mut seen) = (Disk::new(to)?, HashMap::new());
    paths.iter().map(|path| {
        let file = to.join(path);
        // Git skips names that this computer cannot have.
        ensure!(stays_inside(to, path) && file.is_file(), "Git kunde inte göra klart det: {path}");
        // Of two names for one file only the last content is left.
        if let Some(other) = disk.name(path).and_then(|name| seen.insert(name, *path)) { return Err(alike(other, path)); }
        let sha = hash_file(&file)?;
        #[cfg(test)]
        super::tests::power::push(super::tests::power::Did::Wrote(file.clone(), fs::read(&file)?));
        Ok(((*path).to_owned(), Held { file, sha }))
    }).collect()
}

/// Every file in a folder, named below `above`. Links count as files and are not followed.
fn inside(dir: &Path, above: &str, found: &mut Vec<String>) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(name) = entry.file_name().into_string() else { continue };
        let path = format!("{above}/{name}");
        if entry.metadata().is_ok_and(|m| m.is_dir() && !is_link_like(&m)) { inside(&entry.path(), &path, found); } else { found.push(path); }
    }
}

impl Swap {
    /// Makes room for a change. Nothing of the owner's changes before `run`.
    pub fn begin(group: &Path, stamp: i64, room: Option<PathBuf>, git: &Git) -> Result<Self> {
        let folder = group.join(format!(".change-{stamp}"));
        let room = room.unwrap_or_else(|| folder.clone());
        let index = git.places()?.index;
        let index_was = hash_file(&index)?;
        disk::create_dir(&folder)?;
        let swap = Swap { folder, git: Some(git.clone()), held: Vec::new(), moving: false, j: Journal {
            root: git.dir.clone(), room, from: String::new(), moves: Vec::new(), letters: Vec::new(), index_was, index,
            branch: String::new(), old: String::new(), new: String::new(), saved: None, follow: None, undone: None, keep: false, done: false,
            title: String::new(), tidied: false, listed: None,
        } };
        // Also a crash before the change begins leaves nothing behind.
        swap.save()?;
        disk::create_dir_all(swap.j.room.join("old"))?;
        Ok(swap)
    }

    /// Lets go of a change that was refused before it began.
    pub fn give_up<T>(&self, why: anyhow::Error) -> Result<T> {
        self.clear()?;
        Err(why)
    }

    /// The files a discard moved aside.
    pub fn of_undo(folder: &Path) -> Option<Vec<Move>> {
        let done: Journal = serde_json::from_slice(&fs::read(folder.join("done.json")).ok()?).ok()?;
        Some(done.moves.into_iter().filter(|m| m.keep.is_some()).collect())
    }

    fn at(&self, path: &str) -> PathBuf {
        self.j.root.join(path)
    }

    /// The thread's lock and Git's are held meanwhile, so a Git that hangs must end.
    fn git(&self) -> Result<Git> {
        let Some(git) = &self.git else { return Git::within(Some(LIMIT), &self.j.root, false) };
        Ok(Git { limit: Some(LIMIT), ..git.clone() })
    }

    /// The new index, which replaces the real one at the end.
    pub fn new_index(&self) -> Result<Git> {
        Ok(self.git()?.indexed(self.folder.join("index")))
    }

    fn read(folder: &Path) -> Result<Self> {
        Self::read_as(folder, "journal.json")
    }

    fn read_as(folder: &Path, name: &str) -> Result<Self> {
        Ok(Swap { folder: folder.to_owned(), git: None, held: Vec::new(), moving: false, j: serde_json::from_slice(&fs::read(folder.join(name))?)? })
    }

    pub fn save(&self) -> Result<()> {
        write_whole(&self.folder.join("journal.json"), &serde_json::to_vec(&self.j)?)
    }

    /// Where the project itself says that the change is under way, for when Anton's data is gone.
    fn list(&self) -> PathBuf {
        self.j.room.with_file_name(LIST).join(self.j.room.file_name().unwrap_or_default()).join("of.json")
    }

    /// Only a merge has its journal somewhere else than what it moves.
    fn enlist(&mut self) -> Result<()> {
        if self.j.room == self.folder { return Ok(()); }
        if self.j.listed.is_none() { self.j.listed = Some(self.folder.clone()); }
        let list = self.list();
        if let Some(own) = list.parent() { disk::create_dir_all(own)?; }
        write_whole(&list, &serde_json::to_vec(&(&self.folder, &self.j))?)
    }

    fn unlist(&self) -> Result<()> {
        let list = self.list();
        if exists(&list) { patient(list.display(), || disk::remove_file(&list))?; }
        disk::remove_file(list.with_extension("part")).ok();
        if let Some(own) = list.parent() { disk::remove_dir(own).ok(); }
        Ok(())
    }

    /// Whether another Anton has taken over the change from the project's list.
    fn is_elsewhere(&self) -> Result<bool> {
        let list = self.list();
        if !exists(&list) { return Ok(false); }
        // One that cannot be read names nobody.
        let Ok((folder, _)) = serde_json::from_slice::<(PathBuf, Journal)>(&patient(list.display(), || fs::read(&list))?) else { return Ok(false) };
        // Anton's data can have been moved, and then nobody else has it.
        Ok(folder != self.folder && is_held(&folder))
    }

    /// Whether somebody else has ended the change, or it was cut off while tidying the last. Then its journal
    /// goes too.
    fn is_over(&self) -> Result<bool> {
        if self.is_elsewhere()? { return self.forget().map(|()| true); }
        // The room goes last, so this was cut off while tidying, or another Anton has repaired it.
        if !exists(&self.j.room) && !self.is_locked() { return self.clear().map(|()| true); }
        Ok(false)
    }

    /// The folders that come in as a whole.
    fn folders(&self) -> Vec<(&String, &Held)> {
        self.j.moves.iter().filter_map(|m| Some((&m.path, m.put.as_ref().filter(|p| p.sha.is_empty())?))).collect()
    }

    /// Writes down what is in those folders. Without that nobody can tell what is saved there meanwhile.
    fn list_folders(&self) -> Result<()> {
        let (folders, mut all) = (self.folders(), Vec::new());
        if folders.is_empty() { return Ok(()); }
        for (path, put) in folders { inside(&put.file, path, &mut all); }
        write_whole(&self.folder.join("inside.json"), &serde_json::to_vec(&all)?)
    }

    /// The last step of a change. Without its journal nothing is repaired any more.
    fn journal_goes(&self, how: impl Fn(&Path) -> std::io::Result<()>) -> Result<()> {
        let journal = self.folder.join("journal.json");
        patient(journal.display(), || how(&journal))
    }

    fn index_lock(&self) -> PathBuf {
        self.j.index.with_extension("lock")
    }

    fn mark(&self) -> String {
        format!("anton {}\n", self.j.listed.as_ref().unwrap_or(&self.folder).display())
    }

    /// A file of our own beside Git's index. Another thread can be merged into the same project right now.
    fn beside_index(&self, what: &str) -> PathBuf {
        let name = self.j.room.file_name().unwrap_or_default().to_string_lossy();
        self.j.index.with_extension(format!("anton-{what}-{name}"))
    }

    /// Keeps every other Git command from changing the folder meanwhile.
    pub fn lock(&self) -> Result<()> {
        // Nobody would remove a lock that a cut left without our mark, so it gets its name last.
        let part = self.beside_index("lock");
        disk::write(&part, self.mark())?;
        patient(part.display(), || disk::flush("lock", &part))?;
        step();
        let taken = take_name(self.index_lock().display(), &part, &self.index_lock());
        if !matches!(taken, Ok(true)) { disk::remove_file(&part).ok(); }
        if !taken? { return Err(busy(&self.index_lock())); }
        Ok(())
    }

    /// Waits until everything so far is on the disk. The files and Git's folder can be on two of them, and
    /// after a power cut one of them can lack what came before something on the other.
    fn on_disk(&self, name: &'static str) -> Result<()> {
        let probe = self.beside_index("flush");
        patient(probe.display(), || disk::on_disk(name, &probe))?;
        // Otherwise it is in Git's folder too.
        if self.j.room != self.folder { return Ok(()); }
        let probe = self.j.room.join("flush");
        patient(probe.display(), || disk::on_disk(name, &probe))
    }

    fn is_locked(&self) -> bool {
        fs::read_to_string(self.index_lock()).is_ok_and(|text| text == self.mark())
    }

    pub fn unlock(&self) -> Result<()> {
        if self.is_locked() { patient(self.index_lock().display(), || disk::remove_file(self.index_lock()))?; }
        Ok(())
    }

    /// Makes the change. After an error everything is back, except what somebody else changed
    /// meanwhile, which the error names. `more` can add moves when the others are made. Returns what the
    /// owner should know.
    pub fn run(mut self, more: impl FnOnce(&mut Self) -> Result<()>) -> Result<Option<String>> {
        self.list_folders()?;
        self.enlist()?;
        self.save()?;
        step();
        if let Err(why) = self.go(more) {
            self.held.clear();
            // Git can have moved the branch and then hung until it was stopped. With the old files on top of
            // that, the next commit would take the change away again.
            let locks = if why.is::<super::TooSlow>() { self.drop_git_locks() } else { Ok(()) };
            let is_done = self.moving && locks.and_then(|()| self.branch_now()).map_err(stuck)?.1;
            if !is_done {
                return Err(match self.reverse(&answered) {
                    Ok(left) if left.is_empty() => why,
                    Ok(left) => anyhow!(self.left_alone(&left)),
                    Err(why) => stuck(why),
                });
            }
        }
        // It is done. What cannot be tidied now is tidied before the next change or at the next start.
        for _ in 0..4 {
            match self.finish(&answered) {
                Ok(said) => return Ok(said),
                Err(why) => eprintln!("A finished change is not tidied up yet: {why:#}"),
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        Ok(None)
    }

    fn left_alone(&self, left: &[String]) -> String {
        format!("{} ändrades medan det pågick och rördes inte. Allt annat är som förut. De tidigare versionerna finns i {}", names(left), self.j.room.join("old").display())
    }

    fn go(&mut self, more: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        // Git never waits for the disk with files it writes. After a power cut they could be all zeros.
        let new = self.j.room.join("new");
        let files: Vec<&Path> = self.j.moves.iter().filter_map(|m| Some(m.put.as_ref()?.file.as_path())).filter(|file| file.starts_with(&new)).collect();
        patient(new.display(), || disk::flush_all("files", &files))?;
        self.lock()?;
        step();
        // From here on nobody else can. What came before must be what was compared.
        ensure!(hash_file(&self.j.index)? == self.j.index_was && self.git()?.text(&["symbolic-ref", "--quiet", "HEAD"])? == self.j.branch, CHANGED);
        // The same goes for the files. When a program has one of them open, nothing has moved yet.
        for i in 0..self.j.moves.len() { self.hold(i)?; }
        step();
        if let Some((name, to)) = &self.j.saved {
            self.git()?.move_ref(name, to, "")?;
            step();
        }
        for i in 0..self.j.moves.len() { self.take(i)?; }
        for i in 0..self.j.moves.len() { self.place(i)?; }
        // A folder that was not empty is still there under its old name.
        for (_, name) in &self.j.letters { self.spell(name)?; }
        more(self)?;
        self.new_index()?.refresh()?;
        step();
        // Where the branch has moved, or the journal says that it is done, everything before that must be there.
        self.on_disk("moved")?;
        if self.j.old != self.j.new {
            // A new branch can be made on the same commit without Git's lock. The files belong to that one then.
            ensure!(self.git()?.text(&["symbolic-ref", "--quiet", "HEAD"])? == self.j.branch, CHANGED);
            self.moving = true;
            self.git()?.move_ref(&self.j.branch, &self.j.new, &self.j.old)?;
            step();
        }
        self.j.done = true;
        // The moved branch says the same.
        if let Err(why) = self.on_disk("branch").and_then(|()| self.save()) { ensure!(self.j.old != self.j.new, why); }
        step();
        Ok(())
    }

    /// Keeps others from writing to a file that goes away, from before it is compared until it is removed.
    pub fn hold(&mut self, i: usize) -> Result<()> {
        let m = &self.j.moves[i];
        let Some(keep) = m.keep.as_ref().filter(|k| !k.sha.is_empty()) else { return Ok(()) };
        if !stays_inside(&self.j.root, &m.path) { return Err(linked([&m.path])); }
        let at = self.at(&m.path);
        ensure!(at.is_file(), CHANGED);
        let held = patient(&m.path, || hold(&at))?;
        ensure!(hash_file(&at)? == keep.sha, CHANGED);
        self.held.push(held);
        Ok(())
    }

    /// Moves aside what is there now.
    pub fn take(&self, i: usize) -> Result<()> {
        let m = &self.j.moves[i];
        let Some(keep) = &m.keep else { return Ok(()) };
        let at = self.at(&m.path);
        if !stays_inside(&self.j.root, &m.path) { return Err(linked([&m.path])); }
        if let Some(parent) = keep.file.parent() { disk::create_dir_all(parent)?; }
        ensure!(exists(&at) && !exists(&keep.file), CHANGED);
        patient(&m.path, || disk::rename(&at, &keep.file))?;
        step();
        // Many programs save by putting a new file in place. Then this is not the one that was compared.
        ensure!(keep.sha.is_empty() || !is_link(&keep.file) && hash_file(&keep.file)? == keep.sha, CHANGED);
        self.tidy_above(&at);
        Ok(())
    }

    fn place(&self, i: usize) -> Result<()> {
        let m = &self.j.moves[i];
        let Some(put) = &m.put else { return Ok(()) };
        let at = self.at(&m.path);
        if !stays_inside(&self.j.root, &m.path) { return Err(linked([&m.path])); }
        remove_empty(&at);
        if let Some(parent) = at.parent() { disk::create_dir_all(parent)?; }
        ensure!(take_name(&m.path, &put.file, &at)?, CHANGED);
        step();
        Ok(())
    }

    /// Gives a folder exactly these letters, if it is there under others.
    fn spell(&self, name: &str) -> Result<()> {
        let at = self.at(name);
        let Some(now) = Disk::new(&self.j.root)?.name(name) else { return Ok(()) };
        let last = now.rsplit('/').next().unwrap_or(&now);
        if at.file_name().is_none_or(|wanted| wanted == last) { return Ok(()); }
        let renamed = patient(name, || disk::rename(at.with_file_name(last), &at));
        // Git finds the files in a folder A under a as well, so then a program that uses it may.
        if !at.file_name().is_some_and(|wanted| wanted.eq_ignore_ascii_case(last)) { renamed?; }
        step();
        Ok(())
    }

    /// Removes the folders above a file as long as they are empty.
    fn tidy_above(&self, at: &Path) {
        for dir in at.ancestors().skip(1).take_while(|d| *d != self.j.root && d.starts_with(&self.j.root)) {
            if !is_folder(dir) || disk::remove_dir(dir).is_err() { break; }
        }
    }

    /// What cannot be reached now of what the change needs.
    fn missing(&self) -> Option<&Path> {
        if !self.j.root.is_dir() { return Some(self.j.root.as_path()); }
        (!self.j.index.is_file()).then_some(self.j.index.as_path())
    }

    /// A disk that is not connected now must not look like one where nothing had happened.
    fn reachable(&self) -> Result<()> {
        self.missing().map_or(Ok(()), |gone| Err(away(gone)))
    }

    /// Goes back to how it was, from any point. Returns the files that somebody else has changed.
    fn reverse(&self, tell: Tell) -> Result<Vec<String>> {
        self.reachable()?;
        let mut left = Vec::new();
        for (i, m) in self.j.moves.iter().enumerate().rev() {
            let Some(put) = &m.put else { continue };
            let at = self.at(&m.path);
            // `new` is thrown away, so nothing gets there before it is known to be ours.
            let between = self.j.room.join("old").join(format!("back-{i}"));
            if !exists(&between) {
                let waiting = exists(&put.file);
                // Without this it is still the file that was there from the beginning.
                let taken = m.keep.as_ref().is_none_or(|k| exists(&k.file));
                if !taken || !exists(&at) { continue; }
                // While ours still waits, the owner's own file can have the same content, or the same name
                // in other letters. Then only a second name for ours is ours.
                let mut ours = stays_inside(&self.j.root, &m.path) && (!waiting || same_file(&at, &put.file))
                    && if put.sha.is_empty() { is_folder(&at) } else { at.is_file() };
                // Somebody who has it open goes on writing to it, so then it is not ours either.
                let hold = if ours && !put.sha.is_empty() { try_hold(&m.path, &at)? } else { None };
                if !put.sha.is_empty() { ours = hold.is_some() && hash_file(&at)? == put.sha; }
                if !ours {
                    if !waiting && m.keep.is_none() { left.push(m.path.clone()); }
                    continue;
                }
                step();
                patient(&m.path, || disk::rename(&at, if put.sha.is_empty() { &put.file } else { &between }))?;
                step();
            }
            if !put.sha.is_empty() {
                // A program can have put a new file in its place a moment ago. Then it is not ours any more.
                if !hash_file(&between).is_ok_and(|sha| sha == put.sha) {
                    if !take_name(&m.path, &between, &at)? || m.keep.is_none() { left.push(m.path.clone()); }
                    continue;
                }
                // A crash can have left ours under both names.
                patient(&m.path, || if same_file(&between, &put.file) { disk::remove_file(&between) } else { disk::rename(&between, &put.file) })?;
                step();
            }
            self.tidy_above(&at);
        }
        // A folder that went away as a whole can have taken along a file that the owner has saved in it.
        let folders = self.folders();
        for (m, put) in self.j.moves.iter().filter_map(|m| Some((m, m.put.as_ref()?))) {
            for (folder, aside) in &folders {
                let Some(rest) = m.path.strip_prefix(folder.as_str()).and_then(|rest| rest.strip_prefix('/')) else { continue };
                let (from, at) = (aside.file.join(rest), self.at(&m.path));
                if !exists(&from) { continue; }
                if let Some(parent) = at.parent() { disk::create_dir_all(parent)?; }
                // A crash can leave it under both names.
                if same_file(&from, &at) { patient(&m.path, || disk::remove_file(&from))?; } else { take_name(&m.path, &from, &at)?; }
                step();
                if !exists(&put.file) && !left.contains(&m.path) { left.push(m.path.clone()); }
            }
        }
        // So can a file with a new name. An older version made no list, and then nobody can tell.
        let list = fs::read(self.folder.join("inside.json")).ok().and_then(|all| serde_json::from_slice::<HashSet<String>>(&all).ok());
        if let Some(list) = list {
            for (folder, aside) in &folders {
                let mut now = Vec::new();
                inside(&aside.file, folder, &mut now);
                for path in now.into_iter().filter(|path| !list.contains(path)) {
                    let at = self.at(&path);
                    if let Some(parent) = at.parent() { disk::create_dir_all(parent)?; }
                    take_name(&path, &aside.file.join(&path[folder.len() + 1..]), &at)?;
                    step();
                    left.push(path);
                }
            }
        }
        for m in self.j.moves.iter().rev() {
            let Some(keep) = m.keep.as_ref().filter(|k| exists(&k.file)) else { continue };
            let at = self.at(&m.path);
            if !stays_inside(&self.j.root, &m.path) { left.push(m.path.clone()); continue; }
            remove_empty(&at);
            if exists(&at) {
                let hold = if !keep.sha.is_empty() && at.is_file() { try_hold(&m.path, &keep.file)? } else { None };
                // A crash can leave the same file under both names.
                if hold.is_some() && hash_file(&at)? == hash_file(&keep.file)? {
                    patient(&m.path, || disk::remove_file(&keep.file))?;
                } else {
                    left.push(m.path.clone());
                }
                continue;
            }
            // A folder of ours can still be there with its name in other letters.
            self.tidy_above(&at);
            if let Some(parent) = at.parent() {
                if disk::create_dir_all(parent).is_err() { left.push(m.path.clone()); continue; }
            }
            if !take_name(&m.path, &keep.file, &at)? { left.push(m.path.clone()); continue; }
            step();
        }
        let mut named = HashSet::new();
        left.retain(|path| named.insert(path.clone()));
        for (name, _) in &self.j.letters { self.spell(name)?; }
        // Without everything back, this is one more way to find it.
        if let Some((name, to)) = self.j.saved.as_ref().filter(|_| left.is_empty()) {
            let git = self.git()?;
            if git.text(&["rev-parse", "--verify", "--quiet", name]).is_ok_and(|now| now == *to) {
                git.run(&["update-ref", "-d", name, to], b"")?;
            }
        }
        step();
        if left.is_empty() {
            self.unlock()?;
            self.clear()?;
        } else {
            self.leave(aside::LEFT, &self.left_alone(&left), left.clone(), tell)?;
        }
        Ok(left)
    }

    fn half(&self, mut files: Vec<String>, waits: Option<PathBuf>) -> Half {
        let count = files.len();
        files.truncate(50);
        Half { root: self.j.root.clone(), files, count, old: self.j.room.join("old"), waits, at: now_ms(), told: HashSet::new() }
    }

    /// The files that had moved when it was cut off.
    fn moved(&self) -> Vec<String> {
        self.j.moves.iter().filter(|m| match (&m.keep, &m.put) {
            // Everything is moved aside before anything comes in, and comes back last.
            (Some(keep), _) => exists(&keep.file),
            (None, Some(put)) => exists(&self.at(&m.path)) && (!exists(&put.file) || same_file(&self.at(&m.path), &put.file)),
            (None, None) => false,
        }).map(|m| m.path.clone()).collect()
    }

    /// Whether the folder is still on the same version, and nobody has used Git in it since.
    fn is_where_it_was(&self, branch_now: &str) -> Result<bool> {
        Ok(branch_now == self.j.old && self.git()?.asks(&["symbolic-ref", "--quiet", "HEAD"])?.is_some_and(|b| b == self.j.branch)
            && hash_file(&self.j.index)? == self.j.index_was)
    }

    /// Where the branch is now, and whether the change is done. Then only tidying is left.
    fn branch_now(&self) -> Result<(String, bool)> {
        let (git, j) = (self.git()?, &self.j);
        let now = git.asks(&["rev-parse", "--verify", "--quiet", &j.branch])?.unwrap_or_default();
        let mut done = j.done || j.old != j.new && now == j.new;
        // Only a merge adds to the branch, so only there can it have grown since.
        if !done && !j.keep && j.undone.is_none() && !now.is_empty() && now != j.old {
            done = git.asks(&["cat-file", "-e", &j.new])?.is_some() && git.asks(&["merge-base", "--is-ancestor", &j.new, &now])?.is_some();
        }
        Ok((now, done))
    }

    /// When our Git is cut off while it moves a branch, its locks stay and stop every commit there. Nobody else
    /// would remove them. One that is old and says what ours would say is ours.
    fn drop_git_locks(&self) -> Result<()> {
        let j = &self.j;
        // Git writes nothing in the lock of a reference that it removes, and neither in that of HEAD.
        let mut all = vec![(&j.root, j.branch.as_str(), Some(j.new.as_str())), (&j.root, "HEAD", Some(""))];
        // Only to remove a reference.
        if j.saved.is_some() || j.undone.is_some() { all.push((&j.root, "packed-refs", Some(""))); }
        all.extend(j.saved.iter().map(|(name, to)| (&j.root, name.as_str(), Some(to.as_str()))));
        all.extend(j.undone.iter().map(|(name, _, _)| (&j.root, name.as_str(), Some(""))));
        if let Some((dir, branch, _, new)) = &j.follow {
            // The thread's lock is ours, so nobody works in its checkout.
            all.extend([(dir, branch.as_str(), Some(new.as_str())), (dir, "HEAD", Some("")), (dir, "index", None)]);
        }
        // The disk can be in another computer, with another clock. All the locks are on the same one as the index.
        let now = || {
            let probe = j.index.with_extension("now");
            let at = disk::write(&probe, "").and_then(|()| fs::metadata(&probe)?.modified()).ok();
            disk::remove_file(&probe).ok();
            at
        };
        for (dir, name, says) in all {
            // Somebody can have removed the checkout.
            let Ok(path) = crate::storage::git_text(dir, &["rev-parse", "--path-format=absolute", "--git-path", name]) else { continue };
            let (lock, began) = (PathBuf::from(path + ".lock"), Instant::now());
            while let Ok(held) = fs::read(&lock) {
                let text = String::from_utf8_lossy(&held);
                let text = text.trim_matches(|c: char| c == '\0' || c == '\n');
                // Another Git is at work, and then the next locks can be its own too.
                if !text.is_empty() && says.is_some_and(|says| says != text) { return Ok(()); }
                let age = fs::metadata(&lock).and_then(|m| m.modified()).ok().and_then(|at| now()?.duration_since(at).ok());
                if began.elapsed().max(age.unwrap_or_default()) >= STALE {
                    patient(lock.display(), || disk::remove_file(&lock))?;
                } else {
                    std::thread::sleep(Duration::from_millis(500));
                }
            }
        }
        Ok(())
    }

    /// The owner does not want to wait for the repair. No file moves, but a change that is done gets its index:
    /// with the old one the next commit would take the change away again.
    fn let_go(&self, tell: Tell) -> Result<()> {
        if let Some(gone) = self.missing() {
            // Git's lock is there as well, so the change is not over. It waits until the folder is back.
            let all = self.j.moves.iter().map(|m| m.path.clone()).collect();
            return tell(&put_off(gone), Some(self.half(all, Some(self.folder.clone()))), &|| self.journal_goes(|journal| disk::rename(journal, self.folder.join(LATER))));
        }
        if self.is_over()? { return Ok(()); }
        self.drop_git_locks()?;
        let old = self.j.room.join("old");
        if !self.branch_now()?.1 { return self.leave(aside::LEFT, &left_as_it_was(&old), self.moved(), tell); }
        self.bring_index().map_err(|why| self.untidied(&why))?;
        let note = if self.j.keep { aside::DISCARDED } else { aside::KEPT };
        self.leave(note, &format!("Ändringen är gjord. Det enda som blev kvar är att städa efter den. Det som var flyttat undan finns i {}", old.display()), Vec::new(), tell)
    }

    /// Why a change that is done is not tidied up yet. The cause by itself can say that nothing has changed.
    fn untidied(&self, why: &anyhow::Error) -> anyhow::Error {
        eprintln!("A finished change is not tidied up yet: {why:#}");
        let lock = self.index_lock();
        if lock.is_file() && !self.is_locked() {
            return anyhow!("Ändringen är gjord, men Anton kunde inte städa klart efter den. Stäng program som använder mappen och försök igen. Om det inte hjälper och {} finns kvar, ta bort den.", lock.display());
        }
        let why = why.downcast_ref::<InUse>().map_or_else(|| format!("{why:#}"), |used| used.0.clone());
        anyhow!("Ändringen är gjord, men Anton kunde inte städa klart efter den. Stäng program som använder mappen och försök igen: {why}")
    }

    /// Leaves everything as it is now, for the owner to decide. `note` goes beside what was moved aside, and
    /// `half` are the files that may not fit together with the others.
    fn leave(&self, note: &str, said: &str, half: Vec<String>, tell: Tell) -> Result<()> {
        aside::explain(&self.j.room, &self.j, note);
        self.unlock()?;
        self.on_disk("tidy")?;
        // A discard that is done can still be undone.
        let end = if note == aside::DISCARDED { "done.json" } else { "left.json" };
        let half = (!half.is_empty()).then(|| self.half(half, None));
        tell(said, half, &|| self.journal_goes(|journal| disk::rename(journal, self.folder.join(end))))?;
        // If it stays there, the next start tells the owner once more.
        self.unlist().ok();
        Ok(())
    }

    /// Somebody has used Git here since. What they have staged or committed is theirs, but where the
    /// index still has a file as it was before, the next commit would take the change away again.
    fn follow_index(&self) -> Result<()> {
        let git = self.git()?.with_index_in(&self.folder)?;
        // What the thread had staged is saved as the second parent of what was discarded.
        let was = self.j.saved.as_ref().map_or(self.j.old.clone(), |(_, all)| format!("{all}^2"));
        let will = self.j.undone.as_ref().map_or(self.j.new.clone(), |(_, all, _)| format!("{all}^2"));
        let mut theirs = git.staged(&was)?;
        theirs.extend(git.steps(&self.j.new, "HEAD")?.into_iter().map(|s| s.path));
        let ours: String = git.steps(&was, &will)?.iter().filter(|s| !theirs.contains(&s.path))
            .map(|s| format!("{} {}\t{}\0", s.new_mode, s.new_oid, s.path)).collect();
        if !ours.is_empty() {
            git.unfiltered().run(&["update-index", "-z", "--replace", "--index-info"], ours.as_bytes())?;
            // It only saves Git some work later, and the owner's filters can hang.
            git.refresh().ok();
        }
        Ok(())
    }

    /// Gives the folder the index that belongs to the branch. Safe to repeat.
    fn bring_index(&self) -> Result<()> {
        // Somebody can have removed the lock. What they stage right now would be written over.
        if !self.is_locked() { self.lock()?; }
        let now = fs::read(&self.j.index)?;
        let ready = self.folder.join("index");
        // It is gone when only the project knew of the merge.
        if crate::archive::sha256_hex(&now) != self.j.index_was || !exists(&ready) { self.follow_index()?; }
        if let Some(new) = fs::read(&ready).ok().filter(|new| *new != now) {
            let part = self.j.index.with_extension("anton");
            disk::write(&part, new)?;
            patient(part.display(), || disk::flush("index", &part))?;
            step();
            patient(self.j.index.display(), || disk::rename(&part, &self.j.index))?;
            step();
        }
        self.unlock()
    }

    /// What is left when the branch has moved. Safe to repeat. Returns what the owner should know.
    fn finish(&mut self, tell: Tell) -> Result<Option<String>> {
        self.reachable()?;
        self.bring_index()?;
        step();
        if let Some((dir, branch, old, new)) = &self.j.follow {
            // Somebody can have removed the checkout, and its branch too. A new one is made from the branch.
            let here = exists(dir);
            let git = if here { Git::within(Some(LIMIT), dir, false)? } else { self.git()? };
            let tip = || git.text(&["for-each-ref", "--format=%(objectname)", branch]);
            if tip()? == *old { git.move_ref(branch, new, old)?; }
            step();
            if here && tip()? == *new {
                git.unfiltered().run(&["read-tree", "--reset", new], b"")?;
                // It only saves Git some work later, and the owner's filters can hang. Then it leaves its lock.
                if git.refresh().is_err() { disk::remove_file(git.places()?.index.with_extension("lock")).ok(); }
            }
        }
        if let Some((name, to, _)) = &self.j.undone {
            let git = self.git()?;
            if git.ok(&["rev-parse", "--verify", "--quiet", name]) { git.run(&["update-ref", "-d", name, to], b"")?; }
        }
        step();
        if self.j.keep {
            aside::explain(&self.j.room, &self.j, aside::DISCARDED);
            self.on_disk("tidy")?;
            disk::remove_file(self.folder.join("index")).ok();
            disk::remove_dir_all(self.j.room.join("new")).ok();
            disk::remove_file(self.j.room.join("new.index")).ok();
            self.journal_goes(|journal| disk::rename(journal, self.folder.join("done.json")))?;
            return Ok(None);
        }
        let theirs = self.drop_copies()?;
        // On some disks a removed file is only gone when nobody has it open.
        self.held.clear();
        if let Some((_, _, folder)) = &self.j.undone {
            if !exists(&folder.join("old")) || remove_empty(&folder.join("old")) { disk::remove_dir_all(folder).ok(); }
        }
        if theirs.is_empty() { return self.clear().map(|()| None); }
        let said = format!("Ett annat program använde {} medan det pågick. Versionen som programmet hade öppen finns i {}", names(&theirs), self.j.room.join("old").display());
        tell(&said, None, &|| self.clear())?;
        Ok(Some(said))
    }

    /// Removes what was moved aside when Git can give back exactly the same bytes. The rest stays. Returns
    /// the files that somebody has written to since, or still can.
    fn drop_copies(&self) -> Result<Vec<String>> {
        let git = self.git()?;
        let (mut aside, mut held, mut theirs) = (Vec::new(), Vec::new(), Vec::new());
        for (m, keep) in self.j.moves.iter().filter_map(|m| Some((m, m.keep.as_ref()?))) {
            if keep.sha.is_empty() || m.oid.is_empty() || !exists(&keep.file) { continue; }
            // After an interruption nobody has held them.
            match try_hold(&m.path, &keep.file)? {
                Some(hold) if hash_file(&keep.file)? == keep.sha => { aside.push((m, keep)); held.push(hold); }
                _ => theirs.push(m.path.clone()),
            }
        }
        if aside.is_empty() { return Ok(theirs); }
        let list: String = aside.iter().map(|(_, k)| format!("{}\n", k.file.display())).collect();
        let raw = String::from_utf8(git.run(&["hash-object", "--no-filters", "--stdin-paths"], list.as_bytes())?)?;
        let mut other = Vec::new();
        for ((m, keep), oid) in aside.into_iter().zip(raw.lines()) {
            if oid == m.oid { disk::remove_file(&keep.file).ok(); } else { other.push((m, keep)); }
        }
        if other.is_empty() { return Ok(theirs); }
        let paths: Vec<&str> = other.iter().map(|(m, _)| m.path.as_str()).collect();
        let written = write_files(&git, &self.j.from, &paths, &self.j.room.join("was"))?;
        for (m, keep) in other {
            if written.get(&m.path).is_some_and(|w| w.sha == keep.sha) { disk::remove_file(&keep.file).ok(); }
        }
        Ok(theirs)
    }

    /// Removes our own folders. `old` only goes when it is empty.
    fn clear(&self) -> Result<()> {
        for ours in ["new", "was"] {
            disk::remove_dir_all(self.j.room.join(ours)).ok();
            for index in ["index", "index.lock"] { disk::remove_file(self.j.room.join(ours).with_extension(index)).ok(); }
        }
        disk::remove_file(self.beside_index("lock")).ok();
        let old = self.j.room.join("old");
        if exists(&old) && !remove_empty(&old) {
            aside::explain(&self.j.room, &self.j, aside::KEPT);
        } else {
            // From a try before this one.
            disk::remove_file(self.j.room.join(aside::NOTE)).ok();
        }
        // A folder with something in it is never removed this way.
        if self.j.room != self.folder { disk::remove_dir(&self.j.room).ok(); }
        // Before the journal, or a merge that is over could be found there and repaired.
        self.unlist()?;
        // Without the journal and the new index nothing of this could be repaired.
        self.on_disk("tidy")?;
        self.forget()
    }

    /// Removes the journal and what is beside it.
    fn forget(&self) -> Result<()> {
        for ours in ["index", "index.lock", "inside.json", "inside.part", "journal.part"] { disk::remove_file(self.folder.join(ours)).ok(); }
        self.journal_goes(|journal| disk::remove_file(journal))?;
        disk::remove_dir(&self.folder).ok();
        Ok(())
    }
}

/// The thread's checkout lies there too, and a project can have a journal.json of its own.
fn changes(group: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(group).into_iter().flatten().flatten().filter(|e| e.file_name().to_string_lossy().starts_with(".change-")).map(|e| e.path())
}

fn with(group: &Path, name: &str) -> Vec<PathBuf> {
    changes(group).filter(|f| f.join(name).is_file()).collect()
}

fn unfinished(group: &Path) -> Vec<PathBuf> {
    with(group, "journal.json")
}

pub(super) fn is_unfinished(group: &Path) -> bool {
    !unfinished(group).is_empty()
}

/// Whether a change waits for a folder that was away.
pub(super) fn is_put_off(group: &Path) -> bool {
    !with(group, LATER).is_empty()
}

/// Some Anton will repair the change that lies here, now or later.
fn is_held(folder: &Path) -> bool {
    ["journal.json", LATER].iter().any(|name| exists(&folder.join(name)))
}

/// Not while somebody has the file open. That says nothing about what is in it.
fn is_unreadable(folder: &Path) -> bool {
    fs::read(folder.join("journal.json")).is_ok_and(|all| serde_json::from_slice::<Journal>(&all).is_err())
}

/// The folders that were being changed.
pub(super) fn half_changed(group: &Path) -> Vec<String> {
    let mut all: Vec<String> = unfinished(group).iter()
        .map(|f| Swap::read(f).map_or_else(|_| f.clone(), |swap| swap.j.root).display().to_string()).collect();
    all.dedup();
    all
}

/// Where the changes are, or None when a journal cannot be read. With `later` also those that were put off.
pub(super) fn places(group: &Path, later: bool) -> Vec<Option<PathBuf>> {
    let names: &[&str] = if later { &["journal.json", LATER] } else { &["journal.json"] };
    names.iter().flat_map(|name| {
        with(group, name).into_iter().map(move |folder| Swap::read_as(&folder, name).ok().map(|swap| swap.j.root))
    }).collect()
}

/// Takes up the changes that were put off, if their folder is back. Returns what the owner was told about
/// them. A disk that is away can take long to say so.
pub(super) fn take_up(group: &Path, project: Option<&Path>) -> Vec<String> {
    let mut said = Vec::new();
    for folder in with(group, LATER) {
        let swap = Swap::read_as(&folder, LATER);
        // One that cannot be read does not tell what it needs.
        let is_away = swap.as_ref().map_or_else(|_| project.is_some_and(|project| !project.is_dir()), |swap| swap.missing().is_some());
        if is_away || patient(folder.display(), || disk::rename(folder.join(LATER), folder.join("journal.json"))).is_err() { continue; }
        said.extend(swap.iter().flat_map(|swap| [&swap.j.root, &swap.j.index]).map(|gone| put_off(gone)));
        said.extend(project.map(put_off));
    }
    said
}

/// Lets go of all changes as they are now.
pub(super) fn leave_all(group: &Path, project: Option<&Path>, tell: Tell) -> Result<()> {
    if let Some((project, worktrees)) = project.zip(group.parent()).filter(|_| unfinished(group).iter().any(|folder| is_unreadable(folder))) {
        // The project has a copy of the journal of a merge.
        adopt(project, worktrees);
    }
    unfinished(group).into_iter().try_for_each(|folder| match Swap::read(&folder) {
        Ok(swap) => swap.let_go(tell),
        Err(_) => let_go_unread(&folder, project, tell),
    })
}

/// The journal does not say where the change was. What Anton made for it in Git's folder has its name.
fn let_go_unread(folder: &Path, project: Option<&Path>, tell: Tell) -> Result<()> {
    let ends = |said: &str, half: Option<Half>, name: &str| tell(said, half, &|| patient(folder.display(), || disk::rename(folder.join("journal.json"), folder.join(name))));
    let half = |root: &Path, old: &Path, waits: Option<PathBuf>| Half {
        root: root.to_owned(), files: Vec::new(), count: 0, old: old.to_owned(), waits, at: now_ms(), told: HashSet::new(),
    };
    if let Some(gone) = project.filter(|project| !project.is_dir()) {
        return ends(&put_off(gone), Some(half(gone, folder, Some(folder.to_owned()))), LATER);
    }
    let (Some(group), Some(change)) = (folder.parent(), folder.file_name()) else { return Ok(()) };
    let id = group.file_name().unwrap_or_default();
    let room = format!("{}{}", id.to_string_lossy(), change.to_string_lossy().replacen(".change", "", 1));
    let checkouts = fs::read_dir(group)?.flatten().map(|e| e.path()).filter(|dir| dir.join(".git").exists());
    let (mut old, mut root) = (folder.join("old"), project.map(Path::to_owned));
    for dir in project.map(Path::to_owned).into_iter().chain(checkouts) {
        let Ok(index) = Git::within(Some(LIMIT), &dir, false).and_then(|git| Ok(git.places()?.index)) else { continue };
        let lock = index.with_extension("lock");
        let is_ours = fs::read_to_string(&lock).is_ok_and(|text| text.strip_prefix("anton ").is_some_and(|of| Path::new(of.trim_end()).ends_with(Path::new(id).join(change))));
        if is_ours { patient(lock.display(), || disk::remove_file(&lock))?; }
        let there = index.with_file_name(&room).join("old");
        let was_here = is_folder(&there);
        if was_here { old = there; }
        if is_ours || was_here { root = Some(dir); }
    }
    let old = if is_folder(&old) { old.as_path() } else { folder };
    ends(&left_as_it_was(old), root.map(|root| half(&root, old, None)), "left.json")
}

/// Takes over the merges on a project's own list when the data of the Anton that made them is gone.
/// Returns their threads.
pub(super) fn adopt(project: &Path, worktrees: &Path) -> Vec<String> {
    let Ok(said) = crate::storage::git_text(project, &["rev-parse", "--path-format=absolute", "--git-dir", "--show-toplevel"]) else { return Vec::new() };
    let Some((meta, root)) = said.split_once('\n').map(|(meta, root)| (Path::new(meta.trim_end()), Path::new(root))) else { return Vec::new() };
    fs::read_dir(meta.join(LIST)).into_iter().flatten().flatten().filter_map(|entry| {
        let name = entry.file_name().into_string().ok()?;
        let (id, stamp) = name.rsplit_once('-').filter(|(id, stamp)| is_thread(id) && stamp.parse::<i64>().is_ok())?;
        let (was, j): (PathBuf, Journal) = serde_json::from_slice(&fs::read(entry.path().join("of.json")).ok()?).ok()?;
        let (room, folder) = (meta.join(&name), worktrees.join(id).join(format!(".change-{stamp}")));
        // Another Anton has it, even if that one is not running now. Without the room it is over.
        let is_taken = |f: &Path| is_held(f) && !(f == folder && is_unreadable(f));
        if is_taken(&was) || is_taken(&folder) || !is_folder(&room) { return None; }
        let mut swap = Swap { j: j.found_in(root, &room, &meta.join("index"), &folder)?, folder, git: None, held: Vec::new(), moving: false };
        // Until it has its journal, the next start finds it on the list again.
        let taken = disk::create_dir_all(&swap.folder).map_err(Into::into).and_then(|()| swap.enlist()).and_then(|()| swap.save());
        taken.inspect_err(|why| eprintln!("Could not take over the merge in {}: {why:#}", room.display())).ok()?;
        Some(id.to_owned())
    }).collect()
}

/// Finishes or reverses changes that were interrupted. Returns what the owner should know.
pub(super) fn settle(group: &Path, tell: Tell) -> Result<Vec<String>> {
    let mut said = Vec::new();
    // Cut off before it had a journal, or when only the empty folder was left.
    for folder in changes(group).filter(|f| !exists(&f.join("journal.json"))) {
        disk::remove_file(folder.join("journal.part")).ok();
        disk::remove_dir(&folder).ok();
    }
    for folder in unfinished(group) {
        let mut is_done = false;
        let result = (|| -> Result<()> {
            let mut swap = Swap::read(&folder)?;
            // Without the project Git finds no branch either, and that must not look like the owner's doing.
            swap.reachable()?;
            if swap.is_over()? { return Ok(()); }
            swap.drop_git_locks()?;
            let now;
            (now, is_done) = swap.branch_now()?;
            if is_done {
                let finished = swap.finish(tell);
                said.extend(finished.map_err(|why| swap.untidied(&why))?);
                return Ok(());
            }
            // Older versions must never go on top of what somebody has done there since.
            let moved = swap.moved();
            if !moved.is_empty() && !swap.is_where_it_was(&now)? {
                let why = format!("En ändring av {} blev avbruten, och sedan har någon arbetat i mappen. Därför har Anton inte rört något. Det som var flyttat undan finns i {}", names(&moved), swap.j.room.join("old").display());
                swap.leave(aside::LEFT, &why, moved, tell)?;
                said.push(why);
                return Ok(());
            }
            let left = swap.reverse(tell)?;
            if !left.is_empty() { said.push(swap.left_alone(&left)); }
            Ok(())
        })();
        result.map_err(|why| if is_done { why } else { stuck(why) })?;
    }
    Ok(said)
}
