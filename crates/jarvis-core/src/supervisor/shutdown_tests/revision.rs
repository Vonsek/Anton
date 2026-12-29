//! Simulate startup metadata in an isolated profile. No installer or executable is needed.
use super::*;

fn restart_note(previous: &str, expected: Option<&str>, running: &str) -> String {
    let tmp = tempfile::tempdir().unwrap();
    let (store, sup, turns) = active_teams(tmp.path());
    let turn = &turns[1];
    crate::status::record_running_build(&store, previous).unwrap();
    sup.stop_all_for_update(None).unwrap();
    let mut checkpoint: Value = serde_json::from_str(&store.get_meta(RELAUNCH_KEY).unwrap()).unwrap();
    if let Some(expected) = expected {
        checkpoint["previous_build"] = previous.into();
        checkpoint["expected_build"] = expected.into();
    } else {
        // A pre-checkpoint build only wrote the interrupted teams and members.
        checkpoint = serde_json::json!({ "teams": checkpoint["teams"], "busy": checkpoint["busy"] });
    }
    store.set_meta(RELAUNCH_KEY, &checkpoint.to_string()).unwrap();
    crate::status::record_running_build(&store, running).unwrap();
    let reopened = Supervisor::new(tmp.path().join("jarvis.db"), tmp.path().into(), "fixture".into(),
        Arc::new(|_| Some(CliCommand::plain("fake-cli"))));
    assert!(reopened.relaunch_after_update(true).is_empty());
    assert!(reopened.is_launched(&turn.lead.team_id));
    let inbox = store.pending_inbox(&turn.lead.id).unwrap();
    assert_eq!(inbox.iter().filter(|msg| msg.id == turn.pending).count(), 1);
    let notes: Vec<_> = inbox.into_iter().filter(|msg| msg.from == "jarvis").collect();
    assert_eq!(notes.len(), 1);
    reopened.stop_all();
    notes.into_iter().next().unwrap().text
}

fn assert_neutral(note: &str) {
    assert!(!note.contains("update is installed"), "unconfirmed update reported as installed");
    assert!(!note.contains("update did not start"), "startup cannot distinguish rollback from a failed launch");
    assert!(note.contains("Carry on") && note.contains("do not build or release"), "{note}");
}

#[test]
fn restored_executable_does_not_confirm_a_new_update() {
    let prior = "a".repeat(40);
    assert_neutral(&restart_note(&prior, Some(&"b".repeat(40)), &prior));
}

#[test]
fn another_running_revision_cannot_confirm_the_expected_update() {
    assert_neutral(&restart_note(&"a".repeat(40), Some(&"b".repeat(40)), &"c".repeat(40)));
}

#[test]
fn only_the_full_expected_revision_confirms_the_update() {
    let expected = "b".repeat(40);
    let prior = "a".repeat(40);
    assert_eq!(restart_note(&prior, Some(&expected), &expected.to_uppercase()), relaunch_note(true));
    assert_neutral(&restart_note(&prior, Some(&expected), &expected[..8]));
}

#[test]
fn legacy_handoff_resumes_without_inventing_an_update_outcome() {
    assert_neutral(&restart_note("unknown", None, "unknown"));
}
