//! Every screen as a picture, for reviewing how Anton looks. It checks nothing by itself.
//!
//! One process draws one kind of window, so several can run at the same time:
//!   GALLERY=<language>,<light|dark>,<width>x<height>,<scale>[,words in the names]
//!   JARVIS_SHOTS=<folder> jarvis_app-*.exe --ignored --exact ui_tests::gallery::pictures
//! Beside each picture lies a .json with the painted texts and the controls, for scripts/check_gallery.py.
use super::*;
use jarvis_core::{assistant, threads};

/// A film of a thread and of a team at work, one picture for each frame:
///   GALLERY=<as above>,<trad|team> JARVIS_SHOTS=<folder> jarvis_app-*.exe --ignored --exact ui_tests::gallery::film
#[test]
#[ignore = "draws a film for a review, see the top of the file"]
fn film() {
    const FPS: f32 = 20.0;
    let kind = Kind::from_env();
    let team = kind.only.iter().any(|word| word == "team");
    let (env, [export, build, net]) = day();
    let mut s = store(&env);
    type Event = (f32, Box<dyn Fn(&mut Store)>);
    let mut events: Vec<Event> = Vec::new();
    let mut on = |at: f32, what: Box<dyn Fn(&mut Store)>| events.push((at, what));
    let end = if team {
        let id = env.team_id.clone();
        let agent = |name: &'static str, status: RunStatus, doing: &'static str| -> Box<dyn Fn(&mut Store)> {
            let id = id.clone();
            Box::new(move |s| {
                let member = s.member_by_name(&id, name).unwrap().unwrap().id;
                if status == RunStatus::Working {
                    if !s.runtime(&member).status.is_busy() { s.add_log(&id, name, LogKind::System, "Ny tur, meddelanden från lead").unwrap(); }
                    let tool = [("Ändrar", "Edit"), ("Läser", "Read"), ("Söker", "Grep"), ("Kör kommando", "Bash")]
                        .into_iter().find_map(|(line, tool)| doing.strip_prefix(line).map(|rest| format!("{tool}{rest}")));
                    if let Some(tool) = tool { s.add_log(&id, name, LogKind::Tool, &tool).unwrap(); }
                }
                s.update_runtime(&member, |r| (r.status, r.activity) = (status, doing.into())).unwrap();
            })
        };
        let task = |title: &'static str, status: TaskStatus| -> Box<dyn Fn(&mut Store)> {
            let id = id.clone();
            Box::new(move |s| {
                let task = s.tasks(&id).unwrap().into_iter().find(|t| t.title.starts_with(title)).unwrap();
                s.set_task_status(&task.id, status).unwrap();
            })
        };
        s.expire_permissions_for(&id, "netcode").unwrap();
        for (name, doing) in [("lead", "Tänker"), ("engine", "Ändrar: src/render/frame.rs"), ("netcode", "Läser: src/net/session.rs")] {
            agent(name, RunStatus::Working, doing)(&mut s);
        }
        agent("tester", RunStatus::Idle, "")(&mut s);
        task("Review input", TaskStatus::Done)(&mut s);
        let to = id.clone();
        on(1.0, Box::new(move |s| { s.send_message(&to, "lead", "tester", "Skriv testerna för HUD.").unwrap(); }));
        on(1.2, task("Snapshot tests", TaskStatus::InProgress));
        on(2.8, agent("tester", RunStatus::Working, "Söker: hud"));
        on(3.4, agent("lead", RunStatus::Idle, ""));
        on(4.0, agent("engine", RunStatus::Working, "Kör kommando: cargo test -p render"));
        on(5.0, agent("netcode", RunStatus::NeedsApproval, "Väntar på ditt OK"));
        on(6.0, agent("tester", RunStatus::Working, "Ändrar: tests/hud.rs"));
        on(6.4, task("Frame pacing", TaskStatus::Review));
        on(6.5, agent("engine", RunStatus::Idle, ""));
        on(8.0, agent("reviewer", RunStatus::Working, "Läser: src/render/frame.rs"));
        on(8.4, agent("netcode", RunStatus::Working, "Kör kommando: cargo bench"));
        on(10.6, task("Frame pacing", TaskStatus::Done));
        on(11.0, agent("reviewer", RunStatus::Idle, ""));
        on(11.4, task("Rollback", TaskStatus::Review));
        on(11.5, agent("netcode", RunStatus::Idle, ""));
        on(13.0, agent("reviewer", RunStatus::Working, "Läser: src/net/session.rs"));
        on(14.8, task("Rollback", TaskStatus::InProgress));
        on(16.2, agent("netcode", RunStatus::Working, "Ändrar: src/net/session.rs"));
        18.5
    } else {
        let step = |kind: LogKind, text: &'static str| -> Box<dyn Fn(&mut Store)> {
            let id = export.clone();
            Box::new(move |s| {
                if kind != LogKind::Tool { s.add_log(&id, assistant::NAME, kind, "").unwrap(); }
                if !text.is_empty() { s.add_log(&id, assistant::NAME, LogKind::Tool, text).unwrap(); }
            })
        };
        super::live::start_turn(&s, &net, 95_000);
        s.add_log(&net, assistant::NAME, LogKind::Tool, "WebSearch: ping").unwrap();
        super::live::start_turn(&s, &build, 40_000);
        s.add_log(&build, assistant::NAME, LogKind::Tool, "Bash: cargo build").unwrap();
        s.send_message(&export, USER, assistant::NAME, "Knappen gör ingenting i Safari heller. Kan du fixa det?").unwrap();
        super::live::start_turn(&s, &export, 0);
        on(1.8, step(LogKind::Tool, "Grep: export"));
        on(4.0, step(LogKind::ToolResult, "Read: src/export.js"));
        on(6.2, step(LogKind::ToolResult, "Edit: src/export.js"));
        on(9.6, step(LogKind::ToolResult, "Bash: npm test"));
        on(12.0, step(LogKind::Error, "Edit: src/export.js"));
        on(14.6, step(LogKind::ToolResult, "Bash: npm test"));
        on(17.0, step(LogKind::ToolResult, ""));
        let id = export.clone();
        on(17.2, Box::new(move |s| super::live::finish_turn(s, &id, "Nu fungerar exportknappen i Safari. Filen skapades för sent, så nu skapas den direkt när du klickar.")));
        20.0
    };

    let app = JarvisApp::headless(&egui::Context::default(), env.dir.clone(), env.sup.clone()).unwrap();
    let mut h = Harness::builder().with_size(kind.size).with_pixels_per_point(kind.scale).with_max_steps(4).with_step_dt(1.0 / FPS)
        .with_context_setup(crate::theme::install).build_ui_state(full_window, app);
    h.state_mut().theme = if kind.dark { crate::theme::ThemeChoice::Dark } else { crate::theme::ThemeChoice::Light };
    h.state_mut().go(Route::Team(if team { env.team_id.clone() } else { export.clone() }));
    h.run_steps(30);
    let mut events = events.into_iter().peekable();
    let db = rusqlite::Connection::open(s.path()).unwrap();
    let (begun, mut moved) = (std::time::Instant::now(), 0);
    for frame in 0..(end * FPS) as usize {
        let mut changed = frame % 20 == 0;
        // Drawing takes longer than the film. The clocks in it must go as fast as the film does.
        let late = begun.elapsed().as_millis() as i64 - (frame as f32 / FPS * 1000.0) as i64 - moved;
        if changed || events.peek().is_some_and(|(at, _)| *at <= frame as f32 / FPS) {
            moved += late;
            for time in ["logs SET created_at=created_at", "messages SET created_at=created_at", "runtime SET updated_at=updated_at"] {
                db.execute(&format!("UPDATE {time}+?1"), [late]).unwrap();
            }
        }
        while events.peek().is_some_and(|(at, _)| *at <= frame as f32 / FPS) {
            events.next().unwrap().1(&mut s);
            changed = true;
        }
        if changed { h.state_mut().refresh(); }
        // The owner opens the map of the team, and in the thread the large picture for a while.
        if team && frame == (3.0 * FPS) as usize { h.state_mut().layout.tab = TeamTab::Map; }
        for (at, label) in [(8.0, "Show steps"), (15.6, "Hide steps")] {
            if !team && frame == (at * FPS) as usize { h.get_by_label(crate::language::Words::new(&kind.language).text(label)).click(); }
        }
        h.step();
        let _gpu = RENDER.lock().unwrap_or_else(|e| e.into_inner());
        h.render().unwrap().save(shots_dir().join(format!("{frame:04}.png"))).unwrap();
    }
}

struct Kind { language: String, dark: bool, size: egui::Vec2, scale: f32, only: Vec<String> }

impl Kind {
    fn from_env() -> Self {
        let text = std::env::var("GALLERY").unwrap_or_else(|_| "sv,light,1500x920,1".into());
        let mut parts = text.split(',').map(str::trim);
        let mut next = |or: &str| parts.next().unwrap_or(or).to_owned();
        let (language, theme, size, scale) = (next("sv"), next("light"), next("1500x920"), next("1"));
        let (w, h) = size.split_once('x').expect("GALLERY: the size is <width>x<height>");
        Kind {
            language, dark: theme == "dark", scale: scale.parse().unwrap(),
            size: egui::vec2(w.parse().unwrap(), h.parse().unwrap()),
            only: parts.map(str::to_owned).collect(),
        }
    }

    fn window(&self, env: &Env) -> Harness<'static, JarvisApp> {
        let s = store(env);
        let mut prefs = jarvis_core::prefs::Prefs::load(&s);
        prefs.ui_language = self.language.clone();
        prefs.save(&s).unwrap();
        let app = JarvisApp::headless(&egui::Context::default(), env.dir.clone(), env.sup.clone()).unwrap();
        let mut h = Harness::builder().with_size(self.size).with_pixels_per_point(self.scale).with_max_steps(12)
            .with_context_setup(crate::theme::install).build_ui_state(full_window, app);
        h.state_mut().theme = if self.dark { crate::theme::ThemeChoice::Dark } else { crate::theme::ThemeChoice::Light };
        settle(&mut h);
        h
    }

    fn shot(&self, h: &mut Harness<'static, JarvisApp>, name: &str) {
        if !self.only.is_empty() && !self.only.iter().any(|word| name.contains(word.as_str())) { return; }
        save(h, name);
        std::fs::write(shots_dir().join(format!("{name}.json")), serde_json::to_vec(&contents(h)).unwrap()).unwrap();
    }

    /// The whole page, also what a window of the usual height has to be scrolled for.
    fn tall(&self, h: &mut Harness<'static, JarvisApp>, name: &str) {
        self.shot(h, name);
        if self.size.y >= 900.0 && self.size.x <= 1600.0 {
            h.set_size(egui::vec2(self.size.x, 2300.0));
            settle(h);
            self.shot(h, &format!("{name}-hel"));
            h.set_size(self.size);
            settle(h);
        }
    }
}

fn contents(h: &Harness<'static, JarvisApp>) -> serde_json::Value {
    fn texts(shape: &egui::Shape, clip: egui::Rect, out: &mut Vec<serde_json::Value>) {
        match shape {
            egui::Shape::Vec(all) => all.iter().for_each(|s| texts(s, clip, out)),
            egui::Shape::Text(t) if !t.galley.text().trim().is_empty() => {
                let r = t.galley.rect.translate(t.pos.to_vec2());
                let section = t.galley.job.sections.first();
                let color = t.override_text_color.or(section.map(|s| s.format.color)).unwrap_or(egui::Color32::TRANSPARENT);
                out.push(serde_json::json!({
                    "text": t.galley.text(), "rect": [r.left(), r.top(), r.right(), r.bottom()],
                    "clip": [clip.left(), clip.top(), clip.right(), clip.bottom()],
                    "size": section.map(|s| s.format.font_id.size), "color": color.to_array(), "cut": t.galley.elided,
                }));
            }
            _ => {}
        }
    }
    let mut painted = Vec::new();
    for s in &h.output().shapes { texts(&s.shape, s.clip_rect, &mut painted); }
    let controls: Vec<_> = h.query_all(egui_kittest::kittest::by())
        .map(|n| egui_kittest::kittest::NodeT::accesskit_node(&n))
        .filter_map(|n| {
            let (label, b) = (n.label().or_else(|| n.value())?, n.bounding_box()?);
            Some(serde_json::json!({"role": format!("{:?}", n.role()), "label": label, "rect": [b.x0, b.y0, b.x1, b.y1], "disabled": n.is_disabled()}))
        }).collect();
    let size = h.ctx.content_rect().size();
    serde_json::json!({"size": [size.x, size.y], "texts": painted, "controls": controls})
}

const LONG: &str = "## Så hänger det ihop\n\nBygget väntar på **två saker** varje gång:\n\n1. Shaders kompileras om, också när inget har ändrats.\n2. Testerna startar en ny databas per fil.\n\n### Vad jag har mätt\n\n| Steg | Före | Efter |\n|---|---:|---:|\n| Shaders | 40 s | 3 s |\n| Tester | 95 s | 61 s |\n| Totalt | 2 min 40 s | 1 min 28 s |\n\nSå här ser ändringen ut:\n\n```rust\nlet key = hash(&source, &defines);\nif let Some(found) = cache.get(&key) {\n    return Ok(found.clone());\n}\n```\n\n- Inget annat i `build.rs` är rört.\n- Läs mer i [dokumentationen](https://example.com/cache).\n\nJag har inte provat på en dator utan grafikkort.";

/// A working day: several threads, one question, one request, a long answer.
fn day() -> (Env, [String; 3]) {
    let env = seed();
    let ids = super::threads::seed_work(&env);
    seed_accounts(&env);
    let mut s = store(&env);
    let project = s.team(&env.team_id).unwrap().project_path;
    let net = threads::create(&mut s, &env.dir, "Nätkod och ping mellan Europa och USA", Some(&project)).unwrap().id;
    let db = rusqlite::Connection::open(s.path()).unwrap();
    for (id, from, to, text, ago) in [
        ("net-1", USER, "Anton", "Varför tappar spelare anslutningen?", 22),
        ("net-2", "Anton", USER, LONG, 18),
        ("net-3", USER, "Anton", "Tack. Gör samma sak för testerna.", 3),
    ] {
        db.execute("INSERT INTO messages(id,team_id,sender,recipient,text,created_at) VALUES(?1,?2,?3,?4,?5,?6)",
            (id, &net, from, to, text, now_ms() - ago * 60_000)).unwrap();
    }
    let ids = [ids[0].clone(), ids[1].clone(), net];
    for id in &ids { env.sup.launch(id, LaunchOptions::default()).unwrap(); }
    (env, ids)
}

fn ask(env: &Env, chat: &str) {
    use jarvis_core::asks::{Ask, Choice};
    let s = store(env);
    let question = "Ska jag släppa den nya versionen för alla nu?";
    let ask = Ask {
        question: question.into(), recommended: true, state: Default::default(),
        options: [("Släpp nu", "Alla får den i dag. Den är provad i tre versioner av Safari."), ("Vänta till måndag", "Du hinner prova själv först."), ("Släpp inte", "")]
            .map(|(label, detail)| Choice { label: label.into(), detail: detail.into() }).into(),
    };
    rusqlite::Connection::open(s.path()).unwrap().execute(
        "INSERT INTO messages(id,team_id,sender,recipient,text,created_at) VALUES('ask-1',?1,'Anton',?2,?3,?4)",
        (chat, USER, question, now_ms() - 60_000)).unwrap();
    s.set_meta(&format!("ask:{chat}:ask-1"), &serde_json::to_string(&ask).unwrap()).unwrap();
}

fn welcome(h: &mut Harness<'static, JarvisApp>, since: Option<i64>) {
    let mut w = crate::welcome::WelcomeState::new(since);
    w.started = std::time::Instant::now() - std::time::Duration::from_secs(3);
    w.seed = 1;
    h.state_mut().store.set_meta("user_name", "alex").unwrap();
    h.state_mut().welcome = Some(w);
}

#[test]
#[ignore = "draws pictures for a review, see the top of the file"]
fn pictures() {
    let kind = Kind::from_env();

    // The first day: no work yet.
    {
        let env = super::attention::without_teams();
        let mut h = kind.window(&env);
        welcome(&mut h, None);
        kind.shot(&mut h, "a1-start-forsta-dagen");
        h.state_mut().welcome = None;
        kind.shot(&mut h, "a2-hem-forsta-dagen");
        h.state_mut().go(Route::Accounts);
        kind.shot(&mut h, "a3-abonnemang-tomt");
    }

    let (env, [export, build, net]) = day();
    let s = store(&env);
    {
        let mut h = kind.window(&env);
        welcome(&mut h, Some(now_ms() - 3_600_000));
        kind.shot(&mut h, "b1-start");
        h.state_mut().welcome = None;
        kind.shot(&mut h, "b2-hem");
        h.state_mut().layout.hide_overview = true;
        kind.shot(&mut h, "b3-hem-utan-oversikt");
        h.state_mut().layout.hide_overview = false;
        h.state_mut().idea = "Kan du titta på varför sidan laddar långsamt på telefonen?\nDet började i går, efter att vi bytte bilder.".into();
        kind.shot(&mut h, "b4-hem-skriver");
        h.state_mut().idea.clear();
        h.state_mut().search = "knappen".into();
        kind.shot(&mut h, "b5-sok");
        h.state_mut().search = "finns inte".into();
        kind.shot(&mut h, "b6-sok-utan-traff");
        h.state_mut().search.clear();
        h.state_mut().toast_err("Kunde inte spara: disken är full");
        kind.shot(&mut h, "b7-meddelande");
        h.state_mut().toasts.clear();
        h.state_mut().release.ready = true;
        kind.shot(&mut h, "b8-ny-version");
        h.state_mut().release.ready = false;
        for (id, name) in [(&export, "c1-trad-klar"), (&build, "c2-trad-arbetar"), (&net, "c3-trad-langt-svar")] {
            h.state_mut().go(Route::Team(id.clone()));
            kind.shot(&mut h, name);
        }
        h.state_mut().dialog = Some(Dialog::RenameThread { id: net.clone(), name: "Nätkod och ping".into() });
        kind.shot(&mut h, "c4-byt-namn");
        h.state_mut().dialog = None;
        h.state_mut().new_thread(&egui::Context::default(), None);
        kind.shot(&mut h, "c5-ny-trad");
    }

    // Anton works in the main chat and the thread, with steps to show.
    {
        super::live::start_turn(&s, &net, 130_000);
        for step in ["Read: src/net/session.rs", "Bash: cargo test -p net", "Edit: src/net/session.rs"] {
            s.add_log(&net, assistant::NAME, LogKind::Tool, step).unwrap();
        }
        let mut h = kind.window(&env);
        h.state_mut().go(Route::Team(net.clone()));
        settle(&mut h);
        kind.shot(&mut h, "c6-trad-steg-dolda");
        let show = crate::language::Words::new(&kind.language).text("Show steps");
        if let Some(steps) = h.query_all_by_label(show).next() { steps.click(); }
        h.run_steps(30);
        kind.shot(&mut h, "c7-trad-steg");
    }
    {
        ask(&env, assistant::ID);
        ask_in_thread(&env, &export);
        let mut h = kind.window(&env);
        kind.shot(&mut h, "b9-hem-fraga");
    }

    // A project with agents.
    {
        let mut h = kind.window(&env);
        h.state_mut().go(Route::Team(env.team_id.clone()));
        for (tab, name) in [(TeamTab::Conversation, "d1-projekt"), (TeamTab::Tasks, "d2-uppgifter"), (TeamTab::Agents, "d3-agenter"), (TeamTab::Map, "d4-karta"), (TeamTab::Log, "d5-logg")] {
            h.state_mut().layout.tab = tab;
            kind.shot(&mut h, name);
        }
        h.state_mut().layout.tab = TeamTab::Conversation;
        for (name, open) in dialogs(&env) {
            open(h.state_mut());
            kind.shot(&mut h, &format!("f-{name}"));
            h.state_mut().dialog = None;
            settle(&mut h);
        }
    }

    // Everything else.
    {
        let mut h = kind.window(&env);
        h.state_mut().go(Route::Accounts);
        kind.tall(&mut h, "e00-abonnemang");
        for (n, (_, tabs)) in crate::settings::GROUPS.iter().enumerate() {
            for (m, (tab, name)) in tabs.iter().enumerate() {
                h.state_mut().go(Route::Settings(*tab));
                settle(&mut h);
                std::thread::sleep(std::time::Duration::from_millis(300));
                kind.tall(&mut h, &format!("e{}{}-{}", n + 1, m + 1, name.to_lowercase().replace([' ', '\''], "-")));
            }
        }
    }
}

fn ask_in_thread(env: &Env, chat: &str) {
    let s = store(env);
    s.create_permission(chat, assistant::NAME, "Bash", r#"{"command":"npm run deploy -- --environment production","description":"Lägg ut sidan"}"#).unwrap();
}
