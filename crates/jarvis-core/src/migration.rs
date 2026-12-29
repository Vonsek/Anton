//! Serialize upgrades across the desktop app and its MCP processes. An ordinary
//! open only reads user_version, so a busy WAL writer cannot stall the UI here.
use anyhow::{bail, ensure, Context, Result};
use rusqlite::Connection;
use std::fs::{File, TryLockError};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub(crate) const VERSION: i32 = 1;

fn needs_upgrade(db: &Connection) -> Result<bool> {
    let v: i32 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if v < 0 {
        return Err(crate::profile_backup::rescue::found_damage("Databasens versionsnummer är ogiltigt."));
    }
    ensure!(
        v <= VERSION,
        "Databasen kräver en nyare version av Anton (schema {v})."
    );
    Ok(v < VERSION)
}

pub(crate) fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

pub(crate) fn snapshot(db: &Connection, path: &Path) -> Result<()> {
    let mut dest = sibling(path, &format!(".pre-v{VERSION}.bak"));
    match dest.symlink_metadata() {
        Ok(meta) if meta.is_file() => {
            // A previous migration may have stopped after saving its snapshot.
            // Retain that copy even if the owner subsequently restored older data.
            dest = sibling(
                path,
                &format!(".pre-v{VERSION}.{}.bak", uuid::Uuid::new_v4()),
            );
        }
        Ok(_) => bail!("Sökvägen {} är upptagen.", dest.display()),
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }

    verified_copy(db, path)?.persist_noclobber(&dest)?;
    Ok(())
}

/// A copy of the open database, in the same folder and therefore on the same drive. It has the
/// same damage, and it disappears unless the caller gives it a name.
pub(crate) fn unchecked_copy(db: &Connection, path: &Path) -> Result<tempfile::TempPath> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let tmp = tempfile::NamedTempFile::new_in(dir)?.into_temp_path();
    // The online backup includes committed WAL rows and preserves implicit row IDs
    // (used to order review evidence). A copy of the main file alone loses WAL rows.
    db.backup("main", &tmp, rusqlite::backup::NO_PROGRESS)?;
    Ok(tmp)
}

/// The same, after its content has been checked.
pub(crate) fn verified_copy(db: &Connection, path: &Path) -> Result<tempfile::TempPath> {
    let tmp = unchecked_copy(db, path)?;
    {
        let copy = Connection::open(&tmp)?;
        let integrity: String = copy.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
        if integrity != "ok" {
            return Err(crate::profile_backup::rescue::found_damage("Kontrollen av säkerhetskopian misslyckades."));
        }
    }
    File::options().write(true).open(&tmp)?.sync_all()?;
    Ok(tmp)
}

pub(crate) fn prepare(db: &Connection, path: &Path, timeout: Duration) -> Result<Option<File>> {
    if !needs_upgrade(db)? || path == Path::new(":memory:") {
        return Ok(None);
    }
    let guard = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(sibling(path, ".schema.lock"))?;
    let start = Instant::now();
    loop {
        match guard.try_lock() {
            Ok(()) => break,
            Err(TryLockError::WouldBlock) if start.elapsed() < timeout => {
                std::thread::sleep(Duration::from_millis(40));
            }
            Err(TryLockError::WouldBlock) => bail!("En annan process uppgraderar databasen."),
            Err(TryLockError::Error(e)) => return Err(e.into()),
        }
    }

    // Another process may already have upgraded the database while we waited.
    if !needs_upgrade(db)? {
        return Ok(None);
    }
    let populated: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema)", [], |r| {
        r.get(0)
    })?;
    if populated {
        snapshot(db, path)
            .context("Kunde inte säkerhetskopiera databasen. Uppgraderingen avbröts.")?;
    }
    Ok(Some(guard))
}
