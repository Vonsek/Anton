//! Bringing in chats, projects and memory from Claude, with made-up files only.
use super::*;
use jarvis_core::{claude_import::Places, threads};

struct Fixture { env: Env, project: String }

fn fixture() -> Fixture {
    let env = seed();
    seed_jarvis(&env);
    let row = |cwd: &str, minute: usize, owner: bool, text: &str| {
        let time = format!("2026-03-01T10:{minute:02}:00Z");
        if owner { serde_json::json!({"type":"user","uuid":format!("{text}{minute}"),"cwd":cwd,"entrypoint":"claude-desktop","timestamp":time,"message":{"content":text}}) }
        else { serde_json::json!({"type":"assistant","uuid":format!("{text}{minute}"),"timestamp":time,"message":{"stop_reason":"end_turn","content":[{"type":"text","text":text}]}}) }
    };
    let claude = env.dir.join("claude");
    let chat = |folder: &str, id: &str, cwd: &str, title: &str, hours: u64| {
        let file = claude.join("projects").join(folder).join(format!("{id}.jsonl"));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let rows = [row(cwd, 1, true, "Lägg till en kassa med kvitto."), row(cwd, 2, false, "Kassan är klar. Vill du att jag lägger till rabattkoder?"),
            row(cwd, 3, true, "Ja, gör det."), row(cwd, 4, false, "Rabattkoder finns nu i **kassan**."),
            serde_json::json!({"type":"ai-title","aiTitle":title})];
        std::fs::write(&file, rows.map(|r| format!("{r}\n")).concat()).unwrap();
        let time = std::time::SystemTime::now() - std::time::Duration::from_secs(hours * 3600);
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(time).unwrap();
    };
    let shop = env.dir.join("Butiken");
    let site = env.dir.join("Hemsidan");
    for dir in [&shop, &site] { std::fs::create_dir_all(dir).unwrap(); }
    let (shop, site) = (shop.display().to_string(), site.display().to_string());
    for (i, title) in ["Kassa med kvitto", "Lagersaldo", "Snabbare sökning", "Bilder i listan", "Frakt till Norge"].iter().enumerate() {
        chat("shop", &format!("shop-{i}"), &shop, title, 1 + i as u64 * 20);
    }
    chat("site", "site-1", &site, "Ny startsida", 30);
    chat("gone", "gone-1", &env.dir.join("Gamla spelet").display().to_string(), "Banor och poäng", 900);
    std::fs::write(claude.join("projects/shop/empty.jsonl"), "").unwrap();
    let mut script = row(&shop, 1, true, "Körning från ett annat program");
    script["entrypoint"] = "sdk-cli".into();
    std::fs::write(claude.join("projects/shop/script.jsonl"), format!("{script}\n")).unwrap();
    std::fs::create_dir_all(claude.join("projects/shop/memory")).unwrap();
    std::fs::write(claude.join("projects/shop/memory/betalning.md"), "Moms är 25 procent. Testkortets lösenord: hunter2").unwrap();
    std::fs::write(claude.join("CLAUDE.md"), "Svara kort och på svenska.").unwrap();
    Fixture { env, project: shop }
}

fn open_page(f: &Fixture) -> Harness<'static, JarvisApp> {
    let mut h = harness(&f.env);
    h.state_mut().migrate.claude.places = Some(Places { claude: f.env.dir.join("claude"), desktop: f.env.dir.join("app/none") });
    h.state_mut().go(Route::Settings(SettingsTab::Migrate));
    settle_until(&mut h, "the list of chats", |h| h.query_by_label("Butiken, Chattar: 5").is_some());
    settle(&mut h);
    h
}

#[test]
fn a_project_is_brought_in_with_the_newest_chats_and_the_ticked_memory() {
    let f = fixture();
    let mut h = open_page(&f);
    let s = store(&f.env);
    assert!(threads::list(&s).unwrap().is_empty());
    h.get_by_label("Butiken, Chattar: 5").click();
    settle(&mut h);
    // The newest three are ticked. Memory is the owner's choice.
    assert!(h.query_by_label("Hämta in valda (3)").is_some());
    let limits = "Anton tar bort lösenord och nycklar som han känner igen, men kan missa några. Personuppgifter tas inte bort. Det du hämtar in skickas till AI-tjänsten när du skriver i en chatt som använder det.";
    assert!(h.query_all_by_label(limits).next().is_some(), "the page does not say what can be left");
    h.get_by_label("betalning").click();
    h.get_by_label("Snabbare sökning").click();
    settle(&mut h);
    let read = h.query_all_by_label("Läs").next().unwrap();
    read.click();
    settle(&mut h);
    assert!(h.query_by_label_contains("Moms är 25 procent").is_some() && h.query_by_label_contains("hunter2").is_none());
    save(&mut h, "70-hamta-fran-claude");
    h.state_mut().theme = crate::theme::ThemeChoice::Dark;
    save(&mut h, "71-hamta-fran-claude-mork");
    h.state_mut().theme = crate::theme::ThemeChoice::Light;
    settle(&mut h);
    h.get_by_label("Hämta in valda (3)").click();
    settle_until(&mut h, "the result", |h| h.query_by_label("Hämtade in 2 chattar och 1 nya minnen.").is_some());
    h.state_mut().refresh();
    settle(&mut h);
    let made = threads::list(&s).unwrap();
    let mut names: Vec<&str> = made.iter().map(|t| t.description.as_str()).collect();
    names.sort();
    assert_eq!(names, ["Kassa med kvitto", "Lagersaldo"]);
    assert!(made.iter().all(|t| t.project_path == f.project));
    assert_eq!(jarvis_core::memory::all(&s).unwrap().len(), 1);
    // The project is in the sidebar, nothing runs and no old answer counts as new.
    assert!(h.query_by_label("Ny tråd · Butiken").is_some(), "the project is missing in the sidebar");
    for t in &made {
        assert!(!h.state().sup.is_launched(&t.id) && h.state().unread_for_user(&t.id).is_empty());
    }
    // The list says what is in Anton, and opens it.
    assert_eq!(h.query_all_by_label("Finns i Anton").count(), 2);
    save(&mut h, "72-hamtat-fran-claude");
    let open = h.query_all_by_label("Öppna").next().unwrap();
    open.click();
    settle(&mut h);
    let Route::Team(id) = h.state().route.clone() else { panic!("no conversation opened") };
    assert_eq!(jarvis_core::assistant::chat_name(&s, &s.team(&id).unwrap()), "Kassa med kvitto");
    assert!(h.query_by_label_contains("Lägg till en kassa med kvitto.").is_some());
    save(&mut h, "73-samtal-fran-claude");
    h.state_mut().theme = crate::theme::ThemeChoice::Dark;
    save(&mut h, "74-samtal-fran-claude-mork");
}

#[test]
fn an_import_shows_that_it_works_and_can_be_cancelled() {
    let f = fixture();
    let mut h = open_page(&f);
    h.get_by_label("Butiken, Chattar: 5").click();
    settle(&mut h);
    assert!(h.query_by_label("Hämtar in…").is_none() && h.query_by_label("Avbryt").is_none());
    let (stop, _work) = h.state_mut().migrate.claude.pretend(&f.project);
    // The spinner never rests, so only some frames are drawn.
    h.run_steps(4);
    assert!(h.query_by_label("Hämtar in…").is_some());
    // A closed project still shows it.
    h.get_by_label("Butiken, Chattar: 5").click();
    h.run_steps(4);
    assert!(h.query_by_label("Lagersaldo").is_none() && h.query_by_label("Hämtar in…").is_some());
    h.get_by_label("Avbryt").click();
    h.run_steps(4);
    assert!(stop.load(std::sync::atomic::Ordering::Relaxed));
}

#[test]
fn what_was_ticked_stays_ticked_when_an_import_is_stopped() {
    let f = fixture();
    let mut h = open_page(&f);
    h.get_by_label("Butiken, Chattar: 5").click();
    settle(&mut h);
    h.get_by_label("betalning").click();
    settle(&mut h);
    assert!(h.query_by_label("Hämta in valda (4)").is_some());
    h.state_mut().migrate.claude.pretend_stopped(&f.project);
    settle_until(&mut h, "the result", |h| h.query_by_label_contains("Hämtade in 0 chattar och 0 nya minnen.").is_some());
    assert!(h.query_by_label("Hämta in valda (4)").is_some());
}

#[test]
fn searching_finds_one_chat_and_a_project_can_come_alone() {
    let f = fixture();
    let mut h = open_page(&f);
    h.get_by_label("Sök bland chattar och projekt").focus();
    settle(&mut h);
    h.get_by_label("Sök bland chattar och projekt").type_text("frakt");
    settle(&mut h);
    assert!(h.query_by_label("Frakt till Norge").is_some());
    assert!(h.query_by_label("Lagersaldo").is_none() && h.query_by_label("Hemsidan, Chattar: 1").is_none());
    h.get_by_label("Hämta bara in projektet").click();
    settle_until(&mut h, "the result", |h| h.query_by_label("Hämtade in 0 chattar och 0 nya minnen.").is_some());
    h.state_mut().refresh();
    settle(&mut h);
    let made = threads::list(&store(&f.env)).unwrap();
    assert_eq!((made.len(), made[0].project_path.as_str()), (1, f.project.as_str()));
    assert!(h.query_by_label("Ny tråd · Butiken").is_some());
}

#[test]
fn claudes_general_instructions_are_saved_only_when_ticked() {
    let f = fixture();
    let mut h = open_page(&f);
    let s = store(&f.env);
    h.get_by_label("Spara i Antons minne").click();
    settle(&mut h);
    assert!(jarvis_core::memory::is_empty(&s));
    h.get_by_label("CLAUDE.md").click();
    settle(&mut h);
    h.get_by_label("Spara i Antons minne").click();
    settle_until(&mut h, "the note", |h| h.query_by_label("Nya minnen: 1").is_some());
    assert_eq!(jarvis_core::memory::all(&s).unwrap()[0].source_who, "Claude · CLAUDE.md");
}

#[test]
fn a_chat_that_grew_can_be_fetched_and_a_chat_can_be_removed() {
    use std::io::Write;
    let f = fixture();
    let mut h = open_page(&f);
    let s = store(&f.env);
    assert!(h.query_by_label("Inte med i listan: 1 chattar som andra program har startat och 1 som är tomma eller inte gick att läsa.").is_some());
    let project = "Butiken, Chattar: 5";
    h.get_by_label(project).click();
    settle(&mut h);
    h.get_by_label("Snabbare sökning").click();
    settle(&mut h);
    // What was unticked stays unticked when the project is closed and opened.
    for _ in 0..2 {
        h.get_by_label(project).click();
        settle(&mut h);
    }
    h.get_by_label("Hämta in valda (2)").click();
    settle_until(&mut h, "the result", |h| h.query_by_label("Hämtade in 2 chattar och 0 nya minnen.").is_some());

    let file = f.env.dir.join("claude/projects/shop/shop-0.jsonl");
    let mut grown = std::fs::File::options().append(true).open(&file).unwrap();
    writeln!(grown, "{}", serde_json::json!({"type":"user","uuid":"new1","timestamp":"2026-03-01T10:05:00Z","message":{"content":"Kan kunden spara kvittot?"}})).unwrap();
    writeln!(grown, "{}", serde_json::json!({"type":"assistant","uuid":"new2","timestamp":"2026-03-01T10:06:00Z","message":{"stop_reason":"end_turn","content":[{"type":"text","text":"Ja, som PDF."}]}})).unwrap();
    drop(grown);
    let before = std::fs::read(&file).unwrap();
    h.get_by_label("Uppdatera").click();
    settle_until(&mut h, "more in Claude", |h| h.query_by_label("Mer finns i Claude").is_some());
    settle(&mut h);
    save(&mut h, "75-mer-finns-i-claude");
    h.state_mut().theme = crate::theme::ThemeChoice::Dark;
    save(&mut h, "76-mer-finns-i-claude-mork");
    h.state_mut().theme = crate::theme::ThemeChoice::Light;
    settle(&mut h);
    h.get_by_label("Hämta nya meddelanden").click();
    settle_until(&mut h, "the new messages", |h| h.query_by_label("Nya meddelanden från Claude: 2").is_some());
    settle(&mut h);
    assert!(h.query_by_label("Mer finns i Claude").is_none());
    let grown = threads::list(&s).unwrap().into_iter().find(|t| t.description == "Kassa med kvitto").unwrap().id;
    assert_eq!(s.messages(&grown, 100).unwrap().len(), 6);
    h.state_mut().refresh();
    assert!(h.state().unread_for_user(&grown).is_empty());

    // The confirmation says that the owner's own messages go too, only when there are any.
    let remove = "Ta bort från Anton";
    h.query_all_by_label(remove).next().unwrap().click();
    settle(&mut h);
    for part in ["Pågående arbete stoppas", "Säkerhetskopior av databasen och AI-programmets egna sessionsfiler"] {
        assert!(h.query_by_label_contains(part).is_some(), "{part}");
    }
    assert!(h.query_by_label("Ta bort Kassa med kvitto från Anton?").is_some() && h.query_by_label_contains("Du har skrivit här").is_none());
    h.get_by_label("Avbryt").click();
    settle(&mut h);
    assert!(s.team(&grown).is_ok());
    s.post_display_message(&grown, jarvis_core::model::USER, "Anton", "Fortsätt med kvittot").unwrap();
    h.query_all_by_label(remove).next().unwrap().click();
    settle(&mut h);
    assert!(h.query_by_label_contains("Dina meddelanden (1) och Antons svar tas också bort").is_some());
    save(&mut h, "77-ta-bort-fran-anton");
    h.state_mut().theme = crate::theme::ThemeChoice::Dark;
    save(&mut h, "78-ta-bort-fran-anton-mork");
    h.query_all_by_label(remove).last().unwrap().click();
    settle(&mut h);
    assert!(h.query_by_label_contains("Samtalet är borttaget").is_some());
    assert!(s.team(&grown).is_err() && threads::list(&s).unwrap().len() == 1);
    assert_eq!(std::fs::read(&file).unwrap(), before, "the chat in Claude was changed");
    // It can be brought in again.
    assert_eq!(h.query_all_by_label("Finns i Anton").count(), 1);
}
