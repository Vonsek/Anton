//! Ctrl+K finds conversations, messages, tasks, files and memories, and opens what was chosen.
use super::*;
use jarvis_core::find::Kind;

fn put(env: &Env, path: &str, text: &str) {
    let path = env.dir.join("demoatlas").join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn write(h: &mut Harness<'static, JarvisApp>, text: &str) {
    settle(h);
    h.input_mut().events.push(egui::Event::Text(text.into()));
    settle(h);
}

fn found<'a>(h: &'a Harness<'static, JarvisApp>) -> &'a jarvis_core::find::Found {
    match &h.state().dialog { Some(Dialog::Find(view)) => view.found(), _ => panic!("the search is not open") }
}

/// Every place that can be searched has something about the fog.
fn fog() -> Env {
    let env = seed();
    seed_jarvis(&env);
    let mut s = store(&env);
    s.post_display_message(&env.team_id, "lead", USER, "Dimman över bron ritas nu i halva upplösningen och kostar 1,2 ms i stället för 3,9.").unwrap();
    s.post_display_message(jarvis_core::assistant::ID, USER, "Anton", "Hur gick det med dimman i hamnen?").unwrap();
    s.create_task(&env.team_id, "Mjukare dimma vid horisonten", "Dimman klipps av vid 800 meter. Den ska tona ut.", None, "lead").unwrap();
    jarvis_core::memory::remember(&s, "Dimma ska aldrig vara helt grå, den ska ta färg av himlen", USER).unwrap();
    jarvis_core::threads::create(&mut s, &env.dir, "Dimma i hamnen", None).unwrap();
    put(&env, "src/render/dimma.rs", "//! Dimman ritas i halva upplösningen.\npub const SLUT: f32 = 800.0;\n");
    put(&env, "src/render/himmel.rs", "/// Färgen som dimman tar av himlen.\npub fn färg(höjd: f32) -> [f32; 3] {\n    let dimma = höjd / 800.0;\n    [dimma, dimma, 1.0]\n}\n");
    env
}

#[test]
fn ctrl_k_finds_everything_and_enter_opens_it() {
    let env = fog();
    let mut h = harness(&env);
    settle(&mut h);
    h.state_mut().theme = crate::theme::ThemeChoice::Light;
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    settle(&mut h);
    // Before anything is written it shows the latest conversations.
    assert!(h.query_by_label("Senaste samtalen").is_some());
    save(&mut h, "90-sok-tom");
    write(&mut h, "dimma");
    settle_until(&mut h, "the files", |h| found(h).count(Kind::File) == 2 && !found(h).more);
    assert_eq!([Kind::Chat, Kind::Message, Kind::Task, Kind::Memory].map(|k| found(&h).count(k)), [1, 2, 1, 1]);
    save(&mut h, "91-sok-ljus");
    h.state_mut().theme = crate::theme::ThemeChoice::Dark;
    h.get_by_label("Filer 2").click();
    settle(&mut h);
    save(&mut h, "92-sok-filer-mork");
    h.get_by_label("Allt").click();
    settle(&mut h);
    // The conversation is first and the messages follow.
    h.key_press(egui::Key::ArrowDown);
    settle(&mut h);
    h.key_press(egui::Key::Enter);
    settle(&mut h);
    assert!(h.state().dialog.is_none());
    assert_eq!(h.state().route, Route::Home, "the newest message is in the main chat");
}

#[test]
fn an_old_message_that_the_window_no_longer_holds_can_be_opened() {
    let env = fog();
    let s = store(&env);
    let old = s.post_display_message(&env.team_id, USER, "lead", "Kom ihåg sälarna på kajen").unwrap();
    for n in 0..700 { s.post_display_message(&env.team_id, "lead", USER, &format!("Rad {n}")).unwrap(); }
    let mut h = harness(&env);
    settle(&mut h);
    assert!(!h.state().snap.team(&env.team_id).unwrap().messages.iter().any(|m| m.id == old.id), "the test needs an older message");
    crate::finder::open(h.state_mut(), "sälarna");
    settle_until(&mut h, "the message", |h| found(h).count(Kind::Message) == 1);
    h.key_press(egui::Key::Enter);
    settle(&mut h);
    assert_eq!(h.state().route, Route::Team(env.team_id.clone()));
    assert!(h.query_by_label_contains("Kom ihåg sälarna på kajen").is_some());
}

#[test]
fn the_box_beside_the_conversations_leads_to_the_whole_search() {
    let env = fog();
    let mut h = harness(&env);
    settle(&mut h);
    h.state_mut().search = "horisonten".into();
    settle(&mut h);
    h.get_by_label("Sök i allt").click();
    settle_until(&mut h, "the task", |h| matches!(h.state().dialog, Some(Dialog::Find(_))) && found(h).count(Kind::Task) == 1);
    assert!(h.state().search.is_empty());
    h.key_press(egui::Key::Enter);
    settle(&mut h);
    assert!(matches!(&h.state().dialog, Some(Dialog::Task(t)) if t.task.title.contains("horisonten")));
    h.state_mut().dialog = None;
    crate::finder::open(h.state_mut(), "zzzz");
    settle_until(&mut h, "the end", |h| !found(h).more && h.query_by_label_contains("Inga träffar").is_some());
    h.key_press(egui::Key::Escape);
    settle(&mut h);
    assert!(h.state().dialog.is_none());
}
