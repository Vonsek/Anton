//! Several conversations with Anton, each with its own draft and history.
use super::*;
use jarvis_core::{assistant, threads};

fn open_thread(h: &Harness<'static, JarvisApp>) -> String {
    match &h.state().route {
        Route::Team(id) if threads::is_thread(id) => id.clone(),
        other => panic!("no thread is open: {other:?}"),
    }
}

#[test]
fn threads_keep_their_own_draft_history_and_name() {
    let env = seed();
    seed_jarvis(&env);
    let mut h = harness(&env);
    h.state_mut().idea = "Utkast i huvudchatten".into();
    settle(&mut h);
    h.get_by_label("Ny tråd").click();
    settle(&mut h);
    let first = open_thread(&h);
    h.state_mut().ui_for(&first).draft = "Utkast i första".into();
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::T);
    settle(&mut h);
    let second = open_thread(&h);
    assert_ne!(first, second);
    assert!(h.state_mut().send_with_files(&second, assistant::NAME, "Bygg en ny startsida", &[]));
    h.state_mut().refresh();
    settle(&mut h);
    // Once in the conversation, once as the name of the thread.
    assert!(h.query_all_by_label_contains("Bygg en ny startsida").count() >= 2);
    let s = store(&env);
    assert_eq!(s.messages(&second, 10).unwrap().len(), 1);
    assert!(s.messages(&first, 10).unwrap().is_empty());
    assert_eq!(s.messages(assistant::ID, 10).unwrap().len(), 3);
    assert_eq!(h.state_mut().ui_for(&first).draft, "Utkast i första");
    assert_eq!(h.state().idea, "Utkast i huvudchatten");
    // The main chat is one click away and still shows its own history.
    h.get_by_label("Anton").click();
    settle(&mut h);
    assert_eq!(h.state().route, Route::Home);
}

/// Anton makes a folder for a team that has none, named after the team's id.
#[test]
fn a_team_without_a_folder_of_its_own_goes_by_its_name() {
    let env = seed();
    seed_jarvis(&env);
    let mut s = store(&env);
    jarvis_core::delegation::delegate(&mut s, "Kodteamet", "Gör knappen större", Some(&["developer".into()])).unwrap();
    let team = s.team_by_name("Kodteamet").unwrap().unwrap();
    assert!(team.project_path.ends_with(&team.id));
    let mut h = harness(&env);
    settle(&mut h);
    assert!(h.query_by_label("Ny tråd · Kodteamet").is_some());
    threads::create(&mut s, &env.dir, "Fråga om knappen", Some(&team.project_path)).unwrap();
    let mut h = harness(&env);
    settle(&mut h);
    assert_eq!(h.query_all_by_label("Ny tråd · Kodteamet").count(), 1, "a thread in the folder changed its name");
    assert!(h.query_by_label_contains(&team.id).is_none(), "the folder is shown by its id");
}

#[test]
fn threads_can_be_renamed_archived_and_restored() {
    let env = seed();
    seed_jarvis(&env);
    let mut s = store(&env);
    let project = s.team(&env.team_id).unwrap().project_path;
    let id = threads::create(&mut s, &env.dir, "Nätkod", Some(&project)).unwrap().id;
    let other = threads::create(&mut s, &env.dir, "Resan till Rom", None).unwrap().id;
    s.post_display_message(&other, assistant::NAME, USER, "Flyget är bokat till fredag.").unwrap();
    s.post_display_message(&id, USER, assistant::NAME, "Varför tappar spelare anslutningen?").unwrap();
    s.post_display_message(&id, assistant::NAME, USER, "**Orsaken** är hittad: servern stänger anslutningen efter 30 sekunder.").unwrap();
    let mut h = harness(&env);
    h.state_mut().go(Route::Team(id.clone()));
    settle(&mut h);
    assert!(h.query_by_label("Ny tråd · demoatlas").is_some(), "the project group is missing");
    assert!(h.query_by_label("Resan till Rom, Nytt svar").is_some());
    save(&mut h, "50-tradar");
    h.state_mut().dialog = Some(Dialog::RenameThread { id: id.clone(), name: "Nätkod och ping".into() });
    settle(&mut h);
    save(&mut h, "51-byt-namn-trad");
    h.get_by_label("Spara").click();
    settle(&mut h);
    assert!(h.state().dialog.is_none());
    assert_eq!(assistant::chat_name(&s, &s.team(&id).unwrap()), "Nätkod och ping");
    h.state_mut().archive_thread(&id);
    h.state_mut().refresh();
    settle(&mut h);
    assert_eq!(h.state().route, Route::Home);
    assert!(h.state().snap.team(&id).is_none());
    assert_eq!(s.messages(&id, 10).unwrap().len(), 2, "archiving lost history");
    h.get_by_label("Arkiverade (1)").click();
    settle(&mut h);
    h.get_by_label("Nätkod och ping").click();
    settle(&mut h);
    assert_eq!(open_thread(&h), id);
    assert!(!threads::archived(&s, &id));
}

#[test]
fn a_projects_threads_and_agents_share_one_group() {
    let env = seed();
    seed_jarvis(&env);
    let mut s = store(&env);
    let project = s.team(&env.team_id).unwrap().project_path;
    // The same folder, written another way.
    let folder = format!("{}/", project.replace('\\', "/").to_uppercase());
    threads::create(&mut s, &env.dir, "Fixa kartan", Some(&folder)).unwrap();
    let mut h = harness(&env);
    settle(&mut h);
    assert!(h.query_by_label("Nytt team").is_none(), "Anton starts agents, the owner starts threads");
    assert!(h.query_by_label("Team").is_none(), "there is still a separate list of teams");
    // One heading for the folder, with its own button for a new thread.
    assert_eq!(h.query_all_by_label_contains("Ny tråd · ").filter(|n| egui_kittest::kittest::NodeT::accesskit_node(n).label().is_some_and(|l| l.to_lowercase().ends_with("demoatlas"))).count(), 1);
    let thread = h.get_by_label("Fixa kartan").rect();
    let agents = h.query_all_by_label_contains("demoatlas").map(|n| n.rect()).find(|r| r.height() > 40.0 && r.left() < 300.0).expect("the agents are missing");
    assert!(agents.top() >= thread.bottom() && agents.top() - thread.bottom() < 12.0, "the agents are not under their project: {thread:?} {agents:?}");
    save(&mut h, "66-projekt-i-sidofalt");
    h.input_mut().events.push(egui::Event::PointerMoved(agents.center()));
    for pressed in [true, false] {
        h.input_mut().events.push(egui::Event::PointerButton { pos: agents.center(), button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.step();
    }
    settle(&mut h);
    assert_eq!(h.state().route, Route::Team(env.team_id.clone()));
}

#[test]
fn the_subscriptions_page_is_reachable_below_many_threads_and_opens_the_working_one() {
    let env = seed();
    seed_jarvis(&env);
    let mut s = store(&env);
    let ids: Vec<String> = (0..30).map(|i| threads::create(&mut s, &env.dir, &format!("Samtal {i}"), None).unwrap().id).collect();
    let anton = s.member_by_name(&ids[3], assistant::NAME).unwrap().unwrap();
    s.update_runtime(&anton.id, |r| r.status = RunStatus::Working).unwrap();
    let mut h = harness(&env);
    h.set_size(egui::vec2(1500.0, 2300.0));
    h.state_mut().refresh();
    h.state_mut().go(Route::Accounts);
    settle(&mut h);
    // The name alone, because a thread has only one agent.
    let link = h.get_all_by_role(egui::accesskit::Role::Link).find(|n| {
        egui_kittest::kittest::NodeT::accesskit_node(n).label().as_deref() == Some("Samtal 3")
    }).expect("the working thread is missing");
    link.click();
    settle(&mut h);
    assert_eq!(h.state().route, Route::Team(ids[3].clone()));
    h.set_size(egui::vec2(1500.0, 920.0));
    settle(&mut h);
    let row = h.get_by_label("Abonnemang").rect();
    assert!(row.bottom() < h.get_by_label("Inställningar").rect().top() + 1.0 && row.top() > 700.0, "the list pushed the row away: {row:?}");
    save(&mut h, "52-abonnemang-under-tradar");
    h.get_by_label("Abonnemang").click();
    settle(&mut h);
    assert_eq!(h.state().route, Route::Accounts);
}

/// The main chat after Anton started three threads and got one answer.
pub(super) fn seed_work(env: &Env) -> [String; 3] {
    seed_jarvis(env);
    let mut s = store(env);
    let db = rusqlite::Connection::open(s.path()).unwrap();
    let names = ["Fixa exportknappen", "Snabba upp bygget", "Resan till Rom"];
    let ids = names.map(|name| threads::create(&mut s, &env.dir, name, None).unwrap().id);
    let say = |id: &str, chat: &str, from: &str, to: &str, text: &str, ago: i64| {
        db.execute("INSERT INTO messages(id,team_id,sender,recipient,text,created_at) VALUES(?1,?2,?3,?4,?5,?6)",
            (id, chat, from, to, text, now_ms() - ago * 60_000)).unwrap();
    };
    db.execute("UPDATE messages SET created_at=created_at-3600000 WHERE team_id=?1", [assistant::ID]).unwrap();
    let main = assistant::ID;
    say("wish", main, USER, "Anton", "Exportknappen gör inget i Safari, bygget är segt och jag behöver en plan för Rom.", 40);
    for (id, n) in ids.iter().zip(1..) {
        say(&format!("brief-{n}"), id, "@anton", "Anton", "Mål: det ska fungera igen. Läs först koden och visa hur du har provat.", 39);
    }
    say("started", main, "Anton", USER, &format!("Jag har startat tre trådar: {}, {} och {}. Du behöver inte göra något nu.",
        threads::links::link(names[0], &ids[0]), threads::links::link(names[1], &ids[1]), threads::links::link(names[2], &ids[2])), 38);
    say("result-brief-1", main, "@result", "Anton", "Klart", 6);
    say("done", main, "Anton", USER, &format!("{} är klar. Knappen fungerar i Safari igen, provat i tre versioner.", threads::links::link(names[0], &ids[0])), 5);
    say("fixed", &ids[0], "Anton", USER, "Knappen fungerar i Safari igen.", 6);
    let worker = s.member_by_name(&ids[1], assistant::NAME).unwrap().unwrap();
    s.update_runtime(&worker.id, |r| r.status = RunStatus::Working).unwrap();
    s.create_permission(&ids[2], assistant::NAME, "WebFetch", r#"{"url":"https://example.com/rom"}"#).unwrap();
    ids
}

#[test]
fn the_main_chat_links_to_its_threads_and_back() {
    let env = seed();
    let ids = seed_work(&env);
    let mut h = harness(&env);
    h.set_size(egui::vec2(1500., 1150.));
    settle(&mut h);
    save(&mut h, "53-lankar");
    h.state_mut().theme = crate::theme::ThemeChoice::Dark;
    save(&mut h, "53-lankar-mork");
    h.state_mut().theme = crate::theme::ThemeChoice::Light;
    settle(&mut h);
    let link = |label: &str| (egui::Role::Link, label.to_owned());
    // A card under the reply that started the work, with what happens now.
    assert!(h.query_by_role_and_label(egui::Role::Link, "Resan till Rom, 1 väntar på ditt OK").is_some());
    assert_eq!(h.query_all_by_label_contains("Fixa exportknappen, Klart").count(), 1, "a card repeats the link of a report");
    for (role, label) in [link("Snabba upp bygget")] {
        h.get_by_role_and_label(role, &label).click();
        settle(&mut h);
        assert_eq!(open_thread(&h), ids[1]);
    }
    save(&mut h, "54-trad-fran-lank");
    // The brief leads back to the reply that told about it.
    h.get_by_role_and_label(egui::Role::Link, "Huvudchatt").click();
    settle(&mut h);
    assert_eq!(h.state().route, Route::Home);
    assert_eq!(h.state().reading.page(assistant::ID).unwrap().last().unwrap().id, "started");
    // A card opens its thread, also from the archive.
    threads::set_archived(&store(&env), &ids[0], true).unwrap();
    h.state_mut().refresh();
    settle(&mut h);
    h.get_by_role_and_label(egui::Role::Link, "Fixa exportknappen, I arkivet").click();
    settle(&mut h);
    assert_eq!(open_thread(&h), ids[0]);
    assert!(!threads::archived(&store(&env), &ids[0]));
    // Nothing happens to the chat if the link leads nowhere.
    h.state_mut().open_chat("#anton-direct-gone");
    h.state_mut().open_chat("#install");
    settle(&mut h);
    assert_eq!(open_thread(&h), ids[0]);
    assert!(h.query_by_label("Samtalet finns inte längre").is_some());
    assert!(crate::answer::OPENED.with_borrow(Vec::is_empty), "a link to a thread went to the browser");
}

#[test]
fn lists_show_the_title_of_a_link_and_not_its_address() {
    let env = seed();
    seed_work(&env);
    let mut h = harness(&env);
    settle(&mut h);
    assert!(h.query_by_label_contains("Fixa exportknappen är klar. Knappen fungerar").is_some());
    h.state_mut().search = "provat i tre".into();
    settle(&mut h);
    assert!(h.query_by_label_contains("](#").is_none(), "an address is shown");
}

#[test]
fn swedish_publication_approval_reaches_the_asking_conversation() {
    use jarvis_core::{asks, mcp};
    use serde_json::json;

    const QUESTION: &str = "Ska jag publicera fotosidan så att alla kan se den?";
    const YES: &str = "Ja, publicera";
    const WAIT: &str = "Nej, vänta";
    for in_thread in [false, true] {
        let env = super::attention::without_teams();
        let mut s = store(&env);
        let chat = if in_thread {
            threads::create(&mut s, &env.dir, "Fotosidan", None).unwrap().id
        } else {
            assistant::ensure(&mut s, &env.dir).unwrap().id
        };
        s.post_display_message(&chat, USER, assistant::NAME, "lägg ut fotosidan på nätet").unwrap();
        let mut h = harness(&env);
        if in_thread { h.state_mut().go(Route::Team(chat.clone())); }
        settle(&mut h);

        // Supply Anton's tool call in process. There is no scheduler to run the queued answer.
        let ctx = mcp::McpContext {
            db: s.path().to_owned(), team_id: chat.clone(), member: assistant::NAME.into(),
            approval_timeout: std::time::Duration::ZERO,
        };
        let result = mcp::call_tool(&ctx, &mut s, "ask_owner", &json!({
            "question": QUESTION, "options": [{"label": YES}, {"label": WAIT}]
        }));
        assert_eq!(result["isError"], false, "{result}");
        let open = asks::all(&s, &chat).unwrap();
        assert_eq!(open.len(), 1);
        let (id, ask) = open.iter().next().unwrap();
        assert_eq!(ask.state, asks::State::Open);
        h.state_mut().refresh();
        settle(&mut h);
        assert!(h.query_by_label_contains(QUESTION).is_some());
        assert!(h.query_by_role_and_label(egui::Role::Button, WAIT).is_some());
        h.get_by_role_and_label(egui::Role::Button, YES).click();
        settle(&mut h);

        assert_eq!(asks::all(&s, &chat).unwrap()[id].state, asks::State::Chosen(0));
        let anton = s.member_by_name(&chat, assistant::NAME).unwrap().unwrap();
        let inbox = s.pending_inbox(&anton.id).unwrap();
        assert_eq!(inbox.len(), 1);
        assert_eq!(inbox[0].from, USER);
        assert_eq!(inbox[0].text, format!("> {QUESTION}\n\n{YES}"));
        assert!(!env.sup.is_running(&anton.id));
        assert!(h.query_by_label("Ditt svar: Ja, publicera").is_some());
        for label in [YES, WAIT] {
            assert!(h.query_by_role_and_label(egui::Role::Button, label).is_none());
        }
    }
}

#[test]
fn a_question_has_its_answers_as_buttons_and_the_choice_becomes_a_message() {
    let env = seed();
    let ids = seed_work(&env);
    let s = store(&env);
    let db = rusqlite::Connection::open(s.path()).unwrap();
    let question = format!("Ska jag släppa {} för alla nu?", threads::links::link("Fixa exportknappen", &ids[0]));
    let ask = |chat: &str, id: &str, options: &[(&str, &str)]| {
        let ask = jarvis_core::asks::Ask {
            question: question.clone(), recommended: true, state: Default::default(),
            options: options.iter().map(|(label, detail)| jarvis_core::asks::Choice { label: (*label).into(), detail: (*detail).into() }).collect(),
        };
        db.execute("INSERT INTO messages(id,team_id,sender,recipient,text,created_at) VALUES(?1,?2,'Anton',?3,?4,?5)",
            (id, chat, USER, format!("{question}\n\n1. Hela listan"), now_ms() - 60_000)).unwrap();
        s.set_meta(&format!("ask:{chat}:{id}"), &serde_json::to_string(&ask).unwrap()).unwrap();
    };
    ask(assistant::ID, "ask-1", &[
        ("Släpp nu", "Alla får den i dag. Den är provad i tre versioner av Safari."),
        ("Vänta till måndag", "Du hinner prova själv först."),
        ("Släpp inte", ""),
    ]);
    ask(&ids[1], "ask-2", &[("Ja", ""), ("Nej", "")]);
    let mut h = harness(&env);
    h.set_size(egui::vec2(1500., 1150.));
    settle(&mut h);
    save(&mut h, "55-fraga");
    h.state_mut().theme = crate::theme::ThemeChoice::Dark;
    save(&mut h, "55-fraga-mork");
    h.state_mut().theme = crate::theme::ThemeChoice::Light;
    settle(&mut h);
    assert!(h.query_by_label_contains("Hela listan").is_none(), "the answers are listed twice");
    let in_view = |h: &Harness<'_, JarvisApp>| h.ctx.data(|d| d.get_temp::<Vec<String>>(crate::cards::in_view())).unwrap();
    assert_eq!(in_view(&h), ["ask-1"]);
    // A long answer below pushes the buttons out of view, so the list must go on showing the question.
    db.execute("INSERT INTO messages(id,team_id,sender,recipient,text,created_at) VALUES('long',?1,'Anton',?2,?3,?4)",
        (assistant::ID, USER, "En rad till.\n\n".repeat(60), now_ms() - 30_000)).unwrap();
    h.state_mut().dirty = true;
    settle(&mut h);
    assert!(in_view(&h).is_empty(), "the question still counts as seen");
    db.execute("DELETE FROM messages WHERE id='long'", []).unwrap();
    h.state_mut().dirty = true;
    settle(&mut h);
    // The thread that asks shows it both in the side list and on its card.
    assert!(h.query_by_role_and_label(egui::Role::Link, "Snabba upp bygget, Väntar på ditt svar").is_some());
    assert!(h.query_by_role_and_label(egui::Role::Button, "Snabba upp bygget, 1 väntar på dig").is_some());

    h.get_by_role_and_label(egui::Role::Button, "Vänta till måndag").click();
    settle(&mut h);
    let sent = store(&env).messages(assistant::ID, 50).unwrap();
    let mine: Vec<&str> = sent.iter().filter(|m| m.from == USER && m.text.starts_with('>')).map(|m| m.text.as_str()).collect();
    assert_eq!(mine, ["> Ska jag släppa Fixa exportknappen för alla nu?\n\nVänta till måndag"]);
    settle(&mut h);
    save(&mut h, "56-fraga-besvarad");
    assert!(h.query_by_label("Ditt svar: Vänta till måndag").is_some());
    assert!(h.query_by_role_and_label(egui::Role::Button, "Släpp inte").is_none(), "the other answers can still be pressed");
}

#[test]
fn what_anton_saved_by_himself_is_shown_and_can_be_undone() {
    use jarvis_core::memory::private;
    let env = seed();
    seed_jarvis(&env);
    let s = store(&env);
    let anton = s.member_by_name(assistant::ID, assistant::NAME).unwrap().unwrap();
    let said = s.post_display_message(assistant::ID, USER, assistant::NAME, "Boka om mötet till torsdag. Jag är förresten ledig på fredagar från och med nu.").unwrap();
    private::add_from_anton(&s, &anton, "Jag är förresten ledig på fredagar från och med nu.", &said.id, None).unwrap();
    s.post_display_message(assistant::ID, assistant::NAME, USER, "Mötet är flyttat till torsdag klockan 10.").unwrap();
    let mut h = harness(&env);
    settle(&mut h);
    save(&mut h, "61-sparat-i-forbifarten");
    assert!(h.query_by_label_contains("Sparat: Jag är förresten ledig").is_some());
    h.get_by_label_contains("Ångra: Jag är förresten ledig").click();
    settle(&mut h);
    settle(&mut h);
    assert!(private::all(&s).unwrap().is_empty());
    assert!(h.query_by_label_contains("Sparat: Jag är").is_none(), "the line stayed after Undo");
}

#[test]
fn work_that_got_no_answer_can_be_asked_for_again_or_ended() {
    use jarvis_core::delegation::{self, follow};
    let env = seed();
    seed_jarvis(&env);
    let mut s = store(&env);
    delegation::delegate(&mut s, "Orion", "Bygg exporten", Some(&["developer".into()])).unwrap();
    let team = s.team_by_name("Orion").unwrap().unwrap();
    let lead = s.lead(&team.id).unwrap();
    let request = s.pending_inbox(&lead.id).unwrap()[0].id.clone();
    s.mark_delivered(&lead.id, &[request.clone()]).unwrap();
    let hour = 3_600_000;
    follow::overdue(&s, now_ms() + 4 * hour, |_| Ok(false)).unwrap();
    let mut h = harness(&env);
    settle(&mut h);
    save(&mut h, "60-obesvarat-uppdrag");
    h.get_by_label("Fråga igen").click();
    settle(&mut h);
    settle(&mut h);
    assert!(h.query_by_label("Fråga igen").is_none(), "the buttons stayed after the click");
    assert!(s.pending_inbox(&lead.id).unwrap().iter().any(|m| m.text.contains(&request)), "the lead was not asked");

    follow::overdue(&s, now_ms() + 9 * hour, |_| Ok(false)).unwrap();
    h.state_mut().refresh();
    settle(&mut h);
    h.get_by_label("Avsluta uppdraget").click();
    settle(&mut h);
    settle(&mut h);
    assert!(h.query_by_label("Avsluta uppdraget").is_none());
    assert!(s.messages(assistant::ID, 50).unwrap().iter().any(|m| m.from == delegation::RESULT && m.text.contains("ended this request")));
}

#[test]
fn a_long_chat_can_be_read_back_to_its_first_message() {
    const BUTTON: &str = "Visa tidigare meddelanden";
    let env = seed();
    let mut s = store(&env);
    let id = threads::create(&mut s, &env.dir, "Lång", None).unwrap().id;
    let db = rusqlite::Connection::open(s.path()).unwrap();
    db.execute("WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i+1 FROM n WHERE i+1<950)
        INSERT INTO messages(id,team_id,sender,recipient,text,created_at)
        SELECT 'm'||i, ?1, CASE i%2 WHEN 0 THEN 'user' ELSE ?2 END, CASE i%2 WHEN 0 THEN ?2 ELSE 'user' END, 'Rad '||i, 1000+i FROM n",
        [id.as_str(), assistant::NAME]).unwrap();
    let mut h = harness(&env);
    let ctx = h.ctx.clone();
    h.state_mut().start_snapshot_reader(&ctx).unwrap();
    h.state_mut().go(Route::Team(id));
    settle(&mut h);
    let mut first = 940;
    for _ in 0..40 {
        settle(&mut h);
        while first > 0 && h.query_by_label(&format!("Rad {}", first - 1)).is_some() { first -= 1; }
        if h.query_by_label(BUTTON).is_none() { break; }
        h.get_by_label(BUTTON).scroll_to_me();
        h.run_steps(36);
        let row = format!("Rad {first}");
        let before = h.get_by_label(&row).rect().top();
        h.get_by_label(BUTTON).click();
        settle(&mut h);
        settle_until(&mut h, "the older messages", |h| h.state().reading.wanted().is_none());
        let after = h.get_by_label(&row).rect().top();
        assert!((after - before).abs() <= 2., "{row} moved from {before} to {after}");
    }
    assert_eq!(first, 0, "the beginning of the chat was never reached");
    assert!(h.query_by_label(BUTTON).is_none(), "the button stayed at the beginning of the chat");
}
