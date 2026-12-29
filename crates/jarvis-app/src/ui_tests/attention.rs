//! What waits for the owner can be answered in exactly one place, with or without the overview.
use super::*;
use jarvis_core::{assistant, threads};

/// Anton and nothing else, as on the first day.
pub(super) fn without_teams() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_path_buf();
    let sup = Supervisor::new(dir.join("jarvis.db"), dir.clone(), dir.join("jarvis-mcp.exe"), fake_resolver());
    Env { tmp: Some(tmp), dir, sup, team_id: String::new() }
}

fn hide_overview(h: &mut Harness<'static, JarvisApp>) {
    settle(h);
    h.get_by_label("Dölj översikt").click();
    settle(h);
    assert!(h.query_by_label("Klart i dag").is_none());
}

fn count(h: &Harness<'static, JarvisApp>, label: &str) -> usize {
    h.query_all_by_label(label).count()
}

#[test]
fn a_request_has_exactly_one_place_to_answer_in_every_layout() {
    const WIDE: egui::Vec2 = egui::vec2(1500.0, 920.0);
    const NARROW: egui::Vec2 = egui::vec2(980.0, 620.0);
    let mut wrong = Vec::new();
    for (name, teams, size, hide) in [
        ("overview open", true, WIDE, false),
        ("overview hidden", true, WIDE, true),
        ("narrow window", true, NARROW, false),
        ("narrow window, overview hidden", true, NARROW, true),
        ("no teams", false, WIDE, false),
    ] {
        for in_thread in [false, true] {
            let env = if teams { seed() } else { without_teams() };
            seed_jarvis(&env);
            let mut s = store(&env);
            let thread = threads::create(&mut s, &env.dir, "Nätkod", None).unwrap().id;
            let id = if teams { s.pending_permissions(None).unwrap().remove(0).id } else {
                s.create_permission(&thread, assistant::NAME, "Bash", r#"{"command":"git status"}"#).unwrap().id
            };
            let mut h = harness(&env);
            if hide { hide_overview(&mut h); }
            h.set_size(size);
            if in_thread { h.state_mut().go(Route::Team(thread)); }
            settle(&mut h);
            let places = [count(&h, "Tillåt"), count(&h, "Neka")];
            h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
            settle(&mut h);
            let state = s.permission(&id).unwrap().state;
            if places != [1, 1] || state != PermissionState::Allowed {
                wrong.push(format!("{name}, in a thread: {in_thread}: {places:?} places, Ctrl+Enter gave {state:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Anton closed in the middle of an answer. The chat itself says so, and one click goes on.
#[test]
fn an_answer_that_a_close_cut_off_can_be_tried_again_in_its_chat() {
    for in_thread in [false, true] {
        let env = without_teams();
        let mut s = store(&env);
        let main = assistant::ensure(&mut s, &env.dir).unwrap().id;
        let chat = if in_thread { threads::create(&mut s, &env.dir, "Resan", None).unwrap().id } else { main };
        let me = s.member_by_name(&chat, assistant::NAME).unwrap().unwrap().id;
        let message = s.send_message(&chat, USER, assistant::NAME, "Boka tåget").unwrap().id;
        assert!(s.commit_turn_start(&me, &[message.clone()], u32::MAX, "Jobbar", None).unwrap());
        s.create_permission(&chat, assistant::NAME, "Bash", "{}").unwrap();
        env.sup.recover().unwrap();
        env.sup.launch_automatically(&chat).unwrap();
        let mut h = harness(&env);
        if in_thread { h.state_mut().go(Route::Team(chat.clone())); }
        settle(&mut h);
        assert_eq!((count(&h, "Försök igen"), count(&h, "Tillåt")), (1, 0), "in a thread: {in_thread}");
        assert!(h.query_all_by_label_contains("Arbetet avbröts.").count() > 0);
        h.get_by_label("Försök igen").click();
        settle(&mut h);
        settle_until(&mut h, "the click", |_| s.runtime(&me).status != RunStatus::Error);
        let waiting: Vec<_> = s.pending_inbox(&me).unwrap().into_iter().map(|m| m.id).collect();
        assert_eq!((waiting, s.runtime(&me).status), (vec![message], RunStatus::Idle), "in a thread: {in_thread}");
    }
}

#[test]
fn an_interrupted_private_request_can_be_closed_without_replaying_it() {
    const WARNING: &str = "Åtgärden kan redan vara utförd. Kontrollera resultatet innan du försöker igen.";
    const DISMISS: &str = "Avsluta utan nytt försök";
    const REQUEST: &str = "Boka tåget till Boden";
    let preview = format!("”{REQUEST}”");
    for (in_thread, keyboard) in [(false, false), (true, false), (true, true)] {
        let env = without_teams();
        let mut s = store(&env);
        let main = assistant::ensure(&mut s, &env.dir).unwrap().id;
        let thread = threads::create(&mut s, &env.dir, "Resan", None).unwrap().id;
        let chat = if in_thread { &thread } else { &main };
        let me = s.member_by_name(chat, assistant::NAME).unwrap().unwrap().id;
        let message = s.send_message(chat, USER, assistant::NAME, REQUEST).unwrap().id;
        assert!(s.commit_turn_start(&me, std::slice::from_ref(&message), u32::MAX, "Jobbar", None).unwrap());
        env.sup.recover().unwrap();
        env.sup.launch_automatically(chat).unwrap();
        let mut h = harness(&env);
        h.state_mut().go(if in_thread { Route::Home } else { Route::Team(thread.clone()) });
        settle(&mut h);
        assert_eq!((count(&h, &preview), count(&h, DISMISS)), (0, 0), "shown in a different chat");
        assert_eq!(count(&h, "Försök igen"), 0, "could retry without seeing the request");

        h.state_mut().go(if in_thread { Route::Team(thread) } else { Route::Home });
        settle(&mut h);
        assert_eq!((count(&h, WARNING), count(&h, &preview)), (1, 1));
        assert_eq!((count(&h, "Försök igen"), count(&h, DISMISS)), (1, 1));
        assert_eq!(s.runtime(&me).status, RunStatus::Error);
        assert!(s.pending_inbox(&me).unwrap().is_empty());
        if keyboard {
            // A shortcut for a different attention card must not answer this one.
            for key in [egui::Key::Enter, egui::Key::Backspace] {
                h.key_press_modifiers(egui::Modifiers::COMMAND, key);
                settle(&mut h);
                assert_eq!(s.runtime(&me).status, RunStatus::Error);
                assert!(s.pending_inbox(&me).unwrap().is_empty());
            }
            h.get_by_label(DISMISS).focus();
            settle(&mut h);
            assert!(h.get_by_label(DISMISS).is_focused());
            h.key_press(egui::Key::Enter);
        } else {
            h.get_by_label(DISMISS).click();
        }
        settle_until(&mut h, "dismissal", |h| s.runtime(&me).status == RunStatus::Idle && count(h, DISMISS) == 0);
        assert_eq!((count(&h, WARNING), count(&h, "Försök igen"), count(&h, "Ångra")), (0, 0, 0));
        assert!(s.pending_inbox(&me).unwrap().is_empty());
        assert_eq!(s.message(&message).unwrap().unwrap().text, REQUEST);
    }
}

#[test]
fn private_retry_stays_in_its_chat_for_a_batch() {
    check_private_retry(true);
}

#[test]
fn private_retry_stays_in_its_chat_when_another_message_arrives() {
    check_private_retry(false);
}

/// Neither interruption can be dismissed. Retrying still needs an explicit choice in the right chat.
fn check_private_retry(batch: bool) {
    let env = without_teams();
    let mut s = store(&env);
    let main = assistant::ensure(&mut s, &env.dir).unwrap().id;
    let thread = threads::create(&mut s, &env.dir, "Resan", None).unwrap().id;
    let (chat, here, elsewhere) = if batch {
        (&thread, Route::Team(thread.clone()), Route::Home)
    } else {
        (&main, Route::Home, Route::Team(thread.clone()))
    };
    let me = s.member_by_name(chat, assistant::NAME).unwrap().unwrap().id;
    let mut ids = vec![s.send_message(chat, USER, assistant::NAME, "Boka tåget").unwrap().id];
    let second = |s: &mut Store| s.send_message(chat, USER, assistant::NAME, "Visa tidtabellen").unwrap().id;
    if batch { ids.push(second(&mut s)); }
    assert!(s.commit_turn_start(&me, &ids, u32::MAX, "Jobbar", None).unwrap());
    env.sup.recover().unwrap();
    env.sup.launch_automatically(chat).unwrap();
    if !batch { ids.push(second(&mut s)); }
    let queued = || s.pending_inbox(&me).unwrap().into_iter().map(|m| m.id).collect::<Vec<_>>();
    let before = queued();
    assert_eq!(before.len(), usize::from(!batch));
    let mut h = harness(&env);
    h.state_mut().go(elsewhere.clone());
    settle(&mut h);
    assert!(h.state().snap.team(chat).unwrap().interrupted_request.is_none());
    let retry_elsewhere = count(&h, "Försök igen");
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
    settle(&mut h);
    assert_eq!(queued(), before, "Ctrl+Enter in another chat retried interrupted work");
    assert_eq!(s.runtime(&me).status, RunStatus::Error);
    assert_eq!(h.state().route, elsewhere);
    assert_eq!((retry_elsewhere, count(&h, "Avsluta utan nytt försök")), (0, 0));
    h.get_by_role_and_label(egui::Role::Button, "Öppna").click();
    settle(&mut h);
    assert_eq!(h.state().route, here);
    assert_eq!(count(&h, "Åtgärden kan redan vara utförd. Kontrollera resultatet innan du försöker igen."), 1);
    assert_eq!(count(&h, "Avsluta utan nytt försök"), 0);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
    settle(&mut h);
    assert_eq!(queued(), before);
    h.get_by_label("Försök igen").focus();
    settle(&mut h);
    assert!(h.get_by_label("Försök igen").is_focused());
    h.key_press(egui::Key::Enter);
    settle_until(&mut h, "focused retry", |_| s.runtime(&me).status == RunStatus::Idle);
    assert_eq!(queued(), ids);
}

/// Stop is not an error: one button that goes on with the same message.
#[test]
fn stopped_work_has_one_button_that_goes_on_with_it() {
    let env = without_teams();
    let mut s = store(&env);
    let chat = assistant::ensure(&mut s, &env.dir).unwrap().id;
    env.sup.launch_automatically(&chat).unwrap();
    let me = s.member_by_name(&chat, assistant::NAME).unwrap().unwrap().id;
    let message = s.send_message(&chat, USER, assistant::NAME, "Boka tåget").unwrap().id;
    assert!(s.commit_turn_start(&me, &[message.clone()], u32::MAX, "Jobbar", None).unwrap());
    env.sup.interrupt(&me).unwrap();
    let mut h = harness(&env);
    settle(&mut h);
    assert_eq!((count(&h, "Fortsätt"), count(&h, "Försök igen")), (1, 0));
    h.get_by_label("Fortsätt").click();
    settle(&mut h);
    settle_until(&mut h, "the click", |_| s.runtime(&me).status != RunStatus::Paused);
    assert_eq!(s.pending_inbox(&me).unwrap()[0].id, message);
}

/// The Stop came just after the answer. The pause stands, and there is nothing to go on with.
#[test]
fn a_stop_with_nothing_left_to_go_on_with_has_no_card() {
    let env = without_teams();
    let mut s = store(&env);
    let chat = assistant::ensure(&mut s, &env.dir).unwrap().id;
    env.sup.launch_automatically(&chat).unwrap();
    let me = s.member_by_name(&chat, assistant::NAME).unwrap().unwrap().id;
    env.sup.interrupt(&me).unwrap();
    for cards in [0, 1] {
        let mut h = harness(&env);
        settle(&mut h);
        assert_eq!(count(&h, "Fortsätt"), cards);
        s.send_message(&chat, USER, assistant::NAME, "Boka tåget").unwrap();
    }
    assert_eq!(s.runtime(&me).status, RunStatus::Paused);
}

/// After a restart a project with stopped work is not started, and the click starts it.
#[test]
fn a_project_that_is_not_started_has_the_button_too() {
    let env = seed();
    let s = store(&env);
    let team = s.teams().unwrap().into_iter().find(|t| t.name == "island-demo").unwrap().id;
    assert!(!env.sup.is_launched(&team));
    let lead = s.lead(&team).unwrap().id;
    s.update_runtime(&lead, |r| (r.status, r.activity) = (RunStatus::Paused, "Stoppad av dig".into())).unwrap();
    for tab in [TeamTab::Agents, TeamTab::Conversation] {
        let mut h = harness(&env);
        h.state_mut().go(Route::Team(team.clone()));
        h.state_mut().layout.tab = tab;
        settle(&mut h);
        assert_eq!(count(&h, "\u{E3D0} Fortsätt"), 1, "{tab:?}");
        if tab == TeamTab::Conversation {
            h.get_by_label("\u{E3D0} Fortsätt").click();
            settle(&mut h);
            settle_until(&mut h, "the click", |_| s.runtime(&lead).status != RunStatus::Paused);
        }
    }
    assert_eq!(s.get_meta(&jarvis_core::delegation::start_key(&team)), Some(team));
}

#[test]
fn a_held_key_answers_one_request_with_the_overview_hidden() {
    for (key, expected) in [(egui::Key::Enter, PermissionState::Allowed), (egui::Key::Backspace, PermissionState::Denied)] {
        let env = seed();
        seed_jarvis(&env);
        let db = store(&env);
        db.create_permission(&env.team_id, "engine", "Read", "{}").unwrap();
        let ids: Vec<_> = db.pending_permissions(None).unwrap().into_iter().map(|p| p.id).collect();
        let mut h = harness(&env);
        hide_overview(&mut h);
        for _ in 0..3 {
            h.key_down_modifiers(egui::Modifiers::COMMAND, key);
            settle(&mut h);
            h.state_mut().refresh();
        }
        h.key_up_modifiers(egui::Modifiers::COMMAND, key);
        settle(&mut h);
        assert_eq!(db.pending_permissions(None).unwrap().len(), 1, "holding {key:?} did not answer exactly one request");
        h.key_press_modifiers(egui::Modifiers::COMMAND, key);
        settle(&mut h);
        assert!(ids.iter().all(|id| db.permission(id).unwrap().state == expected));
    }
}

#[test]
fn a_hidden_overview_stays_hidden_after_a_restart() {
    #[derive(Default)]
    struct Disk(std::collections::HashMap<String, String>);
    impl eframe::Storage for Disk {
        fn get_string(&self, key: &str) -> Option<String> { self.0.get(key).cloned() }
        fn set_string(&mut self, key: &str, value: String) { self.0.insert(key.to_owned(), value); }
        fn remove_string(&mut self, key: &str) { self.0.remove(key); }
        fn flush(&mut self) {}
    }
    let env = seed();
    seed_jarvis(&env);
    let mut disk = Disk::default();
    let mut h = harness(&env);
    hide_overview(&mut h);
    eframe::App::save(h.state_mut(), &mut disk);
    drop(h);
    let saved: crate::app::Persisted = eframe::get_value(&disk, eframe::APP_KEY).unwrap();
    let mut h = harness(&env);
    h.state_mut().layout = saved.layout;
    settle(&mut h);
    assert!(h.query_by_label("Klart i dag").is_none(), "the overview is back after a restart");
    h.get_by_label("Visa översikt").click();
    settle(&mut h);
    assert!(h.query_by_label("Klart i dag").is_some());
}

#[test]
fn above_a_page_the_oldest_request_is_whole_and_the_rest_are_one_press_away() {
    let (env, ids) = asking(&[BASH, EDIT, BASH]);
    let mut h = window(&env, egui::vec2(980.0, 620.0), 1.0);
    h.state_mut().go(Route::Settings(crate::app::SettingsTab::General));
    h.run_steps(40);
    assert_eq!([count(&h, "Tillåt"), count(&h, "Neka")], [1, 1]);
    assert!(h.query_by_label_contains("Tillåt alla från").is_none(), "one press would allow requests nobody has seen");
    let more = h.get_by_label("Visa alla 3 som väntar").rect().center();
    assert!(more.y < 190.0, "the requests take {} of a small window", more.y);
    // The second press of a double-click must not answer what has just turned up.
    for _ in 0..2 {
        h.drag_at(more);
        h.drop_at(more);
        h.step();
    }
    assert_eq!(waiting(&env, &ids), [true, true, true]);
    if count(&h, "Tillåt") == 1 { h.get_by_label("Visa alla 3 som väntar").click(); }
    h.run_steps(40);
    assert_eq!([count(&h, "Tillåt"), count(&h, "Neka")], [3, 3]);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
    h.run_steps(40);
    assert_eq!(waiting(&env, &ids), [false, true, true], "the keys answer the oldest request");
    h.get_by_label("Visa färre").click();
    h.run_steps(40);
    assert_eq!([count(&h, "Tillåt"), count(&h, "Neka")], [1, 1]);
}

#[test]
fn above_a_page_all_of_a_request_and_its_buttons_are_in_the_window() {
    // Short enough for one line, but wider than the room beside the buttons.
    let command = format!("git status && rm -rf {}", "target/".repeat(11));
    let (env, _ids) = asking(&[&format!(r#"{{"command":"{command}"}}"#)]);
    let mut h = window(&env, egui::vec2(980.0, 620.0), 1.0);
    h.state_mut().go(Route::Settings(crate::app::SettingsTab::General));
    h.run_steps(40);
    let (shown, buttons) = (h.get_by_label(&command).rect(), h.get_by_label("Tillåt").rect());
    assert!(shown.top() > buttons.bottom(), "the end of the command is cut off: {shown:?}");

    let long = long_request();
    let (env, _ids) = asking(&[long.as_str(); 5]);
    let mut h = window(&env, egui::vec2(1024.0, 360.0), 1.0);
    h.state_mut().go(Route::Settings(crate::app::SettingsTab::General));
    h.run_steps(40);
    h.get_by_label("Visa alla 5 som väntar").click();
    h.run_steps(40);
    assert!(count(&h, "Tillåt") > 1);
    let fewer = h.get_by_label("Visa färre").rect();
    assert!(fewer.bottom() < 360.0, "the list cannot be closed again: {fewer:?}");
}

/// The smallest window Anton allows, with the longest words of every language.
#[test]
fn every_page_fits_the_smallest_window_in_every_language() {
    let size = egui::vec2(980.0, 620.0);
    let env = seed();
    let mut h = window(&env, size, 1.0);
    let mut wrong = Vec::new();
    for language in crate::language::Words::languages() {
        h.state_mut().prefs.ui_language = language.id.clone();
        use crate::app::SettingsTab::*;
        let settings = [General, Usage, Providers, Accounts, Keys, Connections].map(Route::Settings);
        for page in [Route::Team(env.team_id.clone()), Route::Accounts].into_iter().chain(settings) {
            h.state_mut().go(page.clone());
            h.run_steps(6);
            for node in h.query_all(egui_kittest::kittest::by()) {
                let node = egui_kittest::kittest::NodeT::accesskit_node(&node);
                let Some(place) = node.bounding_box() else { continue };
                if place.x1 > f64::from(size.x) + 1.0 && place.x1 > place.x0 && place.y1 > place.y0 {
                    wrong.push(format!("{} {page:?}: {:?} ends at {}", language.id, node.label().unwrap_or_default(), place.x1));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn the_list_above_the_chat_is_whole_and_calm() {
    let env = seed();
    seed_jarvis(&env);
    let mut h = harness(&env);
    hide_overview(&mut h);
    for (theme, name) in [(crate::theme::ThemeChoice::Light, "ljus"), (crate::theme::ThemeChoice::Dark, "mork")] {
        h.state_mut().theme = theme;
        save(&mut h, &format!("70-dold-oversikt-{name}"));
    }
    let message = h.get_by_label_contains("shader-kompileringen").rect();
    let field = h.get_by_label("Bifoga fil").rect();
    for label in ["Neka", "Tillåt"] {
        let button = h.get_by_label(label).rect();
        assert!(button.height() >= 30.0 && button.bottom() < message.top(), "{label} {button:?} runs into the chat {message:?}");
    }
    assert!(message.bottom() < field.top() && field.bottom() < 920.0);
    // Only the request is left, which is the usual case.
    let db = store(&env);
    for m in db.members(&env.team_id).unwrap() {
        db.update_runtime(&m.id, |r| if r.status == RunStatus::Error { r.status = RunStatus::Idle; }).unwrap();
    }
    h.state_mut().refresh();
    h.state_mut().mark_read(&env.team_id);
    h.state_mut().refresh();
    for (theme, name) in [(crate::theme::ThemeChoice::Light, "ljus"), (crate::theme::ThemeChoice::Dark, "mork")] {
        h.state_mut().theme = theme;
        save(&mut h, &format!("71-dold-oversikt-en-fraga-{name}"));
    }
}

const BASH: &str = r#"{"command":"cargo bench -p net -- --save-baseline before","description":"Mät nätkoden före ändringen"}"#;
const EDIT: &str = r#"{"file_path":"R:/demoatlas/crates/net/src/lib.rs","old_string":"let tick = 30;\nlet limit = 64;","new_string":"let tick = 60;\nlet limit = 128;"}"#;

fn long_request() -> String {
    let steps: Vec<String> = (0..80).map(|i| format!("Get-ChildItem R:/demoatlas/logs/run-{i:02} | Measure-Object")).collect();
    serde_json::json!({"command": steps.join("\n"), "description": "Räkna alla loggfiler"}).to_string()
}

/// The seeded project with only these requests waiting, the first one oldest.
fn asking(inputs: &[&str]) -> (Env, Vec<String>) {
    let env = seed();
    seed_jarvis(&env);
    let raw = rusqlite::Connection::open(env.dir.join("jarvis.db")).unwrap();
    raw.execute("DELETE FROM permissions", []).unwrap();
    let db = store(&env);
    let ids = inputs.iter().enumerate().map(|(i, input)| {
        let id = db.create_permission(&env.team_id, "netcode", "Bash", input).unwrap().id;
        raw.execute("UPDATE permissions SET created_at=created_at+?2 WHERE id=?1", rusqlite::params![id, i as i64]).unwrap();
        id
    }).collect();
    (env, ids)
}

fn window(env: &Env, size: egui::Vec2, ppp: f32) -> Harness<'static, JarvisApp> {
    let app = JarvisApp::headless(&egui::Context::default(), env.dir.clone(), env.sup.clone()).unwrap();
    let mut h = Harness::builder().with_size(size).with_pixels_per_point(ppp).with_max_steps(12)
        .with_context_setup(crate::theme::install).build_ui_state(full_window, app);
    h.state_mut().layout = serde_json::from_str(r#"{"hide_overview":true}"#).unwrap();
    settle(&mut h);
    h
}

/// A press on the very last points of the button. It hits nothing when the edge is cut off.
fn press_lower_edge(h: &mut Harness<'static, JarvisApp>, label: &str, index: usize) {
    let button = h.get_all_by_label(label).nth(index).unwrap().rect();
    let pos = egui::pos2(button.center().x, button.bottom() - 2.0);
    for pressed in [true, false] {
        h.input_mut().events.push(egui::Event::PointerMoved(pos));
        h.input_mut().events.push(egui::Event::PointerButton { pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE });
        h.step();
    }
    settle(h);
}

fn waiting(env: &Env, ids: &[String]) -> Vec<bool> {
    let db = store(env);
    ids.iter().map(|id| db.permission(id).unwrap().state == PermissionState::Pending).collect()
}

#[test]
fn the_first_card_is_whole_whatever_the_request_holds() {
    let long = long_request();
    let mut wrong = Vec::new();
    for (what, input) in [("command and description", BASH), ("edit", EDIT), ("long", long.as_str())] {
        for (w, height, ppp) in [(1500.0, 920.0, 1.0), (980.0, 620.0, 1.0), (700.0, 920.0, 1.0), (1024.0, 460.0, 1.0), (1024.0, 360.0, 1.0), (640.0, 360.0, 3.0)] {
            for label in ["Tillåt", "Neka"] {
                let (env, ids) = asking(&[input]);
                let mut h = window(&env, egui::vec2(w, height), ppp);
                let button = h.get_by_label(label).rect();
                press_lower_edge(&mut h, label, 0);
                if button.bottom() > height || waiting(&env, &ids) != [false] {
                    wrong.push(format!("{what}, {w} x {height} at {ppp}: {label} ends at {}", button.bottom()));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn the_field_stays_on_screen_below_a_long_request() {
    let (env, _ids) = asking(&[&long_request(), BASH]);
    for (w, height) in [(1500.0, 920.0), (980.0, 620.0), (700.0, 620.0), (1024.0, 470.0)] {
        let h = window(&env, egui::vec2(w, height), 1.0);
        let field = h.get_by_label("Bifoga fil").rect();
        assert!(field.bottom() <= height, "{w} x {height}: the field ends at {}", field.bottom());
    }
}

#[test]
fn a_selected_row_is_moved_into_view_with_its_buttons() {
    let long = long_request();
    let (env, ids) = asking(&[BASH, &long, EDIT]);
    let mut h = window(&env, egui::vec2(1500.0, 920.0), 1.0);
    h.key_press(egui::Key::J);
    settle(&mut h);
    press_lower_edge(&mut h, "Tillåt", 1);
    assert_eq!(waiting(&env, &ids), [true, false, true], "the selected row is not in view");
    // From the last row back to the first, which shows the heading again.
    for _ in 0..4 { h.key_press(egui::Key::J); settle(&mut h); }
    for _ in 0..4 { h.key_press(egui::Key::K); settle(&mut h); }
    let heading = h.get_by_label("Behöver dig").rect();
    let button = h.get_all_by_label("Tillåt").next().unwrap().rect();
    assert!(heading.top() > 60.0 && heading.bottom() < button.top(), "{heading:?} {button:?}");
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
    settle(&mut h);
    assert_eq!(waiting(&env, &ids).iter().filter(|w| **w).count(), 1);
}

#[test]
fn a_decision_key_never_answers_a_row_that_is_out_of_view() {
    let (env, ids) = asking(&[BASH, EDIT, BASH]);
    for key in [egui::Key::Enter, egui::Key::Backspace] {
        let mut h = window(&env, egui::vec2(1500.0, 920.0), 1.0);
        let before = waiting(&env, &ids);
        let title = h.get_all_by_label_contains("vill använda").next().unwrap().rect();
        h.hover_at(title.center());
        h.step();
        h.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, -2000.0),
            phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown, modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(20);
        assert!(h.get_all_by_label("Tillåt").next().unwrap().rect().bottom() < 100.0, "the list did not scroll");
        h.key_press_modifiers(egui::Modifiers::COMMAND, key);
        settle(&mut h);
        assert_eq!(waiting(&env, &ids), before, "{key:?} answered a request nobody could see");
        // The press brought the row back, so the next one works.
        h.key_press_modifiers(egui::Modifiers::COMMAND, key);
        settle(&mut h);
        assert_eq!(waiting(&env, &ids).iter().filter(|w| **w).count(), before.iter().filter(|w| **w).count() - 1);
    }
}

#[test]
fn a_two_field_and_a_long_request_look_calm() {
    use crate::theme::ThemeChoice::{Dark, Light};
    let long = long_request();
    for (name, input, size, ppp, themes) in [
        ("72-dold-tva-falt", BASH, egui::vec2(1500.0, 920.0), 1.0, &[(Light, "ljus"), (Dark, "mork")][..]),
        ("73-dold-lang", long.as_str(), egui::vec2(1500.0, 920.0), 1.0, &[(Light, "ljus"), (Dark, "mork")][..]),
        ("74-dold-lang-700", long.as_str(), egui::vec2(700.0, 920.0), 1.0, &[(Light, "ljus")][..]),
        ("75-dold-lang-300-procent", long.as_str(), egui::vec2(640.0, 360.0), 3.0, &[(Dark, "mork")][..]),
    ] {
        let (env, _ids) = asking(&[EDIT, input]);
        let mut h = window(&env, size, ppp);
        for (theme, shade) in themes {
            h.state_mut().theme = *theme;
            save(&mut h, &format!("{name}-{shade}"));
            // The soft edge below the list never lies over the buttons.
            let button = h.get_all_by_label("Tillåt").next().unwrap().rect();
            let _gpu = RENDER.lock().unwrap_or_else(|e| e.into_inner());
            if let Ok(img) = h.render() {
                let at = |y: f32| *img.get_pixel(((button.left() + 7.0) * ppp) as u32, (y * ppp) as u32);
                assert_eq!(at(button.center().y), at(button.bottom() - 6.0), "{name}-{shade}: the button fades at its lower edge");
            }
        }
    }
}

#[test]
fn the_texts_in_the_header_give_way_to_its_buttons() {
    const NAME: &str = "Klarlägg varför bygget av kartorna tar så lång tid på kvällarna";
    let env = seed();
    let mut db = store(&env);
    let project = env.dir.join("spelmotor-med-ett-ganska-långt-namn");
    std::fs::create_dir_all(&project).unwrap();
    let thread = threads::create(&mut db, &env.dir, NAME, Some(&project.display().to_string())).unwrap().id;
    let anton = db.members(&thread).unwrap().remove(0).id;
    let mut wrong = Vec::new();
    for working in [false, true] {
        db.update_runtime(&anton, |r| {
            r.status = if working { RunStatus::Working } else { RunStatus::Idle };
            r.activity = "Läser igenom loggfilerna från alla byggen den här veckan".into();
        }).unwrap();
        for language in ["sv", "de"] {
            for (width, height, ppp) in [(700.0, 620.0, 1.0), (820.0, 620.0, 1.0), (980.0, 620.0, 1.0), (1500.0, 920.0, 1.0), (640.0, 360.0, 3.0)] {
                let mut h = window(&env, egui::vec2(width, height), ppp);
                h.state_mut().prefs.ui_language = language.into();
                h.state_mut().go(Route::Team(thread.clone()));
                settle(&mut h);
                let case = format!("{language}, {width} at {ppp}, working {working}");
                if language == "sv" && width <= 700.0 {
                    save(&mut h, &format!("76-huvud-{width}-{}", if working { "arbetar" } else { "redo" }));
                }
                let header = egui::Rect::from_min_max(egui::pos2(260.0, 0.0), egui::pos2(width, 64.0));
                let in_header = |role| h.query_all_by_role(role).map(|n| n.rect()).filter(|r| header.contains(r.center())).collect::<Vec<_>>();
                let (texts, buttons) = (in_header(egui::accesskit::Role::Label), in_header(egui::accesskit::Role::Button));
                let words = crate::language::Words::new(language);
                let name = h.query_all_by_label_contains("Klarlägg varför").map(|n| n.rect()).find(|r| header.contains(r.center()));
                // At 300 % the buttons can leave room for little more than "…".
                if name.is_none_or(|r| r.width() < if width < 700.0 { 10.0 } else { 40.0 }) { wrong.push(format!("{case}: the name is {name:?}")); }
                let stop = h.query_all_by_label_contains(words.text("Stop")).map(|n| n.rect()).find(|r| header.contains(r.center()));
                if stop.is_some_and(|r| header.contains_rect(r)) != working { wrong.push(format!("{case}: Stop is {stop:?}")); }
                if buttons.is_empty() { wrong.push(format!("{case}: {} buttons", buttons.len())); }
                let all: Vec<_> = texts.iter().chain(&buttons).collect();
                for (i, a) in all.iter().enumerate() {
                    if !header.contains_rect(**a) { wrong.push(format!("{case}: {a:?} is cut off")); }
                    for b in &all[i + 1..] {
                        if a.shrink(0.5).intersects(b.shrink(0.5)) { wrong.push(format!("{case}: {a:?} lies on {b:?}")); }
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn the_greeting_never_pushes_the_field_out_of_the_window() {
    let env = seed();
    let thread = threads::create(&mut store(&env), &env.dir, "Kort", None).unwrap().id;
    for (w, height) in [(700.0, 620.0), (700.0, 660.0), (980.0, 620.0), (980.0, 700.0), (1500.0, 620.0), (1500.0, 920.0)] {
        let mut h = window(&env, egui::vec2(w, height), 1.0);
        h.state_mut().go(Route::Team(thread.clone()));
        settle(&mut h);
        let field = h.get_by_label("Bifoga fil").rect();
        let greeting = h.get_by_label("Beskriv en idé eller ge Anton en uppgift.").rect();
        // The frame of the field and the space below it.
        assert!(field.bottom() + 24.0 <= height, "{w} x {height}: the field ends at {}", field.bottom());
        assert!(greeting.bottom() + 8.0 <= field.top(), "{w} x {height}: {greeting:?} lies on {field:?}");
        if w == 700.0 && height == 620.0 { save(&mut h, "77-tom-trad-700"); }
    }
}

/// An update waits, with as many and as long notes as a release has.
fn offer_update(h: &mut Harness<'static, JarvisApp>) {
    let note = "Anton skriver kortare svar, sparar halvskrivna meddelanden och visar vad som behöver dig även när översikten är dold";
    let release = &mut h.state_mut().release;
    release.ready = true;
    use jarvis_core::selfbuild::changes::{Change, State};
    // One change and five that came along with it.
    release.changes = (1..=6).map(|id| Change {
        id, title: note.into(), state: if id == 1 { State::Ready } else { State::Joined },
        parts: if id == 1 { (2..=6).collect() } else { vec![] }, ..Default::default()
    }).collect();
    // The line about suggestions takes room as well.
    release.changes.push(Change { id: 7, title: "Annat".into(), ..Default::default() });
    settle(h);
}

#[test]
fn an_update_never_takes_the_place_of_a_request() {
    const ONE: &str = r#"{"command":"cargo bench -p net"}"#;
    let long = long_request();
    let mut wrong = Vec::new();
    for (what, input) in [("one field", ONE), ("two fields", BASH), ("long", long.as_str())] {
        for (w, height, ppp) in [(1500.0, 920.0, 1.0), (980.0, 620.0, 1.0), (1280.0, 680.0, 1.5), (784.0, 496.0, 1.25), (640.0, 360.0, 3.0)] {
            for way in ["mouse", "Ctrl+Enter", "Ctrl+Backspace"] {
                // The oldest request comes first.
                let (env, ids) = asking(&[input, EDIT]);
                let mut h = window(&env, egui::vec2(w, height), ppp);
                offer_update(&mut h);
                let button = h.get_all_by_label("Tillåt").next().unwrap().rect();
                match way {
                    "mouse" => press_lower_edge(&mut h, "Tillåt", 0),
                    "Ctrl+Enter" => h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter),
                    _ => h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Backspace),
                }
                settle(&mut h);
                if waiting(&env, &ids) != [false, true] {
                    wrong.push(format!("{what}, {w} x {height} at {ppp}, {way}: the buttons end at {}", button.bottom()));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn an_update_below_a_request_looks_calm() {
    use crate::theme::ThemeChoice::{Dark, Light};
    let (env, _ids) = asking(&[EDIT, BASH]);
    for (size, ppp) in [(egui::vec2(980.0, 620.0), 1.0), (egui::vec2(640.0, 360.0), 3.0)] {
        let mut h = window(&env, size, ppp);
        offer_update(&mut h);
        for (theme, shade) in [(Light, "ljus"), (Dark, "mork")] {
            h.state_mut().theme = theme;
            save(&mut h, &format!("78-uppdatering-{}-{shade}", size.x));
        }
        let button = h.get_all_by_label("Tillåt").next().unwrap().rect();
        // In the lowest window it waits until the request is answered.
        let update = h.query_by_label("Starta om och uppdatera").map(|n| n.rect());
        assert_eq!(update.is_some(), size.y > 500.0);
        assert!(update.is_none_or(|update| button.bottom() < update.top()), "{size:?}: {button:?} {update:?}");
    }
}

#[test]
fn a_card_that_is_taller_than_the_list_is_answered_with_the_keys_alone() {
    let long = long_request();
    for (w, height, ppp) in [(640.0, 360.0, 3.0), (1024.0, 392.0, 1.0)] {
        let (env, ids) = asking(&[BASH, &long, EDIT]);
        let mut h = window(&env, egui::vec2(w, height), ppp);
        h.get_by_label_contains("Visa alla").click();
        settle(&mut h);
        for (move_on, left) in [(false, 2), (true, 1)] {
            if move_on { h.key_press(egui::Key::J); settle(&mut h); }
            // The first press can be the one that brings the row into view.
            for _ in 0..2 {
                if waiting(&env, &ids).iter().filter(|w| **w).count() > left {
                    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
                    settle(&mut h);
                }
            }
            assert_eq!(waiting(&env, &ids).iter().filter(|w| **w).count(), left, "{w} x {height}: the keys never reach the buttons");
        }
    }
}

#[test]
fn a_message_never_moves_the_open_overview() {
    let (env, _) = asking(&[]);
    let db = store(&env);
    let members = db.members(&env.team_id).unwrap();
    for m in &members {
        db.update_runtime(&m.id, |r| r.status = RunStatus::Idle).unwrap();
        db.post_display_message(&env.team_id, &m.name, USER, "Klart, titta gärna").unwrap();
    }
    let mut h = window(&env, egui::vec2(1500.0, 400.0), 1.0);
    h.state_mut().layout.hide_overview = false;
    settle(&mut h);
    let heading = |h: &Harness<'static, JarvisApp>| h.get_by_label("Behöver dig").rect().top();
    let top = heading(&h);
    h.hover_at(egui::pos2(1330.0, 300.0));
    h.step();
    h.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, -2000.0),
        phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown, modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(20);
    let scrolled = heading(&h);
    assert!(scrolled < top - 100.0, "the overview did not scroll: {top} {scrolled}");
    db.post_display_message(&env.team_id, "netcode", USER, "En sak till").unwrap();
    h.state_mut().refresh();
    h.run_steps(20);
    assert_eq!(heading(&h), scrolled, "a message moved the overview");
    // A key still brings its row into view.
    h.key_press(egui::Key::K);
    h.run_steps(20);
    assert!(heading(&h) > scrolled + 50.0, "K does not show the row it selects");
}

#[test]
fn the_update_card_leaves_room_for_the_field_and_for_its_own_button() {
    use crate::theme::ThemeChoice::{Dark, Light};
    let mut wrong = Vec::new();
    for request in [true, false] {
        for (w, height, ppp) in [(980.0, 620.0, 1.0), (784.0, 496.0, 1.25), (700.0, 620.0, 1.0), (1500.0, 920.0, 1.0)] {
            for language in ["sv", "de"] {
                let env = if request { asking(&[EDIT, BASH]).0 } else { without_teams() };
                if !request { seed_jarvis(&env); }
                let mut h = window(&env, egui::vec2(w, height), ppp);
                h.state_mut().prefs.ui_language = language.into();
                offer_update(&mut h);
                let case = format!("{language}, {w} x {height}, request {request}");
                if language == "sv" && w == 980.0 {
                    for (theme, shade) in [(Light, "ljus"), (Dark, "mork")] {
                        h.state_mut().theme = theme;
                        save(&mut h, &format!("79-uppdatering-{}-{shade}", if request { "med-fraga" } else { "utan-fraga" }));
                    }
                }
                let words = crate::language::Words::new(language);
                // The frame of the field ends 15 points below its icon.
                let field = h.get_by_label(words.text("Attach file")).rect();
                if field.bottom() + 15.0 > height { wrong.push(format!("{case}: the field ends at {}", field.bottom() + 15.0)); }
                let Some(button) = h.query_by_label(words.text("Restart and update")).map(|n| n.rect()) else {
                    // A request and the field alone fill the lowest window.
                    if !request || height > 500.0 { wrong.push(format!("{case}: the update is not shown")); }
                    continue;
                };
                let mut texts: Vec<_> = h.query_all_by_label_contains("Anton skriver kortare svar").map(|n| n.rect()).collect();
                if texts.len() != if request { 0 } else { 6 } { wrong.push(format!("{case}: {} notes", texts.len())); }
                texts.push(h.get_by_label(words.text("A new version of Anton is ready")).rect());
                texts.push(h.get_by_label(words.text("Restart to switch to it.")).rect());
                for text in texts {
                    if text.intersects(button) { wrong.push(format!("{case}: the button {button:?} lies on {text:?}")); }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
