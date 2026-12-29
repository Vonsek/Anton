use super::{available, spawn_recovery, Supervisor};
use jarvis_core::{store::Store, supervisor::learning_db_path_for, syswatch::Snapshot, uploads};
use std::fs;
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

#[test]
fn profile_shutdown_waits_for_recovery_after_upload_and_learning_writes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let db = dir.join("jarvis.db");
    drop(Store::open(&db).unwrap());
    let sup = Supervisor::new(db.clone(), dir.into(), "fixture".into(), Arc::new(|_| None));
    let snapshot = dir.join("jarvis.db.pre-v1.bak");
    rusqlite::Connection::open(db)
        .unwrap()
        .backup("main", &snapshot, rusqlite::backup::NO_PROGRESS)
        .unwrap();
    let backup = available(dir).unwrap().pop().unwrap();
    let expected = fs::read(&snapshot).unwrap();
    let timeout = Duration::from_secs(8);
    let (opened, ready) = channel();
    let (release, resume) = channel();
    let (restored, result) = channel();
    spawn_recovery(&sup, move || {
        let reader = fs::File::open(snapshot).unwrap();
        opened.send(()).unwrap();
        resume.recv_timeout(timeout).unwrap();
        let recovered = backup.restore_copy().unwrap();
        drop(reader);
        restored.send(recovered).unwrap();
    })
    .unwrap();
    ready.recv_timeout(timeout).unwrap();

    // Both operations finish while recovery still holds the snapshot open.
    let source = dir.join("attachment.txt");
    fs::write(&source, b"fixture").unwrap();
    let upload = uploads::copy_file(dir, "team", &source).unwrap();
    sup.record_learning_sys_sample(&Snapshot::default());
    let (closing, started) = channel();
    let (closed, returned) = channel();
    let shutdown = std::thread::spawn(move || {
        closing.send(()).unwrap();
        sup.stop_all_and_wait(timeout);
        closed.send(()).unwrap();
    });
    started.recv_timeout(timeout).unwrap();
    let early = returned.recv_timeout(Duration::from_millis(250));
    release.send(()).unwrap();
    let recovered = result.recv_timeout(timeout).unwrap();
    shutdown.join().unwrap();

    assert_eq!(fs::read(recovered.folder.join("jarvis.db")).unwrap(), expected);
    assert_eq!(fs::read(upload).unwrap(), b"fixture");
    let (learning, _) = learning_db_path_for(dir);
    let samples: i64 = rusqlite::Connection::open(learning)
        .unwrap()
        .query_row("SELECT count(*) FROM learn_events WHERE kind='sys'", [], |row| row.get(0))
        .unwrap();
    assert_eq!(samples, 1);
    tmp.close().unwrap();
    assert_eq!(early, Err(RecvTimeoutError::Timeout), "shutdown returned while recovery held the backup");
    returned.recv_timeout(timeout).unwrap();
}
