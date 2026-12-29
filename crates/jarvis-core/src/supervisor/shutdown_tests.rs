//! Real team rows and queued messages, with no child process or live provider.
use super::*;
use crate::delegation;

mod auto;
mod revision;
mod update;

struct Turn {
    lead: Member,
    pending: String,
    owner_stopped: bool,
    cancelled: Arc<AtomicBool>,
    quick_cancelled: Arc<AtomicBool>,
}

impl Turn {
    fn stopped(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst) && self.quick_cancelled.load(Ordering::SeqCst)
    }
}

fn active_teams(dir: &Path) -> (Store, Supervisor, Vec<Turn>) {
    let db = dir.join("jarvis.db");
    let mut store = Store::open(&db).unwrap();
    let sup = Supervisor::new(db, dir.into(), "fixture".into(), Arc::new(|_| {
        Some(CliCommand::plain("fake-cli"))
    }));
    let mut turns = Vec::new();
    for n in 0..12 {
        let team = Team {
            id: new_id(),
            name: format!("Shutdown fixture {n}"),
            project_path: dir.display().to_string(),
            description: String::new(),
            permission_mode: PermissionMode::Ask,
            isolate_plugins: true,
            created_at: now_ms(),
        };
        let mut lead = Member::new(&team.id, "lead", true);
        lead.model = "fixture".into();
        store.create_team(&team, std::slice::from_ref(&lead)).unwrap();
        sup.launch(&team.id, LaunchOptions::default()).unwrap();
        let pending = store.send_owner_message(&team.id, "lead", "Keep this request").unwrap();
        store.update_runtime(&lead.id, |rt| rt.status = RunStatus::Working).unwrap();
        // A prior explicit stop must survive exit. Other teams retain their ability to resume.
        let owner_stopped = n == 0;
        delegation::set_owner_stopped(&store, &team.id, owner_stopped).unwrap();
        let cancelled = Arc::new(AtomicBool::new(false));
        let quick_cancelled = Arc::new(AtomicBool::new(false));
        let mut inner = sup.inner.lock().unwrap();
        inner.running.insert(lead.id.clone(), Running {
            team: team.id.clone(), pid: None, token: 1, cancelled: cancelled.clone(),
        });
        inner.quick_running.insert(team.id, QuickRunning {
            pid: None, token: 2, cancelled: quick_cancelled.clone(), msg_id: new_id(),
        });
        turns.push(Turn { lead, pending: pending.id, owner_stopped, cancelled, quick_cancelled });
    }
    assert_eq!(sup.launched_teams().len(), 12);
    (store, sup, turns)
}

fn assert_stopped(store: &Store, sup: &Supervisor, turns: &[Turn]) {
    assert_eq!(turns.iter().filter(|turn| turn.stopped()).count(), 12, "teams cancelled");
    assert!(sup.launched_teams().is_empty());
    {
        let inner = sup.inner.lock().unwrap();
        assert!(inner.running.is_empty() && inner.quick_running.is_empty());
    }
    for turn in turns {
        let pending = store.pending_inbox(&turn.lead.id).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, turn.pending);
        assert_eq!(delegation::is_owner_stopped(store, &turn.lead.team_id), turn.owner_stopped);
        assert_eq!(store.runtime(&turn.lead.id).status, RunStatus::Offline);
    }
}

#[test]
fn shutdown_cancels_twelve_teams_when_start_key_cleanup_fails() {
    let tmp = tempfile::tempdir().unwrap();
    let (store, sup, turns) = active_teams(tmp.path());
    let other = tempfile::tempdir().unwrap();
    let (other_store, other_sup, unrelated) = active_teams(other.path());
    store.conn().execute_batch(
        "CREATE TRIGGER reject_start_cleanup BEFORE INSERT ON meta
         WHEN NEW.key GLOB 'anton_start:*'
         BEGIN SELECT RAISE(ABORT, 'fixture rejected start cleanup'); END;"
    ).unwrap();
    assert!(store.set_meta(&delegation::start_key(&turns[0].lead.team_id), "").is_err());
    sup.stop_all_and_wait(Duration::from_millis(100));
    assert_eq!(other_sup.launched_teams().len(), 12);
    for turn in &unrelated {
        assert!(!turn.cancelled.load(Ordering::SeqCst));
        assert!(!turn.quick_cancelled.load(Ordering::SeqCst));
    }
    other_sup.stop_all_and_wait(Duration::from_secs(3));
    assert_stopped(&other_store, &other_sup, &unrelated);
    drop(other_store);
    other.close().unwrap();
    assert_stopped(&store, &sup, &turns);
    drop(store);
    tmp.close().unwrap();
}

#[test]
fn shutdown_cancels_twelve_teams_before_the_database_writer_releases() {
    let tmp = tempfile::tempdir().unwrap();
    let (store, sup, turns) = active_teams(tmp.path());
    store.conn().execute_batch("BEGIN IMMEDIATE").unwrap();
    let (started, ready) = std::sync::mpsc::sync_channel(0);
    let worker = sup.clone();
    let shutdown = std::thread::spawn(move || {
        started.send(()).unwrap();
        worker.stop_all_and_wait(Duration::from_secs(3));
    });
    ready.recv_timeout(Duration::from_secs(5)).unwrap();
    let start = Instant::now();
    while !turns.iter().all(Turn::stopped) && start.elapsed() < Duration::from_secs(1) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let cancelled = turns.iter().filter(|turn| turn.stopped()).count();
    eprintln!("teams cancelled before releasing writer: {cancelled}/12 in {:?}", start.elapsed());
    store.conn().execute_batch("ROLLBACK").unwrap();
    shutdown.join().unwrap();
    assert_eq!(cancelled, 12, "a writer blocked cancellation");
    assert_stopped(&store, &sup, &turns);
    drop(store);
    tmp.close().unwrap();
}

#[test]
fn desktop_shutdown_rejects_a_device_start_suspended_in_preflight() {
    let tmp = tempfile::tempdir().unwrap();
    let (store, sup, mut turns) = active_teams(tmp.path());
    let team = turns[1].lead.team_id.clone();
    sup.stop(&team).unwrap();
    turns[1].owner_stopped = true;
    let mut device = sup.clone();
    let (resolving, entered) = std::sync::mpsc::channel();
    let (release, resume) = std::sync::mpsc::channel();
    let resume = Mutex::new(resume);
    device.resolver = Arc::new(move |_| {
        resolving.send(()).unwrap();
        resume.lock().unwrap().recv_timeout(Duration::from_secs(8)).unwrap();
        Some(CliCommand::plain("fake-cli"))
    });
    let launch = std::thread::spawn(move || {
        device.start_from_device(&team, Some("Must not be queued after exit".into()))
    });
    entered.recv_timeout(Duration::from_secs(5)).unwrap();
    sup.shutdown(Duration::from_millis(100));
    release.send(()).unwrap();
    let result = launch.join().unwrap();
    assert!(result.is_err(), "preflight admitted a team after desktop exit");
    assert_stopped(&store, &sup, &turns);
    drop(store);
    tmp.close().unwrap();
}

#[test]
fn desktop_shutdown_disconnects_the_ticker_but_normal_stop_all_is_reusable() {
    use std::sync::mpsc::TryRecvError;
    let tmp = tempfile::tempdir().unwrap();
    let (store, sup, turns) = active_teams(tmp.path());
    let team = &turns[1].lead.team_id;
    let wake = sup.subscribe_work();
    sup.stop_all();
    sup.launch_automatically(team).unwrap();
    assert!(sup.is_launched(team));
    sup.signal_work();
    assert_eq!(wake.try_recv(), Ok(()));

    sup.shutdown(Duration::from_secs(2));
    assert_eq!(wake.try_recv(), Err(TryRecvError::Disconnected), "ticker still subscribed");
    assert_eq!(sup.subscribe_work().try_recv(), Err(TryRecvError::Disconnected));
    assert!(sup.launch(team, LaunchOptions::default()).is_err());
    assert!(sup.launch_automatically(team).is_err());
    assert!(!sup.is_launched(team));
    // The last UI frame can still have an explicit owner stop to persist.
    sup.stop(team).unwrap();
    assert!(delegation::is_owner_stopped(&store, team));
    drop(store);
    tmp.close().unwrap();
}
