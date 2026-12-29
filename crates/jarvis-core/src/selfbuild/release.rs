//! A finished release: where it is kept, how it is installed, and the way back.
use super::{changes::{self, Change, Pair, State, STALE}, source, stamped_commit, update_script_for, Safety, PROGRAMS};
use crate::{archive::sha256_hex, assistant, model::{now_ms, USER}, profile_backup::rescue, store::Store};
use anyhow::{ensure, Context, Result};
use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};

/// Embedded in the desktop program. Only a program with these can be asked to do it.
pub const ABILITIES: &str = "anton-can:check-profile,confirm-start";
/// Seconds a new version has to show its first view.
const START: u32 = 120;
const KEEP: usize = 3;
const BEHIND: &str = "Uppdateringen saknar kod från versionen du kör, eller så går det inte att kontrollera. Den installeras inte.";
const UNFINISHED: &str = "En tidigare uppdatering är inte avslutad. Stäng Anton och öppna honom igen.";

fn able(program: &Path, name: &str) -> bool {
    let Ok(bytes) = std::fs::read(program) else { return false };
    let (mark, name) = (b"anton-can:", name.as_bytes());
    bytes.windows(mark.len()).enumerate().filter(|(_, w)| w == mark)
        .any(|(at, _)| bytes[at..].iter().take(80).copied().collect::<Vec<_>>().windows(name.len()).any(|w| w == name))
}

pub(super) fn can_check(program: &Path) -> bool {
    able(program, "check-profile")
}

pub(super) fn folder(data: &Path, c: &Change, kind: &str) -> PathBuf {
    data.join("self").join(format!("{kind}-{}-{}", c.id, c.run))
}

fn digest(file: &Path) -> Result<String> {
    let bytes = std::fs::read(file).with_context(|| format!("Missing {}", file.display()))?;
    ensure!(!bytes.is_empty(), "Empty {}", file.display());
    Ok(sha256_hex(&bytes))
}

/// A power cut must not take a copy that a restore depends on.
fn flush(file: &Path) -> Result<()> {
    Ok(std::fs::File::options().write(true).open(file)?.sync_all()?)
}

/// The digest of an installed program, read again only when the file has changed. For the views.
fn seen_digest(file: &Path) -> Option<String> {
    static SEEN: std::sync::Mutex<Vec<(PathBuf, u64, std::time::SystemTime, String)>> = std::sync::Mutex::new(Vec::new());
    let m = std::fs::metadata(file).ok()?;
    let (size, at) = (m.len(), m.modified().ok()?);
    let mut seen = SEEN.lock().ok()?;
    if let Some(known) = seen.iter().find(|x| x.0 == file && x.1 == size && x.2 == at) { return Some(known.3.clone()); }
    let hash = digest(file).ok()?;
    seen.retain(|x| x.0 != file);
    seen.push((file.into(), size, at, hash.clone()));
    Some(hash)
}

/// Whether the installed programs are exactly this pair.
fn installed(install: &Path, pair: Option<&Pair>) -> bool {
    pair.is_some_and(|p| intact(&Pair { folder: install.into(), ..p.clone() }).is_ok())
}

/// Copy both programs away from the build folder, where a later build could replace them.
fn copy_pair(from: &Path, to: &Path, commit: String) -> Result<Pair> {
    let _ = std::fs::remove_dir_all(to);
    std::fs::create_dir_all(to)?;
    let mut files = Vec::new();
    for name in PROGRAMS {
        std::fs::copy(from.join(name), to.join(name)).with_context(|| format!("Missing {name}"))?;
        let hash = digest(&to.join(name))?;
        ensure!(hash == digest(&from.join(name))?, "{name} changed while it was copied");
        flush(&to.join(name))?;
        files.push((name.to_string(), hash));
    }
    Ok(Pair { folder: to.into(), commit, files })
}

pub(super) fn stage(built: &Path, to: &Path, commit: &str) -> Result<Pair> {
    let stamp = stamped_commit(&built.join(PROGRAMS[0]));
    ensure!(stamp.as_deref() == Some(commit), "The program was not built from the reviewed revision");
    copy_pair(built, to, commit.into())
}

pub(super) fn intact(pair: &Pair) -> Result<()> {
    ensure!(pair.files.len() == PROGRAMS.len(), "Incomplete release");
    for (name, hash) in &pair.files {
        ensure!(&digest(&pair.folder.join(name))? == hash, "{name} changed after it was approved");
    }
    Ok(())
}

type Counts = Vec<(&'static str, i64)>;

fn counts(db: &Connection) -> Result<Counts> {
    ["teams", "members", "tasks", "task_comments", "messages", "memories", "accounts"].iter()
        .map(|t| Ok((*t, db.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))?))).collect()
}

fn read_only(db: &Path) -> Result<Connection> {
    Ok(Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)?)
}

fn sound(db: &Connection) -> Result<()> {
    let text: String = db.query_row("PRAGMA integrity_check(1)", [], |r| r.get(0))?;
    if text != "ok" { return Err(rescue::found_damage(format!("The database is damaged: {text}"))); }
    Ok(())
}

/// A complete copy, including rows that still wait in the journal.
pub(super) fn copy_profile(s: &Store, to: &Path) -> Result<Counts> {
    s.conn().backup("main", to, rusqlite::backup::NO_PROGRESS)?;
    flush(to)?;
    let db = read_only(to)?;
    sound(&db)?;
    counts(&db)
}

pub(super) fn kept(db: &Path, before: &Counts) -> Result<()> {
    let db = read_only(db)?;
    sound(&db)?;
    let after = counts(&db)?;
    ensure!(&after == before, "Data changed in the upgrade: {before:?} became {after:?}");
    Ok(())
}

/// `--check-profile <folder>`: open a disposable copy with this version. Starts no agents.
pub fn check_argument(mut args: impl Iterator<Item = std::ffi::OsString>) -> Option<i32> {
    // Keeps the mark in the program.
    std::hint::black_box(ABILITIES);
    (args.nth(1)? == "--check-profile").then(|| {
        let mut check = || -> Result<()> {
            let db = PathBuf::from(args.next().context("Missing folder")?).join("jarvis.db");
            ensure!(db.is_file(), "Missing database");
            for _ in 0..2 {
                let store = Store::open(&db)?;
                store.teams()?;
                changes::all(&store)?;
                sound(store.conn())?;
            }
            Ok(())
        };
        match check() { Ok(()) => 0, Err(e) => { eprintln!("{e:#}"); 1 } }
    })
}

fn schema(s: &Store) -> Result<i64> {
    Ok(s.conn().query_row("PRAGMA user_version", [], |r| r.get(0))?)
}

/// The update waiting for the owner, if its files are still the reviewed ones.
pub fn waiting(s: &Store) -> Result<Option<Change>> {
    Ok(changes::current(s)?.filter(|c| c.state == State::Ready && c.note.is_none()))
}

/// Why a revision cannot replace the running version, as a short code. It must contain it.
pub(super) fn behind(s: &Store, commit: &str) -> Option<String> {
    let Some(running) = crate::status::running_release_commit(s) else { return Some("running_unknown".into()) };
    match source::ready(s) {
        Ok((main, _)) => (!source::contains(&main, commit, &running)).then(|| "line_behind".into()),
        Err(e) => Some(e.to_string()),
    }
}

/// The newest installed update, while it is what runs. Only that one can be undone, so versions
/// unwind in order and one that the owner has installed himself is never replaced.
pub fn undoable(s: &Store, install: &Path) -> Result<Option<Change>> {
    let mut list: Vec<_> = changes::all(s)?.into_iter().filter(|c| c.state == State::Installed).collect();
    list.sort_by_key(|c| std::cmp::Reverse(c.installed_at));
    Ok(list.into_iter().next().filter(|c| c.release.as_ref()
        .is_some_and(|p| !p.files.is_empty() && p.files.iter().all(|(name, hash)| seen_digest(&install.join(name)).as_ref() == Some(hash))))
        .filter(|c| c.previous.as_ref().is_some_and(|p| PROGRAMS.iter().all(|n| p.folder.join(n).is_file()))))
}

/// True if going back also has to bring back the data from before the update.
pub fn undo_replaces_data(s: &Store, c: &Change) -> Result<bool> {
    Ok(schema(s)? > c.schema)
}

pub struct Swap {
    pub id: i64,
    pub release: PathBuf,
    pub commit: Option<String>,
    safety: Safety,
}

/// Saves the running programs and data. Call it after the agents have stopped.
pub fn prepare_install(s: &Store, data: &Path, install: &Path, id: i64) -> Result<Swap> {
    let mut c = changes::get(s, id)?;
    ensure!(c.state == State::Ready && changes::approved(s, &c)?, "{STALE}");
    ensure!(behind(s, &c.commit).is_none(), "{BEHIND}");
    let pair = c.release.clone().context("Missing release")?;
    intact(&pair)?;
    let previous = copy_pair(install, &folder(data, &c, "previous"), stamped_commit(&install.join(PROGRAMS[0])).unwrap_or_default())?;
    let backup = folder(data, &c, "previous").join("jarvis.db");
    (c.previous, c.backup, c.schema, c.state) = (Some(previous), Some(backup.clone()), schema(s)?, State::Installing);
    (c.swap, c.kept) = (uuid::Uuid::new_v4().simple().to_string(), None);
    changes::save(s, &mut c)?;
    // After the state, so that a restored copy knows an update was tried and does not repeat it.
    if let Err(e) = copy_profile(s, &backup) {
        c.state = State::Ready;
        changes::save(s, &mut c)?;
        return Err(e.context("Could not back up the data"));
    }
    Ok(Swap { id, commit: Some(pair.commit), safety: safety(s, &c.swap, &pair.folder, backup, None), release: pair.folder })
}

fn safety(s: &Store, stamp: &str, release: &Path, backup: PathBuf, first: Option<PathBuf>) -> Safety {
    let wait = if able(&release.join(PROGRAMS[0]), "confirm-start") { START } else { 0 };
    Safety { database: s.path().to_owned(), backup, first, wait, stamp: stamp.into(), ..Default::default() }
}

pub fn prepare_undo(s: &Store, data: &Path, install: &Path, id: i64) -> Result<Swap> {
    let mut c = undoable(s, install)?.filter(|c| c.id == id && installed(install, c.release.as_ref())).context(STALE)?;
    // Work in progress is built on the version that would go away.
    ensure!(changes::current(s)?.is_none_or(|c| c.state == State::Approved), "Avsluta eller stoppa den pågående ändringen först.");
    let pair = c.previous.clone().context("Missing programs")?;
    intact(&pair)?;
    let backup = folder(data, &c, "undo").join("jarvis.db");
    std::fs::create_dir_all(backup.parent().context("Missing folder")?)?;
    let _ = std::fs::remove_file(&backup);
    // The older program cannot read newer data. Then it gets the data it had.
    let first = undo_replaces_data(s, &c)?.then(|| c.backup.clone()).flatten();
    c.state = State::Undoing;
    (c.swap, c.kept) = (uuid::Uuid::new_v4().simple().to_string(), None);
    changes::save(s, &mut c)?;
    if let Err(e) = copy_profile(s, &backup) {
        c.state = State::Installed;
        changes::save(s, &mut c)?;
        return Err(e.context("Could not back up the data"));
    }
    if let Some(first) = &first {
        // That copy was made before the update was recorded. Tell it what is happening.
        let old = Connection::open(first)?;
        old.execute("UPDATE self_changes SET state='undoing',data=?2 WHERE id=?1", rusqlite::params![id, serde_json::to_string(&c)?])?;
        drop(old);
        flush(first)?;
    }
    Ok(Swap { id, commit: Some(pair.commit.clone()).filter(|c| !c.is_empty()), safety: safety(s, &c.swap, &pair.folder, backup, first), release: pair.folder })
}

/// The swap never started. The running version simply continues.
pub fn cancel(s: &Store, swap: &Swap) -> Result<()> {
    let mut c = changes::get(s, swap.id)?;
    c.state = if c.state == State::Undoing { State::Installed } else { State::Ready };
    changes::save(s, &mut c)
}

/// Hands over to the hidden swap script. `notice` is what the owner reads if the way back is
/// blocked and Anton cannot start. After a power cut the script goes on at the next sign-in.
pub fn start(swap: &Swap, install: &Path, notice: &str) -> Result<()> {
    ensure!(!super::journal(&swap.safety.database).exists(), "{UNFINISHED}");
    let safety = Safety { sign_in: "startup".into(), notice: notice.into(), ..swap.safety.clone() };
    super::start_script(&swap.release, install, update_script_for(std::process::id(), &swap.release, install, &safety))?;
    // Close only once the script holds its record. An Anton that is opened after that sees it and
    // closes again, instead of working on files that are being replaced.
    for _ in 0..100 {
        if super::journal(&swap.safety.database).exists() { break; }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Ok(())
}

/// What an earlier swap left for this start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    Normal,
    /// The swap script waits for this version to show that it works.
    Watched,
    /// The script was cut off. Programs and data may be half changed.
    Interrupted,
}

pub fn started(db: &Path, install: &Path) -> Start {
    // The script holds its record open until it is done.
    match std::fs::File::options().read(true).write(true).open(super::journal(db)) {
        Ok(_) => Start::Interrupted,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound =>
            if install.join("jarvis.exe.verifying").is_file() { Start::Watched } else { Start::Normal },
        Err(_) => Start::Watched,
    }
}

/// Ends what was cut off. True means that the script has taken over and starts Anton again, so
/// this one must close. False means that no script can finish it: the record belongs to a folder
/// that was moved, or its script is gone. If the data is damaged, the record stays until the owner
/// has something to go on with, see `go_on`. An error means that the way back is blocked. The next
/// sign-in does the same without this version.
pub fn recover(db: &Path, install: &Path) -> Result<bool> {
    let script = install.join("jarvis-update.ps1");
    if !can_finish(db, install) {
        if db.exists() {
            match read_only(db).and_then(|data| sound(&data)) {
                Err(e) if rescue::is_damage(&e) => return Ok(false),
                checked => checked?,
            }
        }
        if db.exists() || spare(db).is_none() { forget(db, install)?; }
        return Ok(false);
    }
    super::run_script(&script, &["recover", &std::process::id().to_string()])?;
    for _ in 0..100 {
        std::thread::sleep(std::time::Duration::from_millis(200));
        if started(db, install) != Start::Interrupted { return Ok(true); }
    }
    anyhow::bail!("The update script does not answer")
}

/// Nothing is left to finish, so Anton starts as usual.
fn forget(db: &Path, install: &Path) -> Result<()> {
    std::fs::remove_file(super::journal(db))?;
    for end in ["verifying", "healthy", "expired"] { let _ = std::fs::remove_file(install.join(format!("jarvis.exe.{end}"))); }
    Ok(())
}

/// Whether the script is there and the record is for this folder and this profile.
fn can_finish(db: &Path, install: &Path) -> bool {
    install.join("jarvis-update.ps1").is_file() && belongs(db, install)
}

/// Anton goes on with the data that is there. A record that no script can finish would keep his
/// agents waiting for ever.
pub fn go_on(db: &Path, install: &Path) -> Result<()> {
    if started(db, install) == Start::Interrupted && !can_finish(db, install) { forget(db, install)?; }
    Ok(())
}

/// Whether the record was written for this folder and this profile.
fn belongs(db: &Path, install: &Path) -> bool {
    let text = std::fs::read(super::journal(db)).unwrap_or_default();
    let text = String::from_utf8_lossy(&text);
    let same = |name: &str, here: &Path| text.lines().find_map(|l| l.strip_prefix(name)).is_some_and(|there| {
        let there = Path::new(there);
        there.canonicalize().ok().zip(here.canonicalize().ok()).is_some_and(|(a, b)| a == b)
            || there.to_string_lossy().to_lowercase() == here.to_string_lossy().to_lowercase()
    });
    same("root ", install) && same("database ", db)
}

/// The newest copy of the data that an update has left.
fn spare(db: &Path) -> Option<PathBuf> {
    let files = |dir: PathBuf| std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
    let newest = |list: Vec<PathBuf>| list.into_iter().max_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
    let start = db.file_name()?.to_string_lossy().into_owned() + ".";
    let named = |of: &dyn Fn(&str) -> bool| newest(files(db.parent()?.into())
        .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().strip_prefix(&start).is_some_and(of))).collect());
    named(&|n| n.starts_with("replaced-") && !n.ends_with("-wal") && !n.ends_with("-shm"))
        .or_else(|| super::journal(db).exists().then(|| named(&|n| n.ends_with(".new"))
            .or_else(|| newest(files(db.with_file_name("self")).map(|p| p.join("jarvis.db")).filter(|p| p.is_file()).collect()))).flatten())
}

/// The data that a cut off update has put aside, when the profile itself is missing. A new and
/// empty profile must not take its place.
pub fn lost(db: &Path) -> Option<PathBuf> {
    if db.exists() { return None; }
    spare(db).or_else(|| Some(super::journal(db)).filter(|j| j.exists()))
}

/// The owner said yes to the copy. A record that no script can finish would keep Anton waiting.
pub fn adopt(db: &Path, copy: &Path, install: Option<&Path>) -> Result<()> {
    // Asked before the file is back: a path that is written in another way matches only when it exists.
    let stuck = install.filter(|dir| started(db, dir) == Start::Interrupted && !can_finish(db, dir));
    put_back(db, copy)?;
    match stuck { Some(dir) => forget(db, dir), None => Ok(()) }
}

/// The owner chose to go on with that copy. The copy itself stays.
pub fn put_back(db: &Path, copy: &Path) -> Result<()> {
    ensure!(!db.exists(), "{STALE}");
    let part = |file: &Path, end: &str| { let mut name = file.as_os_str().to_owned(); name.push(end); PathBuf::from(name) };
    // Rows that wait in its journal belong to it. The database goes last, so this can be repeated.
    let _ = std::fs::remove_file(part(db, "-shm"));
    // If the move was cut off, the rows of a copy that was put aside still lie in the old place.
    let aside = copy.file_name().is_some_and(|n| n.to_string_lossy().contains(".replaced-"));
    if !aside { let _ = std::fs::remove_file(part(db, "-wal")); }
    if part(copy, "-wal").is_file() {
        std::fs::copy(part(copy, "-wal"), part(db, "-wal"))?;
        flush(&part(db, "-wal"))?;
    }
    let fresh = part(db, ".copy");
    std::fs::copy(copy, &fresh)?;
    flush(&fresh)?;
    std::fs::rename(&fresh, db)?;
    sound(&read_only(db)?)
}

/// Tell the hidden swap script that this version works. False means that it has already given
/// up on this version and is going back, so nothing may be concluded or started.
pub fn confirm_start(db: &Path, install: &Path) -> bool {
    let file = |end: &str| install.join(format!("jarvis.exe.{end}"));
    // The script takes the same file when the time is up. Only one of them can.
    match std::fs::rename(file("verifying"), file("healthy")) {
        Ok(()) => true,
        Err(_) => file("healthy").is_file() || started(db, install) == Start::Normal,
    }
}

/// This version works. Compare it with what was being installed and tell the owner what happened.
pub fn settle(s: &Store, running: &str, install: &Path) -> Result<Option<Change>> {
    let Some(mut c) = changes::all(s)?.into_iter().find(|c| matches!(c.state, State::Installing | State::Undoing)) else { return Ok(None) };
    let undoing = c.state == State::Undoing;
    let (wanted, before) = if undoing { (&c.previous, &c.release) } else { (&c.release, &c.previous) };
    let arrived = installed(install, wanted.as_ref()) && wanted.as_ref().is_some_and(|p| p.commit == running);
    let back = installed(install, before.as_ref());
    let main = source::ready(s).ok().map(|(dir, _)| dir);
    let marker = install.join("jarvis.exe.update-failed");
    let fresh = std::fs::metadata(&marker).and_then(|m| m.modified()).ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).is_some_and(|t| t.as_millis() as i64 >= c.updated_at);
    let failure = if fresh { std::fs::read_to_string(&marker).unwrap_or_default() } else { String::new() };
    let aside = |end: &str| {
        let mut name = s.path().as_os_str().to_owned();
        name.push(format!(".replaced-{}{end}", c.swap));
        Some(PathBuf::from(name)).filter(|p| !c.swap.is_empty() && p.is_file())
    };
    // A program that is neither the old nor the new one was put there by the owner.
    let replaced = PROGRAMS.iter().any(|name| digest(&install.join(name)).is_ok_and(|hash|
        [wanted, before].into_iter().flatten().all(|p| p.files.iter().all(|(n, h)| n != name || *h != hash))));
    c.kept = if arrived { aside("") } else { aside("-failed").or_else(|| aside("").filter(|_| replaced)) };
    let kept = c.kept.as_ref().map(|p| format!(" Den andra datafilen finns kvar här: {}", p.display())).unwrap_or_default();
    let mut text;
    if arrived && undoing {
        if let Some(main) = &main {
            // Only when nothing newer was built on top. The branch keeps the work.
            if source::git(main, &["rev-parse", "HEAD"]).ok().as_deref() == Some(&c.commit) {
                let before = if c.from.is_empty() { c.base.clone() } else { c.from.clone() };
                match source::git(main, &["reset", "--keep", &before]) {
                    Ok(_) => s.set_meta(source::LINE, &before)?,
                    Err(e) => c.note("line", format!("{e:#}")),
                }
            }
        }
        c.state = State::Undone;
        text = format!("Jag har gått tillbaka till versionen före ”{}”.", c.title);
        changes::save(s, &mut c)?;
    } else if arrived {
        if let Some(main) = &main {
            if let Err(e) = source::git(main, &["merge", "--ff-only", &c.commit]) { c.note("line", format!("{e:#}")); }
        }
        c.from = s.get_meta(source::LINE).unwrap_or_default();
        // Exactly this revision. Anything else on the main line is asked about.
        s.set_meta(source::LINE, &c.commit)?;
        c.installed_at = Some(now_ms());
        changes::close(s, &mut c, State::Installed)?;
        for id in std::iter::once(c.id).chain(c.parts.iter().copied()) {
            // This message replaces the one for a finished capability.
            if let Some(task) = changes::get(s, id)?.task {
                s.conn().execute("UPDATE org_capability_requests SET notified='active' WHERE task_id=?1 AND notified IS NULL", [task])?;
            }
        }
        text = format!("Uppdateringen ”{}” är installerad och fungerar. Du kan ångra den i Inställningar.", c.title);
    } else {
        let what = if undoing { "Det gick inte att ångra" } else { "Det gick inte att installera" };
        let (code, why) = if replaced {
            ("replaced", "Du har installerat en annan version under tiden. Den ligger kvar.".to_owned())
        } else if !back {
            ("mixed", "Programfilerna hör inte ihop: den nya versionen är bara delvis på plats. Installera Anton igen.".to_owned())
        } else if failure.is_empty() && c.kept.is_none() {
            ("not_started", "Bytet kom aldrig igång. Du kör samma version som förut och inget har ändrats.".to_owned())
        } else if failure.starts_with("The update was interrupted") {
            ("interrupted", "Det avbröts, till exempel av ett strömavbrott. Jag har lagt tillbaka den förra versionen och dina data från före försöket.".to_owned())
        } else {
            ("rolled_back", "Den nya versionen startade inte som den skulle. Jag har lagt tillbaka den förra versionen och dina data från före försöket.".to_owned())
        };
        text = format!("{what} ”{}”. {why}", c.title);
        c.note(code, &failure);
        if undoing {
            c.state = State::Installed;
            changes::save(s, &mut c)?;
        } else {
            changes::close(s, &mut c, State::Failed)?;
        }
    }
    text.push_str(&kept);
    if s.workspace(assistant::ID)?.is_some() {
        s.post_display_message(assistant::ID, assistant::NAME, USER, &text)?;
    }
    sweep(s)?;
    Ok(Some(c))
}

/// Removes the folders that Anton made for changes that are over. The programs and data of the
/// latest updates stay, and so does everything with another name. Runs once after each change.
pub(crate) fn sweep(s: &Store) -> Result<()> {
    const AT: &str = "self_swept";
    let list = changes::all(s)?;
    let latest = list.iter().map(|c| c.updated_at).max().unwrap_or_default().to_string();
    if s.get_meta(AT).unwrap_or_default() == latest || list.is_empty() { return Ok(()); }
    if let Some(team) = super::find_team(s)? {
        // An agent that is about to stop can still use his folder.
        if s.members(&team.id)?.iter().any(|m| s.runtime(&m.id).status.is_busy()) { return Ok(()); }
    }
    let mut recent: Vec<_> = list.iter().filter(|c| c.state == State::Installed).collect();
    recent.sort_by_key(|c| std::cmp::Reverse(c.installed_at));
    recent.truncate(KEEP);
    // "<kind>-<change>-<run>" of a change that is known and over.
    let over = |name: &str, kinds: &[&str]| {
        let mut parts = name.split('-');
        let (kind, id, run) = (parts.next().unwrap_or_default(), parts.next(), parts.next());
        let (Some(id), Some(run)) = (id.and_then(|n| n.parse::<i64>().ok()), run.and_then(|n| n.parse::<u32>().ok())) else { return false };
        kinds.contains(&kind) && parts.next().is_none() && list.iter().any(|c| c.id == id && run <= c.run
            && !(run == c.run && (c.state.open() || recent.iter().any(|r| r.id == id) && kind != "undo")))
    };
    let folders = |dir: &Path| -> Vec<(String, PathBuf)> {
        std::fs::read_dir(dir).into_iter().flatten().flatten()
            .filter(|e| e.metadata().is_ok_and(|m| m.is_dir() && !crate::storage::is_link_like(&m)))
            .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path())).collect()
    };
    let working = changes::current(s)?.is_some_and(|c| c.state != State::Approved);
    for (name, path) in folders(&s.path().with_file_name("self")) {
        if over(&name, &["release", "previous", "undo"]) || !working && name.starts_with("upgrade-") {
            let _ = std::fs::remove_dir_all(path);
        }
    }
    if let Ok((main, _)) = source::ready(s) {
        for (name, path) in folders(main.parent().context("source_not_anton")?) {
            if over(&name, &["check"]) || !working && name == super::steps::TOOLS { let _ = source::discard(&path); }
            // The branch stays. So does a folder with work that was never committed.
            if over(&name, &["change"]) { source::clean(&main, &path); }
        }
    }
    s.set_meta(AT, &latest)
}
