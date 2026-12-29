//! Recover upgrade snapshots to a separate local folder. Opening a recovered
//! profile is a separate decision and is never part of inspecting the snapshot.
use crate::{migration::VERSION, store::Store};
use anyhow::{ensure, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub mod daily;
pub mod rescue;

#[derive(Clone, Debug)]
pub struct Backup {
    profile: PathBuf,
    name: String,
    modified: SystemTime,
    bytes: u64,
}

#[derive(Clone, Debug)]
pub struct Recovered {
    pub folder: PathBuf,
    pub tasks: i64,
    pub messages: i64,
}

fn version(name: &str) -> Option<i32> {
    let stem = name.strip_prefix("jarvis.db.pre-v")?.strip_suffix(".bak")?;
    let value = match stem.split_once('.') {
        Some((version, unique)) => {
            uuid::Uuid::try_parse(unique).ok()?;
            version
        }
        None => stem,
    };
    let n: i32 = value.parse().ok()?;
    ((1..=VERSION).contains(&n) && n.to_string() == value).then_some(n)
}

pub fn available(profile: &Path) -> Result<Vec<Backup>> {
    let mut list = Vec::new();
    for entry in fs::read_dir(profile)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if (version(&name).is_none() && !daily::owns(&name)) || !entry.file_type()?.is_file() {
            continue;
        }
        let info = entry.metadata()?;
        list.push(Backup {
            profile: profile.to_owned(),
            name,
            modified: info.modified()?,
            bytes: info.len(),
        });
    }
    list.sort_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(list)
}

/// The content of a copy was read and is wrong. Every other error says nothing about the copy.
#[derive(Debug)]
struct BadCopy;

impl std::fmt::Display for BadCopy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The recovered database could not be verified.")
    }
}

impl Backup {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn modified(&self) -> SystemTime {
        self.modified
    }

    fn check(&self) -> Result<()> {
        let path = self.profile.join(&self.name);
        let info = path.symlink_metadata()?;
        ensure!(
            info.is_file() && info.len() == self.bytes && self.modified == info.modified()?,
            "The backup changed. Refresh the list."
        );
        // Migration backups are single, closed database files. A separate
        // journal may hold additional state, so never copy just the main file.
        for suffix in ["-wal", "-shm", "-journal"] {
            let sidecar = self.profile.join(format!("{}{suffix}", self.name));
            ensure!(!sidecar.try_exists()?, "The backup may still be open.");
        }
        Ok(())
    }

    pub fn restore_copy(&self) -> Result<Recovered> {
        let (folder, tasks, messages) = self.verified("recovered-")?;
        Ok(Recovered {
            folder: folder.keep(),
            tasks,
            messages,
        })
    }

    /// A checked copy in a folder that disappears unless it is kept, and its tasks and messages.
    fn verified(&self, prefix: &str) -> Result<(tempfile::TempDir, i64, i64)> {
        self.check()?;
        let mut source = fs::File::open(self.profile.join(&self.name))?;
        let temp = tempfile::Builder::new()
            .prefix(prefix)
            .tempdir_in(&self.profile)?;
        let dest = temp.path().join("jarvis.db");
        {
            let mut output = fs::File::create_new(&dest)?;
            let n = std::io::copy(&mut source, &mut output)?;
            ensure!(n == self.bytes, "Incomplete database copy.");
            output.sync_all()?;
        }
        self.check()?;
        let (tasks, messages) = inspect(&dest).map_err(|e| {
            let read = e.downcast_ref::<rusqlite::Error>().is_none() || rescue::is_damage(&e);
            if read { e.context(BadCopy) } else { e }
        })?;
        Ok((temp, tasks, messages))
    }
}

fn inspect(path: &Path) -> Result<(i64, i64)> {
    let store = Store::open_reader(path, Duration::ZERO)?;
    let db = store.conn();
    let schema: i32 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    ensure!(
        (0..=VERSION).contains(&schema),
        "Unsupported database version."
    );
    let integrity: String = db.query_row("PRAGMA integrity_check(1)", [], |r| r.get(0))?;
    ensure!(integrity == "ok", "Database integrity check failed.");
    ensure!(
        !db.prepare("PRAGMA foreign_key_check")?.exists([])?,
        "Broken database references."
    );
    let tables: i32 = db.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table'
         AND name IN ('meta','teams','members','tasks','messages','inbox')",
        [],
        |r| r.get(0),
    )?;
    ensure!(tables == 6, "This file is not an Anton database.");
    Ok(db.query_row(
        "SELECT (SELECT COUNT(*) FROM tasks), (SELECT COUNT(*) FROM messages)",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{new_id, now_ms, Member, PermissionMode, Team};

    fn archived(dir: &Path) -> PathBuf {
        let path = dir.join("jarvis.db");
        let mut s = Store::open(&path).unwrap();
        let team = Team {
            id: new_id(),
            name: "Original".into(),
            description: String::new(),
            project_path: dir.display().to_string(),
            created_at: now_ms(),
            permission_mode: PermissionMode::Ask,
            isolate_plugins: false,
        };
        s.create_team(&team, &[Member::new(&team.id, "lead", true)])
            .unwrap();
        s.create_task(&team.id, "Pending", "Check", None, "lead")
            .unwrap();
        s.send_message(&team.id, "user", "lead", "First").unwrap();
        crate::migration::snapshot(s.conn(), &path).unwrap();
        dir.join(format!("jarvis.db.pre-v{}.bak", crate::migration::VERSION))
    }

    #[test]
    fn consecutive_recoveries_preserve_every_previous_copy() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let path = archived(dir);
        let before = fs::read(&path).unwrap();
        let db = dir.join("jarvis.db");
        let s = Store::open_reader(&db, Duration::ZERO).unwrap();
        crate::migration::snapshot(s.conn(), &db).unwrap();
        fs::write(dir.join("jarvis.db.pre-v1.notes.bak"), "unrelated").unwrap();
        fs::write(dir.join("jarvis.db.pre-v0.bak"), "unrelated").unwrap();
        let backups = available(dir).unwrap();
        assert_eq!(backups.len(), 2);
        let one = backups[0].restore_copy().unwrap();
        let two = backups[0].restore_copy().unwrap();
        assert_ne!(one.folder, two.folder);
        for copy in [one, two] {
            assert!(copy.folder.starts_with(dir));
            assert_eq!(copy.tasks, 1);
            assert_eq!(copy.messages, 1);
            assert_eq!(
                fs::read(copy.folder.join("jarvis.db")).unwrap(),
                fs::read(dir.join(backups[0].name())).unwrap()
            );
        }
        assert_eq!(fs::read(path).unwrap(), before);
    }

    #[test]
    fn changed_damaged_or_unrelated_files_leave_no_recovered_folder() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let path = archived(dir);
        let selected = available(dir).unwrap().pop().unwrap();
        fs::write(dir.join(format!("{}-wal", selected.name())), b"busy").unwrap();
        assert!(selected.restore_copy().is_err());
        fs::remove_file(dir.join(format!("{}-wal", selected.name()))).unwrap();
        fs::write(&path, "broken database").unwrap();
        assert!(selected.restore_copy().is_err());
        assert!(available(dir).unwrap()[0].restore_copy().is_err());
        fs::remove_file(&path).unwrap();
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch("CREATE TABLE unrelated(n)")
            .unwrap();
        assert!(available(dir).unwrap()[0].restore_copy().is_err());
        assert!(fs::read_dir(dir).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("recovered-")));
    }
}
