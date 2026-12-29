//! A damaged database and the newest good copy beside it. Only the start of the desktop program
//! may put a copy in place, because its lock keeps every other Anton away.
use super::{available, BadCopy};
use crate::assistant;
use crate::migration::sibling;
use crate::store::Store;
use anyhow::{Context, Result};
use rusqlite::{Connection, OpenFlags};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// SQLite found damage. A database that is only busy or locked gives another error.
pub fn is_damage(error: &anyhow::Error) -> bool {
    error.downcast_ref::<rusqlite::Error>().is_some_and(damage)
}

fn damage(error: &rusqlite::Error) -> bool {
    use rusqlite::ErrorCode::{DatabaseCorrupt, NotADatabase};
    matches!(error.sqlite_error_code(), Some(DatabaseCorrupt | NotADatabase))
}

/// Damage that a check has found, as the kind of error that SQLite gives for it.
pub(crate) fn found_damage(text: impl Into<String>) -> anyhow::Error {
    use rusqlite::ffi;
    rusqlite::Error::SqliteFailure(ffi::Error::new(ffi::SQLITE_CORRUPT), Some(text.into())).into()
}

/// The same check as a daily copy gets. False also when SQLite cannot say, for example because
/// another program holds the file.
fn has_damage(db: &Connection) -> bool {
    match db.query_row("PRAGMA quick_check(1)", [], |r| r.get::<_, String>(0)) {
        Ok(text) => text != "ok",
        Err(e) => damage(&e),
    }
}

/// On a connection of its own. One that has met a broken search index goes on saying that it is
/// broken until it searches, also when another connection has built it again.
pub(super) fn is_broken(db: &Path) -> bool {
    match Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_WRITE) {
        Ok(conn) => has_damage(&conn),
        Err(e) => damage(&e),
    }
}

/// The database as it was before `repair`. While it has this name, the same damage is not tried
/// again, because every copy is as large as the database.
fn before_repair(db: &Path) -> PathBuf {
    sibling(db, ".before-repair")
}

/// The database is sound again or replaced, so new damage gets its own try. Returns where the
/// database from before the repair is.
pub(super) fn repair_is_over(db: &Path) -> Option<PathBuf> {
    let kept = before_repair(db);
    if !kept.exists() {
        return None;
    }
    let name = sibling(db, &format!(".before-repair-{}", stamp()));
    if let Err(e) = fs::rename(&kept, &name) {
        eprintln!("Could not rename {}: {e}", kept.display());
        return Some(kept);
    }
    remove_older_repairs(db);
    Some(name)
}

/// Each one is as large as the database. Only those that a repair made are counted and removed,
/// never a database that was exchanged and never a file of the owner.
fn remove_older_repairs(db: &Path) {
    let start = format!("{}.before-repair-", db.file_name().unwrap_or_default().to_string_lossy());
    let ours = |name: &str| name.strip_prefix(&start).is_some_and(|at| {
        at.len() == STAMP.len() && at.bytes().zip(STAMP.bytes()).all(|(a, form)| if form == b'-' { a == b'-' } else { a.is_ascii_digit() })
    });
    let mut kept: Vec<PathBuf> = fs::read_dir(db.parent().unwrap_or(db)).into_iter().flatten().flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()) && e.file_name().to_str().is_some_and(ours))
        .map(|e| e.path()).collect();
    kept.sort();
    for old in kept.iter().rev().skip(2) {
        if let Err(e) = fs::remove_file(old) {
            eprintln!("Could not remove {}: {e}", old.display());
        }
    }
}

/// The file from before a repair that the owner has not heard about yet.
const REPAIRED: &str = "database_repaired";

/// The owner hears about a repair once, in the conversation with Anton. A table that lost rows
/// passes every check when its indexes are built again, so only he can miss something. `{path}`
/// in the text becomes the file from before.
pub fn tell_repaired(s: &Store, text: &str) -> Result<()> {
    let Some(kept) = s.get_meta(REPAIRED).filter(|kept| !kept.is_empty()) else { return Ok(()) };
    if s.workspace(assistant::ID)?.is_none() {
        return Ok(());
    }
    s.write(|| {
        s.post_display_message(assistant::ID, assistant::NAME, crate::model::USER, &text.replace("{path}", &kept))?;
        s.set_meta(REPAIRED, "")
    })
}

/// The step could not be done just now, for example on a full disk. That says nothing about whether
/// it would have helped, so the same damage gets another try.
fn is_passing(error: &rusqlite::Error) -> bool {
    use rusqlite::ErrorCode::{CannotOpen, DiskFull, OutOfMemory, SystemIoFailure};
    crate::store::is_busy(error)
        || matches!(error.sqlite_error_code(), Some(DiskFull | SystemIoFailure | CannotOpen | OutOfMemory))
}

/// Builds the indexes and the search index again from the tables. Nothing that the owner has is
/// changed, and the database from before is kept. True when that removed the damage, and None
/// when it has been tried already.
pub(super) fn repair(db: &Path) -> Result<Option<bool>> {
    let kept = before_repair(db);
    if kept.try_exists()? {
        return Ok(None);
    }
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    conn.busy_timeout(Duration::from_secs(10))?;
    {
        // One read transaction. Otherwise every write in the meantime starts the copy over.
        let read = conn.unchecked_transaction()?;
        read.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get::<_, i64>(0))?;
        let copy = crate::migration::unchecked_copy(&read, db)?;
        fs::File::options().write(true).open(&copy)?.sync_all()?;
        copy.persist_noclobber(&kept)?;
    }
    let mut steps = conn.prepare("SELECT name FROM sqlite_schema WHERE type='index'")?
        .query_map([], |r| r.get::<_, String>(0))?
        .map(|name| name.map(|name| format!("REINDEX \"{}\"", name.replace('"', "\"\""))))
        .collect::<rusqlite::Result<Vec<_>>>()?;
    steps.push("INSERT INTO memories_fts(memories_fts) VALUES('rebuild')".into());
    for step in steps {
        // One that cannot be built must not keep the others from it.
        let Err(e) = conn.execute_batch(&step) else { continue };
        if is_passing(&e) {
            fs::remove_file(&kept)?;
            return Err(e.into());
        }
        eprintln!("{step}: {e}");
    }
    if has_damage(&conn) {
        return Ok(Some(false));
    }
    if let Some(kept) = repair_is_over(db) {
        let noted = conn.execute(
            "INSERT INTO meta(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            rusqlite::params![REPAIRED, kept.display().to_string()],
        );
        if let Err(e) = noted {
            eprintln!("The owner is not told about the repair: {e}");
        }
    }
    Ok(Some(true))
}

/// The newest copy when the database beside it is gone, or has the name but none of the content,
/// as after a power cut. A program that opens it must not begin an empty one there. An error means
/// that nobody can tell, and then nothing may begin either.
pub(crate) fn missing(db: &Path) -> Result<Option<PathBuf>> {
    if db.file_name().is_none_or(|name| name != "jarvis.db") {
        return Ok(None);
    }
    let there = match fs::metadata(db) {
        Ok(m) => !m.is_file() || m.len() > 0,
        Err(e) if e.kind() == ErrorKind::NotFound => false,
        Err(e) => return Err(e.into()),
    };
    let dir = db.parent().context("Missing data folder")?;
    if there || !dir.try_exists()? {
        return Ok(None);
    }
    Ok(available(dir)?.into_iter().next().map(|newest| db.with_file_name(newest.name)))
}

fn is_damaged<T>(result: Result<T>) -> bool {
    result.is_err_and(|e| is_damage(&e))
}

/// Opens the database for the window, with everything that must work before he can show it. The
/// check before the start does the same, or damage that only one of them meets would end every
/// start at the same message.
pub fn open(db: &Path, build: &str) -> Result<Store> {
    let store = Store::open(db)?;
    crate::status::record_running_build(&store, build)?;
    store.teams()?;
    Ok(store)
}

/// Left when the window could not open the database because of damage.
fn failed_start(db: &Path) -> PathBuf {
    sibling(db, ".start-failed")
}

/// The next start offers a copy, whatever its own check says.
pub fn offer_at_next_start(db: &Path) -> Result<()> {
    Ok(fs::write(failed_start(db), "")?)
}

/// The database that can be opened and read is the one to use, also when some of it is damaged.
/// The window tells the owner about every other error, and tries again.
fn is_lost(db: &Path, build: &str) -> bool {
    match missing(db) {
        Ok(None) => {}
        Ok(Some(_)) => return true,
        Err(_) => return false,
    }
    // Closing an ordinary connection to a damaged file removes its journal, a reader does not.
    let read = Store::open_reader(db, Duration::from_secs(1)).and_then(|s| {
        Ok(s.conn().query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get::<_, i64>(0))?)
    });
    if is_damaged(read) {
        return true;
    }
    if !is_damaged(open(db, build)) {
        return false;
    }
    if let Err(e) = repair(db) {
        eprintln!("Could not repair the database: {e:#}");
    }
    is_damaged(open(db, build))
}

/// A copy that has just passed its check, in a folder of its own that disappears again.
pub struct Good {
    folder: tempfile::TempDir,
    pub made: SystemTime,
    /// The newest of the later copies that could not be read. It can be good.
    pub unread: Option<String>,
}

impl Good {
    pub fn file(&self) -> PathBuf {
        self.folder.path().join("jarvis.db")
    }
}

/// Not the name of the folders that the owner gets when he restores a copy. Those are his.
pub(super) const CHECKING: &str = "checking-";

/// An error means that there is no good copy, and that one of them could not be checked. It can be
/// good all the same.
fn newest_good(db: &Path) -> Result<Option<Good>> {
    let mut unread = None;
    for copy in available(db.parent().context("Missing data folder")?)? {
        match copy.verified(CHECKING) {
            Ok((folder, ..)) => return Ok(Some(Good { folder, made: copy.modified, unread: unread.map(|(name, _)| name) })),
            Err(e) if e.is::<BadCopy>() => eprintln!("{} cannot be used: {e:#}", copy.name),
            // No other copy has room either.
            Err(e) if is_disk_full(&e) => return Err(e.context(copy.name)),
            Err(e) => {
                eprintln!("{} cannot be read: {e:#}", copy.name);
                if unread.is_none() { unread = Some((copy.name, e)); }
            }
        }
    }
    match unread {
        Some((name, e)) => Err(e.context(name)),
        None => Ok(None),
    }
}

pub fn is_disk_full(error: &anyhow::Error) -> bool {
    error.chain().any(|e| {
        e.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == ErrorKind::StorageFull)
            || e.downcast_ref::<rusqlite::Error>().is_some_and(|e| e.sqlite_error_code() == Some(rusqlite::ErrorCode::DiskFull))
    })
}

fn move_back(moved: &[(PathBuf, PathBuf)]) {
    for (from, to) in moved.iter().rev() {
        if let Err(e) = fs::rename(to, from) {
            eprintln!("Could not move {} back: {e}", to.display());
        }
    }
}

/// The form of `stamp`.
const STAMP: &str = "yyyymmdd-hhmmssmmm";

fn stamp() -> String {
    chrono::Local::now().format("%Y%m%d-%H%M%S%3f").to_string()
}

/// Gives the damaged files another name. Rows that wait in the journal belong to that database.
fn set_aside(db: &Path) -> Result<Vec<(PathBuf, PathBuf)>> {
    let name = format!(".damaged-{}", stamp());
    let mut moved = Vec::new();
    // The database goes first. Nothing has changed if another program holds it.
    for end in ["", "-wal", "-shm"] {
        let (from, to) = (sibling(db, end), sibling(db, &format!("{name}{end}")));
        match fs::rename(&from, &to) {
            Ok(()) => moved.push((from, to)),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => {
                move_back(&moved);
                return Err(e).with_context(|| from.display().to_string());
            }
        }
    }
    Ok(moved)
}

fn replace(db: &Path, copy: &Path) -> Result<()> {
    let moved = set_aside(db)?;
    let done = crate::selfbuild::release::put_back(db, copy);
    if done.is_ok() {
        repair_is_over(db);
    } else if !db.exists() {
        move_back(&moved);
    }
    done
}

/// What the owner has to know or decide.
pub enum Say<'a> {
    /// `usable` is false when Anton cannot start without the copy.
    Offer { copy: &'a Good, usable: bool },
    NoCopy,
    Failed(anyhow::Error),
}

/// True when Anton can start. `say` shows it to the owner and returns his answer.
pub fn settle(db: &Path, build: &str, mut say: impl FnMut(Say<'_>) -> bool) -> bool {
    let usable = !is_lost(db, build);
    let mark = failed_start(db);
    if usable && !mark.exists() {
        return true;
    }
    let start = offer(db, usable, &mut say);
    // He has answered. Only another failed start asks again.
    let _ = fs::remove_file(mark);
    start
}

fn offer(db: &Path, usable: bool, say: &mut impl FnMut(Say<'_>) -> bool) -> bool {
    let copy = match newest_good(db) {
        Ok(Some(copy)) => copy,
        Ok(None) => {
            say(Say::NoCopy);
            return usable;
        }
        Err(e) => {
            say(Say::Failed(e));
            return usable;
        }
    };
    if !say(Say::Offer { copy: &copy, usable }) {
        return usable;
    }
    match replace(db, &copy.file()) {
        Ok(()) => true,
        Err(e) => {
            say(Say::Failed(e));
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile_backup::daily;
    use chrono::NaiveDate;
    use std::io::{Seek, SeekFrom, Write};

    fn at(day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 1, day).unwrap()
    }

    /// A profile with one good copy, and a newer one that is broken.
    fn profile(dir: &Path) -> PathBuf {
        let db = dir.join("jarvis.db");
        let s = Store::open(&db).unwrap();
        s.set_meta("mine", "kept").unwrap();
        s.conn().execute_batch(
            "CREATE TABLE filler(x); WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<3000)
             INSERT INTO filler SELECT hex(zeroblob(100)) FROM n;",
        ).unwrap();
        daily::run(&s, at(1)).unwrap();
        fs::write(dir.join("jarvis.db.day-2026-01-02.bak"), "half a copy").unwrap();
        db
    }

    fn overwrite(db: &Path, from: u64, bytes: u64) {
        let mut file = fs::File::options().write(true).open(db).unwrap();
        file.seek(SeekFrom::Start(from)).unwrap();
        file.write_all(&vec![0; bytes as usize]).unwrap();
    }

    fn files(dir: &Path, part: &str) -> Vec<PathBuf> {
        fs::read_dir(dir).unwrap().map(|e| e.unwrap().path())
            .filter(|p| p.file_name().unwrap().to_string_lossy().contains(part)).collect()
    }

    fn mine(db: &Path) -> Option<String> {
        Store::open(db).unwrap().get_meta("mine")
    }

    #[test]
    fn a_damaged_database_is_replaced_by_the_newest_good_copy_and_kept_under_another_name() {
        for kind in ["cut in half", "first page", "all of it"] {
            let dir = tempfile::tempdir().unwrap();
            let db = profile(dir.path());
            let size = fs::metadata(&db).unwrap().len();
            match kind {
                "cut in half" => fs::File::options().write(true).open(&db).unwrap().set_len(size / 8192 * 4096).unwrap(),
                "first page" => overwrite(&db, 0, 4096),
                _ => overwrite(&db, 0, size),
            }
            let before = fs::read(&db).unwrap();
            fs::write(dir.path().join("jarvis.db-wal"), "rows that waited").unwrap();

            // No changes nothing.
            assert!(!settle(&db, "", |say| { assert!(matches!(say, Say::Offer { .. }), "{kind}"); false }));
            assert_eq!(fs::read(&db).unwrap(), before, "{kind}");

            let mut offered = 0;
            assert!(settle(&db, "", |say| { offered += 1; matches!(say, Say::Offer { .. }) }), "{kind}");
            assert_eq!(offered, 1, "{kind}");
            assert_eq!(mine(&db).as_deref(), Some("kept"), "{kind}");
            let kept = files(dir.path(), ".damaged-");
            assert!(kept.iter().any(|p| fs::read(p).unwrap() == before), "{kind}: {kept:?}");
            assert!(kept.iter().any(|p| fs::read(p).unwrap() == b"rows that waited"), "{kind}: {kept:?}");
            assert_eq!(available(dir.path()).unwrap().len(), 2, "{kind}: a copy is gone");
            assert!(files(dir.path(), CHECKING).is_empty(), "{kind}");
            assert!(settle(&db, "", |_| panic!("{kind}: asked about a sound database")));
        }
    }

    #[test]
    fn a_damaged_database_without_a_good_copy_stays_as_it_is_and_the_owner_is_told() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jarvis.db");
        fs::write(&db, vec![0; 4096]).unwrap();
        fs::write(dir.path().join("jarvis.db.day-2026-01-02.bak"), "half a copy").unwrap();
        let mut told = 0;
        assert!(!settle(&db, "", |say| { told += 1; assert!(matches!(say, Say::NoCopy)); true }));
        assert_eq!(told, 1);
        assert_eq!(fs::read(&db).unwrap(), vec![0; 4096]);
        assert!(files(dir.path(), ".damaged-").is_empty());
    }

    #[test]
    fn a_copy_that_cannot_be_checked_is_not_called_bad() {
        let dir = tempfile::tempdir().unwrap();
        let db = profile(dir.path());
        fs::remove_file(&db).unwrap();
        // Another program has the good copy open.
        let journal = dir.path().join("jarvis.db.day-2026-01-01.bak-wal");
        fs::write(&journal, "").unwrap();
        let mut why = String::new();
        assert!(!settle(&db, "", |say| {
            let Say::Failed(e) = say else { panic!("the owner was told that there is no good copy") };
            why = format!("{e:#}");
            true
        }));
        assert!(why.contains("jarvis.db.day-2026-01-01.bak") && why.contains("still be open"), "{why}");
        fs::remove_file(journal).unwrap();
        assert!(settle(&db, "", |say| matches!(say, Say::Offer { .. })));
        assert_eq!(mine(&db).as_deref(), Some("kept"));
    }

    #[test]
    fn a_copy_that_cannot_be_read_does_not_hide_the_older_ones() {
        let dir = tempfile::tempdir().unwrap();
        let db = profile(dir.path());
        assert!(daily::run(&Store::open(&db).unwrap(), at(3)).unwrap());
        fs::remove_file(&db).unwrap();
        fs::write(dir.path().join("jarvis.db.day-2026-01-03.bak-wal"), "").unwrap();
        assert!(settle(&db, "", |say| {
            let Say::Offer { copy, .. } = say else { panic!("the older copy was not offered") };
            assert_eq!(copy.unread.as_deref(), Some("jarvis.db.day-2026-01-03.bak"));
            true
        }));
        assert_eq!(mine(&db).as_deref(), Some("kept"));
    }

    #[test]
    fn a_full_disk_is_named() {
        let full = std::io::Error::from(ErrorKind::StorageFull);
        assert!(is_disk_full(&anyhow::Error::from(full).context("jarvis.db.day-2026-01-01.bak")));
        assert!(!is_disk_full(&std::io::Error::from(ErrorKind::PermissionDenied).into()));
    }

    #[test]
    fn wherever_the_damage_is_the_start_works_or_a_copy_is_offered() {
        let dir = tempfile::tempdir().unwrap();
        let db = profile(dir.path());
        let pages: Vec<u64> = {
            let s = Store::open(&db).unwrap();
            for n in 0..400 {
                s.set_meta(&format!("running_build_{n}"), &"x".repeat(100)).unwrap();
            }
            open(&db, "an earlier build").unwrap();
            let pages = s.conn().prepare("SELECT pageno FROM dbstat WHERE name IN ('meta','sqlite_autoindex_meta_1','teams')").unwrap()
                .query_map([], |r| r.get::<_, i64>(0)).unwrap().map(|n| n.unwrap() as u64).collect();
            s.conn().query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).unwrap();
            pages
        };
        assert!(pages.len() > 10, "{pages:?}");
        let mut offered = 0;
        for page in pages {
            let dir = tempfile::tempdir().unwrap();
            let hurt = dir.path().join("jarvis.db");
            fs::copy(&db, &hurt).unwrap();
            let copy = "jarvis.db.day-2026-01-01.bak";
            fs::copy(db.with_file_name(copy), dir.path().join(copy)).unwrap();
            overwrite(&hurt, (page - 1) * 4096, 4096);
            assert!(settle(&hurt, "this build", |say| { offered += 1; matches!(say, Say::Offer { usable: false, .. }) }), "page {page}");
            assert!(!is_damaged(open(&hurt, "this build")), "page {page}: he would read the same message at every start");
        }
        assert!(offered > 0);
    }

    #[test]
    fn an_upgrade_of_a_damaged_database_offers_a_copy() {
        let dir = tempfile::tempdir().unwrap();
        let db = profile(dir.path());
        Connection::open(&db).unwrap().execute_batch("PRAGMA user_version=0; PRAGMA wal_checkpoint(TRUNCATE);").unwrap();
        let size = fs::metadata(&db).unwrap().len();
        overwrite(&db, size - 128 * 1024, 64 * 1024);
        assert!(is_damage(&Store::open(&db).err().expect("the damaged database was upgraded")));
        assert!(settle(&db, "", |say| matches!(say, Say::Offer { usable: false, .. })));
        assert_eq!(mine(&db).as_deref(), Some("kept"));
    }

    #[test]
    fn after_a_start_that_failed_the_owner_is_asked_once_and_no_goes_on() {
        for answer in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let db = profile(dir.path());
            Store::open(&db).unwrap().set_meta("mine", "written after the copy").unwrap();
            offer_at_next_start(&db).unwrap();
            let mut asked = 0;
            assert!(settle(&db, "", |say| { asked += 1; assert!(matches!(say, Say::Offer { usable: true, .. })); answer }));
            assert_eq!(asked, 1);
            assert_eq!(mine(&db).as_deref(), Some(if answer { "kept" } else { "written after the copy" }));
            assert!(settle(&db, "", |_| panic!("asked again")));
        }
        // Without any copy he is told, and Anton goes on all the same.
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jarvis.db");
        drop(Store::open(&db).unwrap());
        offer_at_next_start(&db).unwrap();
        let mut told = 0;
        assert!(settle(&db, "", |say| { told += 1; assert!(matches!(say, Say::NoCopy)); false }));
        assert_eq!(told, 1);
    }

    #[test]
    fn a_repair_that_a_full_disk_stopped_is_tried_again() {
        use rusqlite::ffi;
        let error = |code| rusqlite::Error::SqliteFailure(ffi::Error::new(code), None);
        for code in [ffi::SQLITE_FULL, ffi::SQLITE_IOERR, ffi::SQLITE_CANTOPEN, ffi::SQLITE_BUSY] {
            assert!(is_passing(&error(code)), "{code}");
        }
        for code in [ffi::SQLITE_CORRUPT, ffi::SQLITE_CONSTRAINT] {
            assert!(!is_passing(&error(code)), "{code}: every hour would make a copy as large as the database");
        }
    }

    #[test]
    fn a_locked_database_is_never_taken_for_a_damaged_one() {
        let dir = tempfile::tempdir().unwrap();
        let db = profile(dir.path());
        let holder = Connection::open(&db).unwrap();
        holder.execute_batch("PRAGMA locking_mode=EXCLUSIVE; BEGIN EXCLUSIVE; INSERT INTO meta VALUES('held','1');").unwrap();
        let busy = Store::open_reader(&db, Duration::ZERO).and_then(|s| {
            Ok(s.conn().query_row("SELECT count(*) FROM meta", [], |r| r.get::<_, i64>(0))?)
        }).unwrap_err();
        assert!(crate::store::is_busy_anyhow(&busy) && !is_damage(&busy), "{busy:#}");
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1500));
            drop(holder);
        });
        assert!(settle(&db, "", |_| panic!("asked about a database that was only locked")));
        release.join().unwrap();
        assert_eq!(mine(&db).as_deref(), Some("kept"));
    }

    #[test]
    fn a_database_that_can_be_read_is_never_exchanged_and_its_damage_is_told_once() {
        let dir = tempfile::tempdir().unwrap();
        let db = profile(dir.path());
        Store::open(&db).unwrap().set_meta("mine", "written after the copy").unwrap();
        let size = fs::metadata(&db).unwrap().len();
        overwrite(&db, size - 128 * 1024, 64 * 1024);
        let before = {
            let s = Store::open(&db).expect("this kind of damage does not keep the database from opening");
            let error = daily::run(&s, at(3)).unwrap_err();
            assert_eq!(error.to_string(), daily::DAMAGED);
            assert_eq!(daily::problem(&s).as_deref(), Some(daily::DAMAGED));
            fs::read(before_repair(&db)).unwrap()
        };
        for _ in 0..2 {
            assert!(settle(&db, "", |_| panic!("asked although the database can be read")));
            assert_eq!(mine(&db).as_deref(), Some("written after the copy"));
            assert!(!daily::run(&Store::open(&db).unwrap(), at(3)).unwrap(), "told again about the same damage");
        }
        assert!(fs::read(before_repair(&db)).unwrap() == before);
        assert_eq!(available(dir.path()).unwrap().len(), 2, "a copy is gone");
    }

    #[test]
    fn a_broken_search_index_is_built_again_without_a_question() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jarvis.db");
        let s = Store::open(&db).unwrap();
        for n in 0..50 {
            s.conn().execute(
                "INSERT INTO memories(id,text,source_who,source_kind,created_at,updated_at) VALUES(?1,?2,'du','owner',1,1)",
                rusqlite::params![format!("m{n}"), format!("tandläkare nummer {n}")],
            ).unwrap();
        }
        s.conn().execute("UPDATE memories_fts_data SET block=x'00' WHERE id>10", []).unwrap();
        assert!(has_damage(s.conn()), "the index is not broken");
        assert!(daily::run(&s, at(3)).unwrap(), "no copy was made");
        assert!(!is_broken(&db));
        assert!(daily::problem(&s).is_none());
        let found: i64 = s.conn().query_row("SELECT count(*) FROM memories_fts WHERE memories_fts MATCH 'nummer'", [], |r| r.get(0)).unwrap();
        assert_eq!(found, 50);
        assert_eq!(files(dir.path(), ".before-repair-").len(), 1, "the database from before the repair is gone");
        assert!(!before_repair(&db).exists(), "the next damage would not be repaired");
        s.conn().execute(
            "INSERT INTO teams(id,name,description,project_path,permission_mode,isolate_plugins,created_at) VALUES(?1,'Anton','','','',0,1)",
            [assistant::ID],
        ).unwrap();
        for _ in 0..2 {
            tell_repaired(&s, "It is here: {path}").unwrap();
        }
        let told: Vec<String> = s.conn().prepare("SELECT text FROM messages").unwrap()
            .query_map([], |r| r.get(0)).unwrap().map(|text| text.unwrap()).collect();
        assert_eq!(told, [format!("It is here: {}", files(dir.path(), ".before-repair-")[0].display())]);
    }

    #[test]
    fn only_the_two_newest_databases_from_before_a_repair_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jarvis.db");
        let put = |name: &str| {
            let file = dir.path().join(name);
            fs::write(&file, "a database").unwrap();
            file
        };
        let gone = [put("jarvis.db.before-repair-20260101-101010123"), put("jarvis.db.before-repair-20260102-101010123")];
        let newest = put("jarvis.db.before-repair-20260103-101010123");
        let others = [put("jarvis.db.damaged-20260101-101010123"), put("jarvis.db.before-repair-mine"),
            put("jarvis.db.before-repair-20260101-101010123.txt"), put("recovered-20260101")];
        put("jarvis.db.before-repair");
        let kept = repair_is_over(&db).unwrap();
        assert!(kept.exists() && newest.exists());
        assert!(gone.iter().all(|file| !file.exists()));
        assert!(others.iter().all(|file| file.exists()), "a file that no repair made is gone");
    }

    #[test]
    fn a_missing_or_empty_database_beside_copies_asks_instead_of_starting_empty() {
        for kind in ["missing", "empty"] {
            let dir = tempfile::tempdir().unwrap();
            let db = profile(dir.path());
            fs::remove_file(&db).unwrap();
            if kind == "empty" {
                fs::write(&db, "").unwrap();
            }
            // An update on trial goes back because of this error.
            assert!(Store::open(&db).is_err(), "{kind}: a new database took its place");
            assert!(fs::metadata(&db).map_or(true, |m| m.len() == 0), "{kind}");
            let mut asked = 0;
            assert!(!settle(&db, "", |say| { asked += 1; assert!(matches!(say, Say::Offer { .. })); false }), "{kind}");
            assert_eq!(asked, 1, "{kind}");
            assert!(settle(&db, "", |say| matches!(say, Say::Offer { .. })), "{kind}");
            assert_eq!(mine(&db).as_deref(), Some("kept"), "{kind}");
        }
    }

    #[test]
    fn a_new_profile_without_copies_starts_without_a_question() {
        let dir = tempfile::tempdir().unwrap();
        assert!(settle(&dir.path().join("jarvis.db"), "", |_| panic!("asked about a new profile")));
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("jarvis.db"), "").unwrap();
        assert!(settle(&dir.path().join("jarvis.db"), "", |_| panic!("asked about a new profile")));
    }
}
