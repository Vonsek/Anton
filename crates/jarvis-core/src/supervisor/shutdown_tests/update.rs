//! Synthetic supervisor handoff only. Never invoke the updater or start a child.
use super::*;

const BUILD: &str = "0123456789abcdef0123456789abcdef01234567";

fn deny_checkpoint(store: &Store) {
    store.conn().execute_batch(
        "CREATE TRIGGER deny_checkpoint BEFORE INSERT ON meta
         WHEN NEW.key = 'relaunch_after_update'
         BEGIN SELECT RAISE(ABORT, 'fixture blocked checkpoint'); END;"
    ).unwrap();
}

fn assert_running(store: &Store, sup: &Supervisor, turns: &[Turn]) {
    assert_eq!(sup.launched_teams().len(), turns.len(), "update stopped a team without a checkpoint");
    for turn in turns {
        assert!(sup.is_running(&turn.lead.id));
        assert!(!turn.cancelled.load(Ordering::SeqCst));
        assert!(!turn.quick_cancelled.load(Ordering::SeqCst));
        assert_eq!(store.runtime(&turn.lead.id).status, RunStatus::Working);
        assert_eq!(store.pending_inbox(&turn.lead.id).unwrap()[0].id, turn.pending);
    }
}

fn notes(store: &Store, turn: &Turn) -> Vec<String> {
    let inbox = store.pending_inbox(&turn.lead.id).unwrap();
    assert_eq!(inbox.iter().filter(|msg| msg.id == turn.pending).count(), 1);
    inbox.into_iter().filter(|msg| msg.from == "jarvis").map(|msg| msg.text).collect()
}

#[test]
fn failed_checkpoint_leaves_twelve_teams_running() {
    let tmp = tempfile::tempdir().unwrap();
    let (store, sup, turns) = active_teams(tmp.path());
    deny_checkpoint(&store);
    sup.stop_all_for_update(Some(BUILD.into())).expect_err("checkpoint write was denied");
    assert_running(&store, &sup, &turns);
    assert_eq!(store.get_meta(RELAUNCH_KEY), None);
    store.conn().execute_batch("DROP TRIGGER deny_checkpoint").unwrap();
    sup.stop_all_for_update(Some(BUILD.into())).unwrap();
    assert_stopped(&store, &sup, &turns);
    assert!(store.get_meta(RELAUNCH_KEY).is_some());
}

#[test]
fn a_busy_database_stops_no_team_and_the_next_try_works() {
    let tmp = tempfile::tempdir().unwrap();
    let (store, sup, turns) = active_teams(tmp.path());
    let writer = Store::open(&tmp.path().join("jarvis.db")).unwrap();
    writer.conn().execute_batch("BEGIN IMMEDIATE").unwrap();
    let start = Instant::now();
    let busy = sup.stop_all_for_update(Some(BUILD.into())).unwrap_err();
    assert!(crate::store::is_busy_anyhow(&busy), "{busy:#}");
    assert!(start.elapsed() < Duration::from_secs(8), "the window stood still for {:?}", start.elapsed());
    assert_running(&store, &sup, &turns);
    writer.conn().execute_batch("ROLLBACK").unwrap();
    sup.stop_all_for_update(Some(BUILD.into())).unwrap();
    assert_stopped(&store, &sup, &turns);
}

#[test]
fn failed_acknowledgment_never_duplicates_a_resume_note() {
    let tmp = tempfile::tempdir().unwrap();
    let (store, sup, turns) = active_teams(tmp.path());
    // The restarted process reports the exact build that was installed.
    crate::status::record_running_build(&store, BUILD).unwrap();
    sup.stop_all_for_update(Some(BUILD.into())).unwrap();
    let checkpoint = store.get_meta(RELAUNCH_KEY).unwrap();
    deny_checkpoint(&store);
    let errors = sup.relaunch_after_update(true);
    assert_eq!(store.get_meta(RELAUNCH_KEY).as_deref(), Some(checkpoint.as_str()));
    assert!(turns.iter().all(|turn| notes(&store, turn).is_empty()), "unacknowledged resume note");
    assert!(!errors.is_empty(), "the update did not report the failed acknowledgment");
    store.conn().execute_batch("DROP TRIGGER deny_checkpoint").unwrap();
    // Let recovery start. Deny only the acknowledgment inside the delivery
    // transaction, after both the message and its inbox row have been inserted.
    store.conn().execute_batch(
        "CREATE TRIGGER deny_queued_ack BEFORE INSERT ON meta
         WHEN NEW.key = 'relaunch_after_update' AND EXISTS (
             SELECT 1 FROM messages m JOIN inbox i ON i.message_id = m.id WHERE m.sender = 'jarvis'
         )
         BEGIN SELECT RAISE(ABORT, 'fixture blocked note acknowledgment'); END;"
    ).unwrap();
    assert!(!sup.relaunch_after_update(true).is_empty());
    assert!(turns.iter().all(|turn| notes(&store, turn).is_empty()), "rolled back only the checkpoint");
    store.conn().execute_batch("DROP TRIGGER deny_queued_ack").unwrap();
    assert!(sup.relaunch_after_update(true).is_empty());
    assert!(sup.relaunch_after_update(true).is_empty());
    for turn in &turns {
        let expected = if turn.owner_stopped { vec![] } else { vec![relaunch_note(true)] };
        assert_eq!(notes(&store, turn), expected);
    }
    sup.stop_all();
}

/// The update goes on by itself with a turn that it cut off, so the owner is not asked about it.
#[test]
fn a_turn_that_the_update_cut_off_goes_on_once_with_what_it_was_given() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut store, sup, turns) = active_teams(tmp.path());
    let turn = &turns[1];
    let given = store.send_owner_message(&turn.lead.team_id, "lead", "Do this now").unwrap().id;
    store.mark_delivered(&turn.lead.id, std::slice::from_ref(&given)).unwrap();
    store.set_meta(&format!("running_turn:{}", turn.lead.id), &serde_json::json!({"ids": [given]}).to_string()).unwrap();
    sup.stop_all_for_update(Some(BUILD.into())).unwrap();
    let reopened = Supervisor::new(tmp.path().join("jarvis.db"), tmp.path().into(), "fixture".into(),
        Arc::new(|_| Some(CliCommand::plain("fake-cli"))));
    reopened.recover().unwrap();
    for _ in 0..2 {
        assert!(reopened.relaunch_after_update(false).is_empty());
        assert_eq!(notes(&store, turn), vec![relaunch_note(false)]);
        // The next turn gets it through the guarded prompt.
        assert_eq!(store.pending_inbox(&turn.lead.id).unwrap().iter().filter(|m| m.id == given).count(), 1);
        assert_eq!(store.held_inputs(&turn.lead.id).unwrap(), [given.clone()]);
        assert_eq!(store.running_turn(&turn.lead.id).unwrap(), None);
        assert_eq!(store.runtime(&turn.lead.id).status, RunStatus::Idle);
    }
    reopened.stop_all();
}

#[test]
fn closing_in_the_middle_of_the_relaunch_leaves_the_rest_for_the_next_start() {
    let tmp = tempfile::tempdir().unwrap();
    let (store, sup, turns) = active_teams(tmp.path());
    crate::status::record_running_build(&store, BUILD).unwrap();
    sup.stop_all_for_update(Some(BUILD.into())).unwrap();
    sup.shutdown(Duration::ZERO);
    assert!(sup.relaunch_after_update(true).is_empty(), "closing was told as a team that cannot start");
    let next = Supervisor::new(tmp.path().join("jarvis.db"), tmp.path().into(), "fixture".into(),
        Arc::new(|_| Some(CliCommand::plain("fake-cli"))));
    assert!(next.relaunch_after_update(true).is_empty());
    for turn in &turns {
        assert_eq!(next.is_launched(&turn.lead.team_id), !turn.owner_stopped);
        let expected = if turn.owner_stopped { vec![] } else { vec![relaunch_note(true)] };
        assert_eq!(notes(&store, turn), expected);
    }
    next.stop_all();
}

#[test]
fn partial_rollback_retries_only_the_missing_resume_note() {
    let tmp = tempfile::tempdir().unwrap();
    let (store, sup, turns) = active_teams(tmp.path());
    sup.stop_all_for_update(Some(BUILD.into())).unwrap();
    let blocked = &turns[1];
    store.set_meta("blocked_team", &blocked.lead.team_id).unwrap();
    store.conn().execute_batch(
        "CREATE TRIGGER deny_one_note BEFORE INSERT ON messages
         WHEN NEW.sender = 'jarvis' AND NEW.team_id = (SELECT value FROM meta WHERE key = 'blocked_team')
         BEGIN SELECT RAISE(ABORT, 'fixture blocked one resume note'); END;"
    ).unwrap();
    let errors = sup.relaunch_after_update(false);
    assert!(notes(&store, blocked).is_empty());
    assert_eq!(notes(&store, &turns[2]), vec![relaunch_note(false)]);
    store.conn().execute_batch("DROP TRIGGER deny_one_note").unwrap();
    assert!(sup.relaunch_after_update(true).is_empty());
    assert_eq!(notes(&store, blocked), vec![relaunch_note(false)], "failed swap retried as a successful install");
    assert_eq!(notes(&store, &turns[2]), vec![relaunch_note(false)]);
    assert!(!errors.is_empty());
    sup.stop_all();
}

#[test]
fn another_update_takes_over_what_the_last_one_left() {
    let tmp = tempfile::tempdir().unwrap();
    let (store, sup, turns) = active_teams(tmp.path());
    let pending = serde_json::json!({"teams": ["prior"], "busy": [["prior", "lead"]]}).to_string();
    store.set_meta(RELAUNCH_KEY, &pending).unwrap();
    sup.stop_all_for_update(Some(BUILD.into())).unwrap();
    assert_stopped(&store, &sup, &turns);
    let saved: serde_json::Value = serde_json::from_str(&store.get_meta(RELAUNCH_KEY).unwrap()).unwrap();
    assert_eq!(saved["teams"].as_array().unwrap().len(), turns.len() + 1);
    assert!(saved["busy"].as_array().unwrap().contains(&serde_json::json!(["prior", "lead"])));
    // A damaged list must not stop the next update either.
    store.set_meta(RELAUNCH_KEY, "{broken").unwrap();
    sup.stop_all_for_update(Some(BUILD.into())).unwrap();
}

#[test]
fn a_team_that_cannot_start_does_not_stop_the_next_update() {
    let tmp = tempfile::tempdir().unwrap();
    let (store, sup, turns) = active_teams(tmp.path());
    crate::assistant::ensure(&mut Store::open(&tmp.path().join("jarvis.db")).unwrap(), tmp.path()).unwrap();
    sup.stop_all_for_update(Some(BUILD.into())).unwrap();
    let broken = &turns[1];
    store.conn().execute("UPDATE teams SET project_path=?2 WHERE id=?1",
        [broken.lead.team_id.as_str(), tmp.path().join("gone").to_str().unwrap()]).unwrap();
    let problems = sup.relaunch_after_update(false);
    assert_eq!(problems.iter().map(|p| p.team.as_deref()).collect::<Vec<_>>(), [Some(broken.lead.team_id.as_str())]);
    assert!(!sup.is_launched(&broken.lead.team_id));
    assert_eq!(notes(&store, broken), vec![relaunch_note(false)], "the interrupted agent lost its note");
    assert!(store.messages(crate::assistant::ID, 10).unwrap().iter().any(|m| m.to == USER && m.text.contains("efter uppdateringen")));
    assert_eq!(store.get_meta(RELAUNCH_KEY).as_deref(), Some("{}"));
    assert!(sup.relaunch_after_update(false).is_empty(), "the same team was tried again");
    sup.stop_all_for_update(Some(BUILD.into())).unwrap();
}

#[test]
fn a_newer_checkpoint_survives_preflight_without_a_stale_resume_note() {
    let tmp = tempfile::tempdir().unwrap();
    let (store, sup, turns) = active_teams(tmp.path());
    sup.stop_all_for_update(Some(BUILD.into())).unwrap();
    let db = tmp.path().join("jarvis.db");
    let replacement = serde_json::json!({"teams": ["later"], "busy": []}).to_string();
    let next = replacement.clone();
    let restart = Supervisor::new(db.clone(), tmp.path().into(), "fixture".into(), Arc::new(move |_| {
        Store::open(&db).unwrap().set_meta(RELAUNCH_KEY, &next).unwrap();
        Some(CliCommand::plain("fake-cli"))
    }));
    let errors = restart.relaunch_after_update(true);
    assert_eq!(store.get_meta(RELAUNCH_KEY), Some(replacement));
    assert!(turns.iter().all(|turn| notes(&store, turn).is_empty()), "replayed a stale checkpoint");
    assert!(!errors.is_empty());
    assert!(restart.launched_teams().is_empty(), "a superseded update still launched a team");
    restart.stop_all();
}

#[test]
fn a_reserved_argument_turn_still_requires_the_owner_to_retry_after_an_update() {
    let tmp = tempfile::tempdir().unwrap();
    let (store, sup, turns) = active_teams(tmp.path());
    // The restarted process reports the exact build that was installed.
    crate::status::record_running_build(&store, BUILD).unwrap();
    let held = &turns[1];
    let member = &held.lead.id;
    let ids = std::slice::from_ref(&held.pending);
    // Reproduce a crash after the reservation committed but before the
    // process start could be confirmed. No process is created in this test.
    store.reserve_argument_turn(member, ids, &[]).unwrap();
    assert!(store.pending_inbox(member).unwrap().is_empty());
    sup.stop_all_for_update(Some(BUILD.into())).unwrap();
    let reopened = Supervisor::new(tmp.path().join("jarvis.db"), tmp.path().into(), "fixture".into(),
        Arc::new(|_| Some(CliCommand::plain("fake-cli"))));
    assert!(reopened.relaunch_after_update(true).is_empty());
    assert!(reopened.is_launched(&held.lead.team_id));
    assert_eq!(store.held_inputs(member).unwrap(), ids);
    assert!(store.pending_inbox(member).unwrap().is_empty(), "a resume note masked the held request");
    let runtime = store.runtime(member);
    assert_eq!(runtime.status, RunStatus::Error);
    let version = Some((runtime.status, runtime.updated_at));
    assert!(reopened.try_resume_current(member, version).unwrap());
    assert!(!reopened.try_resume_current(member, version).unwrap());
    let pending = store.pending_inbox(member).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, held.pending);
    assert_eq!(notes(&store, &turns[2]), vec![relaunch_note(true)]);
    reopened.stop_all();
}
