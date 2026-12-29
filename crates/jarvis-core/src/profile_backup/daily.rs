//! One checked copy of the database a day and one before every update, next to the database.
use super::*;
use chrono::NaiveDate;
use rusqlite::{Connection, OpenFlags};

const PREFIX: &str = "jarvis.db.day-";
const BEFORE_UPDATE: &str = "jarvis.db.before-update.bak";
const KEEP: usize = 7;
/// The last failure, until a copy succeeds.
const ERROR_KEY: &str = "backup_error";
/// What the owner reads when the database itself is the reason.
pub const DAMAGED: &str = "Some of Anton's database is damaged and could not be repaired. Anton goes on with it, and nothing has been deleted. He cannot make new backups of it, but the older ones are kept.";

fn day(name: &str) -> Option<NaiveDate> {
    let day = name.strip_prefix(PREFIX)?.strip_suffix(".bak")?;
    NaiveDate::parse_from_str(day, "%Y-%m-%d").ok().filter(|d| d.to_string() == day)
}

pub(super) fn owns(name: &str) -> bool {
    name == BEFORE_UPDATE || day(name).is_some()
}

/// What to tell the owner.
pub fn problem(s: &Store) -> Option<String> {
    s.get_meta(ERROR_KEY).filter(|e| !e.is_empty())
}

fn copy(s: &Store, name: &str) -> Result<()> {
    write_copy(s, name).map_err(|e| {
        if !rescue::is_broken(s.path()) {
            return e;
        }
        eprintln!("Database backup: {e:#}");
        anyhow::anyhow!(DAMAGED)
    })
}

fn write_copy(s: &Store, name: &str) -> Result<()> {
    // One read transaction. Otherwise every write in the meantime starts the copy over.
    let read = s.conn().unchecked_transaction()?;
    read.query_row("SELECT count(*) FROM meta", [], |r| r.get::<_, i64>(0))?;
    crate::migration::verified_copy(&read, s.path())?.persist(s.path().with_file_name(name))?;
    Ok(())
}

fn noted(s: &Store, result: Result<()>) -> Result<()> {
    let text = result.as_ref().err().map(|e| format!("{e:#}")).unwrap_or_default();
    if problem(s).unwrap_or_default() != text {
        // A database that is damaged or full may refuse the note too. The first reason is the one to tell.
        let saved = s.set_meta(ERROR_KEY, &text);
        if result.is_ok() {
            saved?;
        }
    }
    result
}

/// Makes today's copy unless it exists, then removes the oldest beyond seven and old activity
/// rows. Nothing is removed on a day without a copy. True when a copy was made.
pub fn run(s: &Store, today: NaiveDate) -> Result<bool> {
    let name = format!("{PREFIX}{today}.bak");
    if s.path() == Path::new(":memory:") || s.path().with_file_name(&name).try_exists()? {
        return Ok(false);
    }
    let made = match copy(s, &name) {
        Err(e) if e.to_string() == DAMAGED => match rescue::repair(s.path()) {
            Ok(Some(true)) => copy(s, &name),
            Ok(Some(false)) => Err(e),
            // The owner has been told, and Anton goes on with what he has.
            Ok(None) if problem(s).as_deref() == Some(DAMAGED) => return Ok(false),
            Ok(None) => Err(e),
            Err(why) => Err(why),
        },
        made => made.map(|()| { rescue::repair_is_over(s.path()); }),
    };
    noted(s, made.and_then(|()| rotate(s)))?;
    s.prune_logs(crate::model::now_ms())?;
    Ok(true)
}

#[derive(Debug, PartialEq, Eq)]
pub enum RestoreCheck {
    Deferred,
    Unchanged,
    Verified,
}

/// Try today's copy in a disposable folder. Only a successful check is recorded.
/// A busy writer takes precedence and the hourly worker can try again.
pub fn check_restore(
    s: &Store, today: NaiveDate, copied: bool, free_bytes: impl FnOnce(&Path) -> Option<u64>,
) -> Result<RestoreCheck> {
    use RestoreCheck::*;
    const VERIFIED: &str = "daily_restore_checked";
    const DEFERRED: &str = "daily_restore_first_deferred";
    if s.path() == Path::new(":memory:") || s.read_meta(ERROR_KEY)?.is_some_and(|e| !e.is_empty()) {
        return Ok(Deferred);
    }
    let checked = s.read_meta(VERIFIED)?;
    if copied {
        // Avoid a second full read on startup, but not indefinitely on short sessions.
        let last = checked.as_deref().and_then(|v| v.split('|').next()?.parse::<NaiveDate>().ok());
        let Some(since) = last.or(s.read_meta(DEFERRED)?.and_then(|v| v.parse().ok())) else {
            s.try_set_meta(DEFERRED, &today.to_string())?;
            return Ok(Deferred);
        };
        if (today - since).num_days().abs() < 3 { return Ok(Deferred); }
    }

    // Release the probe transaction before touching any backup file.
    if s.try_write_now(|| Ok(()))?.is_none() { return Ok(Deferred); }
    let profile = s.path().parent().context("Missing data folder")?;
    let copy = available(profile)?.into_iter().find(|b| day(b.name()) == Some(today))
        .context("Missing daily backup")?;
    let owner = created(s.conn())?;
    let modified = copy.modified.duration_since(SystemTime::UNIX_EPOCH)?.as_nanos();
    let stamp = owner.map(|id| format!("{today}|{}|{modified}|{id}", copy.bytes));
    if stamp.is_some() && checked == stamp {
        // Even an unchanged file can have acquired an open journal.
        copy.check()?;
        return Ok(Unchanged);
    }
    // Leave room for another copy and a margin for the live database.
    let needed = copy.bytes.saturating_mul(2).saturating_add(500 << 20);
    let Some(free) = free_bytes(profile) else { return Ok(Deferred); };
    ensure!(free >= needed, "Not enough space for a restore check");
    let (trial, ..) = copy.verified(rescue::CHECKING)?;
    let opened = Store::open_reader(&trial.path().join("jarvis.db"), Duration::ZERO)?;
    // The first conversation may have been created after the day's copy.
    let Some(identity) = created(opened.conn())? else { return Ok(Deferred); };
    ensure!(Some(identity) == owner, "Daily copy belongs to a different profile");
    opened.workspaces()?;
    drop(opened);
    trial.close()?;
    copy.check()?;
    let recorded = s.try_set_meta(VERIFIED, &stamp.context("Missing profile identity")?)?;
    Ok(if recorded { Verified } else { Deferred })
}

/// Replaces the copy from before the previous update. The daily ones stay.
pub fn before_update(s: &Store) -> Result<()> {
    noted(s, copy(s, BEFORE_UPDATE))
}

/// Tells one profile from another. An empty one has no conversation yet.
fn created(db: &Connection) -> Result<Option<i64>> {
    Ok(db.query_row("SELECT MIN(created_at) FROM teams WHERE id=?1", [crate::assistant::ID], |r| r.get(0))?)
}

/// An ordinary reader would leave a journal beside the copy, and then the copy looks open.
fn read_copy(file: &Path) -> Result<Connection> {
    let path = file.to_str().context("Unsupported file name")?;
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    let path = path.replace('%', "%25").replace('?', "%3f").replace('#', "%23").replace('\\', "/");
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI;
    Ok(Connection::open_with_flags(format!("file:///{path}?immutable=1"), flags)?)
}

/// Copies that were never finished, because Anton or the computer stopped. Each one is as large
/// as the database. A new one can belong to a helper that is still writing it.
pub fn remove_unfinished(profile: &Path) {
    for file in fs::read_dir(profile).into_iter().flatten().flatten().map(|e| e.path()) {
        // Anton stopped while he asked the owner about this copy. Only one Anton at a time asks.
        let checked = temporary(&file, rescue::CHECKING) && fs::symlink_metadata(&file).is_ok_and(|m| m.is_dir());
        if !checked && !unfinished(&file) {
            continue;
        }
        let database = if checked { file.join("jarvis.db") } else { file.clone() };
        for end in ["-wal", "-shm", "-journal", ""] {
            match fs::remove_file(crate::migration::sibling(&database, end)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => eprintln!("Could not remove {}{end}: {e}", database.display()),
                _ => {}
            }
        }
        if checked {
            let _ = fs::remove_dir(&file);
        }
    }
}

/// A name that tempfile gives.
fn temporary(file: &Path, prefix: &str) -> bool {
    file.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_prefix(prefix))
        .is_some_and(|rest| rest.len() == 6 && rest.bytes().all(|b| b.is_ascii_alphanumeric()))
}

fn unfinished(file: &Path) -> bool {
    use std::io::Read;
    let old = || fs::symlink_metadata(file).ok().filter(|m| m.is_file()).and_then(|m| m.modified().ok()?.elapsed().ok())
        .is_some_and(|age| age > Duration::from_secs(3600));
    // The first page can be missing in half a copy. Anything else is not ours.
    let database = || {
        let mut start = Vec::new();
        fs::File::open(file).and_then(|f| f.take(16).read_to_end(&mut start)).is_ok()
            && (start == b"SQLite format 3\0" || start.iter().all(|b| *b == 0))
    };
    temporary(file, ".tmp") && old() && database()
}

fn rotate(s: &Store) -> Result<()> {
    let mut days: Vec<(NaiveDate, PathBuf)> = fs::read_dir(s.path().parent().context("Missing data folder")?)?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| Some((day(e.file_name().to_str()?)?, e.path())))
        .collect();
    if days.len() <= KEEP {
        return Ok(());
    }
    // The copies of an earlier profile can be all that is left of it, so only our own ones count.
    let ours = created(s.conn())?;
    days.retain(|(_, file)| read_copy(file).and_then(|copy| created(&copy)).is_ok_and(|theirs| theirs == ours));
    days.sort();
    for (_, old) in days.iter().rev().skip(KEEP) {
        fs::remove_file(old)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use RestoreCheck::*;

    fn at(n: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 1, n).unwrap()
    }

    fn sufficient_space(_: &Path) -> Option<u64> { Some(1 << 30) }

    fn with_conversation(profile: &Path) -> Store {
        let mut s = Store::open(&profile.join("jarvis.db")).unwrap();
        crate::assistant::ensure(&mut s, profile).unwrap();
        s
    }

    #[test]
    fn restore_check_waits_for_known_sufficient_space() {
        let dir = tempfile::tempdir().unwrap();
        let s = with_conversation(dir.path());
        assert!(run(&s, at(1)).unwrap());
        assert_eq!(check_restore(&s, at(1), false, |_| None).unwrap(), Deferred);
        assert!(s.read_meta("daily_restore_checked").unwrap().is_none());
        assert!(check_restore(&s, at(1), false, |_| Some(0)).is_err());
        assert!(s.read_meta("daily_restore_checked").unwrap().is_none());
        assert_eq!(check_restore(&s, at(1), false, |_| Some(u64::MAX)).unwrap(), Verified);
    }

    #[test]
    fn restore_check_defers_reading_the_copy_while_another_writer_is_active() {
        let dir = tempfile::tempdir().unwrap();
        let writer = with_conversation(dir.path());
        let s = Store::open(writer.path()).unwrap();
        let copy = dir.path().join("jarvis.db.day-2026-01-01.bak");
        fs::write(&copy, b"unreadable database").unwrap();
        writer.conn().execute_batch("BEGIN IMMEDIATE").unwrap();
        let deferred = check_restore(&s, at(1), false, |_| panic!("busy writer did not defer the trial"));
        writer.conn().execute_batch("ROLLBACK").unwrap();
        assert_eq!(deferred.unwrap(), Deferred);
        assert!(check_restore(&s, at(1), false, sufficient_space).is_err());
        assert_eq!(fs::read(copy).unwrap(), b"unreadable database");
    }

    #[test]
    fn restore_check_needs_a_profile_identity() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(&dir.path().join("jarvis.db")).unwrap();
        assert!(run(&s, at(1)).unwrap());
        assert_eq!(check_restore(&s, at(1), false, sufficient_space).unwrap(), Deferred);
        assert!(s.read_meta("daily_restore_checked").unwrap().is_none());
    }

    #[test]
    fn restore_check_does_not_reuse_success_after_a_journal_or_a_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let s = with_conversation(dir.path());
        assert!(run(&s, at(1)).unwrap());
        assert_eq!(check_restore(&s, at(1), false, sufficient_space).unwrap(), Verified);
        let copy = dir.path().join("jarvis.db.day-2026-01-01.bak");
        let journal = crate::migration::sibling(&copy, "-journal");
        fs::write(&journal, b"active").unwrap();
        assert!(check_restore(&s, at(1), false, sufficient_space).is_err());
        assert_eq!(fs::read(&journal).unwrap(), b"active");
        fs::remove_file(journal).unwrap();
        fs::write(&copy, b"truncated").unwrap();
        assert!(check_restore(&s, at(1), false, sufficient_space).is_err());
        assert_eq!(fs::read(copy).unwrap(), b"truncated");
    }

    #[test]
    fn a_migration_snapshot_preserves_a_running_restore_check() {
        let dir = tempfile::tempdir().unwrap();
        let s = with_conversation(dir.path());
        assert!(run(&s, at(1)).unwrap());
        let (trial, ..) = available(dir.path()).unwrap()[0].verified(rescue::CHECKING).unwrap();
        let file = trial.path().join("jarvis.db");
        let before = fs::read(&file).unwrap();
        crate::migration::snapshot(s.conn(), s.path()).unwrap();
        assert_eq!(fs::read(file).unwrap(), before);
    }

    #[test]
    fn short_sessions_still_verify_a_daily_copy_and_do_not_repeat_a_finished_check() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jarvis.db");
        for n in 1..=4 {
            let s = with_conversation(dir.path());
            let copied = run(&s, at(n)).unwrap();
            assert!(copied);
            assert_eq!(check_restore(&s, at(n), copied, sufficient_space).unwrap(), if n == 4 { Verified } else { Deferred });
        }
        let s = Store::open(&db).unwrap();
        assert_eq!(check_restore(&s, at(4), false, sufficient_space).unwrap(), Unchanged);
        assert!(run(&s, at(5)).unwrap());
        assert_eq!(check_restore(&s, at(5), true, sufficient_space).unwrap(), Deferred);
        assert_eq!(check_restore(&s, at(5), false, sufficient_space).unwrap(), Verified);
    }

    #[test]
    fn an_interrupted_start_can_retry_without_waiting_for_a_writer_or_disturbing_other_trials() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jarvis.db");
        let writer = with_conversation(dir.path());
        assert!(run(&writer, at(1)).unwrap());
        assert_eq!(check_restore(&writer, at(1), true, sufficient_space).unwrap(), Deferred);
        let other = dir.path().join("checking-Ab3dE9");
        fs::create_dir(&other).unwrap();
        fs::write(other.join("jarvis.db"), b"still running").unwrap();
        let s = Store::open(&db).unwrap();
        writer.conn().execute_batch("BEGIN IMMEDIATE").unwrap();
        assert_eq!(check_restore(&s, at(1), false, sufficient_space).unwrap(), Deferred);
        writer.conn().execute_batch("ROLLBACK").unwrap();
        assert_eq!(check_restore(&s, at(1), false, sufficient_space).unwrap(), Verified);
        assert_eq!(fs::read(other.join("jarvis.db")).unwrap(), b"still running");
    }

    #[test]
    fn restore_check_never_replaces_a_busy_or_foreign_copy() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(&dir.path().join("jarvis.db")).unwrap();
        s.conn().execute(
            "INSERT INTO teams(id,name,description,project_path,permission_mode,isolate_plugins,created_at) VALUES(?1,'Anton','','','',0,1)",
            [crate::assistant::ID],
        ).unwrap();
        assert!(run(&s, at(1)).unwrap());
        let copy = dir.path().join("jarvis.db.day-2026-01-01.bak");
        let original = fs::read(&copy).unwrap();
        let journal = dir.path().join("jarvis.db.day-2026-01-01.bak-journal");
        fs::write(&journal, b"active").unwrap();
        assert!(check_restore(&s, at(1), false, sufficient_space).is_err());
        assert_eq!(fs::read(&journal).unwrap(), b"active");
        fs::remove_file(journal).unwrap();
        s.conn().execute("UPDATE teams SET created_at=2 WHERE id=?1", [crate::assistant::ID]).unwrap();
        assert!(check_restore(&s, at(1), false, sufficient_space).is_err());
        assert_eq!(fs::read(&copy).unwrap(), original);
        assert_eq!(created(s.conn()).unwrap(), Some(2));
    }

    #[test]
    fn every_new_day_makes_one_checked_copy_and_removes_the_eighth() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(&dir.path().join("jarvis.db")).unwrap();
        crate::migration::snapshot(s.conn(), s.path()).unwrap();
        fs::write(dir.path().join("jarvis.db.day-mine.bak"), "the owner's own file").unwrap();
        for n in 1..=8 {
            s.set_meta("today", &n.to_string()).unwrap();
            assert!(run(&s, at(n)).unwrap());
            assert!(!run(&s, at(n)).unwrap(), "two copies on one day");
        }
        before_update(&s).unwrap();
        before_update(&s).unwrap();
        let names: Vec<_> = available(dir.path()).unwrap().iter().map(|b| b.name().to_owned()).collect();
        assert_eq!(names.iter().filter(|n| day(n).is_some()).count(), 7);
        assert!(!names.contains(&"jarvis.db.day-2026-01-01.bak".to_owned()));
        assert_eq!(names.len(), 9, "the upgrade and update copies are kept and listed: {names:?}");
        assert!(dir.path().join("jarvis.db.day-mine.bak").exists());
        // The copy is complete although the newest rows were still in the write-ahead log.
        for b in available(dir.path()).unwrap().iter().filter(|b| b.name().contains("01-08")) {
            let copy = Store::open_reader(&b.restore_copy().unwrap().folder.join("jarvis.db"), Duration::ZERO).unwrap();
            assert_eq!(copy.get_meta("today").as_deref(), Some("8"));
        }
    }

    #[test]
    fn a_new_empty_profile_never_pushes_out_the_copies_of_the_old_one() {
        let dir = tempfile::Builder::new().prefix("50% ägare #").tempdir().unwrap();
        let db = dir.path().join("jarvis.db");
        let profile = |created: i64| {
            let s = Store::open(&db).unwrap();
            s.conn().execute(
                "INSERT INTO teams(id,name,description,project_path,permission_mode,isolate_plugins,created_at) VALUES(?1,'Anton','','','',0,?2)",
                rusqlite::params![crate::assistant::ID, created],
            ).unwrap();
            s
        };
        let s = profile(1);
        for n in 1..=8 {
            run(&s, at(n)).unwrap();
        }
        drop(s);
        // The owner moved the database away and started over.
        let copies: Vec<_> = available(dir.path()).unwrap().iter().map(|b| dir.path().join(b.name())).collect();
        assert_eq!(copies.len(), 7);
        let away = tempfile::tempdir().unwrap();
        for file in &copies {
            fs::rename(file, away.path().join(file.file_name().unwrap())).unwrap();
        }
        fs::remove_file(&db).unwrap();
        let s = profile(2);
        for file in &copies {
            fs::rename(away.path().join(file.file_name().unwrap()), file).unwrap();
        }
        for n in 11..=20 {
            run(&s, at(n)).unwrap();
        }
        assert!(copies.iter().all(|file| file.exists()), "a copy of the old profile is gone");
        let ours = available(dir.path()).unwrap().iter().filter(|b| day(b.name()).is_some_and(|d| d > at(10))).count();
        assert_eq!(ours, 7);
        assert!(available(dir.path()).unwrap().iter().all(|b| b.restore_copy().is_ok()), "a copy looks open");
    }

    #[test]
    fn copies_that_were_never_finished_are_removed_at_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let put = |name: &str, content: &[u8], minutes: u64| {
            let file = dir.path().join(name);
            fs::write(&file, content).unwrap();
            let at = SystemTime::now() - Duration::from_secs(minutes * 60);
            fs::File::options().write(true).open(&file).unwrap().set_modified(at).unwrap();
            file
        };
        let database = b"SQLite format 3\0 and a page";
        let gone = [put(".tmpAb3dE9", database, 120), put(".tmpAb3dE9-wal", b"rows", 120), put(".tmpzzzzzz", &[0; 64], 120)];
        let kept = [
            put(".tmpNew111", database, 0), put(".tmpText11", b"the owner's own notes", 120),
            put(".tmp-mine", database, 120), put("jarvis.db", database, 120), put("jarvis.db.day-2026-01-01.bak", database, 120),
        ];
        let folder = |name: &str| {
            fs::create_dir(dir.path().join(name)).unwrap();
            put(&format!("{name}/jarvis.db"), database, 0)
        };
        let (asked, restored) = (folder("checking-Ab3dE9"), folder("recovered-Ab3dE9"));
        remove_unfinished(dir.path());
        assert!(!asked.parent().unwrap().exists());
        assert!(restored.exists(), "a copy that the owner restored is gone");
        assert!(gone.iter().all(|file| !file.exists()));
        assert!(kept.iter().all(|file| file.exists()));
    }

    #[test]
    fn a_failed_copy_is_remembered_removes_nothing_and_clears_after_success() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(&dir.path().join("jarvis.db")).unwrap();
        for n in 1..=7 {
            run(&s, at(n)).unwrap();
        }
        // A folder in the way of the update copy cannot be replaced.
        fs::create_dir(dir.path().join(BEFORE_UPDATE)).unwrap();
        assert!(before_update(&s).is_err());
        assert!(problem(&s).is_some());
        assert_eq!(available(dir.path()).unwrap().len(), 7);
        assert!(Store::open(s.path()).is_ok(), "start-up was blocked");
        run(&s, at(8)).unwrap();
        assert!(problem(&s).is_none());
    }
}
