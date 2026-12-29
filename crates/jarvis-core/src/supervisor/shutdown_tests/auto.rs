use super::*;
use crate::assistant;

fn close_during_handoff(stop_requested: bool) {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("jarvis.db");
    let mut store = Store::open(&db).unwrap();
    assistant::ensure(&mut store, tmp.path()).unwrap();
    let team = Team {
        id: new_id(),
        name: "Delayed handoff".into(),
        project_path: tmp.path().display().to_string(),
        description: String::new(),
        permission_mode: PermissionMode::Ask,
        isolate_plugins: true,
        created_at: now_ms(),
    };
    let lead = Member::new(&team.id, "lead", true);
    store.create_team(&team, std::slice::from_ref(&lead)).unwrap();
    let sup = Supervisor::new(db.clone(), tmp.path().into(), "fixture".into(), Arc::new(|_| {
        Some(CliCommand::plain("fake-cli"))
    }));
    sup.launch(assistant::ID, LaunchOptions::default()).unwrap();
    delegation::delegate(&mut store, &team.name, "Review the plan", None).unwrap();
    let original = store.pending_inbox(&lead.id).unwrap();
    assert_eq!(original.len(), 1);
    assert_eq!(delegation::requested_starts(&store).unwrap(), [team.id.clone()]);
    assert!(store.messages(assistant::ID, 10).unwrap().is_empty());

    let (resolving, entered) = std::sync::mpsc::channel();
    let (release, resume) = std::sync::mpsc::channel();
    let mut ticker = sup.clone();
    let resume = Mutex::new(resume);
    ticker.resolver = Arc::new(move |_| {
        resolving.send(()).unwrap();
        resume.lock().unwrap().recv_timeout(Duration::from_secs(8)).unwrap();
        Some(CliCommand::plain("fake-cli"))
    });
    let pass = std::thread::spawn(move || ticker.tick_at(now_ms()));
    entered.recv_timeout(Duration::from_secs(5)).unwrap();
    sup.shutdown(Duration::from_millis(100));
    if stop_requested {
        // A later owner action has its own supervisor and the same synthetic
        // profile, independent of the old ticker's per-team transition mutex.
        let owner = Supervisor::new(db, tmp.path().into(), "fixture".into(), Arc::new(|_| None));
        owner.stop(&team.id).unwrap();
    }
    // The process may exit before a blocked provider ever returns.
    let durable_at_exit = delegation::requested_starts(&store).unwrap();
    release.send(()).unwrap();
    pass.join().unwrap().unwrap();
    sup.stop_all_and_wait(Duration::from_secs(20));
    sup.tick_at(now_ms()).unwrap();
    assert!(sup.launched_teams().is_empty(), "a late tick reopened a team");
    assert_eq!(store.runtime(&lead.id).status, RunStatus::Offline);
    let pending = store.pending_inbox(&lead.id).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, original[0].id);
    assert_eq!(delegation::is_owner_stopped(&store, &team.id), stop_requested);
    let expected = if stop_requested { Vec::new() } else { vec![team.id] };
    assert_eq!(durable_at_exit, expected, "wrong pending start at exit");
    assert_eq!(delegation::requested_starts(&store).unwrap(), expected, "wrong pending start after exit");
    assert!(store.messages(assistant::ID, 10).unwrap().is_empty(), "closing surfaced a false startup error");
    drop(store);
    tmp.close().unwrap();
}

#[test]
fn exit_keeps_the_pending_start_with_the_original_request() {
    close_during_handoff(false);
}

#[test]
fn exit_respects_a_later_owner_stop_without_a_false_error() {
    close_during_handoff(true);
}
