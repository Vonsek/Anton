use super::*;
use jarvis_core::store::Store;

fn working(activity: &str) -> (Store, TeamView) {
    let store = Store::open_in_memory().unwrap();
    let view = working_in(&store, activity);
    (store, view)
}

fn working_in(store: &Store, activity: &str) -> TeamView {
    let id = jarvis_core::assistant::ID;
    let m = Member::new(id, "Anton", false);
    let team = Team {
        id: id.into(), name: "Anton".into(), description: String::new(), project_path: String::new(),
        permission_mode: PermissionMode::Auto, isolate_plugins: false, created_at: 0,
    };
    store.add_log(id, "Anton", LogKind::System, &format!("{}user", turn::STARTED)).unwrap();
    store.add_log(id, "Anton", LogKind::Tool, activity).unwrap();
    let mut view = TeamView { launched: true, team: Some(team), ..Default::default() };
    view.runtime.insert(m.id.clone(), MemberRuntime { member_id: m.id.clone(), status: RunStatus::Working, ..Default::default() });
    view.members.push(m);
    view.read_turns(store).unwrap();
    view
}

#[test]
fn every_language_forms_a_whole_sentence_and_keeps_the_file_name() {
    let (_store, view) = working("Read: R:/work/README {name}.md");
    assert_eq!(view.live(now_ms()).unwrap().object, None, "braces are not part of a file name we show");
    let (_store, view) = working("Read: R:/work/README.md");
    let live = view.live(now_ms()).unwrap();
    assert_eq!(live.sentence(Words::new("en"), "Anton"), "Anton is reading README.md");
    assert_eq!(live.sentence(Words::new("sv"), "Anton"), "Anton läser README.md");
    assert_eq!(live.sentence(Words::new("tr"), "Anton"), "Anton README.md okuyor");
    assert_eq!(live.sentence(Words::new("en"), "{step}"), "{step} is reading README.md");
    for language in Words::languages() {
        let words = Words::new(&language.id);
        let text = live.sentence(words, "Anton");
        assert!(text.contains("Anton") && text.contains("README.md") && !text.contains('{'), "{}: {text}", language.id);
        assert!(live.short(words).contains("README.md"));
    }
}

#[test]
fn a_turn_that_is_starting_never_shows_the_previous_one() {
    let (_store, mut view) = working("Read: old.rs");
    let id = view.members[0].id.clone();
    let now = now_ms() + 3_600_000;
    let rt = view.runtime.get_mut(&id).unwrap();
    (rt.status, rt.updated_at) = (RunStatus::Starting, now);
    let live = view.live(now + 4_000).unwrap();
    assert_eq!((live.kind, live.steps, live.started), ("starting", 0, Some(now)));
    let under = Under::of(&view, None, now + 4_000).unwrap();
    assert!(under.turn.is_none(), "old steps would be listed under the new turn");
    assert_eq!(under.text(Words::new("en"), "Anton"), ("Anton is starting…".into(), "4 s".into()));
    // An idle agent shows nothing in the lists, and only the summary in the chat.
    view.runtime.get_mut(&id).unwrap().status = RunStatus::Idle;
    assert_eq!(view.live(now), None);
}

/// Anton can say something on the way. That is no answer if the work was stopped after it.
#[test]
fn only_finished_work_is_marked_as_done() {
    let (_store, mut view) = working("Read: a.rs");
    let id = view.members[0].id.clone();
    let now = now_ms() + 1_000;
    let said = Message { id: "m".into(), team_id: view.id().into(), from: "Anton".into(), to: USER.into(), text: "I have started".into(), created_at: now };
    let mut end = |status, activity: &str| {
        let rt = view.runtime.get_mut(&id).unwrap();
        (rt.status, rt.activity) = (status, activity.into());
        Under::of(&view, Some(&said), now).unwrap().end
    };
    assert_eq!(end(RunStatus::Idle, "Redo"), Scene::Done);
    assert_eq!(end(RunStatus::Paused, "Stoppad av dig"), Scene::Rest);
    assert_eq!(end(RunStatus::Idle, jarvis_core::supervisor::accounts::WAITING), Scene::Rest);
    assert_eq!(end(RunStatus::Error, ""), Scene::Fault);
}

/// When Anton closes or the whole team is stopped, the agent's state only says that it is off.
#[test]
fn work_that_was_cut_off_with_the_team_is_not_marked_as_done() {
    use jarvis_core::org::{finish_run, start_run, RunLedgerStatus, StartRun};
    for (ended, mark) in [(RunLedgerStatus::Completed, Scene::Done), (RunLedgerStatus::Cancelled, Scene::Rest), (RunLedgerStatus::Indeterminate, Scene::Rest)] {
        let store = Store::open_in_memory().unwrap();
        let run = start_run(&store, StartRun {
            team_id: jarvis_core::assistant::ID.into(), member: "Anton".into(), task_id: None, provider: "claude".into(),
            provider_session_id: None, reason: "message".into(), head_before: None, owner_identity: None,
        }).unwrap();
        let mut view = working_in(&store, "Read: a.rs");
        view.read_end(&store).unwrap();
        assert!(!view.cut_off, "work that goes on is not cut off");
        assert!(finish_run(&store, &run.id, ended, None, None, None, "").unwrap());
        let now = now_ms() + 1_000;
        let said = Message { id: "m".into(), team_id: view.id().into(), from: "Anton".into(), to: USER.into(), text: "I have started".into(), created_at: now };
        // Off after the stop, and at rest when the team has started again.
        for status in [RunStatus::Offline, RunStatus::Idle] {
            for rt in view.runtime.values_mut() { rt.status = status; }
            view.read_end(&store).unwrap();
            assert_eq!(Under::of(&view, Some(&said), now).unwrap().end, mark, "{ended:?}, {status:?}");
            assert_eq!(view.last_turn_json()["end"], mark.id(), "{ended:?}, {status:?}");
        }
    }
}

/// Stopped work has its button also when the team is not started, and the map says the same.
#[test]
fn an_agent_that_stands_still_looks_so_when_its_team_is_off() {
    let (_store, mut view) = working("Read: a.rs");
    let m = view.members[0].clone();
    view.launched = false;
    for (status, seen, scene) in [(RunStatus::Paused, RunStatus::Paused, Scene::Rest), (RunStatus::Error, RunStatus::Error, Scene::Fault), (RunStatus::Working, RunStatus::Offline, Scene::Rest)] {
        view.runtime.get_mut(&m.id).unwrap().status = status;
        assert_eq!(view.look(&m, now_ms()), (seen, Look { scene, quiet: false }));
    }
}

/// Somebody who has gone silent, or who waits for the owner, does not look like progress in a list.
#[test]
fn silence_and_questions_show_in_the_lists() {
    let (_store, mut view) = working("Read: a.rs");
    let now = now_ms();
    let m = view.members[0].clone();
    let rt = view.runtime.get_mut(&m.id).unwrap();
    (rt.activity, rt.updated_at) = ("Läser: a.rs".into(), now);
    assert_eq!(view.look(&m, now), (RunStatus::Working, Look { scene: Scene::Read, quiet: false }));
    assert_eq!(view.look(&m, now + QUIET_MS).1, Look { scene: Scene::Read, quiet: true });
    assert_eq!(view.scene(now), Some(Look { scene: Scene::Read, quiet: false }));
    assert_eq!(view.scene(now + QUIET_MS + 60_000).map(|look| look.quiet), Some(true));
    let words = Words::new("en");
    assert_eq!(view.silence(&m, now, words), None);
    assert_eq!(view.silence(&m, now + 3 * QUIET_MS, words).unwrap(), "Nothing new for 3 min");
    assert!(view.going_on(words, now + 3 * QUIET_MS).unwrap().0.starts_with("Nothing new for 3 min · "), "the lists do not say it");
    view.perms.push(PermissionRequest {
        id: "p".into(), team_id: view.id().into(), member: "Anton".into(), tool: "Bash".into(), input: "{}".into(),
        state: PermissionState::Pending, reason: None, created_at: now,
    });
    assert_eq!(view.look(&m, now + QUIET_MS), (RunStatus::NeedsApproval, Look { scene: Scene::Wait, quiet: false }));
    assert_eq!(view.status_of(&m), RunStatus::NeedsApproval, "the list of agents says something else than the map");
}

#[test]
fn time_is_written_shortly() {
    for (ms, text) in [(-5, "0 s"), (59_999, "59 s"), (60_000, "1 min"), (3_599_000, "59 min"), (3_900_000, "1 h 5 min")] {
        assert_eq!(span(ms), text);
    }
}
