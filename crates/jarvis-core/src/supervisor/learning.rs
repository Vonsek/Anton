//! The board transaction is the durable FIFO. Only a wake-up and cancellation
//! flag live in memory per active profile, even while the learner is locked.
use super::{learning_db_path_for, report_learning_write};
use crate::lock::Mutex;
use crate::model::TaskStatus;
use crate::store::Store;
use anyhow::{Context, Result};
use jarvis_learning::{LearnEvent, LearnStore};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

pub(super) struct Wake {
    again: bool,
    cancelled: Arc<AtomicBool>,
}

pub(super) static PENDING_LEARNING: LazyLock<Mutex<HashMap<PathBuf, Wake>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(crate) fn install(store: &Store) -> Result<()> {
    if store.path() != Path::new(":memory:") {
        store.conn().execute_batch(include_str!("learning.sql"))?;
    }
    Ok(())
}

/// Recover work from earlier processes and transactions committed by a caller.
pub(crate) fn resume(store: &Store) {
    if store.path() == Path::new(":memory:") || !store.conn().is_autocommit() {
        return;
    }
    if let Err(error) = crate::lessons::learn_from_history(store) {
        eprintln!("Lessons from history: {error:#}");
    }
    if let Err(error) = crate::brain::taught::learn_from_history(store) {
        eprintln!("Corrections from history: {error:#}");
    }
    match store.conn().query_row(
        "SELECT EXISTS(SELECT 1 FROM task_learning_outbox)",
        [],
        |r| r.get::<_, bool>(0),
    ) {
        Ok(true) => wake(store),
        Ok(false) => {}
        Err(error) => report_learning_write(None, None, Err(error.into())),
    }
}

pub(crate) fn wake(store: &Store) {
    let path = store.path();
    if path == Path::new(":memory:")
        || !store.conn().is_autocommit()
        || path.parent().is_none_or(|dir| dir.as_os_str().is_empty())
    {
        return;
    }
    let mut pending = PENDING_LEARNING.lock().unwrap();
    if let Some(worker) = pending.get_mut(path) {
        worker.again = true;
        return;
    }
    let cancelled = Arc::new(AtomicBool::new(false));
    pending.insert(
        path.to_owned(),
        Wake {
            again: false,
            cancelled: cancelled.clone(),
        },
    );
    drop(pending);
    let db = path.to_owned();
    if let Err(error) = crate::background::run(move || run(db, cancelled)) {
        PENDING_LEARNING.lock().unwrap().remove(path);
        report_learning_write(None, None, Err(error.into()));
    }
}

pub(super) fn request_stop(db: &Path) {
    if let Some(worker) = PENDING_LEARNING.lock().unwrap().get(db) {
        worker.cancelled.store(true, Ordering::Release);
    }
}

fn run(db: PathBuf, cancelled: Arc<AtomicBool>) {
    loop {
        // Drain drops both SQLite handles before we signal shutdown. A commit
        // landing between the empty SELECT and close sets 'again' under lock.
        let result = drain(&db, &cancelled);
        let succeeded = result.is_ok();
        report_learning_write(None, None, result);
        let mut pending = PENDING_LEARNING.lock().unwrap();
        let worker = pending.get_mut(&db).unwrap();
        if !succeeded || !worker.again || cancelled.load(Ordering::Acquire) {
            pending.remove(&db);
            return;
        }
        worker.again = false;
    }
}

pub(super) fn open_source(db: &Path, cancelled: &Arc<AtomicBool>) -> Result<Store> {
    let source = Store::open_delivery(db, cancelled.clone())?;
    source.conn().busy_timeout(Duration::from_millis(75))?;
    // The default waits for the disk at every commit and holds the write lock meanwhile, so
    // a slow disk made the owner's next click give up. A lost acknowledgment is only replayed.
    source.conn().pragma_update(None, "synchronous", "NORMAL")?;
    Ok(source)
}

fn drain(db: &Path, cancelled: &Arc<AtomicBool>) -> Result<(PathBuf, bool)> {
    let target = learning_db_path_for(db.parent().context("Missing profile directory")?);
    let source = open_source(db, cancelled)?;
    let mut sink = None;
    let mut ack = Vec::new();
    let mut busy_since = None;
    let mut delay = Duration::from_millis(10);
    while !cancelled.load(Ordering::Acquire) {
        let result = if ack.is_empty() {
            write_batch(&source, &target.0, &mut sink, cancelled, &mut ack)
        } else {
            // Retry an unavailable board independently of already committed
            // learning writes. Never hold the board writer across sink I/O.
            acknowledge(&source, &ack).map(|()| {
                ack.clear();
                true
            })
        };
        match result {
            Ok(false) => break,
            Ok(true) => {
                busy_since = None;
                delay = Duration::from_millis(10);
            }
            Err(error) => {
                let busy = matches!(
                    error.downcast_ref::<rusqlite::Error>(),
                    Some(rusqlite::Error::SqliteFailure(code, _))
                       if matches!(code.code, rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
                );
                if !busy
                    || !db.is_file()
                    || busy_since.get_or_insert_with(Instant::now).elapsed()
                        >= Duration::from_secs(8)
                {
                    // The next wake, tick or restart retries the durable head.
                    return Err(error);
                }
                std::thread::sleep(delay);
                delay = (delay * 2).min(Duration::from_millis(100));
            }
        }
    }
    Ok(target)
}

fn write_batch(
    source: &Store,
    target: &Path,
    sink: &mut Option<LearnStore>,
    cancelled: &AtomicBool,
    ack: &mut Vec<Vec<u8>>,
) -> Result<bool> {
    // Drop the read snapshot before any slow sink work, including retries.
    let rows = source
        .conn()
        .prepare(
            "SELECT source_id,changed_at,team_id,task_id,task_number,from_status,to_status
         FROM task_learning_outbox ORDER BY seq LIMIT 32",
        )?
        .query_map([], transition)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if rows.is_empty() {
        return Ok(false);
    }
    if sink.is_none() {
        *sink = Some(LearnStore::open(target)?);
    }
    let sink = sink.as_mut().unwrap();
    for (id, event) in rows {
        if cancelled.load(Ordering::Acquire) {
            return Ok(false);
        }
        if event.from_status != event.to_status {
            sink.record_task_once(&id, event)?;
        }
        ack.push(id);
    }
    Ok(true)
}

fn acknowledge(store: &Store, ids: &[Vec<u8>]) -> Result<()> {
    let tx = rusqlite::Transaction::new_unchecked(
        store.conn(),
        rusqlite::TransactionBehavior::Immediate,
    )?;
    {
        let mut delete = tx.prepare("DELETE FROM task_learning_outbox WHERE source_id=?1")?;
        for id in ids {
            delete.execute([id.as_slice()])?;
        }
    }
    tx.commit()?;
    Ok(())
}

fn transition(row: &rusqlite::Row<'_>) -> rusqlite::Result<(Vec<u8>, LearnEvent)> {
    let from = TaskStatus::parse(&row.get::<_, String>(5)?).unwrap_or_default();
    let to = TaskStatus::parse(&row.get::<_, String>(6)?).unwrap_or_default();
    let verdict = match (from, to) {
        (TaskStatus::Review, TaskStatus::Done) => Some("approved"),
        (TaskStatus::Review, TaskStatus::InProgress | TaskStatus::Todo) => {
            Some("changes_requested")
        }
        (_, TaskStatus::Review) => Some("pending"),
        _ => None,
    };
    let outcome = if to == TaskStatus::Done {
        "done"
    } else if from == TaskStatus::Review {
        "review_rejected"
    } else {
        to.as_str()
    };
    let event = LearnEvent {
        ts: row.get(1)?,
        kind: jarvis_learning::KIND_TASK.into(),
        team_id: row.get(2)?,
        task_id: row.get(3)?,
        task_number: row.get(4)?,
        from_status: Some(from.as_str().to_string()),
        to_status: Some(to.as_str().to_string()),
        outcome: Some(outcome.to_string()),
        reviewer_verdict: verdict.map(str::to_string),
        ..Default::default()
    };
    Ok((row.get(0)?, event))
}
