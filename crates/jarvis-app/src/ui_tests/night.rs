//! The page for the night and the morning, from the queue to what came of it.
use super::*;
use jarvis_core::night::{self, Plan, State};
use jarvis_core::quota::{self, AccountQuota, QuotaWindow};

fn quotas(s: &Store) {
    for (p, left) in [(Provider::Claude, 64), (Provider::Codex, 38)] {
        quota::save(s, &AccountQuota { provider: p, account_id: None, plan: Some("Max".into()), note: None, checked_at_ms: now_ms(),
            windows: vec![QuotaWindow { label: "Veckogräns".into(), remaining_pct: Some(left), resets_at_ms: Some(now_ms() + 86_400_000), status: "allowed".into() }] });
    }
}

/// This hour, in the night that ends at `morning`.
fn at(morning: i64, hours_before: i64) -> i64 {
    morning - hours_before * 3_600_000
}

fn page(env: &Env, clock: i64) -> Harness<'static, JarvisApp> {
    let mut h = harness(env);
    h.state_mut().night.clock = Some(clock);
    h.state_mut().go(Route::Night);
    settle(&mut h);
    h
}

fn queued(env: &Env) -> Vec<String> {
    night::queue(&store(env)).unwrap().into_iter().map(|j| j.text).collect()
}

fn suggested_project(env: &Env, name: &str) -> String {
    let mut s = store(env);
    let folder = env.dir.join(name);
    std::fs::create_dir(&folder).unwrap();
    let team = Team {
        id: new_id(), name: name.into(), description: String::new(), project_path: folder.display().to_string(),
        permission_mode: PermissionMode::Ask, isolate_plugins: false, created_at: now_ms(),
    };
    s.create_team(&team, &[member(&team.id, "lead", true, Provider::Claude, "claude-opus-5-5", "")]).unwrap();
    s.create_task(&team.id, "Granska testerna", "", Some("lead"), "lead").unwrap();
    team.project_path
}

#[test]
fn night_suggestion_does_not_drop_a_missing_project() {
    let env = seed();
    seed_jarvis(&env);
    let folder = suggested_project(&env, "Lunden");
    let mut h = page(&env, night::morning_after(now_ms()).unwrap() + 3_600_000);
    h.set_size(egui::vec2(1500.0, 1500.0));
    settle(&mut h);
    let add = h.get_by_label("Lägg i kön: Lunden · Granska testerna");
    std::fs::rename(&folder, env.dir.join("moved")).unwrap();
    add.click();
    settle(&mut h);
    assert!(queued(&env).is_empty(), "the job was queued without its project");
    assert!(h.state().toasts.iter().any(|t| t.kind == crate::app::ToastKind::Error && t.text.contains(&folder)),
        "the owner needs to know which project is unavailable");
}

#[test]
fn night_suggestion_keeps_the_same_task_in_another_project() {
    let env = seed();
    seed_jarvis(&env);
    let first = suggested_project(&env, "Lunden");
    let second = suggested_project(&env, "Viken");
    let s = store(&env);
    night::add(&s, "Granska testerna", &first, now_ms()).unwrap();
    let mut h = page(&env, night::morning_after(now_ms()).unwrap() + 3_600_000);
    h.set_size(egui::vec2(1500.0, 1500.0));
    settle(&mut h);
    assert!(h.query_by_label("Lägg i kön: Lunden · Granska testerna").is_none());
    h.get_by_label("Lägg i kön: Viken · Granska testerna").click();
    settle(&mut h);
    let projects: Vec<_> = night::queue(&s).unwrap().into_iter().map(|j| j.project).collect();
    assert_eq!(projects, [first, second]);
}

#[test]
fn the_evening_page_queues_orders_and_limits_the_night() {
    let env = seed();
    seed_jarvis(&env);
    let s = store(&env);
    quotas(&s);
    let project = env.dir.join("demoatlas").display().to_string();
    for (text, folder) in [("Gå igenom alla tester som ibland faller, och laga dem", project.as_str()), ("Skriv om startsidan så att den laddar snabbare", &project), ("Sammanfatta veckans ändringar", "")] {
        night::add(&s, text, folder, now_ms()).unwrap();
    }
    let morning = night::morning_after(now_ms()).unwrap();
    let mut h = page(&env, at(morning, 7) - 90 * 60_000);
    h.state_mut().theme = crate::theme::ThemeChoice::Light;
    save(&mut h, "93-natt-kvall-ljus");
    h.state_mut().theme = crate::theme::ThemeChoice::Dark;
    save(&mut h, "94-natt-kvall-mork");
    h.query_all_by_label("Gör senare").next().unwrap().click();
    settle(&mut h);
    assert_eq!(queued(&env)[0], "Skriv om startsidan så att den laddar snabbare");
    h.query_all_by_label("Ta bort ur kön").last().unwrap().click();
    settle(&mut h);
    assert_eq!(queued(&env).len(), 2);
    let field = h.query_by_role(egui::Role::MultilineTextInput).unwrap();
    field.focus();
    h.run_steps(2);
    h.input_mut().events.push(egui::Event::Text("Rensa gamla loggar".into()));
    settle(&mut h);
    // The suggestions have the same button, so take the one below the field.
    h.query_all_by_label("Lägg i kön").last().unwrap().click();
    settle(&mut h);
    assert_eq!(queued(&env).last().unwrap(), "Rensa gamla loggar");
    let limit = Plan::load(&s).limit;
    h.query_by_role(egui::Role::Slider).unwrap().focus();
    h.run_steps(2);
    h.key_press(egui::Key::ArrowRight);
    settle(&mut h);
    assert_eq!(Plan::load(&s).limit, limit + 1);
}

#[test]
fn the_morning_page_shows_what_was_done_once_as_news() {
    let env = seed();
    seed_jarvis(&env);
    let s = store(&env);
    quotas(&s);
    let now = now_ms();
    let morning = night::morning_after(now).unwrap() - 86_400_000;
    let project = env.dir.join("demoatlas").display().to_string();
    let jobs = [
        ("Gå igenom alla tester som ibland faller, och laga dem", State::Done, "Tre tester berodde på klockan. De är lagade och har gått hundra gånger utan fel.", 3.0),
        ("Skriv om startsidan så att den laddar snabbare", State::Asks, "Den nya sidan är klar att titta på. Får jag slå ihop den?", 4.0),
        ("Byt ut det gamla biblioteket för bilder", State::Failed, "Arbetet avbröts flera gånger innan det blev klart.", 1.0),
        ("Rita om kartans nivåer", State::Paused, "Nattens gräns är nådd. Jobbet fortsätter nästa natt.", 2.0),
    ];
    for (n, (text, state, said, used)) in jobs.iter().enumerate() {
        let id = night::add(&s, text, &project, now).unwrap();
        let state = match state { State::Done => "done", State::Asks => "asks", State::Failed => "failed", _ => "paused" };
        let from = at(morning, 7) + n as i64 * 5_000_000;
        rusqlite::Connection::open(s.path()).unwrap().execute("UPDATE night_jobs SET state=?2,said=?3,used=?4,morning=?5,started=?6,ended=?7 WHERE id=?1",
            rusqlite::params![id, state, said, used, morning, from, from + 4_000_000]).unwrap();
    }
    let mut h = harness(&env);
    settle(&mut h);
    assert!(h.query_by_label("Morgonkoll · 4 jobb").is_some());
    h.state_mut().night.clock = Some(morning + 90 * 60_000);
    h.get_by_label("Morgonkoll · 4 jobb").click();
    settle(&mut h);
    h.state_mut().theme = crate::theme::ThemeChoice::Light;
    h.set_size(egui::vec2(1500.0, 1500.0));
    save(&mut h, "95-morgon-ljus");
    h.state_mut().theme = crate::theme::ThemeChoice::Dark;
    save(&mut h, "96-morgon-mork");
    assert!(h.query_by_label("Det här blev gjort i natt").is_some());
    assert!(h.query_by_label("Morgonkoll · 4 jobb").is_none(), "the page was opened and is still news");
    h.get_by_label("Försök igen i natt").click();
    settle(&mut h);
    assert_eq!(queued(&env).last().unwrap(), "Byt ut det gamla biblioteket för bilder");
}

#[test]
fn a_running_night_is_seen_and_disturbs_nobody() {
    let env = seed();
    seed_jarvis(&env);
    let mut s = store(&env);
    quotas(&s);
    let chat = jarvis_core::threads::create(&mut s, &env.dir, "Nattjobb", None).unwrap();
    let id = night::add(&s, "Gå igenom alla tester som ibland faller", "", now_ms()).unwrap();
    night::begin(&s, now_ms()).unwrap();
    rusqlite::Connection::open(s.path()).unwrap().execute("UPDATE night_jobs SET state='running',thread=?2,morning=?3,started=?4 WHERE id=?1",
        rusqlite::params![id, chat.id, night::morning_after(now_ms()).unwrap(), now_ms()]).unwrap();
    s.post_display_message(&chat.id, "Anton", USER, "Tre tester är lagade.").unwrap();
    let morning = night::morning_after(now_ms()).unwrap();
    let mut h = page(&env, at(morning, 3));
    save(&mut h, "97-natt-arbetar");
    assert!(crate::night::is_quiet(h.state(), &chat.id));
    let told = |h: &Harness<'static, JarvisApp>| crate::home::push_items(h.state()).iter().any(|i| i.detail.contains("Tre tester"));
    assert!(!told(&h), "the phone rang at night");
    night::wait_for_night(&s).unwrap();
    rusqlite::Connection::open(s.path()).unwrap().execute("UPDATE night_jobs SET state='done',ended=?2 WHERE id=?1", rusqlite::params![id, now_ms()]).unwrap();
    h.state_mut().dirty = true;
    settle(&mut h);
    if !night::is_night(now_ms()) { assert!(told(&h), "the morning says nothing"); }
}

#[test]
fn night_project_labels_distinguish_queued_folders_with_the_same_name() {
    let env = seed();
    let s = store(&env);
    for parent in ["Norr", "Söder"] {
        let project = env.dir.join(parent).join("Butiken");
        std::fs::create_dir_all(&project).unwrap();
        night::add(&s, "Granska kassan", project.to_str().unwrap(), now_ms()).unwrap();
    }
    let h = page(&env, at(night::morning_after(now_ms()).unwrap(), 9));
    for parent in ["Norr", "Söder"] {
        assert!(h.query_by_label_contains(parent).is_some(), "missing {parent} in the queue");
    }
}

#[test]
fn night_project_labels_keep_a_selected_drive_root_visible() {
    let env = seed();
    let root = env.dir.ancestors().last().unwrap().to_str().unwrap();
    store(&env).touch_project(root).unwrap();
    let mut h = page(&env, at(night::morning_after(now_ms()).unwrap(), 9));
    h.get_by_role(egui::Role::ComboBox).click();
    settle(&mut h);
    h.get_by_label(root).click();
    settle(&mut h);
    assert!(h.query_by_role_and_label(egui::Role::ComboBox, &format!("Projekt: {root}")).is_some());
}
