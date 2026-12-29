//! The owner's view of what Anton changes in himself, on disposable profiles.
use super::*;
use jarvis_core::selfbuild::changes::{self, Change, Origin, Size, State};

fn propose(s: &Store, key: &str, title: &str, origin: Origin) -> i64 {
    changes::propose(s, Change {
        key: key.into(), title: title.into(), goal: format!("Goal of {title}"), acceptance: "A test".into(),
        reason: "2".into(), seen: 5, origin, size: Size::Small, ..Default::default()
    }).unwrap()
}

/// The background reader does this in the real window.
fn show(h: &mut Harness<'static, JarvisApp>, env: &Env) {
    h.state_mut().release.changes = changes::all(&store(env)).unwrap();
    settle(h);
}

#[test]
fn suggestions_wait_quietly_until_the_owner_builds_them_together() {
    let env = seed();
    let s = store(&env);
    let mut prefs = jarvis_core::prefs::Prefs::load(&s);
    prefs.ui_language = "en".into();
    prefs.save(&s).unwrap();
    let (a, b) = (propose(&s, "a", "Turns that time out", Origin::Learned), propose(&s, "b", "Darker colors", Origin::Reported));
    let c = propose(&s, "c", "Dropped idea", Origin::Reported);
    let mut h = harness(&env);
    show(&mut h, &env);
    h.get_by_label_contains("Suggestions for Anton: 3").click();
    settle(&mut h);
    assert!(h.state().route == Route::Settings(SettingsTab::SelfWork));
    save(&mut h, "19g-antons-andringar");
    assert!(h.query_by_label("Happened 5 times in 2 projects.").is_some());
    assert!(h.query_all_by_label("Reported from 2. Times: 5").count() == 2);
    assert!(h.query_by_label("Goal: ”Goal of Darker colors”").is_some(), "the owner must see the text he approves");
    // Also for what Anton has counted himself: the agents get this text word for word.
    assert!(h.query_by_label("Goal: ”Goal of Turns that time out”").is_some());
    assert_eq!(h.query_all_by_label("Measured by: ”A test”").count(), 3);

    let ids: std::collections::BTreeSet<_> = [a, b].into();
    h.state_mut().picked = ids;
    settle(&mut h);
    // The full texts push the button below the first screen.
    h.get_by_label("Build (2)").scroll_to_me();
    settle(&mut h);
    h.get_by_label("Build (2)").click();
    settle(&mut h);
    let change = changes::get(&s, a).unwrap();
    assert_eq!((change.state, change.parts.as_slice()), (State::Approved, [b].as_slice()));
    show(&mut h, &env);
    assert!(h.query_by_label("Waiting to start").is_some());
    assert!(h.query_by_label("Build").is_none(), "one change at a time");
    h.get_by_label("Never").scroll_to_me();
    settle(&mut h);
    h.get_by_label("Never").click();
    settle(&mut h);
    assert_eq!(changes::get(&s, c).unwrap().state, State::Never);
    h.get_by_label("Stop").scroll_to_me();
    settle(&mut h);
    h.get_by_label("Stop").click();
    settle(&mut h);
    assert_eq!(changes::get(&s, a).unwrap().state, State::Stopped);
    assert_eq!(changes::get(&s, b).unwrap().state, State::Proposed);
    show(&mut h, &env);
    assert!(h.query_by_label("History").is_some());
}

#[test]
fn a_text_that_changed_after_it_was_drawn_is_not_approved() {
    let env = seed();
    let s = store(&env);
    let id = propose(&s, "a", "Darker colors", Origin::Asked);
    let seen = [changes::get(&s, id).unwrap()];
    changes::edit(&s, id, "Darker colors", "Something else").unwrap();
    assert!(changes::approve_shown(&s, &seen).is_err());
    assert_eq!(changes::get(&s, id).unwrap().state, State::Proposed);
}

#[test]
fn a_stale_build_click_cannot_reopen_a_stopped_change_with_the_same_text() {
    let env = seed();
    let s = store(&env);
    let mut prefs = jarvis_core::prefs::Prefs::load(&s);
    prefs.ui_language = "en".into();
    prefs.save(&s).unwrap();
    let id = propose(&s, "asked:calendar export", "Calendar export", Origin::Asked);
    let mut h = harness(&env);
    h.state_mut().go(Route::Settings(SettingsTab::SelfWork));
    show(&mut h, &env);
    h.get_by_label("Build").scroll_to_me();
    settle(&mut h);

    // Another connection accepted the proposal and the owner stopped it before
    // the background reader replaced the original card in this window.
    let shown = &h.state().release.changes;
    assert_eq!(changes::approve_shown(&s, shown).unwrap(), id);
    env.sup.stop_self_change(id).unwrap();
    let approvals = || jarvis_core::org::events_since(&s, 0, 100).unwrap().into_iter()
        .filter(|e| e.event_type == "self.approved").count();
    let stopped = changes::get(&s, id).unwrap();
    assert_eq!((stopped.state, stopped.run, approvals()), (State::Stopped, 1, 1));
    let errors = |app: &JarvisApp| app.toasts.iter().filter(|t| t.kind == crate::app::ToastKind::Error).count();
    let before = errors(h.state());
    h.get_by_label("Build").click();
    settle(&mut h);

    let after = changes::get(&s, id).unwrap();
    assert_eq!((after.state, after.run, after.rev, approvals()), (State::Stopped, 1, stopped.rev, 1));
    assert!(errors(h.state()) > before, "the owner was not told the card was stale");
}

#[test]
fn a_moved_main_line_is_shown_with_what_was_done() {
    let env = seed();
    let s = store(&env);
    let mut prefs = jarvis_core::prefs::Prefs::load(&s);
    prefs.ui_language = "en".into();
    prefs.save(&s).unwrap();
    let mut h = harness(&env);
    h.state_mut().release.changes = vec![Change {
        id: 1, title: "Darker colors".into(), state: State::Owner, line: Some("a".repeat(40)), note: Some("line_moved".into()),
        detail: "0123456 Someone: Quiet".into(), guarded: vec!["crates/jarvis-core/src/policy.rs".into()], ..Default::default()
    }];
    h.state_mut().go(Route::Settings(SettingsTab::SelfWork));
    settle(&mut h);
    for text in ["Anton's source has changed outside an approved change. Allow it only if you made the change yourself.",
        "0123456 Someone: Quiet", "crates/jarvis-core/src/policy.rs", "Allow this change", "Stop"] {
        assert!(h.query_by_label(text).is_some(), "{text}");
    }
}

#[test]
fn a_foreign_folder_is_refused_in_plain_words() {
    let env = seed();
    let mut h = harness(&env);
    let words = crate::language::Words::new("en");
    crate::selfwork::choose(h.state_mut(), words, &env.dir);
    assert!(h.state().toasts.iter().any(|t| t.text.contains("This folder cannot be used")));
    assert!(store(&env).get_meta("jarvis_source").is_none());
}
