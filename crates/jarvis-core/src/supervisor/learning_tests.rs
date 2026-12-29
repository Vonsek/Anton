use super::{learning_db_path_for, Supervisor, PENDING_LEARNING};
use crate::model::TaskStatus::{self, Done, InProgress, Review, Todo};
use crate::model::{now_ms, Member, PermissionMode, RunStatus, Task, Team};
use crate::store::Store;
use rusqlite::Connection;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn profile() -> (tempfile::TempDir, Store, Supervisor, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("jarvis.db");
    let store = Store::open(&path).unwrap();
    let supervisor = Supervisor::new(
        path,
        dir.path().into(),
        "fixture".into(),
        Arc::new(|_| None),
    );
    let (learn, _) = learning_db_path_for(dir.path());
    assert!(learn.starts_with(dir.path()));
    drop(jarvis_learning::LearnStore::open(&learn).unwrap());
    (dir, store, supervisor, Connection::open(learn).unwrap())
}

type Transition = (String, String, String, String, i64);

fn transitions(db: &Connection) -> Vec<Transition> {
    db.prepare(
        "SELECT team_id, task_id, from_status, to_status, retries
         FROM learn_events WHERE kind='task' ORDER BY id",
    )
    .unwrap()
    .query_map([], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
    })
    .unwrap()
    .collect::<rusqlite::Result<_>>()
    .unwrap()
}

fn board(store: &mut Store) -> Task {
    let team = Team {
        id: "board".into(),
        name: "Atlas".into(),
        description: String::new(),
        project_path: String::new(),
        permission_mode: PermissionMode::Ask,
        isolate_plugins: false,
        created_at: now_ms(),
    };
    store
        .create_team(
            &team,
            &[
                Member::new(&team.id, "lead", true),
                Member::new(&team.id, "dev", false),
            ],
        )
        .unwrap();
    store
        .create_task(
            &team.id,
            "Private title",
            "Private description",
            Some("dev"),
            "lead",
        )
        .unwrap()
}

fn queued_rows(store: &Store) -> Option<usize> {
    let installed: bool = store
        .conn()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='task_learning_outbox')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    installed.then(|| {
        let count: i64 = store
            .conn()
            .query_row("SELECT COUNT(*) FROM task_learning_outbox", [], |row| {
                row.get(0)
            })
            .unwrap();
        usize::try_from(count).unwrap()
    })
}

fn restart(dir: &tempfile::TempDir) -> Supervisor {
    Supervisor::new(
        dir.path().join("jarvis.db"),
        dir.path().into(),
        "fixture".into(),
        Arc::new(|_| None),
    )
}

#[test]
fn durable_restart_resumes_a_locked_backlog_in_order() {
    let (dir, mut store, supervisor, learning) = profile();
    let task = board(&mut store);
    learning.execute_batch("BEGIN IMMEDIATE").unwrap();
    let mut expected = Vec::<Transition>::new();
    let mut previous = Todo;
    for rejection in 1..=32 {
        for (next, count) in [(Review, rejection - 1), (InProgress, rejection)] {
            store.set_task_status(&task.id, next).unwrap();
            expected.push((
                task.team_id.clone(),
                task.id.clone(),
                previous.as_str().into(),
                next.as_str().into(),
                count,
            ));
            previous = next;
        }
    }
    supervisor.shutdown(Duration::from_secs(2));
    let worker_left = PENDING_LEARNING
        .lock()
        .unwrap()
        .keys()
        .any(|p| p.starts_with(dir.path()));
    let pending = queued_rows(&store);
    drop((supervisor, store));
    learning.execute_batch("ROLLBACK").unwrap();
    let reopened = restart(&dir);
    reopened.stop_all_and_wait(Duration::from_secs(8));
    let recovered = transitions(&learning);
    println!(
        "Locked restart: worker left {worker_left}, persisted {pending:?}, replayed {}/64",
        recovered.len()
    );
    assert!(
        !worker_left,
        "shutdown retained a writer for an unavailable sink"
    );
    assert_eq!(pending, Some(expected.len()));
    assert_eq!(recovered, expected);
    assert_eq!(queued_rows(&reopened.store().unwrap()), Some(0));
}

#[test]
fn durable_shutdown_stops_a_writer_registered_after_team_cancellation() {
    let (dir, mut store, supervisor, learning) = profile();
    let card = board(&mut store);
    let reader = Store::open_reader(store.path(), Duration::from_secs(1)).unwrap();
    learning.execute_batch("BEGIN IMMEDIATE").unwrap();
    // stop_all drains launched teams only after shutdown has signalled the
    // existing learner. Delay a tracked commit until that exact boundary.
    supervisor
        .inner
        .lock()
        .unwrap()
        .launched
        .insert(card.team_id.clone());
    let running = supervisor.clone();
    let (written, committed) = std::sync::mpsc::channel();
    supervisor.spawn_worker(move || {
        let deadline = Instant::now() + Duration::from_secs(4);
        while running.is_launched(&card.team_id) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!running.is_launched(&card.team_id));
        assert!(running.inner.lock().unwrap().shutting_down);
        store.set_task_status(&card.id, InProgress).unwrap();
        written.send(()).unwrap();
    });
    let started = Instant::now();
    // Leave room for a slow disk, but less than the eight seconds an uncancelled writer retries.
    supervisor.shutdown(Duration::from_secs(5));
    let elapsed = started.elapsed();
    let submitted = committed.try_recv();
    let active = PENDING_LEARNING.lock().unwrap().contains_key(reader.path());
    let pending = queued_rows(&reader);
    learning.execute_batch("ROLLBACK").unwrap();
    supervisor.stop_all_and_wait(Duration::from_secs(4));
    drop((supervisor, reader));
    let restarted = restart(&dir);
    restarted.stop_all_and_wait(Duration::from_secs(4));
    println!("Late learner at shutdown: active {active}, persisted {pending:?}, exit {elapsed:?}");
    assert_eq!(submitted, Ok(()), "the late worker did not actually commit");
    assert_eq!(pending, Some(1));
    assert!(
        !active,
        "a late learning writer retained the closed profile"
    );
    assert_eq!(transitions(&learning).len(), 1);
    assert_eq!(queued_rows(&restarted.store().unwrap()), Some(0));
}

#[test]
fn durable_shutdown_without_a_writer_returns_before_the_timeout() {
    let (_dir, store, supervisor, _learning) = profile();
    assert_eq!(queued_rows(&store), Some(0));
    let started = Instant::now();
    supervisor.shutdown(Duration::from_secs(2));
    let elapsed = started.elapsed();
    println!("Idle profile exit {elapsed:?}");
    assert!(elapsed < Duration::from_secs(1));
    assert!(!PENDING_LEARNING.lock().unwrap().contains_key(store.path()));
}

#[test]
fn durable_restart_after_sink_commit_before_ack_does_not_duplicate() {
    let (dir, mut store, supervisor, learning) = profile();
    let task = board(&mut store);
    learning.execute_batch("BEGIN IMMEDIATE").unwrap();
    store.set_task_status(&task.id, InProgress).unwrap();
    // Let the sink commit, but make the source unavailable for an ACK.
    store.conn().execute_batch("BEGIN IMMEDIATE").unwrap();
    learning.execute_batch("ROLLBACK").unwrap();
    let deadline = Instant::now() + Duration::from_secs(4);
    while transitions(&learning).is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    let before = transitions(&learning);
    supervisor.shutdown(Duration::from_secs(2));
    let pending = queued_rows(&store);
    store.conn().execute_batch("ROLLBACK").unwrap();
    drop((supervisor, store));
    let reopened = restart(&dir);
    reopened.stop_all_and_wait(Duration::from_secs(5));
    assert_eq!(before.len(), 1, "sink must not wait on a source writer");
    assert_eq!(
        pending,
        Some(1),
        "source row must survive until acknowledged"
    );
    assert_eq!(
        transitions(&learning),
        before,
        "sink replay duplicated a row"
    );
    assert_eq!(queued_rows(&reopened.store().unwrap()), Some(0));
}

#[test]
fn durable_restart_upgrades_only_writable_profiles_without_backfilling_history() {
    let (dir, mut store, supervisor, learning) = profile();
    let task = board(&mut store);
    let path = store.path().to_owned();
    store
        .conn()
        .execute_batch(
            "DROP TRIGGER IF EXISTS queue_task_learning;
         DROP TABLE IF EXISTS task_learning_outbox;
         UPDATE tasks SET status='in_progress';",
        )
        .unwrap();
    learning
        .execute_batch(
            "DROP TRIGGER IF EXISTS purge_task_receipt;
         DROP TABLE IF EXISTS learn_task_receipts;",
        )
        .unwrap();
    learning
        .execute(
            "INSERT INTO learn_events(ts,kind,team_id,task_id,from_status,to_status,retries)
         VALUES(?1,'task',?2,?3,'todo','in_progress',0)",
            rusqlite::params![now_ms(), task.team_id, task.id],
        )
        .unwrap();
    drop((store, supervisor));
    let reader = Store::open_reader(&path, Duration::from_secs(1)).unwrap();
    assert_eq!(
        queued_rows(&reader),
        None,
        "a read-only open must not migrate"
    );
    drop(reader);
    let store = Store::open(&path).unwrap();
    assert_eq!(queued_rows(&store), Some(0), "old cards are not new events");
    assert_eq!(store.task(&task.id).unwrap().status, InProgress);
    store.set_task_status(&task.id, Review).unwrap();
    let reopened = restart(&dir);
    reopened.stop_all_and_wait(Duration::from_secs(5));
    let expected: [Transition; 2] = [
        (
            task.team_id.clone(),
            task.id.clone(),
            "todo".into(),
            "in_progress".into(),
            0,
        ),
        (
            task.team_id,
            task.id,
            "in_progress".into(),
            "review".into(),
            0,
        ),
    ];
    assert_eq!(transitions(&learning), expected);
    assert_eq!(queued_rows(&store), Some(0));
}

#[test]
fn durable_outer_rollback_records_no_phantom_transitions() {
    let (_dir, mut store, supervisor, learning) = profile();
    let mut task = board(&mut store);
    let tx = store.conn().unchecked_transaction().unwrap();
    store.set_task_status(&task.id, InProgress).unwrap();
    task.status = Review;
    store.update_task(&task).unwrap();
    tx.rollback().unwrap();
    supervisor.stop_all_and_wait(Duration::from_secs(5));
    assert_eq!(store.task(&task.id).unwrap().status, Todo);
    let seen = transitions(&learning);
    assert!(
        seen.is_empty(),
        "rolled-back edits reached learning: {seen:?}"
    );
}

#[test]
fn durable_checked_agent_status_is_recorded_once() {
    let (_dir, mut store, supervisor, learning) = profile();
    let mut task = board(&mut store);
    task.status = InProgress;
    store.update_task_checked(&task, "dev", true).unwrap();
    task.title = "Renamed without another transition".into();
    store.update_task_checked(&task, "dev", true).unwrap();
    supervisor.stop_all_and_wait(Duration::from_secs(5));
    let expected: Transition = (
        task.team_id,
        task.id,
        "todo".into(),
        "in_progress".into(),
        0,
    );
    assert_eq!(transitions(&learning), [expected]);
}

#[test]
fn durable_watched_goal_reopening_is_recorded_once() {
    let (_dir, mut store, supervisor, learning) = profile();
    let task = board(&mut store);
    let qa = Member::new(&task.team_id, "QA", false);
    store.add_member(&qa).unwrap();
    store
        .update_runtime(&qa.id, |run| run.status = RunStatus::Idle)
        .unwrap();
    crate::roadmap::execute(
        &store,
        "set_roadmap",
        &serde_json::json!({
            "title":"Ship", "team":task.team_id, "milestones":[
                {"title":"Compile", "acceptance":"Works locally",
                 "tasks":[{"team":task.team_id,"number":task.number}]}
            ]
        }),
    )
    .unwrap();
    store.conn().execute(
        "INSERT INTO org_goal_watch(goal_id) SELECT id FROM org_goals WHERE owner=?1 AND level=0",
        [&task.team_id],
    ).unwrap();
    store.set_task_status(&task.id, Done).unwrap();
    supervisor.stop_all_and_wait(Duration::from_secs(5));
    let watched = std::slice::from_ref(&task.team_id);
    assert_eq!(crate::roadmap::watch::check(&store, watched).unwrap(), 1);
    assert_eq!(store.task(&task.id).unwrap().status, Review);
    supervisor.stop_all_and_wait(Duration::from_secs(5));
    let expected: [Transition; 2] = [
        (
            task.team_id.clone(),
            task.id.clone(),
            "todo".into(),
            "done".into(),
            0,
        ),
        (task.team_id, task.id, "done".into(), "review".into(), 0),
    ];
    assert_eq!(transitions(&learning), expected);
}

/// Seed the starting states without recording the fixture itself as work.
pub(super) fn seed_tasks(
    store: &mut Store,
    team_id: &str,
    tasks: &[(&str, i64)],
    initial: TaskStatus,
) {
    let team = Team {
        id: team_id.into(),
        name: team_id.into(),
        description: String::new(),
        project_path: String::new(),
        permission_mode: PermissionMode::Ask,
        isolate_plugins: false,
        created_at: now_ms(),
    };
    store
        .create_team(&team, &[Member::new(team_id, "lead", true)])
        .unwrap();
    for (task, number) in tasks {
        store.conn().execute(
            "INSERT INTO tasks(id,team_id,number,title,description,status,assignee,created_by,created_at,updated_at)
             VALUES(?1,?2,?3,'Card','',?4,NULL,'lead',1,1)",
            rusqlite::params![task,team_id,number,initial.as_str()]
        ).unwrap();
    }
}

#[test]
fn repeated_concurrent_bursts_keep_each_tasks_order_and_release_the_profile() {
    let (dir, mut store, supervisor, db) = profile();
    let tasks = [("one", 1), ("two", 2), ("three", 3), ("four", 4)];
    seed_tasks(&mut store, "A", &tasks, InProgress);
    for _ in 0..3 {
        let start = Arc::new(std::sync::Barrier::new(tasks.len()));
        let mut producers = Vec::new();
        for (task, _) in tasks {
            let source = Store::open_delivery(store.path(), Arc::default()).unwrap();
            let start = start.clone();
            producers.push(std::thread::spawn(move || {
                start.wait();
                for to in [Review, InProgress] {
                    source.set_task_status(task, to).unwrap();
                }
            }));
        }
        for producer in producers {
            producer.join().unwrap();
        }
        supervisor.stop_all_and_wait(Duration::from_secs(5));
        assert!(!PENDING_LEARNING.lock().unwrap().contains_key(store.path()));
    }
    let rows = transitions(&db);
    drop((db, supervisor, store));
    dir.close().unwrap();
    assert_eq!(rows.len(), 24);
    for (task, _) in tasks {
        let actual: Vec<_> = rows
            .iter()
            .filter(|row| row.1 == task)
            .map(|row| (row.3.as_str(), row.4))
            .collect();
        assert_eq!(
            actual,
            [
                ("review", 0),
                ("in_progress", 1),
                ("review", 1),
                ("in_progress", 2),
                ("review", 2),
                ("in_progress", 3)
            ]
        );
    }
}

#[test]
fn the_learner_never_holds_the_board_while_it_waits_for_the_disk() {
    let (_dir, store, _supervisor, _learning) = profile();
    let source = super::learning::open_source(store.path(), &Arc::default()).unwrap();
    let mode: i64 = source.conn().query_row("PRAGMA synchronous", [], |r| r.get(0)).unwrap();
    assert_eq!(mode, 1, "NORMAL, like every other connection to the board");
}

#[test]
fn locked_profile_preserves_order_without_holding_up_another_profile() {
    const TASKS: [(&str, i64); 3] = [("one", 1), ("two", 2), ("three", 3)];
    const STEPS: [(TaskStatus, TaskStatus, i64); 4] = [
        (Todo, Review, 0),
        (Review, InProgress, 1),
        (InProgress, Review, 1),
        (Review, Done, 1),
    ];
    let (dir_a, mut a, supervisor_a, db_a) = profile();
    let (dir_b, mut b, supervisor_b, db_b) = profile();
    seed_tasks(&mut a, "A", &TASKS, Todo);
    seed_tasks(&mut b, "B", &[("one", 1)], Review);
    let reader = Store::open_reader(a.path(), Duration::from_secs(1)).unwrap();
    db_a.execute_batch("BEGIN IMMEDIATE").unwrap();
    let start = Instant::now();
    // The test thread can always release the lock, even if a queue starts
    // blocking producers instead of handling a burst in the background.
    let producer = std::thread::spawn(move || {
        let started = Instant::now();
        for (task, _) in TASKS {
            for (_, to, _) in STEPS {
                a.set_task_status(task, to).unwrap();
            }
        }
        // Same task ID, different profile. B has no rejected reviews.
        b.set_task_status("one", Done).unwrap();
        started.elapsed()
    });

    // Hold A for multiple 250 ms SQLite busy timeouts, including when B
    // finishes right away. Release it before asserting or waiting for drain.
    let mut b_visible = None;
    while start.elapsed() < Duration::from_secs(1) {
        if b_visible.is_none() && !transitions(&db_b).is_empty() {
            b_visible = Some(start.elapsed());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let pending = queued_rows(&reader).unwrap();
    db_a.execute_batch("ROLLBACK").unwrap();
    let submitted = producer.join().unwrap();
    supervisor_a.stop_all_and_wait(Duration::from_secs(5));
    supervisor_b.stop_all_and_wait(Duration::from_secs(5));
    let saved_a = transitions(&db_a);
    let saved_b = transitions(&db_b);
    println!(
        "Learning, 1 s profile A lock: submit 13 in {submitted:?}, B visible during lock {b_visible:?}, A pending {pending}, drained A {}/12, B {}/1",
        saved_a.len(), saved_b.len()
    );
    drop((reader, db_a, db_b, supervisor_a, supervisor_b));
    dir_a.close().unwrap();
    dir_b.close().unwrap();

    assert!(
        submitted < Duration::from_millis(500),
        "producer waited on learning storage"
    );
    assert!(b_visible.is_some(), "unrelated profile B stalled behind A");
    assert_eq!(
        pending, 12,
        "a busy learner must retain each pending transition"
    );
    let mut expected: Vec<Transition> = Vec::new();
    for (task, _) in TASKS {
        for (from, to, retries) in STEPS {
            expected.push((
                "A".into(),
                task.into(),
                from.as_str().into(),
                to.as_str().into(),
                retries,
            ));
        }
    }
    assert_eq!(
        saved_a, expected,
        "source order, review counts and every row must survive"
    );
    let sentinel: Transition = ("B".into(), "one".into(), "review".into(), "done".into(), 0);
    assert_eq!(saved_b, [sentinel]);
}

#[test]
fn an_older_list_of_lessons_never_replaces_a_newer_one() {
    use crate::assistant;
    use std::sync::atomic::{AtomicBool, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("jarvis.db");
    let mut store = Store::open(&path).unwrap();
    assistant::ensure(&mut store, dir.path()).unwrap();
    store.post_display_message(assistant::ID, crate::model::USER, assistant::NAME, "Never use red buttons").unwrap();
    // The supervisor reads earlier messages once when it starts.
    let sup = Supervisor::new(path, dir.path().into(), "fixture".into(), Arc::new(|_| None));
    let end = Arc::new(AtomicBool::new(false));
    // The engine reads the list again and again.
    let engine = std::thread::spawn({
        let (sup, end) = (sup.clone(), end.clone());
        move || while !end.load(Ordering::SeqCst) {
            sup.update_observations().unwrap();
            std::thread::sleep(Duration::from_millis(1));
        }
    });
    let mut old = None;
    for round in 0..50 {
        let text = format!("Rule {round}");
        sup.change_lessons(|s| {
            s.conn().execute("UPDATE owner_lessons SET text=?1", [&text])?;
            Ok(())
        }).unwrap();
        for _ in 0..3 {
            let shown = sup.observations().suggested[0].text.clone();
            if shown != text { old = Some((shown, text.clone())); }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    end.store(true, Ordering::SeqCst);
    engine.join().unwrap();
    assert_eq!(old, None, "an older list came back on screen");
}
