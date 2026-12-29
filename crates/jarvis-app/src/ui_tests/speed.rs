//! How much work a refresh and a frame take with many threads and long chats.
use super::*;
use jarvis_core::{assistant, receipts::Receipt, threads};
use rusqlite::params;
use std::time::{Duration, Instant};

const MESSAGES: usize = 1_000;
const LOGS: usize = 600;

/// Every fourth reply is a long one with headings, lists and code.
fn text(i: usize) -> String {
    let line = "The build reads the **current** settings from `settings.json` and keeps the old file until the new one is complete. ";
    match i % 8 {
        0 | 2 | 6 => format!("Can you look at step {i} again?"),
        3 => format!("## Result {i}\n\n{}\n- First point\n- Second point with `code`\n\n```\n{}```\n{}",
            line.repeat(12), "let value = read(path)?;\n".repeat(20), line.repeat(18)),
        _ => format!("{i}: {}", line.repeat(4)),
    }
}

/// Every reply is a long one that uses all of markdown. Every tenth fills many screens.
fn long(i: usize) -> String {
    if i % 2 == 0 { return text(i * 2); }
    let part = format!("{}\n1. First step with [the guide](https://example.com/guide/{i})\n   - Nested *point*\n   - ~~Old~~ point\n2. Second step\n\n\
        > A quote with **weight**\n\n| Name | Time | Note |\n|:--|--:|---|\n{}\n---\n", text(i * 8 + 3), "| `build` | 12 s | Reads the **current** file |\n".repeat(12));
    part.repeat(if i % 20 == 1 { 15 } else { 1 })
}

struct Profile { env: Env, ids: Vec<String> }

fn profile(count: usize, text: fn(usize) -> String) -> Profile {
    let env = seed();
    let mut s = store(&env);
    let mut ids = vec![assistant::ensure(&mut s, &env.dir).unwrap().id];
    for n in 0..count {
        ids.push(threads::create(&mut s, &env.dir, &format!("Thread {n} about the import"), None).unwrap().id);
    }
    let mut db = rusqlite::Connection::open(env.dir.join("jarvis.db")).unwrap();
    let start = now_ms() - 86_400_000;
    for id in &ids {
        let tx = db.transaction().unwrap();
        for i in 0..MESSAGES {
            let (from, to) = if i % 2 == 0 { (USER, assistant::NAME) } else { (assistant::NAME, USER) };
            tx.execute("INSERT INTO messages(id,team_id,sender,recipient,text,created_at) VALUES(?1,?2,?3,?4,?5,?6)",
                params![format!("{id}-{i}"), id, from, to, text(i), start + i as i64 * 60_000]).unwrap();
        }
        for i in 0..LOGS {
            let (kind, text) = if i % 200 == 0 { ("system", jarvis_core::turn::STARTED.to_owned() + "user") }
                else if i % 2 == 0 { ("tool", format!("Read: src/file{i}.rs")) } else { ("tool_result", "x".repeat(300)) };
            tx.execute("INSERT INTO logs(team_id,member,kind,text,created_at) VALUES(?1,?2,?3,?4,?5)",
                params![id, assistant::NAME, kind, text, start + i as i64]).unwrap();
        }
        tx.commit().unwrap();
    }
    // The owner has read all but a few.
    for id in &ids[..ids.len() - ids.len() / 10] { Receipt::record(&s, id, None).unwrap(); }
    Profile { env, ids }
}

fn row(label: &str, mut us: Vec<u128>) {
    us.sort_unstable();
    println!("{label:<44} p50 {:>7} us  p95 {:>7} us  max {:>7} us", us[us.len() / 2], us[us.len() * 95 / 100], us[us.len() - 1]);
}

fn refreshes(p: &Profile) {
    let s = store(&p.env);
    let reader = Store::open_reader(&p.env.dir.join("jarvis.db"), Duration::from_secs(1)).unwrap();
    let mut cache = Default::default();
    let mut load = |warm: bool| {
        if !warm { cache = Default::default(); }
        let start = Instant::now();
        let snap = reader.read_snapshot(|r| crate::state::Snapshot::load_with(r, &[], &[], &mut cache)).unwrap();
        let time = start.elapsed().as_micros();
        drop(snap);
        time
    };
    row("refresh, nothing read before", (0..5).map(|_| load(false)).collect());
    row("refresh after one activity row", (0..20).map(|n| {
        s.add_log(&p.ids[1], assistant::NAME, LogKind::Tool, &format!("Read: src/{n}.rs")).unwrap();
        load(true)
    }).collect());
    row("refresh on the window's own thread", (0..5).map(|_| {
        let mut app = JarvisApp::headless(&egui::Context::default(), p.env.dir.clone(), p.env.sup.clone()).unwrap();
        let start = Instant::now();
        app.refresh();
        start.elapsed().as_micros()
    }).collect());
    row("refresh after one message", (0..20).map(|n| {
        s.post_display_message(&p.ids[1], USER, assistant::NAME, &text(n)).unwrap();
        load(true)
    }).collect());
}

/// 100 projects with eight agents and forty tasks each. In every fifth, two agents are far into a turn.
fn projects() -> (Env, Vec<String>) {
    let env = seed();
    let mut s = store(&env);
    let mut ids = vec![];
    for n in 0..100 {
        let team = Team {
            id: new_id(), name: format!("Project {n}"), description: String::new(), project_path: env.dir.display().to_string(),
            permission_mode: PermissionMode::Ask, isolate_plugins: false, created_at: now_ms(),
        };
        let members: Vec<_> = (0..8).map(|m| Member::new(&team.id, &format!("agent-{m}"), m == 0)).collect();
        s.create_team(&team, &members).unwrap();
        if n % 5 == 0 {
            for m in &members[..2] {
                s.put_runtime(&MemberRuntime { member_id: m.id.clone(), status: RunStatus::Working, ..Default::default() }).unwrap();
            }
        }
        ids.push(team.id);
    }
    let mut db = rusqlite::Connection::open(env.dir.join("jarvis.db")).unwrap();
    let tx = db.transaction().unwrap();
    for (n, id) in ids.iter().enumerate() {
        for i in 0..40 {
            tx.execute("INSERT INTO tasks(id,team_id,number,title,description,status,assignee,created_by,created_at,updated_at)
                VALUES(?1,?2,?3,?4,?5,'todo','agent-1','agent-0',1,1)", params![format!("{id}-{i}"), id, i, format!("Task {i}"), text(1)]).unwrap();
        }
        for i in 0..if n % 5 == 0 { 3_000 } else { 100 } {
            let (kind, text) = if i < 2 { ("system", jarvis_core::turn::STARTED.to_owned() + "user") } else { ("tool", format!("Read: src/file{i}.rs")) };
            tx.execute("INSERT INTO logs(team_id,member,kind,text,created_at) VALUES(?1,?2,?3,?4,1)",
                params![id, format!("agent-{}", i % 2), kind, text]).unwrap();
        }
    }
    tx.commit().unwrap();
    (env, ids)
}

struct Window { ctx: egui::Context, app: JarvisApp, events: Vec<egui::Event>, start: Instant }

impl Window {
    fn new(p: &Profile) -> Self {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        let mut app = JarvisApp::headless(&ctx, p.env.dir.clone(), p.env.sup.clone()).unwrap();
        app.start_snapshot_reader(&ctx).unwrap();
        Self { ctx, app, events: vec![], start: Instant::now() }
    }

    fn run(&mut self) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1500., 920.))),
            time: Some(self.start.elapsed().as_secs_f64()),
            focused: true,
            events: std::mem::take(&mut self.events),
            ..Default::default()
        };
        let app = &mut self.app;
        let mut out = self.ctx.run_ui(input, |ui| app.frame(ui));
        out.textures_delta.clear(); // No graphics card receives them here.
        out
    }

    /// The time for the interface, then for turning it into triangles.
    fn frame(&mut self) -> (u128, u128) {
        let begin = Instant::now();
        let out = self.run();
        let ui = begin.elapsed().as_micros();
        let begin = Instant::now();
        std::hint::black_box(self.ctx.tessellate(out.shapes, out.pixels_per_point));
        (ui, begin.elapsed().as_micros())
    }

    fn scroll(&mut self, by: f32) {
        self.events.push(egui::Event::PointerMoved(egui::pos2(700., 400.)));
        self.events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0., by), phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown, modifiers: egui::Modifiers::NONE,
        });
    }

    fn measure(&mut self, label: &str) {
        let (mut ui, mut paint, mut phases) = (vec![], vec![], std::collections::BTreeMap::<_, Vec<u128>>::new());
        for n in 0..240 {
            let begin = Instant::now();
            self.scroll(if n % 120 < 60 { 60. } else { -60. });
            let (a, b) = self.frame();
            ui.push(a);
            paint.push(b);
            for (name, time) in &self.app.services.diagnostics.phases { phases.entry(*name).or_default().push(*time); }
            std::thread::sleep(Duration::from_micros(8_333).saturating_sub(begin.elapsed()));
        }
        row(&format!("{label}: ui"), ui);
        row(&format!("{label}: triangles"), paint);
        for (name, times) in phases { row(&format!("    {name}"), times); }
    }
}

fn frames(p: &Profile, count: usize) {
    let mut w = Window::new(p);
    w.app.go(Route::Team(p.ids[1].clone()));
    for _ in 0..60 { w.frame(); std::thread::sleep(Duration::from_millis(4)); }
    w.measure(&format!("{count} threads, latest 32"));
    let writing = |w: &mut Window, label: &str| {
        let (stop, signal) = std::sync::mpsc::channel::<()>();
        let (path, id) = (p.env.dir.join("jarvis.db"), p.ids[1].clone());
        let writer = std::thread::spawn(move || {
            let s = Store::open(&path).unwrap();
            let mut n = 0;
            while signal.recv_timeout(Duration::from_millis(40)).is_err_and(|e| e == std::sync::mpsc::RecvTimeoutError::Timeout) {
                s.add_log(&id, assistant::NAME, LogKind::Tool, &format!("Read: src/{n}.rs")).unwrap();
                n += 1;
            }
        });
        w.measure(label);
        drop(stop);
        writer.join().unwrap();
    };
    writing(&mut w, &format!("{count} threads, latest 32, agent writes"));
    // Show the whole history the way the owner does.
    for _ in 0..40 {
        w.scroll(1e6);
        for _ in 0..30 { w.frame(); std::thread::sleep(Duration::from_millis(8)); }
        let words = crate::language::Words::new(&w.app.prefs.ui_language);
        let Some(at) = w.run().shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == words.text("Show earlier messages") => Some(t.visual_bounding_rect().center()),
            _ => None,
        }) else { break };
        for pressed in [true, false] {
            w.events.push(egui::Event::PointerMoved(at));
            w.events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
            w.frame();
        }
    }
    w.measure(&format!("{count} threads, whole history"));
    writing(&mut w, &format!("{count} threads, whole history, agent writes"));
    w.app.search = "current settings".into();
    w.measure(&format!("{count} threads, searching"));
    w.app.search.clear();
    log_tab(p, &mut w, count);
}

/// Threads have no log tab, so this is the project in the profile.
fn log_tab(p: &Profile, w: &mut Window, count: usize) {
    let mut db = rusqlite::Connection::open(p.env.dir.join("jarvis.db")).unwrap();
    let tx = db.transaction().unwrap();
    for i in 0..LOGS {
        let (kind, text) = if i % 2 == 0 { ("tool", format!("Read: src/file{i}.rs")) } else { ("text", "The build reads the settings. ".repeat(i % 12)) };
        tx.execute("INSERT INTO logs(team_id,member,kind,text,created_at) VALUES(?1,'lead',?2,?3,?4)",
            params![p.env.team_id, kind, text, now_ms()]).unwrap();
    }
    tx.commit().unwrap();
    w.app.go(Route::Team(p.env.team_id.clone()));
    w.app.layout.tab = TeamTab::Log;
    let deadline = Instant::now() + Duration::from_secs(60);
    while w.app.snap.team(&p.env.team_id).is_none_or(|t| t.logs.len() < LOGS) {
        assert!(Instant::now() < deadline, "the log was never read");
        w.frame();
        std::thread::sleep(Duration::from_millis(4));
    }
    for _ in 0..60 { w.frame(); std::thread::sleep(Duration::from_millis(8)); }
    w.measure(&format!("{count} threads, log tab, {LOGS} rows"));
}

/// `test --features desktop-probe --config profile.dev.opt-level=2 --bin jarvis -- speed::measure --ignored --nocapture`
#[test]
#[ignore = "a measurement, not a check"]
fn measure() {
    for count in [1, 50] {
        let p = profile(count, text);
        println!("--- {count} threads, {MESSAGES} messages each");
        refreshes(&p);
        frames(&p, count);
    }
}

/// `test --features desktop-probe --config profile.dev.opt-level=2 --bin jarvis -- speed::many_projects --ignored --nocapture`
#[test]
#[ignore = "a measurement, not a check"]
fn many_projects() {
    let (env, ids) = projects();
    let s = store(&env);
    let reader = Store::open_reader(&env.dir.join("jarvis.db"), Duration::from_secs(1)).unwrap();
    let mut cache = Default::default();
    let mut load = || {
        let start = Instant::now();
        reader.read_snapshot(|r| crate::state::Snapshot::load_with(r, &[], &[], &mut cache)).unwrap();
        start.elapsed().as_micros()
    };
    println!("--- 100 projects");
    row("refresh, nothing read before", vec![load()]);
    row("refresh after a change in one project", (0..20).map(|n| {
        s.add_log(&ids[5], "agent-0", LogKind::Tool, &format!("Read: src/{n}.rs")).unwrap();
        s.create_task(&ids[5], &format!("New {n}"), "", None, "agent-0").unwrap();
        load()
    }).collect());
}

/// Chats with one answer that is far longer than usual, or with many of them.
fn huge(label: &str, texts: impl Iterator<Item = String>) {
    let p = profile(1, |_| String::new());
    let id = &p.ids[1];
    {
        let mut db = rusqlite::Connection::open(p.env.dir.join("jarvis.db")).unwrap();
        let tx = db.transaction().unwrap();
        tx.execute("DELETE FROM messages WHERE team_id=?1", [id]).unwrap();
        for (i, text) in texts.enumerate() {
            tx.execute("INSERT INTO messages(id,team_id,sender,recipient,text,created_at) VALUES(?1,?2,?3,?4,?5,?6)",
                params![format!("huge-{i}"), id, assistant::NAME, USER, text, now_ms() + i as i64]).unwrap();
        }
        tx.commit().unwrap();
    }
    let mut w = Window::new(&p);
    // Fonts and pictures are ready before the chat opens.
    for _ in 0..30 { w.frame(); }
    w.app.go(Route::Team(id.clone()));
    row(&format!("{label}: opening, slowest frame"), vec![(0..10).map(|_| { let (ui, paint) = w.frame(); ui + paint }).max().unwrap()]);
    w.measure(label);
}

/// `test --features desktop-probe --config profile.dev.opt-level=2 --bin jarvis -- speed::huge_answers --ignored --nocapture`
#[test]
#[ignore = "a measurement, not a check"]
fn huge_answers() {
    println!("--- huge answers");
    let code: String = (0..20_000).map(|n| format!("let value_{n} = read_settings(path)?;\n")).collect();
    huge("code of 20,000 lines", std::iter::once(format!("```rust\n{code}```")));
    huge("line of 200,000 characters", std::iter::once("x".repeat(200_000)));
    huge("32 answers of 100 KB", (0..32).map(|n| text(8 * n + 3).repeat(100_000 / text(3).len())));
}

/// `test --features desktop-probe --config profile.dev.opt-level=2 --bin jarvis -- speed::long_answers --ignored --nocapture`
#[test]
#[ignore = "a measurement, not a check"]
fn long_answers() {
    println!("--- long answers");
    frames(&profile(1, long), 1);
}

/// Run explicitly with desktop-probe. One harness, one temporary local chat, no model.
/// These are CPU steps including accessibility and receipt of a new note, not GPU frame times.
#[test]
#[ignore = "desktop-probe: compare closed, expanded and docked map and measure note arrival"]
fn memory_map() {
    use jarvis_core::{brain::map::{self, Chat, Kind}, memory::private};

    fn measure(h: &mut Harness<'static, JarvisApp>, label: &str) {
        settle(h);
        let mut elapsed = Vec::new();
        for _ in 0..120 {
            let start = Instant::now();
            h.step();
            elapsed.push(start.elapsed().as_micros());
            std::thread::sleep(Duration::from_millis(8).saturating_sub(start.elapsed()));
        }
        row(label, elapsed);
    }

    let p = profile(1, text);
    let s = store(&p.env);
    let id = assistant::ID;
    let member = s.member_by_name(id, assistant::NAME).unwrap().unwrap();
    let remember = |n: usize| {
        let note = format!("Etapp {n} av vandringen utgår från bryggan i hamnen.");
        let m = s.post_display_message(id, USER, assistant::NAME, &note).unwrap();
        private::add_from_anton(&s, &member, &note, &m.id, None).unwrap();
    };
    for n in 0..48 { remember(n); }
    let chat = Chat { team: id.into(), conversation: None };
    let graph = s.read_snapshot(|s| map::read(s, &chat)).unwrap();
    let messages = graph.nodes.iter().filter(|n| n.kind == Kind::Message).count();
    let notes = graph.nodes.len() - messages;
    assert_eq!((messages, notes), (64, 48));
    println!("1500 x 920, {} source messages, {messages} message nodes, {notes} memories, {} links",
        MESSAGES + 48, graph.edges.len());
    let mut h = harness(&p.env);
    settle(&mut h);
    measure(&mut h, "Map closed, kittest step");
    h.get_by_label("Minneskarta").click();
    settle_until(&mut h, "loaded map", |h| h.query_by_label("Öppna meddelande").is_some());
    measure(&mut h, "Expanded map, kittest step");
    h.get_by_label("Visa bredvid chatten").click();
    settle_until(&mut h, "docked map", |h| h.query_by_label("Förstora kartan").is_some());
    measure(&mut h, "Docked map, kittest step");

    let mut arrivals = Vec::new();
    for n in 1..=12 {
        // Vary the write's phase relative to the reader's half-second cadence.
        let delay = Duration::from_millis((n * 137 % 500) as u64);
        let wait = Instant::now();
        while wait.elapsed() < delay {
            h.step();
            std::thread::sleep(Duration::from_millis(8));
        }
        remember(47 + n);
        let start = Instant::now();
        let label = format!("Nytt i kartan · {n}");
        while h.query_by_label(&label).is_none() {
            assert!(start.elapsed() < Duration::from_secs(10), "missing {label}");
            h.step();
            std::thread::sleep(Duration::from_millis(8));
        }
        arrivals.push(start.elapsed().as_micros());
    }
    row("Note commit to visible button (12 samples)", arrivals);
}
