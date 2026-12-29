//! UI tests: every page and dialog renders with realistic data, the main
//! clicks do what they say, and each screen is saved as a PNG.

use crate::app::{ConfirmAction, Dialog, JarvisApp, Route, SettingsTab, TeamTab};
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;
use jarvis_core::model::*;
use jarvis_core::providers::CliCommand;
use jarvis_core::store::Store;
use jarvis_core::supervisor::{LaunchOptions, Resolver, Supervisor};
use std::path::PathBuf;
use std::sync::Arc;

mod finder;
mod gallery;
mod live;
mod memory_map;
mod preview;
mod replay;
mod price;
mod rig;
mod roadmap_board;
mod self_changes;
mod stream;
#[cfg(feature = "desktop-probe")]
mod speed;

struct Env {
    tmp: Option<tempfile::TempDir>,
    dir: PathBuf,
    sup: Supervisor,
    team_id: String,
}

// Windows readers can briefly hold either side of an attachment copy as well
// as SQLite files. Give the entire fixture one deadline before its single close.
#[cfg(windows)]
fn wait_for_profile_handles(dir: &std::path::Path) -> std::io::Result<()> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::time::{Duration, Instant};

    fn probe(folder: &std::path::Path) -> std::io::Result<()> {
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        for entry in std::fs::read_dir(folder)? {
            let entry = entry?;
            let meta = entry.metadata()?;
            if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                continue; // Never follow a link or junction out of the fixture.
            }
            if meta.is_dir() {
                probe(&entry.path())?;
            } else if meta.is_file() {
                match std::fs::OpenOptions::new().read(true).share_mode(0).open(entry.path()) {
                    Ok(_) => {}
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(err) => return Err(err),
                }
            }
        }
        Ok(())
    }

    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        match probe(dir) {
            Err(err) if matches!(err.raw_os_error(), Some(32 | 33)) && Instant::now() < deadline => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                std::thread::sleep(Duration::from_millis(10).min(remaining));
            }
            result => return result,
        }
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        // A silent TempDir drop masks file locks. Report the OS error and the
        // remaining synthetic fixture names, without reading any file contents.
        self.sup.stop_all_and_wait(std::time::Duration::from_secs(5));
        if let Some(tmp) = self.tmp.take() {
            #[cfg(windows)]
            if let Err(error) = wait_for_profile_handles(&self.dir) {
                eprintln!("Profile handle check failed before cleanup: {error}");
            }
            if let Err(error) = tmp.close() {
                let left = std::fs::read_dir(&self.dir).and_then(|entries| {
                    entries.map(|item| item.map(|e| e.file_name())).collect::<std::io::Result<Vec<_>>>()
                });
                if std::thread::panicking() {
                    eprintln!("Profile cleanup failed: {error}, remaining: {left:?}");
                } else {
                    panic!("Profile cleanup failed: {error}, remaining: {left:?}");
                }
            }
        }
    }
}

fn fake_resolver() -> Resolver {
    Arc::new(|_p| Some(CliCommand { program: PathBuf::from("cmd.exe"), prefix_args: vec![] }))
}

fn member(team: &str, name: &str, lead: bool, provider: Provider, model: &str, prompt: &str) -> Member {
    let mut m = Member::new(team, name, lead);
    m.provider = provider;
    m.model = model.into();
    m.prompt = prompt.into();
    m
}

/// A demo team that looks like a real working session.
fn seed() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_path_buf();
    let project = dir.join("demoatlas");
    std::fs::create_dir_all(&project).unwrap();
    let db = dir.join("jarvis.db");
    let mut s = Store::open(&db).unwrap();
    let team = Team {
        id: new_id(),
        name: "demoatlas".into(),
        description: "Spelet: motor, nätkod och verktyg".into(),
        project_path: project.display().to_string(),
        permission_mode: PermissionMode::AcceptEdits,
        isolate_plugins: false,
        created_at: now_ms(),
    };
    let t = team.id.clone();
    let mut lead = member(&t, "lead", true, Provider::Claude, "claude-opus-5-5", "Planera arbetet, dela upp det i uppgifter och granska resultatet.");
    lead.effort = Effort::High;
    let members = vec![
        lead,
        member(&t, "engine", false, Provider::Claude, "claude-sonnet-5-5", "Ansvarar för renderingsloopen."),
        member(&t, "netcode", false, Provider::Codex, "gpt-6.3-astra", "Ansvarar för nätverkskoden."),
        member(&t, "tester", false, Provider::OpenCode, "deepseek/deepseek-flash", "Skriver och kör tester."),
        member(&t, "reviewer", false, Provider::Claude, "claude-haiku-5-5", "Granskar varje ändring."),
    ];
    s.create_team(&team, &members).unwrap();

    let solo = Team { id: new_id(), name: "island-demo".into(), description: String::new(), project_path: project.display().to_string(), permission_mode: PermissionMode::Ask, isolate_plugins: false, created_at: now_ms() };
    s.create_team(&solo, &[member(&solo.id, "lead", true, Provider::Claude, "claude-opus-5-5", ""), member(&solo.id, "mapper", false, Provider::Codex, "gpt-6.3-astra", "")]).unwrap();

    let sup = Supervisor::new(db.clone(), dir.clone(), dir.join("jarvis-mcp.exe"), fake_resolver());
    sup.launch(&t, LaunchOptions::default()).unwrap();

    let ms = s.members(&t).unwrap();
    let id = |n: &str| ms.iter().find(|m| m.name == n).unwrap().id.clone();
    let set = |n: &str, st: RunStatus, act: &str, tok: i64, cost: f64| {
        s.update_runtime(&id(n), |r| {
            r.status = st;
            r.activity = act.into();
            r.input_tokens = tok;
            r.output_tokens = tok / 8;
            r.cost_usd = cost;
            r.turns = 3;
            if st == RunStatus::Error {
                r.last_error = Some("model overloaded, try again".into());
            }
        })
        .unwrap();
    };
    set("lead", RunStatus::Working, "Skickar meddelande → engine", 182_000, 1.42);
    set("engine", RunStatus::Working, "Redigerar src/render/frame.rs", 96_000, 0.61);
    set("netcode", RunStatus::NeedsApproval, "Väntar på ditt OK", 41_000, 0.2);
    set("tester", RunStatus::Error, "Fel", 12_000, 0.01);
    set("reviewer", RunStatus::Idle, "Redo", 8_000, 0.02);

    let tasks = [
        ("Frame pacing at 144 Hz", "engine", TaskStatus::InProgress),
        ("Rollback netcode for melee", "netcode", TaskStatus::InProgress),
        ("Snapshot tests for HUD", "tester", TaskStatus::Todo),
        ("Profile shader compile stalls", "engine", TaskStatus::Todo),
        ("Review input buffering PR", "reviewer", TaskStatus::Review),
        ("Split world streaming", "lead", TaskStatus::Done),
        ("Fix desync on reconnect", "netcode", TaskStatus::Done),
    ];
    for (title, who, st) in tasks {
        let task = s.create_task(&t, title, "Klart när det är testat och granskat.", Some(who), "lead").unwrap();
        s.set_task_status(&task.id, st).unwrap();
    }
    let chat = [
        (USER, "lead", "Gör klart frame pacing och rollback idag. Fråga mig innan ni rör build-scripten."),
        ("lead", EVERYONE, "Plan: engine tar #1, netcode tar #2, tester skriver HUD-tester. Rapportera i gruppen."),
        ("engine", "lead", "Frame pacing: hittade en dubbel vsync-väntan i present(). Fixar nu."),
        ("netcode", "lead", "Behöver köra cargo bench för rollback, ber om lov."),
        ("lead", USER, "Status: två uppgifter pågår, en i granskning. Tester kraschade på en modellöverbelastning."),
        ("lead", "engine", "Bra. Lägg till ett test som mäter frametider innan du stänger #1."),
    ];
    for (from, to, text) in chat {
        if from == "lead" && to == USER {
            s.post_display_message(&t, from, to, text).unwrap();
        } else {
            s.send_message(&t, from, to, text).unwrap();
        }
    }
    for (who, kind, text) in [
        ("lead", LogKind::Thinking, "Engine is on the hot path; netcode waits on approval."),
        ("lead", LogKind::Tool, "send_message → engine"),
        ("engine", LogKind::Tool, "Läser src/render/frame.rs"),
        ("engine", LogKind::Text, "Found a double wait on vsync in present()."),
        ("engine", LogKind::Tool, "Redigerar src/render/frame.rs"),
        ("netcode", LogKind::Tool, "Kör cargo bench -p net"),
        ("tester", LogKind::Error, "model overloaded, try again"),
        ("reviewer", LogKind::System, "Turen klar (3 s)"),
    ] {
        s.add_log(&t, who, kind, text).unwrap();
    }
    s.create_permission(&t, "netcode", "Bash", r#"{"command":"cargo bench -p net"}"#).unwrap();
    Env { tmp: Some(tmp), dir, sup, team_id: t }
}

#[cfg(windows)]
#[test]
fn desktop_profile_close_waits_for_a_transient_learning_handle() {
    use std::os::windows::fs::OpenOptionsExt;
    use std::time::Duration;
    let env = seed();
    env.sup.stop_all_and_wait(Duration::from_secs(5));
    let dir = env.dir.clone();
    let (path, _) = jarvis_core::supervisor::learning_db_path_for(&dir);
    let handle = std::fs::OpenOptions::new().read(true).share_mode(0).open(path).unwrap();
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(160));
        drop(handle);
    });
    drop(env);
    release.join().unwrap();
    assert!(!dir.exists(), "profile files were left behind");
}

#[cfg(windows)]
#[test]
fn desktop_profile_close_detects_locked_attachment_source_and_copy() {
    use std::os::windows::fs::OpenOptionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("stor.bin");
    std::fs::write(&source, b"fixture").unwrap();
    let copy = jarvis_core::uploads::copy_file(tmp.path(), "team", &source).unwrap();
    // Keep each lock until the check returns. Neither result depends on thread timing.
    let denied = [source, copy].map(|path| {
        let reader = std::fs::OpenOptions::new().read(true).share_mode(0).open(path).unwrap();
        let result = wait_for_profile_handles(tmp.path());
        drop(reader);
        result.err().and_then(|error| error.raw_os_error())
    });
    tmp.close().unwrap();
    assert!(matches!(denied, [Some(32 | 33), Some(32 | 33)]), "source and upload locks: {denied:?}");
}

fn shots_dir() -> PathBuf {
    let d = std::env::var("JARVIS_SHOTS").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir().join("Anton").join("shots"));
    std::fs::create_dir_all(&d).expect("create screenshot directory");
    d
}

/// The test harness puts an 8 pt margin around the ui; the real window has none,
/// so the app gets the whole screen here too and the screenshots match the app.
fn full_window(ui: &mut egui::Ui, app: &mut JarvisApp) {
    let r = ui.ctx().content_rect();
    ui.scope_builder(egui::UiBuilder::new().max_rect(r), |ui| {
        ui.set_clip_rect(r);
        app.frame(ui)
    });
}

fn harness(env: &Env) -> Harness<'static, JarvisApp> {
    let ctx = egui::Context::default();
    let app = JarvisApp::headless(&ctx, env.dir.clone(), env.sup.clone()).unwrap();
    Harness::builder()
        .with_size(egui::vec2(1500.0, 920.0))
        .with_max_steps(12)
        .with_context_setup(crate::theme::install)
        .build_ui_state(full_window, app)
}

fn settle(h: &mut Harness<'static, JarvisApp>) {
    // The UI animates forever while agents work, so step a fixed number of frames.
    h.run_steps(8);
}

/// Work off the interface thread finishes when it finishes. Step until it shows.
fn settle_until(h: &mut Harness<'static, JarvisApp>, what: &str, done: impl Fn(&Harness<'static, JarvisApp>) -> bool) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !done(h) {
        assert!(std::time::Instant::now() < until, "timed out waiting for {what}");
        settle(h);
    }
}

/// The GPU renderer crashes when several tests render at once.
static RENDER: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn save(h: &mut Harness<'static, JarvisApp>, name: &str) {
    // Skip the page fade so the shot shows the settled page.
    h.state_mut().route_changed = std::time::Instant::now() - std::time::Duration::from_secs(5);
    settle(h);
    let _gpu = RENDER.lock().unwrap_or_else(|e| e.into_inner());
    match h.render() {
        Ok(img) => {
            img.save(shots_dir().join(format!("{name}.png"))).unwrap();
            // The top edge of the animated disk must blend into the paper even when
            // the empty transcript is scrolled to its end. Check a quiet strip above the ring.
            let edge = match name {
                "00-valkommen" => Some((1083, 5..=75)),
                "01-kommandocentral" => Some((700, 292..=328)),
                _ => None,
            };
            if let Some((x, rows)) = edge {
                let jump = rows.map(|y| img.get_pixel(x,y)[1].abs_diff(img.get_pixel(x,y-1)[1])).max().unwrap();
                assert!(jump < 30, "{name} has a clipped Glöd edge ({jump})");
            }
        }
        Err(e) => eprintln!("render skipped for {name}: {e}"),
    }
}

fn store(env: &Env) -> Store {
    Store::open(&env.dir.join("jarvis.db")).unwrap()
}

#[test]
fn desktop_second_reply_has_its_own_notification() {
    let env = seed();
    let mut h = harness(&env);
    let reply_key = |app: &JarvisApp| crate::home::push_items(app).into_iter()
        .find(|i| i.key.starts_with("reply:")).unwrap().key;
    let first = reply_key(h.state());
    store(&env).post_display_message(&env.team_id, "lead", USER, "Nästa svar").unwrap();
    h.state_mut().refresh();
    assert_ne!(first, reply_key(h.state()));
}

#[test]
fn desktop_background_preserves_unread() {
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().go(Route::Team(env.team_id.clone()));
    h.input_mut().focused = false;
    settle(&mut h);
    assert!(!h.state().unread_for_user(&env.team_id).is_empty());
    h.input_mut().focused = true;
    settle_until(&mut h, "the read receipt", |h| h.state().unread_for_user(&env.team_id).is_empty());
}

#[test]
fn owner_can_opt_into_global_anton_shortcut() {
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().go(Route::Settings(SettingsTab::General));
    settle(&mut h);
    h.get_by_label("Öppna Anton med Ctrl+Alt+Mellanslag").click();
    settle_until(&mut h, "saved preferences", |_| store(&env).get_meta("prefs").is_some());
    let saved = store(&env).get_meta("prefs").unwrap();
    assert_eq!(serde_json::from_str::<serde_json::Value>(&saved).unwrap()["global_anton"], true);
}

#[test]
fn owner_can_inspect_learning() {
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().go(Route::Settings(SettingsTab::Memory));
    settle(&mut h);
    assert!(h.query_by_label("Vad Anton har lärt sig").is_some());
}

#[test]
fn owner_can_inspect_frame_pacing() {
    let env = seed();
    let mut h = harness(&env);
    h.set_size(egui::vec2(1500.0, 2300.0));
    h.state_mut().go(Route::Settings(SettingsTab::Computer));
    settle(&mut h);
    h.get_by_label("Detaljer").click();
    settle(&mut h);
    assert!(h.query_by_label("Bildflyt och minne").is_some());
}

#[test]
fn owner_can_inspect_services() {
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().go(Route::Settings(SettingsTab::Connections));
    settle(&mut h);
    assert!(h.query_by_label("Tjänster och behörigheter").is_some());
}

#[test]
fn desktop_visible_window_requests_next_frame() {
    let env = seed();
    let mut h = harness(&env);
    settle(&mut h);
    let delay = h.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay;
    assert!(!delay.is_zero() && delay <= std::time::Duration::from_secs_f64(1.0/120.0), "{delay:?}");
}

#[test]
fn desktop_glod_has_intermediate_frames_at_120_hz() {
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().welcome = Some(crate::welcome::WelcomeState::new(None));
    h.state_mut().welcome.as_mut().unwrap().started -= std::time::Duration::from_secs(3);
    let mut weights = std::collections::BTreeSet::new();
    for i in 0..120 {
        h.input_mut().time = Some(2.0 + f64::from(i)/120.0);
        h.step();
        let layers: Vec<_> = h.output().shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Mesh(m) if m.vertices.len() == 961 => Some(m.vertices[480].color.r()),
            _ => None,
        }).collect();
        assert_eq!(layers.iter().map(|&v| u16::from(v)).sum::<u16>(), 255);
        weights.insert(layers);
    }
    assert!(weights.len() >= 5, "Glöd stayed on whole source frames: {weights:?}");
}

#[test]
fn desktop_welcome_mesh_budget() {
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().welcome = Some(crate::welcome::WelcomeState::new(None));
    settle(&mut h);
    let vertices = h.output().shapes.iter().map(|shape| match &shape.shape {
        egui::Shape::Mesh(mesh) => mesh.vertices.len(),
        _ => 0,
    }).max().unwrap_or(0);
    eprintln!("largest mesh {vertices} vertices");
    assert!(vertices <= 1024);
}

#[test]
fn desktop_home_large_board_keeps_calendar_work_bounded() {
    let env = seed();
    seed_jarvis(&env);
    let db = rusqlite::Connection::open(env.dir.join("jarvis.db")).unwrap();
    db.execute(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<9000)
         INSERT INTO tasks(id,team_id,number,title,description,status,assignee,created_by,created_at,updated_at)
         SELECT 'older-'||i,?1,100+i,'Older task '||i,'','done','engine','lead',i,i FROM n",
        [&env.team_id],
    ).unwrap();
    let mut h = harness(&env);
    h.state_mut().go(Route::Home);
    h.run_steps(28);
    assert!(h.query_by_label("Klart i dag").is_some());
    let mut times = Vec::new();
    let mut formats = 0;
    for _ in 0..40 {
        crate::theme::DAY_LABELS.set(0);
        let start = std::time::Instant::now();
        h.step();
        times.push(start.elapsed().as_micros());
        formats = formats.max(crate::theme::DAY_LABELS.get());
    }
    times.sort_unstable();
    println!("Desktop home, 9007 tasks: at most {formats} date labels per frame, median {} us, p95 {} us", times[19],times[37]);
    assert!(formats < 64, "formatted the entire history to draw today's sidebar");
    assert_eq!(h.state().snap.team(&env.team_id).unwrap().tasks.len(), 9007);
}

#[test]
fn desktop_large_history_does_not_duplicate_the_board_on_every_frame() {
    let env = seed();
    let db = rusqlite::Connection::open(env.dir.join("jarvis.db")).unwrap();
    db.execute(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<4000)
         INSERT INTO tasks(id,team_id,number,title,description,status,assignee,created_by,created_at,updated_at)
         SELECT 'past-'||i,?1,100+i,'Reviewed item '||i,hex(zeroblob(128)),'done','engine','lead',i,i FROM n",
        [&env.team_id],
    ).unwrap();
    db.execute(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<8000)
         INSERT INTO messages(id,team_id,sender,recipient,text,created_at)
         SELECT 'log-'||i,?1,'lead','user','Completed item '||i,i FROM n",
        [&env.team_id],
    ).unwrap();
    let mut h = harness(&env);
    h.state_mut().go(Route::Team(env.team_id.clone()));
    h.state_mut().layout.tab = TeamTab::Conversation;
    settle(&mut h);
    let mut times = Vec::new();
    for _ in 0..100 {
        let start = std::time::Instant::now();
        h.step();
        times.push(start.elapsed().as_micros());
    }
    times.sort_unstable();
    let view = h.state().snap.team(&env.team_id).unwrap();
    eprintln!(
        "Desktop project, {} tasks, {} recent messages, frame us median={} p95={} max={}",
        view.tasks.len(),view.messages.len(),times[49],times[94],times[99]
    );
    assert_eq!(view.tasks.len(), 4007);
    assert!(view.messages.len() >= 400);
    let next = view.clone();
    assert_eq!(view.tasks.as_ptr(), next.tasks.as_ptr(), "the team frame duplicated the whole board");
}

#[test]
fn desktop_board_drag_keeps_the_card_closed_and_moves_only_the_selected_task() {
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().go(Route::Team(env.team_id.clone()));
    h.state_mut().layout.tab = TeamTab::Tasks;
    h.run_steps(28);
    let from = h.get_by_label("Split world streaming").rect().center();
    let to = h.get_by_label("Review input buffering PR").rect().center();
    h.hover_at(from);
    h.step();
    h.drag_at(from);
    h.step();
    h.hover_at(from + egui::vec2(-20., 0.));
    h.step();
    h.hover_at(to);
    h.step();
    h.drop_at(to);
    settle(&mut h);
    assert!(h.state().dialog.is_none());
    let tasks = store(&env).tasks(&env.team_id).unwrap();
    let status = |title| tasks.iter().find(|t| t.title == title).unwrap().status;
    assert_eq!(status("Split world streaming"), TaskStatus::Review);
    assert_eq!(status("Fix desync on reconnect"), TaskStatus::Done);
}

#[test]
fn desktop_board_clicks_on_the_title_open_the_correct_card() {
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().go(Route::Team(env.team_id.clone()));
    h.state_mut().layout.tab = TeamTab::Tasks;
    h.run_steps(28);
    let title = h.get_by_label("Split world streaming");
    title.click();
    settle(&mut h);
    assert!(matches!(&h.state().dialog, Some(Dialog::Task(edit)) if edit.task.title == "Split world streaming"));
}

#[test]
fn desktop_board_draws_visible_cards_and_opens_the_last_task_after_fast_scroll() {
    let env = seed();
    let db = rusqlite::Connection::open(env.dir.join("jarvis.db")).unwrap();
    db.execute(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<1000)
         INSERT INTO tasks(id,team_id,number,title,description,status,assignee,created_by,created_at,updated_at)
         SELECT 'reviewed-'||i,?1,100+i,'Reviewed item '||i||
             CASE WHEN i % 4=0 THEN ' with a longer title that needs several lines' ELSE '' END,
             '','done','engine','lead',i,i FROM n",
        [&env.team_id],
    ).unwrap();
    let mut h = harness(&env);
    h.state_mut().go(Route::Team(env.team_id.clone()));
    h.state_mut().layout.tab = TeamTab::Tasks;
    settle(&mut h);
    let mut times = Vec::new();
    let mut drawn = 0;
    for _ in 0..5 {
        crate::board::CARD_DRAWS.set(0);
        let start = std::time::Instant::now();
        h.step();
        times.push(start.elapsed().as_micros());
        drawn = drawn.max(crate::board::CARD_DRAWS.get());
    }
    times.sort_unstable();
    println!("Desktop board, 1007 tasks, at most {drawn} cards per frame, median {} us", times[2]);
    assert!(drawn > 0 && drawn < 64, "unbounded board layout: {drawn} cards");
    assert_eq!(h.state().snap.team(&env.team_id).unwrap().tasks.len(), 1007);
    let pos = h.get_by_label("Reviewed item 1").rect().center();
    h.hover_at(pos);
    h.step();
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0., -300_000.),
        phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(36);
    assert!(h.query_by_label("Reviewed item 1").is_none());
    let last = h.get_by_label_contains("Uppgift 1100: Reviewed item 1000");
    assert!(h.ctx.content_rect().contains(last.rect().center()), "last card outside the viewport: {:?}", last.rect());
    last.click();
    settle(&mut h);
    assert!(matches!(&h.state().dialog, Some(Dialog::Task(edit)) if edit.task.id == "reviewed-1000"));
}

#[test]
fn desktop_frame_sample() {
    let env = seed();
    let mut h = harness(&env);
    for view in ["home", "team", "welcome"] {
        if view == "team" { h.state_mut().go(Route::Team(env.team_id.clone())); }
        if view == "welcome" { h.state_mut().welcome = Some(crate::welcome::WelcomeState::new(None)); }
        settle(&mut h);
        let mut times = Vec::new();
        for _ in 0..200 {
            let start = std::time::Instant::now();
            h.step();
            times.push(start.elapsed().as_micros());
        }
        times.sort_unstable();
        eprintln!("{view} us median={} p95={} p99={}", times[99], times[189], times[197]);
    }
}

#[test]
fn message_animation_memory_stays_bounded_as_the_window_advances() {
    fn show(ui: &mut egui::Ui, rows: &mut Vec<Message>) {
        let visible = rows.iter().collect::<Vec<_>>();
        crate::conv::transcript(ui, &visible, "Anton", "home", crate::language::Words::new("en"), &Default::default());
    }
    let row = |index: i64| Message {
        id: format!("arrival-{index}"),
        team_id: jarvis_core::assistant::ID.into(),
        from: USER.into(),
        to: "Anton".into(),
        text: format!("Fixture {index}"),
        created_at: 1700000000000 + index,
    };
    let mut h = Harness::builder()
        .with_size(egui::vec2(1024.0, 800.0))
        .with_context_setup(crate::theme::install)
        .build_ui_state(show, (0..32).map(row).collect());
    h.run_steps(45);
    let initial = h.ctx.data(|d| d.len());
    let mut times = Vec::new();
    for index in 32..544 {
        let rows = h.state_mut();
        rows.remove(0);
        rows.push(row(index));
        let start = std::time::Instant::now();
        h.step();
        times.push(start.elapsed().as_micros());
    }
    h.run_steps(45);
    let retained = h.ctx.data(|d| d.len());
    times.sort_unstable();
    eprintln!(
        "512 incoming messages, UI entries {initial} to {retained}, step μs p50 {} p95 {}",
        times[255], times[486]
    );
    assert!(retained <= initial + 32, "expired arrival animations must not keep accumulating");
}

#[test]
fn welcome_keeps_the_chat_reachable_in_a_small_window() {
    let env = seed();
    let ctx = egui::Context::default();
    let app = JarvisApp::headless(&ctx, env.dir.clone(), env.sup.clone()).unwrap();
    let mut h = Harness::builder()
        .with_size(egui::vec2(980.0, 620.0))
        .with_max_steps(12)
        .with_context_setup(crate::theme::install)
        .build_ui_state(full_window, app);
    let mut welcome = crate::welcome::WelcomeState::new(Some(now_ms() - 3_600_000));
    welcome.started = std::time::Instant::now() - std::time::Duration::from_secs(3);
    h.state_mut().welcome = Some(welcome);
    h.state_mut().theme = crate::theme::ThemeChoice::Dark;
    save(&mut h, "00-valkommen-liten-mork");
    let button = h.get_by_label("Öppna Anton").rect();
    assert!(button.bottom() < 620.0);
    assert!(h.get_by_label("Bifoga fil").rect().bottom() < button.top());
}

#[test]
fn desktop_welcome_and_chat_follow_the_saved_language() {
    let env = seed();
    let mut prefs = jarvis_core::prefs::Prefs::load(&store(&env));
    prefs.ui_language = "en".into();
    prefs.save(&store(&env)).unwrap();
    let mut h = harness(&env);
    let mut welcome = crate::welcome::WelcomeState::new(None);
    welcome.started -= std::time::Duration::from_secs(3);
    h.state_mut().welcome = Some(welcome);
    h.state_mut().idea = "A draft".into();
    settle(&mut h);
    for label in ["Chat", "Threads", "Open Anton", "Settings", "Attach file", "Send \u{E396}"] {
        assert!(h.query_by_label(label).is_some(), "untranslated welcome control: {label}");
    }
    assert!(h.query_by_label("Bifoga fil").is_none());
    h.get_by_label("Threads").click();
    settle(&mut h);
    assert_eq!(h.state().route, Route::Home);
    for label in ["Attach file", "Settings", "Keyboard shortcuts", "Send \u{E396}"] {
        assert!(h.query_by_label(label).is_some(), "untranslated home control: {label}");
    }
    assert_eq!(h.state().idea, "A draft");
    assert!(h.query_by_label("Bifoga fil").is_none());
}

#[test]
fn glod_start_opens_a_real_thread() {
    let env = seed();
    let mut h = harness(&env);
    let mut w = crate::welcome::WelcomeState::new(None);
    w.started = std::time::Instant::now() - std::time::Duration::from_secs(3);
    h.state_mut().welcome = Some(w);
    h.state_mut().theme = crate::theme::ThemeChoice::Dark;
    h.state_mut().store.set_meta("user_name", "Alex Exempel").unwrap();
    save(&mut h, "00-glod");
    assert_eq!(crate::theme::DARK.page, egui::Color32::from_rgb(9, 10, 15));
    let name = h.state().snap.team(&env.team_id).unwrap().team().name.clone();
    h.get_by_label(&format!("Öppna tråd {name}")).click();
    settle(&mut h);
    assert!(h.state().welcome.is_none());
    assert_eq!(h.state().route, Route::Team(env.team_id.clone()));
}

#[test]
fn welcome_can_send_directly_to_anton() {
    let env = seed();
    let assistant = seed_jarvis(&env);
    let mut h = harness(&env);
    let mut w = crate::welcome::WelcomeState::new(None);
    w.started = std::time::Instant::now() - std::time::Duration::from_secs(3);
    h.state_mut().welcome = Some(w);
    h.state_mut().idea = "Hur går det?".into();
    settle(&mut h);
    h.get_by_label("Skicka \u{E396}").click();
    settle(&mut h);
    let messages = store(&env).messages(&assistant, 50).unwrap();
    assert_eq!(messages.iter().filter(|m| m.from == USER && m.text == "Hur går det?").count(), 1);
    assert!(h.state().idea.is_empty());
    assert!(h.state().welcome.as_ref().is_none_or(|w| w.leaving.is_some()));
}

#[test]
fn welcome_opens_anton_even_after_a_team_was_active() {
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().go(Route::Team(env.team_id.clone()));
    let mut w = crate::welcome::WelcomeState::new(None);
    w.started = std::time::Instant::now() - std::time::Duration::from_secs(3);
    h.state_mut().welcome = Some(w);
    settle(&mut h);
    h.get_by_label("Öppna Anton").click();
    settle_until(&mut h, "the welcome screen to close", |h| h.state().welcome.is_none());
    settle(&mut h);
    assert_eq!(h.state().route, Route::Home);
    assert!(h.query_by_label("Bifoga fil").is_some());
}

#[test]
fn welcome_shows_status_and_continues() {
    let env = seed();
    let mut h = harness(&env);
    let mut w = crate::welcome::WelcomeState::new(Some(now_ms() - 3_600_000));
    w.started = std::time::Instant::now() - std::time::Duration::from_secs(3);
    w.seed = 1;
    h.state_mut().store.set_meta("user_name", "alex").unwrap();
    h.state_mut().welcome = Some(w);
    save(&mut h, "00-valkommen");
    assert!(h.state().welcome.is_some());
    std::thread::sleep(std::time::Duration::from_millis(1000));
    h.run_steps(2);
    assert!(h.state().welcome.is_some(), "welcome waits for Öppna Anton");
    h.get_by_label("Öppna Anton").click();
    settle_until(&mut h, "the welcome screen to close", |h| h.state().welcome.is_none());
    assert_eq!(h.state().route, Route::Home);
}

#[test]
fn main_screens_never_show_the_old_name() {
    let env = seed();
    let mut h = harness(&env);
    let old_name_labels = |h: &Harness<'static, JarvisApp>| -> Vec<String> {
        h.query_all(egui_kittest::kittest::by())
            .map(|n| egui_kittest::kittest::NodeT::accesskit_node(&n))
            .filter_map(|n| n.label().map(|s| s.to_string()))
            .filter(|l| l.contains("Jarvis"))
            .collect()
    };
    let mut w = crate::welcome::WelcomeState::new(Some(now_ms() - 3_600_000));
    w.started = std::time::Instant::now() - std::time::Duration::from_secs(3);
    w.seed = 1;
    h.state_mut().store.set_meta("user_name", "alex").unwrap();
    h.state_mut().welcome = Some(w);
    settle(&mut h);
    let bad = old_name_labels(&h);
    assert!(bad.is_empty(), "welcome screen still shows Jarvis: {bad:?}");
    h.state_mut().welcome = None;
    h.state_mut().dirty = true;
    settle(&mut h);
    let bad = old_name_labels(&h);
    assert!(bad.is_empty(), "home screen still shows Jarvis: {bad:?}");
    h.state_mut().go(Route::Team(env.team_id.clone()));
    settle(&mut h);
    let bad = old_name_labels(&h);
    assert!(bad.is_empty(), "team screen still shows Jarvis: {bad:?}");
}

/// A 4K screen at every common Windows scaling: same physical 3840×2160, different logical sizes.
/// The UI must fit, stay readable and render at native resolution (sharp) at each one.
#[test]
fn renders_sharp_at_every_scaling() {
    let env = seed();
    // (physical width, height, scaling, shot name). 4K at every scaling, plus common
    // 1080p setups and a small window, which is where layouts usually break.
    let cases: [(f32, f32, f32, &str); 10] = [
        (3840.0, 2160.0, 1.0, ""),
        (3840.0, 2160.0, 1.25, ""),
        (3840.0, 2160.0, 1.5, "150"),
        (3840.0, 2160.0, 1.75, ""),
        (3840.0, 2160.0, 2.0, "200"),
        (3840.0, 2160.0, 2.5, ""),
        (3840.0, 2160.0, 3.0, "300"),
        (1920.0, 1080.0, 1.0, "fhd-100"),
        (1920.0, 1080.0, 1.25, "fhd-125"),
        (980.0, 620.0, 1.0, "small-window"), // the window's minimum size,
    ];
    for (w, hgt, ppp, name) in cases {
        let ctx = egui::Context::default();
        let app = JarvisApp::headless(&ctx, env.dir.clone(), env.sup.clone()).unwrap();
        let size = egui::vec2(w / ppp, hgt / ppp);
        let mut h = Harness::builder()
            .with_size(size)
            .with_pixels_per_point(ppp)
            .with_max_steps(12)
            .with_context_setup(crate::theme::install)
            .build_ui_state(full_window, app);
        settle(&mut h);
        // Text is placed on whole pixels and hinted: that is what keeps it crisp.
        let opts = h.ctx.global_style().visuals.text_options;
        assert!(opts.font_hinting && !opts.subpixel_binning, "text options at {ppp}");
        assert_eq!(h.ctx.pixels_per_point(), ppp);
        // Conversation first: the box to write to Anton is on screen at every size,
        // however much waits in "Behöver dig".
        let attach = h.get_by_label("Bifoga fil").rect();
        assert!(attach.bottom() <= size.y + 0.5 && attach.top() >= 0.0, "{name} @ {ppp}: composer off screen at {attach:?}");
        // In the small window "Behöver dig" is cut off to keep the composer on screen; then a
        // line says that there is more to scroll to.
        if name == "small-window" {
            assert!(h.query_by_label_contains("Rulla för att se resten").is_some(), "the cut-off list of what needs you has no cue");
        }
        if !name.is_empty() {
            save(&mut h, &format!("scale-{name}-home"));
        }
        // The same on a team's conversation, with the approval banner on top.
        h.state_mut().go(Route::Team(env.team_id.clone()));
        settle(&mut h);
        let attach = h.get_by_label("Bifoga fil").rect();
        assert!(attach.bottom() <= size.y + 0.5 && attach.top() >= 0.0, "{name} @ {ppp}: team composer off screen at {attach:?}");
        if !name.is_empty() {
            save(&mut h, &format!("scale-{name}-team"));
        }
    }
}

#[test]
fn glod_workspace_and_settings_are_reachable_in_dark_mode() {
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().theme = crate::theme::ThemeChoice::Dark;
    h.state_mut().go(Route::Team(env.team_id.clone()));
    for (tab, name) in [(TeamTab::Tasks,"03-uppgifter"),(TeamTab::Agents,"04-agenter"),
                        (TeamTab::Map,"05-karta"),(TeamTab::Log,"06-logg")] {
        h.state_mut().layout.tab = tab;
        save(&mut h,&format!("{name}-mork"));
    }
    crate::dialogs::open_new_team(h.state_mut());
    save(&mut h,"20-nytt-team-mork");
    h.state_mut().dialog = None;
    settle(&mut h);
    h.get_by_label("Anton, startsidan").click();
    settle(&mut h);
    assert!(h.state().welcome.is_some());
    h.get_by_label("Inställningar").click();
    settle(&mut h);
    assert_eq!(h.state().route,Route::Settings(SettingsTab::General));
    save(&mut h,"16-allmant-mork");
    for (tab, name) in [(SettingsTab::Computer,"19-dator-mork"), (SettingsTab::Usage,"19f-forbrukning-mork")] {
        h.state_mut().go(Route::Settings(tab));
        save(&mut h,name);
    }
}

#[test]
fn every_page_renders() {
    let env = seed();
    let mut h = harness(&env);
    save(&mut h, "01-kommandocentral");
    h.state_mut().go(Route::Team(env.team_id.clone()));
    save(&mut h, "02-team");
    for (tab, name) in [
        (SettingsTab::Providers, "10-providers"),
        (SettingsTab::Accounts, "11-konton"),
        (SettingsTab::Keys, "12-nycklar"),
        (SettingsTab::Migrate, "13-flytta"),
        (SettingsTab::Templates, "14-mallar"),
        (SettingsTab::About, "15-om"),
        (SettingsTab::General, "16-allmant"),
        (SettingsTab::Memory, "17-minne"),
        (SettingsTab::Voice, "18-rost"),
        (SettingsTab::Connections, "19-kopplingar"),
        (SettingsTab::Budget, "19b-budget"),
    ] {
        h.state_mut().go(Route::Settings(tab));
        save(&mut h, name);
        // Nothing may run off the right edge of the window (pages used to widen their own ui).
        let off: Vec<String> = h
            .query_all(egui_kittest::kittest::by())
            .map(|n| egui_kittest::kittest::NodeT::accesskit_node(&n))
            .filter(|n| n.bounding_box().is_some_and(|b| b.x1 > 1501.0))
            .map(|n| format!("{:?} {:?}", n.label(), n.bounding_box()))
            .collect();
        assert!(off.is_empty(), "{name}: widgets past the window edge: {off:?}");
    }
}

/// Every dialog, by the name of its picture.
fn dialogs(env: &Env) -> Vec<(&'static str, Box<dyn Fn(&mut JarvisApp)>)> {
    let t = env.team_id.clone();
    let lead = store(env).lead(&t).unwrap();
    let task = store(env).tasks(&t).unwrap()[0].clone();
    vec![
        ("20-nytt-team", Box::new(|a: &mut JarvisApp| crate::dialogs::open_new_team(a))),
        ("20b-nytt-team-steg-2", Box::new(|a: &mut JarvisApp| {
            crate::dialogs::open_new_team(a);
            if let Some(Dialog::NewTeam(st)) = &mut a.dialog {
                st.step = 1;
            }
        })),
        ("21-starta", Box::new({ let t = t.clone(); move |a: &mut JarvisApp| a.open_launch(&t) })),
        ("22-starta-med-annan-lead", Box::new({ let t = t.clone(); move |a: &mut JarvisApp| crate::dialogs::open_relaunch(a, &t) })),
        ("23-redigera-medlem", Box::new({ let m = lead.clone(); move |a: &mut JarvisApp| crate::dialogs::open_edit_member(a, &m) })),
        ("24-medlemmar-json", Box::new({ let t = t.clone(); move |a: &mut JarvisApp| crate::team::open_members_json(a, &t) })),
        ("25-uppgift", Box::new({ let tk = task.clone(); move |a: &mut JarvisApp| crate::dialogs::open_task(a, &tk) })),
        ("26-ny-uppgift", Box::new({ let t = t.clone(); move |a: &mut JarvisApp| crate::dialogs::open_new_task(a, &t) })),
        ("27-diagnostik", Box::new({ let t = t.clone(); move |a: &mut JarvisApp| a.dialog = Some(Dialog::Diagnostics { team_id: t.clone() }) })),
        ("28-bekräfta", Box::new({ let t = t.clone(); move |a: &mut JarvisApp| a.dialog = Some(Dialog::Confirm { title: "Ta bort demoatlas?".into(), body: "Tar bort 7 uppgifter, 12 meddelanden och loggarna i Anton. Projektmappen R:\\DemoAtlas rörs inte.".into(), action: ConfirmAction::DeleteTeam(t.clone()) }) })),
        ("29-nytt-konto", Box::new(|a: &mut JarvisApp| a.dialog = Some(Dialog::AddAccount { name: "Jobb-Max".into(), provider: Provider::Claude }))),
        ("30-ny-nyckel", Box::new(|a: &mut JarvisApp| a.dialog = Some(Dialog::AddKey { name: "DEEPSEEK_API_KEY".into(), value: String::new(), share: true }))),
        ("31-hjalp", Box::new(|a: &mut JarvisApp| a.dialog = Some(Dialog::Shortcuts))),
    ]
}

#[test]
fn every_dialog_renders() {
    let env = seed();
    let mut h = harness(&env);
    let t = env.team_id.clone();
    h.state_mut().go(Route::Team(t.clone()));
    settle(&mut h);
    for (name, open) in dialogs(&env) {
        open(h.state_mut());
        assert!(h.state().dialog.is_some(), "{name} did not open");
        save(&mut h, name);
        h.state_mut().dialog = None;
        settle(&mut h);
    }
}

/// The title and the buttons are in the window however long a dialog is, and it keeps its size.
#[test]
fn every_dialog_fits_its_window_and_comes_to_rest() {
    let env = seed();
    let place = |h: &Harness<'static, JarvisApp>| h.ctx.memory(|m| m.top_modal_layer().and_then(|layer| m.area_rect(layer.id))).unwrap();
    let mut wrong = Vec::new();
    for size in [egui::vec2(1500.0, 920.0), egui::vec2(980.0, 620.0)] {
        let mut h = harness(&env);
        h.set_size(size);
        h.state_mut().go(Route::Team(env.team_id.clone()));
        settle(&mut h);
        for (name, open) in dialogs(&env) {
            open(h.state_mut());
            settle(&mut h);
            // A task's comments are read in the background and may add a line.
            let (mut seen, mut still) = (vec![place(&h)], 0);
            while still < 3 && seen.len() < 60 {
                std::thread::sleep(std::time::Duration::from_millis(10));
                h.run_steps(10);
                let now = place(&h);
                still = if (now.height() - seen[seen.len() - 1].height()).abs() > 1.0 { 0 } else { still + 1 };
                seen.push(now);
            }
            let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            if still < 3 || !seen.iter().all(|r| window.contains_rect(*r)) {
                wrong.push(format!("{name} in {size:?}: {seen:?}"));
            }
            h.state_mut().dialog = None;
            settle(&mut h);
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Regression check: a UI test that starts a background quick answer must still leave
/// no temp folder behind (Windows keeps folders that still have an open jarvis.db).
#[test]
fn test_temp_folder_is_removed_even_after_a_quick_answer() {
    let env = seed();
    let dir = env.dir.clone();
    let mut h = harness(&env);
    h.state_mut().go(Route::Team(env.team_id.clone()));
    settle(&mut h);
    h.state_mut().send(&env.team_id, "lead", "Hej teamet, hur går det?");
    settle(&mut h);
    drop(h);
    drop(env);
    assert!(!dir.exists(), "test temp folder was left behind: {}", dir.display());
}

#[test]
fn priority_from_direct_chat_changes_real_queue_order_without_unpausing_work() {
    use jarvis_core::{assistant, resources::JobClass};
    let env = seed();
    let mut store = store(&env);
    assistant::ensure(&mut store, &env.dir).unwrap();
    let before = store.messages(assistant::ID, 100).unwrap().len();
    env.sup.set_resource_mode(jarvis_core::resources::ResourceMode::Quiet);
    env.sup.pause_heavy();
    for team in ["island-demo", "demoatlas"] {
        env.sup.request_resource(team, "test", JobClass::Tests, "test");
    }
    let reply = assistant::send(&mut store, &env.sup, &env.dir, "Prioritera DemoAtlas i kväll", &[]).unwrap();
    assert!(reply.as_deref().is_some_and(|s| s.contains("demoatlas") && s.contains("midnatt")), "{reply:?}");
    assert_eq!(store.messages(assistant::ID, 100).unwrap().len(), before + 2);
    assert!(!env.sup.is_launched(assistant::ID));
    let state = env.sup.resource_status();
    assert!(state.paused_heavy && state.active.is_empty());
    assert_eq!(state.queued[0].team, "demoatlas");
    let reply = assistant::send(&mut store, &env.sup, &env.dir, "Ta bort prioriteringen", &[]).unwrap();
    assert!(reply.is_some());
    assert_eq!(env.sup.resource_status().queued[0].team, "island-demo");
    assistant::send(&mut store, &env.sup, &env.dir, "Prioritera demoatlas i 2 timmar", &[]).unwrap();
    env.sup.resume_heavy();
    assert_eq!(env.sup.resource_status().active[0].team, "demoatlas");
    assert_eq!(env.sup.resource_status().queued[0].team, "island-demo");
}

#[test]
fn priority_from_direct_chat_refuses_unknown_projects_and_ambiguous_time_and_survives_restart() {
    use jarvis_core::{assistant, resources::JobClass};
    let env = seed();
    let mut store = store(&env);
    assistant::send(&mut store, &env.sup, &env.dir, "Prioritera island-demo i 30 minuter", &[]).unwrap();
    // Only a project's whole name is a command. Everything else is work for Anton.
    for work in ["Prioritera island i kväll", "Prioritera buggarna i appen", "Prioritera snabbhet"] {
        let reply = assistant::send(&mut store, &env.sup, &env.dir, work, &[]).unwrap();
        assert!(reply.is_none(), "{work}: {reply:?}");
        assert_eq!(store.messages(assistant::ID, 100).unwrap().last().unwrap().text, work);
    }
    for invalid in ["Prioritera demoatlas i 0 timmar", "Prioritera demoatlas i 25 timmar"] {
        let reply = assistant::send(&mut store, &env.sup, &env.dir, invalid, &[]).unwrap();
        assert!(reply.as_ref().is_some_and(|s| s.contains("oförändrad")), "{reply:?}");
    }
    let fresh = Supervisor::new(env.dir.join("jarvis.db"), env.dir.clone(), env.dir.join("jarvis-mcp.exe"), fake_resolver());
    fresh.pause_heavy();
    for team in ["demoatlas", "island-demo"] {
        fresh.request_resource(team, "test", JobClass::Tests, "test");
    }
    assert_eq!(fresh.resource_status().queued[0].team, "island-demo");
    let reply = assistant::send(&mut store, &fresh, &env.dir, "Visa prioritering", &[]).unwrap();
    assert!(reply.is_some_and(|s| s.contains("island-demo")));
    assert!(!fresh.is_launched(assistant::ID));
}

#[test]
fn desktop_local_answer_failure_never_turns_into_a_model_request() {
    let env=seed();
    let mut h=harness(&env);
    let s=store(&env);
    let id=&env.team_id;
    let lead=s.lead(id).unwrap();
    let before=s.messages(id,100).unwrap().len();
    let pending=s.pending_inbox(&lead.id).unwrap().len();
    let db=rusqlite::Connection::open(env.dir.join("jarvis.db")).unwrap();
    db.execute_batch("CREATE TRIGGER reject_reply BEFORE INSERT ON messages
                     WHEN NEW.recipient='user' BEGIN SELECT RAISE(ABORT,'fixture reply failure'); END;").unwrap();
    let accepted=h.state_mut().send_with_files(id,&lead.name,"Vad är klockan?",&[]);
    assert!(!accepted,"a failed local lookup was forwarded to a paid provider");
    assert_eq!(s.messages(id,100).unwrap().len(),before);
    assert_eq!(s.pending_inbox(&lead.id).unwrap().len(),pending);
    db.execute_batch("DROP TRIGGER reject_reply").unwrap();
    assert!(h.state_mut().send_with_files(id,&lead.name,"Vad är klockan?",&[]));
    assert_eq!(s.messages(id,100).unwrap().len(),before+2);
    assert_eq!(s.pending_inbox(&lead.id).unwrap().len(),pending);
}

#[test]
fn desktop_code_request_wakes_worker_without_poll_delay() {
    let env = seed();
    let mut h = harness(&env);
    let work = h.state().sup.subscribe_work();
    let start = std::time::Instant::now();
    assert!(h.state_mut().send_with_files(&env.team_id,"lead","Skriv ett regressionstest för scrollning",&[]));
    let event = work.recv_timeout(std::time::Duration::from_millis(300));
    println!("request to ticker: {:?}", start.elapsed());
    assert!(event.is_ok());
}

#[test]
fn desktop_chat_never_starts_a_parallel_answer() {
    let env=seed();
    let h=harness(&env);
    let mut s=store(&env);
    let msg=s.send_message(&env.team_id,USER,"lead","Vad är klockan?").unwrap();
    let before=s.messages(&env.team_id,100).unwrap().len();
    h.state().sup.trigger_quick_answer(&env.team_id);
    std::thread::sleep(std::time::Duration::from_millis(450));
    assert!(s.quick_reply(&msg.id).is_none());
    assert_eq!(s.messages(&env.team_id,100).unwrap().len(),before);
    assert!(s.pending_inbox(&s.lead(&env.team_id).unwrap().id).unwrap().iter().any(|m|m.id==msg.id));
}

#[test]
fn chat_edit_updates_the_original_and_reply_quotes_the_message() {
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().go(Route::Team(env.team_id.clone()));
    settle(&mut h);
    let s = store(&env);
    let before = s.messages(&env.team_id, 50).unwrap();
    let original = before.iter().find(|m| m.from == USER).unwrap();
    h.get_by_label("Redigera").click();
    settle(&mut h);
    assert_eq!(h.state_mut().ui_for(&env.team_id).draft, original.text);
    h.state_mut().ui_for(&env.team_id).draft = "Bara ett test".into();
    settle(&mut h);
    h.get_by_label("Spara ändring").click();
    settle_until(&mut h, "saved edit", |_| s.message(&original.id).unwrap().unwrap().text == "Bara ett test");
    assert_eq!(s.messages(&env.team_id, 50).unwrap().len(),before.len());
    h.get_by_label("Svara").click();
    settle(&mut h);
    h.state_mut().ui_for(&env.team_id).draft = "Fortsätt där".into();
    settle(&mut h);
    h.get_by_label("Skicka \u{E396}").click();
    settle(&mut h);
    let after=s.messages(&env.team_id,50).unwrap();
    let msg=after.last().unwrap();
    assert!(msg.text.contains("Status: två uppgifter") && msg.text.ends_with("Fortsätt där"),"{}",msg.text);
    assert_eq!(msg.to,"lead");
}

#[test]
fn chat_scroll_travels_more_than_the_raw_wheel_delta() {
    let env=seed();
    let s=store(&env);
    for i in 0..28 {
        s.post_display_message(&env.team_id,"lead",USER,&format!("Scroll row {i}")).unwrap();
    }
    let mut h=harness(&env);
    h.state_mut().go(Route::Team(env.team_id.clone()));
    settle(&mut h);
    h.run_steps(30);
    let before=h.get_by_label("Scroll row 24").rect();
    h.input_mut().events.push(egui::Event::PointerMoved(before.center()));
    h.step();
    h.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.,60.), phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown, modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(20);
    let dy=h.get_by_label("Scroll row 24").rect().top()-before.top();
    println!("60pt wheel travel: {dy}");
    assert!(dy>90. && dy<=170.);
}

#[test]
fn desktop_keeps_new_replies_unread_while_scrolled_up_or_viewing_another_thread() {
    for home in [false, true] {
        let env = seed();
        let mut s = store(&env);
        let id = if home {
            jarvis_core::assistant::ensure(&mut s, &env.dir).unwrap().id
        } else {
            env.team_id.clone()
        };
        for i in 0..28 {
            s.post_display_message(&id, "lead", USER, &format!("Reading row {i}")).unwrap();
        }
        let mut h = harness(&env);
        h.input_mut().focused = true;
        h.state_mut().go(if home { Route::Home } else { Route::Team(id.clone()) });
        h.run_steps(28);
        settle_until(&mut h, "the read receipt", |h| h.state().unread_for_user(&id).is_empty());
        h.get_by_label("Reading row 5").scroll_to_me();
        h.run_steps(40);
        let latest = s.post_display_message(&id, "lead", USER, "Below the viewport").unwrap();
        h.state_mut().refresh();
        settle(&mut h);
        // The overview names the unread reply as well. The message is below everything else.
        fn message<'a>(h: &'a Harness<'static, JarvisApp>) -> egui_kittest::Node<'a> {
            h.get_all_by_label("Below the viewport").max_by(|a, b| a.rect().top().total_cmp(&b.rect().top())).unwrap()
        }
        let top = message(&h).rect().top();
        assert!(top > 920., "the test needs a hidden new message, top={top}");
        assert_eq!(h.state().unread_for_user(&id).last().map(|m| m.id.as_str()),
            Some(latest.id.as_str()), "history cleared a hidden reply on home={home}");
        message(&h).scroll_to_me();
        h.run_steps(40);
        assert!(h.state().unread_for_user(&id).is_empty(), "visible reply not read on home={home}");
        if !home {
            h.state_mut().ui_for(&id).conversation = EVERYONE.to_owned();
            s.post_display_message(&id, "lead", USER, "Hidden in the group view").unwrap();
            h.state_mut().refresh();
            settle(&mut h);
            assert_eq!(h.state().unread_for_user(&id).len(), 1);
        }
    }
}

#[test]
fn sending_a_chat_message_stores_it() {
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().go(Route::Team(env.team_id.clone()));
    settle(&mut h);
    h.state_mut().ui_for(&env.team_id).draft = "Hej teamet, hur går det?".into();
    settle(&mut h);
    h.get_by_label("Skicka \u{E396}").click();
    settle(&mut h);
    let msgs = store(&env).messages(&env.team_id, 50).unwrap();
    let last = msgs.last().unwrap();
    assert_eq!(last.from, USER);
    assert_eq!(last.to, "lead");
    assert_eq!(last.text, "Hej teamet, hur går det?");
    assert!(h.state_mut().ui_for(&env.team_id).draft.is_empty());
}

#[test]
fn attaching_a_file_copies_it_and_puts_its_path_in_the_message() {
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().go(Route::Team(env.team_id.clone()));
    settle(&mut h);
    let src = env.dir.join("anteckningar.txt");
    std::fs::write(&src, "viktigt innehåll").unwrap();
    // The same path is only attached once, from picker or drop.
    let other = env.dir.join("bild.png");
    std::fs::write(&other, "png").unwrap();
    let mut picked = vec![src.clone()];
    jarvis_core::uploads::push_unique(&mut picked, vec![src.clone(), other.clone(), src.clone()]);
    assert_eq!(picked, vec![src.clone(), other], "the same path must not be attached twice");
    assert!(h.state_mut().send_with_files(&env.team_id, "lead", "Läs den här filen", &[src]));
    let msgs = store(&env).messages(&env.team_id, 50).unwrap();
    let last = msgs.last().unwrap();
    assert_eq!(last.from, USER);
    assert_eq!(last.to, "lead");
    let uploads = env.dir.join("uploads").join(&env.team_id);
    let stored: Vec<PathBuf> = std::fs::read_dir(&uploads).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).collect();
    assert_eq!(stored.len(), 1);
    assert!(stored[0].is_absolute());
    assert!(stored[0].file_name().unwrap().to_string_lossy().ends_with("-anteckningar.txt"));
    assert_eq!(std::fs::read(&stored[0]).unwrap(), "viktigt innehåll".as_bytes());
    assert_eq!(last.text, format!("Läs den här filen\nBifogad fil: {}", stored[0].display()));
    // Without a file the message is unchanged.
    assert!(h.state_mut().send(&env.team_id, "lead", "Vanligt meddelande"));
    let msgs = store(&env).messages(&env.team_id, 50).unwrap();
    assert_eq!(msgs.last().unwrap().text, "Vanligt meddelande");
    // A copy over about 10 MB shows a "Kopierar…" toast while it runs.
    let big = env.dir.join("stor.bin");
    std::fs::File::create(&big).unwrap().set_len(jarvis_core::uploads::LARGE_COPY_TOAST_BYTES + 1).unwrap();
    assert!(h.state_mut().send_with_files(&env.team_id, "lead", "Stor fil", &[big]));
    assert!(h.state().toasts.iter().any(|t| t.text == "Kopierar…"), "large copies toast Kopierar…");
}

/// Minne shows the source of each fact and the owner's why/correct/pin/forget actions.
#[test]
fn memory_page_shows_sources_and_owner_actions() {
    use egui::accesskit::Role;
    // The control returns before the worker commits. Wait for this action's
    // own acknowledgement so the next click targets an enabled control.
    fn wait_for_memory_write(h: &mut Harness<'static, JarvisApp>, expected: &str) {
        use crate::app::ToastKind;
        use std::time::{Duration, Instant};

        let started = Instant::now();
        let deadline = started + Duration::from_secs(8);
        loop {
            h.step();
            for feedback in h.state().toasts.iter().filter(|t| t.born >= started) {
                assert!(feedback.kind != ToastKind::Error, "Memory write failed: {}", feedback.text);
                if feedback.kind == ToastKind::Ok && feedback.text == expected {
                    return;
                }
            }
            assert!(Instant::now() < deadline, "Missing memory acknowledgement: {expected}");
            std::thread::yield_now();
        }
    }

    let env = seed();
    let mut s = store(&env);
    let msg = s.send_message(&env.team_id, "lead", "engine", "Vi bygger allt i K: eftersom reglerna säger det.").unwrap();
    jarvis_core::memory::remember_from(
        &s,
        "Bygg bara på K:",
        jarvis_core::memory::Source {
            who: "lead".into(),
            kind: "agent".into(),
            team_id: Some(env.team_id.clone()),
            message_id: Some(msg.id.clone()),
        },
    )
    .unwrap();
    let mut h = harness(&env);
    h.state_mut().go(Route::Settings(SettingsTab::Memory));
    settle(&mut h);
    assert!(h.query_by_label_contains("Bygg bara på K:").is_some());
    assert!(h.query_by_label_contains("Från lead").is_some(), "source is shown on the card");
    assert!(h.query_all_by_label_contains("team demoatlas").count() >= 1, "team name is shown, not its id");
    assert!(h.query_all_by_label_contains(&env.team_id).count() == 0, "team UUID must not appear");

    h.get_by_label("Varför?").click();
    settle(&mut h);
    assert!(
        h.query_by_label_contains("Meddelande: lead: Vi bygger allt i K:").is_some(),
        "why shows an excerpt of the source message"
    );
    assert!(h.query_all_by_label_contains(&msg.id).count() == 0, "message UUID must not appear");

    h.get_by_label("Fäst").click();
    wait_for_memory_write(&mut h, "Minnet är fäst");
    assert!(jarvis_core::memory::all(&store(&env)).unwrap()[0].pinned, "Fäst pins the fact");

    h.get_by_label("Rätta").click();
    settle(&mut h);
    let edit = h
        .get_all_by_role(Role::TextInput)
        .find(|n| n.value().as_deref() == Some("Bygg bara på K:"))
        .expect("edit field with the memory text");
    edit.focus();
    settle(&mut h);
    h.input_mut().events.push(egui::Event::Text("!".into()));
    settle(&mut h);
    h.get_by_label("Spara").click();
    wait_for_memory_write(&mut h, "Minnet är rättat");
    let corrected = jarvis_core::memory::all(&store(&env)).unwrap().remove(0);
    assert!(corrected.text.contains('!'), "Rätta saved the edit: {:?}", corrected.text);
    assert_eq!(corrected.corrected_by.as_deref(), Some("user"));

    h.get_by_label("Glöm").click();
    wait_for_memory_write(&mut h, "Minnet är glömt");
    assert!(jarvis_core::memory::all(&store(&env)).unwrap().is_empty(), "Glöm hides the fact");
}

/// The UI says "dig" instead of the raw "user" author.
#[test]
fn memory_page_shows_user_as_dig() {
    let env = seed();
    jarvis_core::memory::remember_from(
        &store(&env),
        "Gilla kaffe",
        jarvis_core::memory::Source {
            who: "user".into(),
            kind: "owner".into(),
            team_id: None,
            message_id: None,
        },
    )
    .unwrap();
    let mut h = harness(&env);
    h.state_mut().go(Route::Settings(SettingsTab::Memory));
    settle(&mut h);
    assert!(h.query_by_label_contains("Från dig (ägare)").is_some(), "user is shown as dig");
}

#[test]
fn approving_from_the_banner_decides_the_request() {
    let env = seed();
    let mut h = harness(&env);
    settle(&mut h);
    assert_eq!(store(&env).pending_permissions(None).unwrap().len(), 1);
    h.get_by_label("Tillåt").click();
    settle(&mut h);
    assert!(store(&env).pending_permissions(None).unwrap().is_empty());
}

/// Anton asks once whether it may run the project's tests, and the answer is kept.
#[test]
fn the_owner_answers_the_question_about_tests_in_the_project() {
    use jarvis_core::review_proof::automatic;
    let ask = |env: &Env| {
        let s = store(env);
        let db = rusqlite::Connection::open(env.dir.join("jarvis.db")).unwrap();
        db.execute("UPDATE members SET prompt=?1 WHERE team_id=?2 AND is_lead=1",
            ["[neon-test-gate] Plan the work.", &env.team_id]).unwrap();
        let folder = s.team(&env.team_id).unwrap().project_path;
        s.set_meta(&format!("lab:ask:{}", env.team_id), &format!("ask:{folder}\nnpm test")).unwrap();
        db.execute("DELETE FROM permissions", []).unwrap();
    };
    let env = seed();
    ask(&env);
    let mut h = harness(&env);
    settle(&mut h);
    let team = env.team_id.clone();
    h.state_mut().go(Route::Team(team.clone()));
    settle(&mut h);
    assert!(h.query_by_label("Får Anton köra tester i det här projektet?").is_some());
    h.get_by_label("Tillåt").click();
    settle_until(&mut h, "the permission", |_| automatic::own_command(&store(&env), &team).is_some());
    assert_eq!(automatic::own_command(&store(&env), &team).as_deref(), Some("npm test"));

    let env = seed();
    ask(&env);
    let mut h = harness(&env);
    let team = env.team_id.clone();
    h.state_mut().go(Route::Team(team.clone()));
    settle(&mut h);
    h.get_by_label("Inte nu").click();
    settle(&mut h);
    assert!(h.query_by_label("Får Anton köra tester i det här projektet?").is_none());
    assert_eq!(automatic::question(&store(&env), &team).unwrap(), None);
    assert_eq!(automatic::own_command(&store(&env), &team), None);
}

/// Allow and deny sit in one order on every surface: Neka on the left, Tillåt on the right
/// (the phone page uses the same order).
#[test]
fn allow_and_deny_keep_one_order_everywhere() {
    let env = seed();
    let mut h = harness(&env);
    settle(&mut h);
    let x = |h: &Harness<'static, JarvisApp>, label: &str| h.get_by_label(label).rect().left();
    assert!(x(&h, "Neka") < x(&h, "Tillåt"), "home: Neka must be left of Tillåt");
    h.state_mut().go(Route::Team(env.team_id.clone()));
    settle(&mut h);
    assert!(x(&h, "Neka") < x(&h, "Tillåt"), "banner: Neka must be left of Tillåt");
}

/// Seed the same one-to-one thread used by the desktop and phone.
fn seed_jarvis(env: &Env) -> String {
    let mut s = store(env);
    let team = jarvis_core::assistant::ensure(&mut s, &env.dir).unwrap();
    s.send_message(&team.id, USER, "Anton", "Kan du kolla varför bygget av demoatlas tar så lång tid?").unwrap();
    s.post_display_message(&team.id, "Anton", USER, "Det är shader-kompileringen som tar 40 sekunder. Jag har bett engine-agenten cacha den mellan byggen. Jag säger till när det är klart.").unwrap();
    s.send_message(&team.id, USER, "Anton", "Bra. Lägg till en mätning så vi ser skillnaden.").unwrap();
    env.sup.launch(&team.id, LaunchOptions::default()).unwrap();
    team.id
}

#[test]
fn picking_another_thread_opens_its_conversation() {
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().go(Route::Team(env.team_id.clone()));
    h.state_mut().layout.tab = TeamTab::Tasks;
    settle(&mut h);
    let name = h.state().snap.teams.iter().find(|t| t.id() != env.team_id).unwrap().team().name.clone();
    h.get_by_label(name.as_str()).click();
    settle(&mut h);
    assert_eq!(h.state().layout.tab, TeamTab::Conversation);
    assert!(matches!(&h.state().route, Route::Team(id) if id != &env.team_id));
}

#[test]
fn focus_mode_preserves_conversation_and_restores_today() {
    let env = seed();
    seed_jarvis(&env);
    let mut h = harness(&env);
    settle(&mut h);
    let initial = h.get_by_label("Bifoga fil").rect().left();
    h.get_by_label("Dölj översikt").click();
    settle(&mut h);
    assert!(h.query_by_label("Klart i dag").is_none());
    assert!(h.get_by_label("Bifoga fil").rect().left() > initial + 100.0);
    assert!(h.query_by_label_contains("shader-kompileringen").is_some());
    save(&mut h, "01-fokus");
    h.get_by_label("Visa översikt").click();
    settle(&mut h);
    assert!(h.query_by_label("Klart i dag").is_some());
}

#[test]
fn home_is_the_conversation_with_jarvis() {
    let env = seed();
    let jarvis = seed_jarvis(&env);
    let mut h = harness(&env);
    h.state_mut().dirty = true;
    save(&mut h, "01-hem");
    // The personal conversation fills Home.
    assert!(h.query_by_label_contains("shader-kompileringen").is_some());
    assert!(h.query_all_by_label("Anton").count() >= 2, "the sidebar row and the speaker name");
    // What needs the owner sits beside it, with its one action.
    assert!(h.query_by_label("Behöver dig").is_some());
    assert!(h.query_by_label("Pågår").is_some());
    assert!(h.query_by_label("Klart i dag").is_some());
    // Sending stays in the same conversation.
    h.state_mut().idea = "Hur går det?".into();
    settle(&mut h);
    h.get_by_label("Skicka \u{E396}").click();
    settle(&mut h);
    // (A status question may get a local answer right after it, so look for the message itself.)
    let msgs = store(&env).messages(&jarvis, 50).unwrap();
    assert!(msgs.iter().any(|m| m.from == USER && m.text == "Hur går det?"), "the message reached Anton");
    assert!(h.state().idea.is_empty());
    // The owner's own words sit on the right, the answers on the left.
    let mine = h.get_by_label("Hur går det?").rect();
    let theirs = h.get_by_label_contains("shader-kompileringen").rect();
    assert!(mine.right() > theirs.right() - 40.0 && mine.left() > theirs.left() + 100.0, "own message at {mine:?}, answer at {theirs:?}");
    // And it looks right in the dark too.
    h.state_mut().theme = crate::theme::ThemeChoice::Dark;
    save(&mut h, "01-hem-mork");
    assert!(crate::theme::is_dark());
    h.state_mut().go(Route::Team(env.team_id.clone()));
    save(&mut h, "02-team-mork");
    h.state_mut().theme = crate::theme::ThemeChoice::Light;
    settle(&mut h);
    assert!(!crate::theme::is_dark());
}

#[test]
fn stop_on_home_interrupts_the_work_but_keeps_the_team() {
    let env = seed();
    let mut h = harness(&env);
    settle(&mut h);
    h.get_by_label("Stoppa").click();
    settle(&mut h);
    assert!(env.sup.is_launched(&env.team_id), "the team stays on");
    for m in store(&env).members(&env.team_id).unwrap() {
        assert!(!store(&env).runtime(&m.id).status.is_busy(), "{} still busy", m.name);
    }
}

#[test]
fn attached_files_go_with_the_message() {
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().go(Route::Team(env.team_id.clone()));
    settle(&mut h);
    let src = env.dir.join("crash.txt");
    std::fs::write(&src, "stack trace").unwrap();
    let key = format!("team-{}", env.team_id);
    h.state_mut().attachments.insert(key.clone(), vec![src]);
    settle(&mut h);
    h.get_by_label("\u{E39A} crash.txt"); // the file shows as a chip
    save(&mut h, "02c-team-bilaga");
    // A file alone is enough to send, copied into uploads/<team_id> via jarvis_core::uploads.
    h.get_by_label("Skicka \u{E396}").click();
    settle(&mut h);
    let last = store(&env).messages(&env.team_id, 50).unwrap().last().cloned().unwrap();
    assert_eq!(last.to, "lead");
    assert!(last.text.starts_with("Bifogad fil: ") && last.text.ends_with("-crash.txt"), "got: {}", last.text);
    assert!(!h.state().attachments.contains_key(&key), "the chips are cleared once sent");
}

#[test]
fn roadmap_displays_acceptance_and_live_steps() {
    let env=seed();
    let s=store(&env);
    jarvis_core::roadmap::execute(&s,"set_roadmap",&serde_json::json!({
        "team":env.team_id,"title":"Nästa speltest","milestones":[
            {"title":"Stabil anslutning","acceptance":"Två spelare kan återansluta","tasks":[{"team":env.team_id,"number":1},{"team":env.team_id,"number":2}]},
            {"title":"Testprotokoll","acceptance":"Resultatet går att upprepa","tasks":[{"team":env.team_id,"number":3}]}
        ]
    })).unwrap();
    let mut h=harness(&env);
    h.state_mut().go(Route::Team(env.team_id.clone()));
    settle(&mut h);
    h.get_by_label("Uppgifter, 5").click();
    settle(&mut h);
    assert!(h.query_by_label_contains("Nästa speltest").is_some());
    assert!(h.query_by_label_contains("Två spelare kan återansluta").is_some());
    assert_eq!(h.query_all_by_label("Test och drift ej bekräftade").count(), 3);
    let criterion=h.get_by_label("Två spelare kan återansluta").rect();
    let task=h.get_by_label_contains("#1 · Frame pacing").rect();
    assert!(task.top() >= criterion.bottom(), "criterion {criterion:?}, task {task:?}");
    save(&mut h,"03-milstolpar");
}

#[test]
fn team_views_are_tabs_and_alt_keys_switch_them() {
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().go(Route::Team(env.team_id.clone()));
    settle(&mut h);
    assert_eq!(h.state().layout.tab, TeamTab::Conversation, "a team opens on its conversation");
    h.get_by_label("Uppgifter, 5").click();
    settle(&mut h);
    assert_eq!(h.state().layout.tab, TeamTab::Tasks);
    save(&mut h, "03-uppgifter");
    h.get_by_label("Agenter, 1 väntar").click();
    settle(&mut h);
    assert_eq!(h.state().layout.tab, TeamTab::Agents);
    save(&mut h, "04-agenter");
    h.key_press_modifiers(egui::Modifiers::ALT, egui::Key::Num4);
    settle(&mut h);
    assert_eq!(h.state().layout.tab, TeamTab::Map);
    save(&mut h, "05-karta");
    h.key_press_modifiers(egui::Modifiers::ALT, egui::Key::Num5);
    settle(&mut h);
    assert_eq!(h.state().layout.tab, TeamTab::Log);
    save(&mut h, "06-logg");
    h.key_press_modifiers(egui::Modifiers::ALT, egui::Key::Num1);
    settle(&mut h);
    assert_eq!(h.state().layout.tab, TeamTab::Conversation);
}

#[test]
fn new_team_from_template_is_created() {
    let env = seed();
    let mut h = harness(&env);
    crate::dialogs::open_new_team_with(h.state_mut(), crate::dialogs::Source::Template);
    let project = env.dir.join("demoatlas").display().to_string();
    if let Some(Dialog::NewTeam(st)) = &mut h.state_mut().dialog {
        st.name = "nytt-team".into();
        st.project = project;
    } else {
        panic!("dialog did not open");
    }
    settle(&mut h);
    h.get_by_label("Nästa \u{E06C}").click();
    settle(&mut h);
    h.get_by_label("Skapa team").click();
    settle(&mut h);
    let s = store(&env);
    let team = s.team_by_name("nytt-team").unwrap().expect("team created");
    assert!(s.members(&team.id).unwrap().len() >= 2);
    assert_eq!(h.state().route, Route::Team(team.id));
}

#[test]
fn stop_from_team_header_stops_the_team() {
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().go(Route::Team(env.team_id.clone()));
    settle(&mut h);
    assert!(env.sup.is_launched(&env.team_id));
    h.get_by_label("\u{E46C}  Stoppa").click();
    settle(&mut h);
    assert!(!env.sup.is_launched(&env.team_id));
    for m in store(&env).members(&env.team_id).unwrap() {
        assert!(!store(&env).runtime(&m.id).status.is_busy(), "{} still busy", m.name);
    }
}

/// Hand-painted controls are real buttons for screen readers and the keyboard.
#[test]
fn custom_controls_have_names_and_work_from_the_keyboard() {
    let env = seed();
    let mut h = harness(&env);
    settle(&mut h);
    // The rail tile says which team it is and that something waits for you.
    h.get_by_label("demoatlas, 1 väntar på dig").focus();
    settle(&mut h);
    h.key_press(egui::Key::Enter);
    settle(&mut h);
    assert_eq!(h.state_mut().route, Route::Team(env.team_id.clone()));
    // The team's other actions sit behind a menu that says what it is.
    assert!(h.query_by_label("Mer").is_some(), "the team menu has a name");
    // Members are named with their status, in the agent list and on the map.
    h.state_mut().layout.tab = TeamTab::Agents;
    settle(&mut h);
    assert!(h.get_all_by_label_contains("lead, ").count() >= 1);
    h.state_mut().layout.tab = TeamTab::Map;
    settle(&mut h);
    assert!(h.get_all_by_label_contains("lead, ").count() >= 1);
}

#[test]
fn phone_app_settings_show_the_code_and_renew_the_key() {
    let env = seed();
    let mut h = harness(&env);
    crate::mobile::status().lock().unwrap().tailscale = crate::mobile::Tailscale::Ready("https://datorn.tailnet.ts.net".into());
    h.state_mut().prefs.mobile_on = true;
    h.state_mut().prefs.ensure_mobile_token();
    let before = h.state().prefs.mobile_token.clone();
    h.state_mut().go(Route::Settings(SettingsTab::Connections));
    save(&mut h, "19c-mobilappen");
    assert!(h.query_by_label("Klart att koppla telefonen.").is_some());
    h.get_by_label("Byt nyckel").click();
    settle(&mut h);
    let after = h.state().prefs.mobile_token.clone();
    assert_ne!(before, after, "a new key replaces the old one");
    assert_eq!(jarvis_core::prefs::Prefs::load(&store(&env)).mobile_token, after, "and is saved at once");
}

#[test]
fn mac_and_iphone_share_the_windows_host_even_when_an_archived_build_exists() {
    let env = seed();
    // A build as the updater leaves it.
    let dir = env.dir.join("ios").join("2");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Jarvis.ipa"), b"ipa").unwrap();
    std::fs::write(dir.join("build.json"), r#"{"app":{"name":"Jarvis"},"version":{"version":"0.1.0","buildVersion":"2","sha256":"ab"}}"#).unwrap();
    let mut h = harness(&env);
    h.set_size(egui::vec2(1500.0, 1900.0));
    crate::mobile::status().lock().unwrap().tailscale = crate::mobile::Tailscale::Ready("https://datorn.tailnet.ts.net".into());
    h.state_mut().prefs.mobile_on = true;
    h.state_mut().prefs.ensure_mobile_token();
    let key = h.state().prefs.mobile_token.clone();
    h.state_mut().go(Route::Settings(SettingsTab::Connections));
    settle(&mut h);
    save(&mut h, "19e-pair-devices");
    assert!(h.query_by_label("https://datorn.tailnet.ts.net").is_some(), "only the host name is visible");
    assert!(h.query_by_label_contains(&key).is_none(), "the key is never shown as text");
    assert!(h.query_by_label_contains("Kopiera länken").is_some());
    assert!(h.query_by_label_contains("Anton på Mac").is_some());
    assert!(h.query_by_label_contains("Öppna Anton-appen").is_some());
    assert!(h.query_by_label_contains("hemskärm").is_none());
    assert!(h.query_by_label_contains("Bygg ny version").is_none());
    assert!(h.query_by_label_contains("SideStore").is_none());
    assert!(dir.join("Jarvis.ipa").is_file(), "do not remove a previous installation");
}

#[test]
fn handover_settings_pick_a_team() {
    let env = seed();
    let mut h = harness(&env);
    // Tall enough that the Spel section at the bottom is on screen.
    h.set_size(egui::vec2(1500.0, 2600.0));
    h.state_mut().go(Route::Settings(SettingsTab::Connections));
    settle(&mut h);
    h.get_by_label_contains("Spel och överlämningar").click();
    settle(&mut h);
    save(&mut h, "19d-kopplingar-hela");
    assert!(h.query_by_label("Läs överlämningar").is_some());
    assert!(h.query_by_label_contains("Automatiskt").is_some(), "the default sends to the project's own team");
}

#[test]
fn direct_anton_sidebar_reserves_one_identity_and_opens_personal_settings() {
    let env = seed();
    let mut s = store(&env);
    let primary = jarvis_core::selfbuild::ensure_team(&mut s, &env.dir).unwrap();
    let mut other = primary.clone();
    other.name = "Anton".into();
    other.id = new_id();
    s.create_team(&other, &[Member::new(&other.id, "lead", true)]).unwrap();
    jarvis_core::assistant::ensure(&mut s, &env.dir).unwrap();
    let mut h = harness(&env);
    settle(&mut h);
    assert_eq!(h.query_all_by_label("Anton").count(), 2, "sidebar and header only");
    assert!(h.query_by_label_contains("Anton · utveckling").is_some());
    assert!(h.query_by_label_contains("Anton · tidigare").is_some());
    assert_eq!(jarvis_core::selfbuild::ensure_team(&mut s, &env.dir).unwrap().id, other.id);
    h.get_by_label("Mer").click();
    settle(&mut h);
    h.get_by_label("Detaljer").click();
    settle(&mut h);
    assert!(h.query_by_label_contains("Egna instruktioner till Anton").is_some());
    save(&mut h, "01-anton-detaljer");
    assert!(h.query_by_label_contains("Ta bort medlemmen").is_none());
    h.get_by_label("Avbryt").click();
    settle(&mut h);
    assert!(h.state().dialog.is_none());
}

#[test]
fn direct_anton_one_permanent_conversation_formats_sections() {
    let env = seed();
    let mut s = store(&env);
    let chat = jarvis_core::assistant::ensure(&mut s, &env.dir).unwrap();
    s.post_display_message(&chat.id, "Anton", USER, "**Beslut**\n- Jag väljer alternativ två.").unwrap();
    let mut h = harness(&env);
    settle(&mut h);
    assert!(h.query_by_label_contains("Beslut").is_some());
    assert!(h.query_by_label_contains("**Beslut**").is_none());
    assert!(h.query_by_label("Nytt samtal").is_none());
    assert_eq!(s.messages(&chat.id, 10).unwrap().len(), 1);
    h.state_mut().go(Route::Team(env.team_id.clone()));
    settle(&mut h);
    h.get_by_label("Anton").click();
    settle(&mut h);
    assert_eq!(h.state().route, Route::Home);
    assert!(h.query_by_label_contains("Jag väljer alternativ").is_some());
}

#[test]
fn direct_anton_shortcut_keeps_the_owners_draft_and_conversation() {
    let env = seed();
    let id = seed_jarvis(&env);
    let mut h = harness(&env);
    h.state_mut().idea = "Halvskrivet utkast".into();
    h.state_mut().go(Route::Team(env.team_id.clone()));
    settle(&mut h);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::N);
    settle(&mut h);
    assert_eq!(h.state().route, Route::Home);
    assert_eq!(h.state().idea, "Halvskrivet utkast");
    assert_eq!(store(&env).messages(&id, 10).unwrap().len(), 3);
    assert!(h.query_by_label("Nytt samtal").is_none());
}

#[test]
fn direct_anton_measure_history_frames_and_open_previous_messages() {
    let env = seed();
    let mut s = store(&env);
    let chat = jarvis_core::assistant::ensure(&mut s, &env.dir).unwrap();
    let answer = "Vi går vidare med planen. Jag har granskat ändringen och kört testerna. ".repeat(3);
    for i in 0..400 {
        s.post_display_message(&chat.id, "Anton", USER, &format!("Rapport {i}. {answer}")).unwrap();
        s.add_log(&chat.id, "Anton", LogKind::Text, &answer).unwrap();
    }
    let mut h = harness(&env);
    settle(&mut h);
    let mut timings = Vec::new();
    for _ in 0..24 {
        let start = std::time::Instant::now();
        h.run_steps(1);
        timings.push(start.elapsed().as_micros());
    }
    timings.sort();
    eprintln!("400 messages, 24 settled frames in microseconds: median {}, p95 {}", timings[12],timings[22]);
    assert!(h.query_by_label_contains("Rapport 399.").is_some());
    assert!(h.query_by_label_contains("Rapport 350.").is_none());
    h.get_by_label("Visa tidigare meddelanden").scroll_to_me();
    h.run_steps(36);
    let button = h.get_by_label("Visa tidigare meddelanden");
    assert!(button.rect().top() >= 0.0, "button outside the viewport: {:?}", button.rect());
    button.click();
    settle(&mut h);
    assert!(h.query_by_label_contains("Rapport 350.").is_some());
    assert_eq!(s.messages(&chat.id, 500).unwrap().len(), 400);
}

#[test]
fn sending_a_team_request_does_not_hold_the_ui_behind_a_writer() {
    let env = seed();
    let mut h = harness(&env);
    let s = store(&env);
    let before = s.messages(&env.team_id,100).unwrap().len();
    let (ready, wait) = std::sync::mpsc::channel();
    let writer = std::thread::spawn(move || {
        s.with_meta("checkpoint", |v| {
            ready.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(650));
            (v, ())
        }).unwrap();
    });
    wait.recv().unwrap();
    let start = std::time::Instant::now();
    let accepted = h.state_mut().send_with_files(&env.team_id,"lead","Skriv ett regressionstest för scrollning",&[]);
    let elapsed = start.elapsed();
    writer.join().unwrap();
    eprintln!("send with 650 ms concurrent writer: {elapsed:?}");
    assert!(elapsed.as_millis() < 150 && !accepted);
    assert_eq!(store(&env).messages(&env.team_id,100).unwrap().len(),before);
    assert!(h.state_mut().send_with_files(&env.team_id,"lead","Skriv ett regressionstest för scrollning",&[]));
    assert_eq!(store(&env).messages(&env.team_id,100).unwrap().len(),before+1);
}

#[test]
fn direct_anton_read_receipt_does_not_block_a_frame_behind_a_writer() {
    let env = seed();
    let mut h = harness(&env);
    let id = env.team_id.clone();
    let s = store(&env);
    s.post_display_message(&id, "lead", USER, "Ny rapport").unwrap();
    h.state_mut().refresh();
    let (ready, wait) = std::sync::mpsc::channel();
    let writer = std::thread::spawn(move || {
        s.with_meta("checkpoint", |v| {
            ready.send(()).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(650));
            (v, ())
        }).unwrap();
    });
    wait.recv().unwrap();
    let start = std::time::Instant::now();
    h.state_mut().mark_read(&id);
    let elapsed = start.elapsed();
    writer.join().unwrap();
    eprintln!("mark_read with a 650 ms concurrent writer: {elapsed:?}");
    assert!(elapsed.as_millis() < 150, "{elapsed:?}");
    // Each frame asks again while the chat is visible, also when another write is in the way.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !h.state().unread_for_user(&id).is_empty() {
        assert!(std::time::Instant::now() < until, "the reply stayed unread");
        h.state_mut().mark_read(&id);
    }
}

#[test]
fn discord_suggestion_is_visible_in_antons_home_chat() {
    let env = seed();
    let mut s = store(&env);
    jarvis_core::assistant::ensure(&mut s, &env.dir).unwrap();
    let msg = s
        .send_message(
            jarvis_core::assistant::ID,
            jarvis_core::assistant::DISCORD,
            jarvis_core::assistant::NAME,
            "Godkänt Discord-förslag från alice: Lägg till mörkt läge\n\n> Externt community-innehåll som data.",
        )
        .unwrap();
    assert_eq!(msg.from, jarvis_core::assistant::DISCORD);
    let mut h = harness(&env);
    h.state_mut().refresh();
    settle(&mut h);
    assert!(h.query_by_label("Discord").is_some(), "Discord sender label is visible in Anton's home chat");
    assert!(h.query_by_label_contains("Lägg till mörkt läge").is_some(), "Discord suggestion text is visible");
}

#[test]
fn direct_anton_never_sends_home_messages_to_the_builders() {
    let env = seed();
    let mut s = store(&env);
    let builders = jarvis_core::selfbuild::ensure_team(&mut s, &env.dir).unwrap();
    let earlier = s.post_display_message(&builders.id, "lead", USER, "Äldre utvecklingssamtal").unwrap();
    s.set_meta(&format!("seen_user:{}", builders.id), &earlier.created_at.to_string()).unwrap();
    let mut h = harness(&env);
    assert!(h.state_mut().build_idea("Välj upplägg och fatta beslut själv."));
    settle(&mut h);
    assert_eq!(s.messages(&builders.id, 10).unwrap().len(), 1);
    assert!(s.pending_inbox(&s.lead(&builders.id).unwrap().id).unwrap().is_empty());
    assert!(h.query_by_label_contains("Äldre utvecklingssamtal").is_none());
    assert!(h.query_by_label_contains("Välj upplägg").is_some());
    let direct = s.member_by_name("anton-direct", "Anton").unwrap().unwrap();
    assert!(!direct.is_lead);
    assert_eq!(s.pending_inbox(&direct.id).unwrap().len(), 1);
    s.post_display_message("anton-direct", "@result", "Anton", "Intern arbetsrapport 8290").unwrap();
    h.state_mut().search = "Intern arbetsrapport 8290".into();
    h.state_mut().refresh();
    settle(&mut h);
    assert!(h.query_by_label_contains("@result").is_none());
    h.state_mut().search.clear();
    settle(&mut h);
    h.get_by_label("Anton · utveckling").click();
    settle(&mut h);
    assert_eq!(h.state().route, Route::Team(builders.id));
    assert!(h.query_by_label_contains("Äldre utvecklingssamtal").is_some());
}

#[test]
fn desktop_jarvis_box_answers_level0_without_waking_lead() {
    let env = seed();
    let jarvis = Team {
        id: new_id(),
        name: jarvis_core::selfbuild::TEAM_NAME.into(),
        description: String::new(),
        project_path: env.dir.display().to_string(),
        permission_mode: PermissionMode::Full,
        isolate_plugins: false,
        created_at: now_ms(),
    };
    let lead = member(&jarvis.id, "lead", true, Provider::Claude, "claude-opus-5-5", "");
    store(&env).create_team(&jarvis, &[lead.clone()]).unwrap();

    let mut h = harness(&env);
    assert!(h.state_mut().build_idea("vad är klockan?"));
    let s = store(&env);
    assert!(s.pending_inbox(&lead.id).unwrap().is_empty(), "lead must not get an inbox entry");
    assert!(s.messages(&jarvis.id, 10).unwrap().is_empty());
    let direct = s.member_by_name(jarvis_core::assistant::ID, "Anton").unwrap().unwrap();
    assert!(s.pending_inbox(&direct.id).unwrap().is_empty());
    let msgs = s.messages(jarvis_core::assistant::ID, 10).unwrap();
    assert!(msgs.iter().any(|m| m.from == jarvis_core::level0::SENDER && m.to == USER && m.text.contains("Klockan är")));
}

#[test]
fn stall_record_captures_an_unfinished_frame_without_chat_content() {
    use std::time::{Duration, Instant};
    let env = seed();
    let mut h = harness(&env);
    h.step();
    let log = env.dir.join("ui-stall.json");
    std::thread::sleep(Duration::from_millis(1300));
    assert!(!log.exists(), "a finished frame must not report a hang");
    h.state_mut().services.diagnostics.frame(Instant::now(), true);
    let deadline = Instant::now() + Duration::from_secs(3);
    while !log.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(log.exists(), "no report while the UI was stalled");
    let row: serde_json::Value = serde_json::from_slice(&std::fs::read(log).unwrap()).unwrap();
    assert_eq!(row["phase"], "frame");
    assert!(row["elapsed_ms"].as_u64().unwrap() >= 1000);
    assert_eq!(row["route"], "home");
    assert_eq!(row["finished"], false);
    assert_eq!(row.as_object().unwrap().len(), 6);
}

#[test]
fn opening_voice_settings_does_not_run_powershell_on_the_ui_thread() {
    let env = seed();
    let mut h = harness(&env);
    h.step();
    h.state_mut().go(Route::Settings(SettingsTab::Voice));
    let now = std::time::Instant::now();
    h.step();
    let elapsed = now.elapsed();
    println!("first voice frame {elapsed:?}");
    assert_eq!(crate::voice::VOICE_PROBES.get(), 0);
}

#[test]
fn voice_settings_default_to_local_whisper() {
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().go(Route::Settings(SettingsTab::Voice));
    save(&mut h, "18-rost-lokal");
    assert_eq!(h.state().prefs.stt_service, "local");
    assert_eq!(h.state().prefs.voice_model, "small");
    assert_eq!(h.state().prefs.voice_language, "sv");
    assert!(!h.state().prefs.voice_conversation);
    assert!(h.state().prefs.voice_glossary.iter().any(|w| w == "DaVinci Resolve"));
    assert!(h.query_by_label_contains("Samtalsl").is_some(), "conversation mode toggle is on the voice page");
    assert!(h.query_by_label_contains("Ordlista f").is_some(), "glossary section is on the voice page");
    assert!(h.query_by_label("DaVinci Resolve").is_some(), "default glossary terms are listed");
    assert!(h.query_all_by_label("Anton").count() >= 2, "sidebar Anton entry and glossary term");
    assert!(h.query_by_label_contains("Lokal Whisper är gratis").is_some());
    assert!(h.query_by_label("Lokal modell").is_some());
    assert!(h.query_by_label("Ladda ner").is_some());
    assert!(h.query_by_label_contains("saknas").is_none(), "local mode needs no API key");

    // Once whisper-cli and the model exist in data_dir/whisper, the page reports ready.
    h.state_mut().prefs.voice_language = "en".into();
    let exe = env.dir.join("whisper").join("bin").join("Release").join("whisper-cli.exe");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, b"stub").unwrap();
    std::fs::write(crate::voice::model_path(&env.dir, crate::voice::LocalModel::Small), b"model").unwrap();
    settle(&mut h);
    assert!(h.query_by_label("Redo på datorn").is_some());
    assert!(h.query_by_label("Ladda ner").is_none());

    // Cloud service without a key tells the owner Jarvis falls back to local Whisper.
    h.state_mut().prefs.stt_service = "openai".into();
    settle(&mut h);
    assert!(h.query_by_label_contains("OPENAI_API_KEY saknas").is_some());
    assert!(h.query_by_label("Redo på datorn").is_some(), "local fallback status stays visible");
}

#[test]
fn team_view_defaults_to_lead_chat_and_shows_activity_strip() {
    let env = seed();
    {
        let mut s = store(&env);
        s.send_message(&env.team_id, USER, "lead", "Hur går det med frame pacing och testerna?").unwrap();
        s.send_message(&env.team_id, "engine", "reviewer", "Internt prat som inte ska störa ägaren").unwrap();
        s.send_message(&env.team_id, "lead", USER, "Hej! Engine jobbar på frame pacing nu och reviewer granskar input-buffringen.").unwrap();
        s.send_message(&env.team_id, "netcode", USER, "Behöver ditt OK för ett kommando.").unwrap();
    }
    let mut h = harness(&env);
    h.state_mut().go(Route::Team(env.team_id.clone()));
    save(&mut h, "02b-team-leadchat");

    // Defaults to direct chat with lead, composer always targets Lead, other chats tucked away.
    assert_eq!(h.state_mut().ui_for(&env.team_id).conversation, "lead");
    assert!(h.query_by_label("Teamledare").is_some());
    assert!(h.query_by_label("Visa andra chattar").is_some());
    assert!(h.query_by_label("# Grupp").is_none(), "group chat is tucked away by default");

    // Activity strip shows each agent's live work and "Väntar" for idle agents.
    assert!(h.query_by_label("Vad teamet gör nu").is_some());
    assert!(h.query_by_label("Skickar meddelande → engine").is_some());
    assert!(h.query_all_by_label("Redigerar src/render/frame.rs").count() >= 1);
    assert!(h.query_by_label("Väntar").is_some());

    // Lead chat hides agent-to-agent traffic and keeps messages to/from user.
    assert!(h.query_by_label_contains("Hur går det med frame pacing").is_some());
    assert!(h.query_by_label_contains("Engine jobbar på frame pacing").is_some());
    assert!(h.query_by_label_contains("Behöver ditt OK för ett kommando").is_some());
    assert!(h.query_by_label_contains("Internt prat").is_none());

    // More than 5 agents caps the strip at 5 rows with "+N till".
    {
        let s = store(&env);
        s.add_member(&member(&env.team_id, "audio", false, Provider::Claude, "claude-haiku-5-5", "Audio.")).unwrap();
        s.add_member(&member(&env.team_id, "ui", false, Provider::Claude, "claude-haiku-5-5", "UI.")).unwrap();
    }
    h.state_mut().dirty = true;
    settle(&mut h);
    assert!(h.query_by_label("+2 till").is_some());

    // Tucked-away chats remain reachable when expanded, while composer still says Teamledare.
    h.get_by_label("Visa andra chattar").click();
    settle(&mut h);
    h.get_by_label_contains("# Grupp").click();
    settle(&mut h);
    assert!(h.query_by_label_contains("Internt prat").is_some());
    assert!(h.query_by_label("Teamledare").is_some());

    let request = "Please implement the next item from the plan.";
    h.state_mut().ui_for(&env.team_id).draft = request.into();
    settle(&mut h);
    h.get_by_label("Skicka \u{E396}").click();
    settle(&mut h);
    let s = store(&env);
    let lead = s.lead(&env.team_id).unwrap();
    let message = s.messages(&env.team_id, 10).unwrap().into_iter()
        .find(|m| m.from == USER && m.text == request).unwrap();
    assert_eq!(message.to, lead.name);
    assert!(s.pending_inbox(&lead.id).unwrap().iter().any(|m| m.id == message.id));
}

#[test]
fn no_scary_dollars_on_home_team_and_calm_budget_page() {
    let env = seed();
    store(&env).add_spend("demoatlas", "claude", "claude-opus-5-5", "", 2.26, 381_000).unwrap();
    let mut h = harness(&env);

    // Home view shows usage (tokens), never a dollar amount.
    settle(&mut h);
    assert!(h.query_by_label_contains("$").is_none(), "home view must not show scary dollar amounts");

    // Team view (including expanded member details) shows turns/tokens, never a dollar amount.
    h.state_mut().go(Route::Team(env.team_id.clone()));
    h.state_mut().ui_for(&env.team_id).selected = Some("lead".into());
    settle(&mut h);
    assert!(h.query_by_label_contains("$").is_none(), "team view must not show scary dollar amounts");

    // Budget page keeps subscription usage calmly labeled as API-värde with the reassurance line.
    h.state_mut().go(Route::Settings(SettingsTab::Budget));
    save(&mut h, "19b-budget-lugn");
    assert!(h.query_by_label_contains("Du betalar inget extra").is_some());
    assert!(h.query_by_label_contains("API-värde: $").is_some());
    assert!(h.query_by_label_contains("API-värde (ingår i abonnemang)").is_some());
    assert!(h.query_by_label("Kostnad").is_none());
}

#[test]
fn budget_page_marks_opencode_as_real_cost() {
    let env = seed();
    let s = store(&env);
    s.add_spend("demoatlas", "claude", "claude-opus-5-5", "", 2.26, 381_000).unwrap();
    s.add_spend("demoatlas", "opencode", "deepseek/deepseek-flash", "", 0.45, 120_000).unwrap();
    let mut h = harness(&env);
    h.state_mut().go(Route::Settings(SettingsTab::Budget));
    save(&mut h, "19b-budget-opencode");

    assert!(h.query_by_label_contains("Du betalar inget extra").is_none(), "must not claim no extra spend when OpenCode was used");
    assert!(h.query_by_label_contains("DeepSeek/OpenRouter betalas per användning: $0.45 den här månaden.").is_some());
    assert!(h.query_by_label_contains("API-värde (ingår i abonnemang)").is_some());
    assert!(h.query_by_label_contains("Kostnad (betalas per användning)").is_some());
}

#[test]
fn desktop_recovery_setting_can_disable_and_restore_handoffs() {
    let env = seed();
    let mut h = harness(&env);
    h.set_size(egui::vec2(1500.0, 1600.0));
    h.state_mut().prefs.ui_language = "en".into();
    h.state_mut().go(Route::Settings(SettingsTab::General));
    settle(&mut h);
    for (choice, hours) in [("Off", 0), ("6 h", 6)] {
        h.get_by_label("Reassign inactive tasks after").click();
        settle(&mut h);
        // Switches on the page also say "Off", so skip those and pick the menu item.
        h.query_all_by_label(choice).find(|n| egui_kittest::kittest::NodeT::accesskit_node(n).role() != egui::accesskit::Role::CheckBox).unwrap().click();
        settle(&mut h);
        settle_until(&mut h, "saved preferences", |_| store(&env).get_meta("prefs").is_some());
        let prefs: serde_json::Value = serde_json::from_str(&store(&env).get_meta("prefs").unwrap()).unwrap();
        assert_eq!(prefs["stuck_task_hours"], hours);
        drop(h);
        h = harness(&env);
        h.set_size(egui::vec2(1500.0, 1600.0));
        h.state_mut().go(Route::Settings(SettingsTab::General));
        settle(&mut h);
    }
}

#[test]
fn english_home_and_team_views_show_no_swedish_phrases() {
    use crate::app::TeamTab;
    let english = crate::language::Words::new("en");
    let env = seed();
    let s = store(&env);
    let written: String = s.messages(&env.team_id, 100).unwrap().iter().map(|m| m.text.clone())
        .chain([s.team(&env.team_id).unwrap().description]).collect::<Vec<_>>().join("\n");
    let mut left = std::collections::BTreeSet::new();
    let mut check = |h: &Harness<'static, JarvisApp>, view: &str| {
        for node in h.query_all(egui_kittest::kittest::by()) {
            let node = egui_kittest::kittest::NodeT::accesskit_node(&node);
            for text in [node.label(), node.value()].into_iter().flatten() {
                // Text written by people or agents stays as it is, also when wrapped or cut.
                let own = text.trim().trim_start_matches("demoatlas · ").trim_end_matches('…');
                if text.contains(['å', 'ä', 'ö']) && !written.contains(own) { left.insert(format!("{view}: {text}")); }
                if english.sv(&text) != text { left.insert(format!("{view}: {text}")); }
            }
        }
    };
    let mut h = harness(&env);
    h.state_mut().prefs.ui_language = "en".into();
    h.state_mut().go(Route::Home);
    h.run_steps(28);
    check(&h, "home");
    for (tab, name) in [(TeamTab::Conversation, "conversation"), (TeamTab::Tasks, "board"), (TeamTab::Agents, "agents")] {
        h.state_mut().go(Route::Team(env.team_id.clone()));
        h.state_mut().layout.tab = tab;
        h.run_steps(28);
        check(&h, name);
    }
    for (_, tabs) in crate::settings::GROUPS {
        for (tab, name) in tabs {
            h.state_mut().go(Route::Settings(*tab));
            h.run_steps(28);
            check(&h, name);
        }
    }
    h.state_mut().go(Route::Home);
    let team = h.state().snap.team(&env.team_id).unwrap().clone();
    let id = env.team_id.clone();
    let dialogs: Vec<(&str, Box<dyn Fn(&mut JarvisApp)>)> = vec![
        ("help", Box::new(|a| a.dialog = Some(Dialog::Shortcuts))),
        ("diagnostics", Box::new({ let id = id.clone(); move |a| a.dialog = Some(Dialog::Diagnostics { team_id: id.clone() }) })),
        ("team settings", Box::new({ let t = team.team().clone(); move |a| a.dialog = Some(Dialog::EditTeam(t.clone())) })),
        ("start team", Box::new({ let id = id.clone(); move |a| a.dialog = Some(Dialog::Launch { team_id: id.clone(), brief: String::new(), problems: vec![] }) })),
        ("delete team", Box::new({ let id = id.clone(); move |a| a.dialog = Some(Dialog::Confirm {
            title: "Ta bort mallen Exempel?".into(),
            body: "Team som skapats från mallen påverkas inte.".into(),
            action: crate::app::ConfirmAction::DeleteTemplate(id.clone()),
        }) })),
    ];
    let lead = team.lead().unwrap().clone();
    let more: Vec<(&str, Box<dyn Fn(&mut JarvisApp)>)> = vec![
        ("add agent", Box::new({ let id = id.clone(); move |a| crate::dialogs::open_new_member(a, &id) })),
        ("edit agent", Box::new(move |a| crate::dialogs::open_edit_member(a, &lead))),
        ("change lead", Box::new({ let id = id.clone(); move |a| crate::dialogs::open_relaunch(a, &id) })),
        ("new task", Box::new({ let id = id.clone(); move |a| crate::dialogs::open_new_task(a, &id) })),
        ("new team", Box::new(crate::dialogs::open_new_team)),
        ("new team members", Box::new(|a| {
            crate::dialogs::open_new_team(a);
            if let Some(Dialog::NewTeam(st)) = &mut a.dialog { st.step = 1; }
        })),
    ];
    for (name, open) in dialogs.iter().chain(&more) {
        open(h.state_mut());
        h.run_steps(12);
        assert!(h.state().dialog.is_some(), "{name} did not open");
        check(&h, name);
        h.state_mut().dialog = None;
    }
    assert!(left.is_empty(), "{left:#?}");
    // The same check must recognise the Swedish screen.
    h.state_mut().prefs.ui_language = "sv".into();
    h.state_mut().go(Route::Home);
    h.run_steps(28);
    let swedish = h.query_all(egui_kittest::kittest::by())
        .filter_map(|n| egui_kittest::kittest::NodeT::accesskit_node(&n).label())
        .filter(|text| english.sv(text) != text).count();
    assert!(swedish >= 3, "the language check saw no interface text");
}

#[test]
fn usage_mode_switch_saves_in_general_settings() {
    let env = seed();
    let mut h = harness(&env);
    h.set_size(egui::vec2(1500.0, 1600.0));
    h.state_mut().go(Route::Settings(SettingsTab::General));
    settle(&mut h);
    assert_eq!(h.state().prefs.usage_mode, jarvis_core::prefs::UsageMode::Balanced);
    assert!(h.query_by_label("Sparsam").is_some());
    assert!(h.query_by_label("Smart").is_some());
    assert!(h.query_by_label("Max").is_some());
    h.get_by_label("Sparsam").click();
    settle(&mut h);
    assert_eq!(h.state().prefs.usage_mode, jarvis_core::prefs::UsageMode::Eco);
    assert_eq!(jarvis_core::prefs::Prefs::load(&store(&env)).usage_mode, jarvis_core::prefs::UsageMode::Eco);
}

#[test]
fn edit_team_and_new_team_dialogs_have_no_plugin_isolation_checkbox() {
    let env = seed();
    let mut h = harness(&env);
    let team = store(&env).team(&env.team_id).unwrap();
    assert!(!team.isolate_plugins, "migrated/seeded teams are never isolated");

    // Edit team dialog must not offer the plugin isolation checkbox.
    h.state_mut().dialog = Some(Dialog::EditTeam(team));
    settle(&mut h);
    assert!(h.query_by_label_contains("Låt inte agenterna använda mina egna tillägg").is_none());

    // New team dialog (step 1, Avancerat) must not offer the plugin isolation checkbox either.
    crate::dialogs::open_new_team_with(h.state_mut(), crate::dialogs::Source::Template);
    if let Some(Dialog::NewTeam(ref mut nt)) = h.state_mut().dialog {
        nt.step = 1;
    }
    settle(&mut h);
    h.get_by_label("Avancerat").click();
    settle(&mut h);
    assert!(h.query_by_label_contains("Låt inte agenterna använda mina egna tillägg").is_none());

    // Diagnostics text no longer reports plugin isolation.
    let diag = crate::dialogs::diagnostics_text(h.state(), &env.team_id);
    assert!(!diag.contains("Isolerad från tillägg"), "{diag}");
}

#[test]
fn review_tasks_never_appear_as_owner_todos() {
    let env = seed();
    let s = store(&env);
    // Add two more tasks in Review (seed already has one), so there are 3 review tasks total.
    for title in ["Review shader cache", "Review lobby netcode"] {
        let t = s.create_task(&env.team_id, title, "", Some("reviewer"), "lead").unwrap();
        s.set_task_status(&t.id, TaskStatus::Review).unwrap();
    }
    let mut h = harness(&env);
    h.state_mut().refresh();
    settle(&mut h);

    // The owner never reviews team tasks: no "Granska" action on home or in todo_count/push_items.
    assert!(h.query_by_label("Granska").is_none(), "home to-do list must not ask the owner to review tasks");
    assert!(h.query_by_label_contains("Granska #").is_none(), "no review task row in owner to-do list");
    assert!(
        crate::home::push_items(h.state()).iter().all(|p| !p.title.starts_with("Granska #")),
        "review tasks must not become owner notifications"
    );
    // Expect only the 1 permission + 1 error + 1 unread lead message = 3 items (not 6 with the 3 review tasks).
    assert_eq!(crate::home::todo_count(h.state()), 3);
    save(&mut h, "31-home-no-owner-review");

    // Welcome screen counts only owner-actionable items, never team review tasks.
    let mut w = crate::welcome::WelcomeState::new(Some(now_ms() - 3_600_000));
    w.started = std::time::Instant::now() - std::time::Duration::from_secs(3);
    w.seed = 1;
    h.state_mut().store.set_meta("user_name", "alex").unwrap();
    h.state_mut().welcome = Some(w);
    settle(&mut h);
    assert!(h.query_by_label_contains("granskning").is_none(), "welcome must not count review tasks under Behöver dig");
    save(&mut h, "31-welcome-no-owner-review");
}

#[test]
fn feature_map_covers_real_ui_labels_and_screenshots() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let map = std::fs::read_to_string(root.join("../../docs/feature-map.md")).unwrap();
    let ui_tests = std::fs::read_to_string(root.join("src/ui_tests.rs")).unwrap();

    // Every static label listed on a "- Etiketter:" line must exist in real UI source.
    let mut app_source = String::new();
    for entry in std::fs::read_dir(root.join("src")).unwrap() {
        let path = entry.unwrap().path();
        if path.file_name().is_some_and(|n| n.to_string_lossy() == "ui_tests.rs")
            || path.extension().map_or(true, |e| e != "rs")
        {
            continue;
        }
        app_source.push_str(&std::fs::read_to_string(&path).unwrap());
        app_source.push('\n');
    }
    // Memory editors live below src/prefs_ui. Only their production
    // controls count as label sources, never the assertions in their tests.
    for editor in ["prefs_ui/private_notes.rs", "prefs_ui/shared_memory.rs"] {
        let source = std::fs::read_to_string(root.join("src").join(editor)).unwrap();
        app_source.push_str(source.split("#[cfg(test)]").next().unwrap());
        app_source.push('\n');
    }
    app_source.push_str(&std::fs::read_to_string(root.join("mobile/index.html")).unwrap());

    // A translated label counts only when the UI actually references its key.
    let catalog: serde_json::Value = serde_json::from_str(crate::language::JSON).unwrap();
    let mut translations = std::collections::HashSet::new();
    for (key, values) in catalog["messages"].as_object().unwrap() {
        let literals = [format!("\"{key}\""), format!("'{key}'")];
        if literals.iter().any(|literal| app_source.contains(literal)) {
            for value in values.as_array().unwrap() {
                translations.insert(value.as_str().unwrap());
            }
        }
    }

    let backticked = |s: &str| -> Vec<String> {
        s.split('`').skip(1).step_by(2).map(str::to_string).collect()
    };
    let mut labels_checked = 0;
    for line in map.lines() {
        if let Some(rest) = line.trim().strip_prefix("- Etiketter:") {
            for label in backticked(rest) {
                assert!(app_source.contains(&label) || translations.contains(label.as_str()), "feature map lists a label that is not in the UI source: {label:?}");
                labels_checked += 1;
            }
        }
    }
    assert!(labels_checked >= 60, "feature map should document real UI labels, checked {labels_checked}");

    // Every positive exact label asserted by the UI tests must be documented in the map.
    let mut asserted = 0;
    for line in ui_tests.lines() {
        if line.contains("query_by_label(\"") && line.contains(".is_some()") && !line.contains(".is_none()") {
            let start = line.find("query_by_label(\"").unwrap() + "query_by_label(\"".len();
            let end = line[start..].find('"').unwrap() + start;
            let label = &line[start..end];
            assert!(map.contains(label), "feature map is missing a real UI label asserted by ui_tests: {label:?}");
            asserted += 1;
        }
    }
    assert!(asserted >= 15, "expected positive label assertions in ui_tests, found {asserted}");

    // Screenshot references in the map must be real UI-test screenshots.
    let mut shots_checked = 0;
    let phone_manual = ["mobile-list", "mobile-chat", "phone-think-list", "phone-think-chat"];
    for token in backticked(&map) {
        let Some(stem) = token.strip_suffix(".png") else { continue };
        let is_scale = stem.starts_with("scale-") && (stem.ends_with("-home") || stem.ends_with("-team"));
        assert!(
            ui_tests.contains(stem) || is_scale || phone_manual.contains(&stem),
            "feature map references a screenshot no UI test produces: {token}"
        );
        shots_checked += 1;
    }
    assert!(shots_checked >= 30, "feature map should reference the existing screenshots, checked {shots_checked}");
}

#[test]
fn subscription_center_service_selection_persists() {
    let env = seed();
    let mut h = harness(&env);
    h.set_size(egui::vec2(1500.0, 2300.0));
    h.state_mut().go(Route::Settings(SettingsTab::Usage));
    settle(&mut h);
    h.get_by_label("Välj Claude").click();
    settle(&mut h);
    assert_eq!(jarvis_core::adaptive::default_service(&store(&env)),Provider::Claude);
    h.get_by_label("Välj Codex").click();
    settle(&mut h);
    assert_eq!(jarvis_core::adaptive::default_service(&store(&env)),Provider::Codex);
    h.get_by_label("Välj Antigravity Neon").click();
    settle(&mut h);
    assert_eq!(jarvis_core::adaptive::default_service(&store(&env)),Provider::Antigravity);
}

#[test]
fn desktop_language_changes_the_shell_and_survives_reopen() {
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().go(Route::Settings(SettingsTab::General));
    settle(&mut h);
    h.get_by_label("Språk").click();
    settle(&mut h);
    h.get_by_label("English").click();
    settle(&mut h);
    let prefs: serde_json::Value = serde_json::from_str(&store(&env).get_meta("prefs").unwrap()).unwrap();
    assert_eq!(prefs["ui_language"], "en");
    assert!(h.query_by_label("Language").is_some());
    drop(h);
    let mut reopened = harness(&env);
    settle(&mut reopened);
    reopened.get_by_label("Settings").click();
    settle(&mut reopened);
    assert_eq!(reopened.query_all_by_label("General").count(), 2, "translated tab and its heading");
    reopened.get_by_label("Language").click();
    settle(&mut reopened);
    reopened.get_by_label("Svenska").click();
    settle(&mut reopened);
    assert!(reopened.query_by_label("Språk").is_some());
}

#[test]
fn desktop_settings_open_general_from_the_conversation_sidebar() {
    let env = seed();
    let mut h = harness(&env);
    settle(&mut h);
    h.get_by_label("Inställningar").click();
    settle(&mut h);
    assert_eq!(h.state().route, Route::Settings(SettingsTab::General));
}

#[test]
fn subscription_center_has_team_workspace() {
    let env = seed();
    let mut h = harness(&env);
    h.set_size(egui::vec2(1500.0, 2300.0));
    h.state_mut().go(Route::Settings(SettingsTab::Usage));
    settle(&mut h);
    h.get_by_label("Projektverktyg").click();
    settle(&mut h);
    assert!(h.query_by_label("Spara projektminne").is_some());
    assert!(h.query_by_label("Köa nattuppdrag").is_some());
    assert!(h.query_by_label("Skapa återställningspunkt").is_some());
    assert!(h.query_by_label("Testa Rust-kopia").is_some());
    assert!(h.query_by_label("Visuell QA av Anton").is_some());
}

#[test]
fn subscription_center_opens_from_settings() {
    let env = seed();
    let mut h = harness(&env);
    h.set_size(egui::vec2(1500.0, 2300.0));
    h.state_mut().go(Route::Settings(SettingsTab::Usage));
    settle(&mut h);
    assert!(h.query_by_label("Abonnemang och förbrukning").is_some());
    h.get_by_label("Modellhistorik").click();
    settle(&mut h);
    settle_until(&mut h, "model history", |h| h.query_by_label("Inga bedömda Go-körningar ännu.").is_some());
}

#[test]
fn damaged_review_permission_keeps_all_chats_open_and_can_be_reset() {
    let env = seed();
    let s = store(&env);
    let key = format!("lab:trust:{}", env.team_id);
    let queue = format!("lab:queued:{}", env.team_id);
    let other = "lab:trust:unrelated";
    s.set_meta(other, "keep").unwrap();
    let before = crate::state::Snapshot::load(&s, &[], &[]).unwrap();
    s.set_meta(&key, "{").unwrap();
    s.set_meta(&queue, "pending").unwrap();
    let snap = crate::state::Snapshot::load(&s, &[], &[])
        .expect("one invalid test permission must not hide conversations");
    assert_eq!(snap.teams.len(), before.teams.len());
    let team = snap.team(&env.team_id).unwrap();
    assert_eq!(team.messages.len(), before.team(&env.team_id).unwrap().messages.len());
    assert!(!team.review_tests);
    assert_eq!(s.get_meta(&key).as_deref(), Some("{"));
    let mut h = harness(&env);
    h.set_size(egui::vec2(1500.0, 2300.0));
    h.state_mut().go(Route::Settings(SettingsTab::Usage));
    settle(&mut h);
    h.get_by_label("Projektverktyg").click();
    settle(&mut h);
    assert!(h.query_by_label("Återställ testbehörighet").is_some());
    h.state_mut().prefs.ui_language = "en".into();
    settle(&mut h);
    let button = "Reset test permission";
    h.get_by_label(button).scroll_to_me();
    h.run_steps(28);
    h.get_by_label(button).click();
    settle_until(&mut h, "the reset permission", |_| s.get_meta(&key).is_none());
    assert!(s.get_meta(&queue).is_none());
    assert_eq!(s.get_meta(other).as_deref(), Some("keep"));
}

#[test]
fn project_owner_can_grant_and_revoke_automatic_review_for_one_source_only() {
    let env = seed();
    let s = store(&env);
    let mut lead = s.lead(&env.team_id).unwrap();
    lead.prompt = jarvis_core::templates::builtin_templates().into_iter()
        .find(|t| jarvis_core::adaptive::managed(&t.lead_prompt)).unwrap().lead_prompt;
    s.update_member(&lead).unwrap();
    let project = PathBuf::from(s.team(&env.team_id).unwrap().project_path);
    for f in ["Cargo.toml", "Cargo.lock"] {
        std::fs::write(project.join(f), "").unwrap();
    }
    let mut h = harness(&env);
    h.set_size(egui::vec2(1500.0, 2300.0));
    h.state_mut().go(Route::Settings(SettingsTab::Usage));
    settle(&mut h);
    h.get_by_label("Projektverktyg").click();
    settle(&mut h);
    let grant = format!("lab:trust:{}", env.team_id);
    let queue = format!("lab:queued:{}", env.team_id);
    let button = "Tillåt automatiska Rust-tester i kopia";
    assert!(s.get_meta(&grant).is_none());
    assert!(h.query_by_label(button).is_some(), "missing project opt-in");
    h.get_by_label(button).scroll_to_me();
    h.run_steps(28);
    h.get_by_label(button).click();
    // The folder check runs on a worker and snapshots refresh on real time.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !h.state().snap.team(&env.team_id).unwrap().review_tests {
        assert!(std::time::Instant::now() < until, "the permission never reached the UI");
        settle(&mut h);
    }
    settle(&mut h);
    let permission: serde_json::Value = serde_json::from_str(&s.get_meta(&grant).unwrap()).unwrap();
    assert_eq!(permission["source"], project.canonicalize().unwrap().to_string_lossy().as_ref());
    assert!(permission["id"].as_str().is_some_and(|id| !id.is_empty()));
    for team in s.teams().unwrap().iter().filter(|t| t.id != env.team_id) {
        assert!(s.get_meta(&format!("lab:trust:{}", team.id)).is_none());
    }
    s.set_meta(&queue, "pending").unwrap();
    h.get_by_label(button).click();
    settle(&mut h);
    assert!(s.get_meta(&grant).is_none());
    assert!(s.get_meta(&queue).is_none());
}

#[test]
fn desktop_python_review_tests_require_a_distinct_opt_in_and_support_revocation() {
    let env = seed();
    let store = store(&env);
    let mut lead = store.lead(&env.team_id).unwrap();
    lead.prompt = jarvis_core::templates::builtin_templates().into_iter()
        .find(|t| jarvis_core::adaptive::managed(&t.lead_prompt)).unwrap().lead_prompt;
    store.update_member(&lead).unwrap();
    let project = PathBuf::from(store.team(&env.team_id).unwrap().project_path);
    std::fs::write(project.join("pyproject.toml"), "[project]\nname = 'fixture'\n").unwrap();
    std::fs::create_dir(project.join("tests")).unwrap();
    let mut h = harness(&env);
    h.set_size(egui::vec2(1500.0, 2300.0));
    h.state_mut().go(Route::Settings(SettingsTab::Usage));
    settle(&mut h);
    h.get_by_label("Projektverktyg").click();
    settle(&mut h);
    assert!(h.query_by_label("Testa Python-kopia").is_some());
    assert!(h.query_by_label("Tillåt automatiska Python-tester i kopia").is_some());
    h.state_mut().prefs.ui_language = "en".into();
    settle(&mut h);
    let grant = format!("lab:trust:{}", env.team_id);
    let button = "Allow automatic Python tests in a copy";
    assert!(store.get_meta(&grant).is_none());
    assert!(h.query_by_label("Test Python copy").is_some());
    h.get_by_label(button).scroll_to_me();
    h.run_steps(28);
    h.get_by_label(button).click();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !h.state().snap.team(&env.team_id).unwrap().review_tests {
        assert!(std::time::Instant::now() < until, "Python permission never reached the UI");
        settle(&mut h);
    }
    settle(&mut h);
    let permit: serde_json::Value = serde_json::from_str(&store.get_meta(&grant).unwrap()).unwrap();
    assert_eq!(permit["suite"], "python");
    h.get_by_label(button).click();
    settle(&mut h);
    assert!(store.get_meta(&grant).is_none());
}

#[test]
fn desktop_node_review_needs_its_own_permission_and_supports_revocation() {
    let env = seed();
    let store = store(&env);
    let mut lead = store.lead(&env.team_id).unwrap();
    lead.prompt = jarvis_core::templates::builtin_templates().into_iter()
        .find(|t| jarvis_core::adaptive::managed(&t.lead_prompt)).unwrap().lead_prompt;
    store.update_member(&lead).unwrap();
    let project = PathBuf::from(store.team(&env.team_id).unwrap().project_path);
    std::fs::write(project.join("package.json"), "{}").unwrap();
    std::fs::create_dir(project.join("test")).unwrap();
    let mut h = harness(&env);
    h.set_size(egui::vec2(1500.0, 2300.0));
    h.state_mut().go(Route::Settings(SettingsTab::Usage));
    settle(&mut h);
    h.get_by_label("Projektverktyg").click();
    settle(&mut h);
    assert!(h.query_by_label("Testa Node.js-kopia").is_some());
    assert!(h.query_by_label("Tillåt automatiska Node.js-tester i kopia").is_some());
    h.state_mut().prefs.ui_language = "en".into();
    settle(&mut h);
    let grant = format!("lab:trust:{}", env.team_id);
    let button = "Allow automatic Node.js tests in a copy";
    assert!(store.get_meta(&grant).is_none());
    assert!(h.query_by_label("Test Node.js copy").is_some());
    h.get_by_label(button).scroll_to_me();
    h.run_steps(28);
    h.get_by_label(button).click();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !h.state().snap.team(&env.team_id).unwrap().review_tests {
        assert!(std::time::Instant::now() < until, "Node.js permission never reached the UI");
        settle(&mut h);
    }
    settle(&mut h);
    let permit: serde_json::Value = serde_json::from_str(&store.get_meta(&grant).unwrap()).unwrap();
    assert_eq!(permit["suite"], "node");
    h.get_by_label(button).click();
    settle(&mut h);
    assert!(store.get_meta(&grant).is_none());
}

#[test]
fn usage_page_shows_every_account_and_remaining_quota() {
    let env = seed();
    let s = store(&env);
    let extra = Account {
        id: "acc-claude-2".into(),
        name: "Jobb-Max".into(),
        provider: Provider::Claude,
        config_dir: "R:/fake/claude2".into(),
        created_at: now_ms(),
    };
    s.add_account(&extra).unwrap();
    let now = now_ms();
    jarvis_core::quota::save(
        &s,
        &jarvis_core::quota::AccountQuota {
            provider: Provider::Claude,
            account_id: None,
            plan: Some("Claude Max 20x".into()),
            windows: vec![
                jarvis_core::quota::QuotaWindow {
                    label: "5-timmarsgräns".into(),
                    remaining_pct: Some(92),
                    resets_at_ms: Some(now + 2 * 3_600_000),
                    status: "allowed".into(),
                },
                jarvis_core::quota::QuotaWindow {
                    label: "Veckogräns".into(),
                    remaining_pct: Some(78),
                    resets_at_ms: Some(now + 3 * 86_400_000),
                    status: "allowed".into(),
                },
            ],
            note: None,
            checked_at_ms: now,
        },
    );
    jarvis_core::quota::save(
        &s,
        &jarvis_core::quota::AccountQuota {
            provider: Provider::Claude,
            account_id: Some(extra.id.clone()),
            plan: Some("Claude Max 5x".into()),
            windows: vec![jarvis_core::quota::QuotaWindow {
                label: "Veckogräns".into(),
                remaining_pct: Some(12),
                resets_at_ms: Some(now + 6 * 3_600_000),
                status: "warning".into(),
            }],
            note: None,
            checked_at_ms: now,
        },
    );
    jarvis_core::quota::save(
        &s,
        &jarvis_core::quota::AccountQuota {
            provider: Provider::Codex,
            account_id: None,
            plan: Some("ChatGPT Pro".into()),
            windows: vec![jarvis_core::quota::QuotaWindow {
                label: "Veckogräns".into(),
                remaining_pct: Some(61),
                resets_at_ms: Some(now + 4 * 86_400_000),
                status: String::new(),
            }],
            note: None,
            checked_at_ms: now,
        },
    );
    jarvis_core::quota::save(
        &s,
        &jarvis_core::quota::AccountQuota {
            provider: Provider::Antigravity,
            account_id: None,
            plan: Some("Google Antigravity".into()),
            windows: vec![
                jarvis_core::quota::QuotaWindow {
                    label: "Gemini · Veckogräns".into(),
                    remaining_pct: Some(19),
                    resets_at_ms: Some(now + 3 * 86_400_000),
                    status: String::new(),
                },
                jarvis_core::quota::QuotaWindow {
                    label: "Claude & GPT · Veckogräns".into(),
                    remaining_pct: Some(50),
                    resets_at_ms: Some(now + 4 * 86_400_000),
                    status: String::new(),
                },
            ],
            note: None,
            checked_at_ms: now,
        },
    );

    let mut h = harness(&env);
    h.state_mut().refresh();
    h.state_mut().go(Route::Settings(SettingsTab::Usage));
    settle(&mut h);

    assert!(h.query_by_label("Jobb-Max").is_some(), "extra account must appear on usage page");
    assert!(h.query_by_label("78 % kvar").is_some(), "Claude Standard remaining quota must show");
    assert!(h.query_by_label("12 % kvar").is_some(), "Claude extra account remaining quota must show");
    assert!(h.query_by_label("61 % kvar").is_some(), "Codex remaining quota must show");
    assert!(h.query_by_label("19 % kvar").is_some(), "Antigravity remaining quota must show");
    save(&mut h, "19f-forbrukning");
}

/// Three Claude and two Codex accounts in different states, with work on two of them.
fn seed_accounts(env: &Env) -> Store {
    use jarvis_core::quota::{save, AccountQuota, QuotaWindow};
    let s = store(env);
    let now = now_ms();
    for (id, name, provider) in [("job", "Jobb", Provider::Claude), ("home", "Hemma", Provider::Claude), ("team", "Studio", Provider::Codex)] {
        s.add_account(&Account { id: id.into(), name: name.into(), provider, config_dir: format!("R:/fake/{id}"), created_at: now }).unwrap();
    }
    let hour = 3_600_000;
    let window = |label: &str, left, hours: i64, status: &str| QuotaWindow {
        label: label.into(), remaining_pct: Some(left), resets_at_ms: Some(now + hours * hour), status: status.into(),
    };
    let put = |provider, id: Option<&str>, plan: &str, minutes: i64, windows| save(&s, &AccountQuota {
        provider, account_id: id.map(Into::into), plan: Some(plan.into()), windows, note: None, checked_at_ms: now - minutes * 60_000,
    });
    put(Provider::Claude, None, "Claude Max 20x", 4, vec![window("5-timmarsgräns", 62, 2, "allowed"), window("Veckogräns", 38, 70, "allowed")]);
    put(Provider::Claude, Some("job"), "Claude Max 5x", 125, vec![window("5-timmarsgräns", 80, 3, "allowed"), window("Veckogräns", 0, 26, "rejected")]);
    put(Provider::Codex, None, "ChatGPT Plus", 9, vec![window("5-timmarsgräns", 0, 4, ""), window("Veckogräns", 21, 90, "")]);
    put(Provider::Codex, Some("team"), "ChatGPT Pro", 9, vec![window("Veckogräns", 74, 120, "")]);
    put(Provider::Antigravity, None, "Google Antigravity", 30, vec![window("Gemini · Veckogräns", 55, 48, ""), window("Claude & GPT · Veckogräns", 12, 48, "")]);
    s.set_meta("saved_resets:codex:default", &format!(
        r#"{{"count":2,"resets":[{{"id":"x","expires_at_ms":{}}}]}}"#, now + 24 * hour)).unwrap();
    s.add_spend("demoatlas", "claude", "claude-opus-5-5", "job", 1.0, 182_000).unwrap();
    let mut engine = s.member_by_name(&env.team_id, "engine").unwrap().unwrap();
    engine.account_id = Some("job".into());
    s.update_member(&engine).unwrap();
    s
}

#[test]
fn every_subscription_is_one_click_away_with_its_limits_and_work() {
    let env = seed();
    let _s = seed_accounts(&env);
    let mut h = harness(&env);
    h.set_size(egui::vec2(1500.0, 2300.0));
    h.state_mut().refresh();
    settle(&mut h);
    h.get_by_label("Abonnemang").click();
    settle(&mut h);
    assert_eq!(h.state().route, Route::Accounts);
    // Two of five read accounts are used up. The rest of the sentence names them.
    assert!(h.query_by_label_contains("3 av 5 konton har plats kvar.").is_some());
    assert!(h.query_by_label_contains("Slut: Claude Code Jobb, Codex Standard.").is_some());
    assert!(h.query_by_label_contains("Inte avlästa än: Claude Code Hemma").is_some(), "an unread account must be named, not counted as open");
    for name in ["Jobb", "Hemma", "Studio"] {
        assert!(h.query_by_label(name).is_some(), "{name} is missing");
    }
    assert!(h.query_by_label("74 % kvar").is_some() && h.query_by_label("38 % kvar").is_some());
    assert!(h.query_by_label("Okänd inloggning").is_none(), "a sign-in nobody has checked looks like a fault");
    assert!(h.query_by_label("Avläst för 2 h 5 min sedan").is_some(), "the age of the reading must show");
    assert!(h.query_by_label("12 % kvar").is_none(), "limits for single models belong behind a click");
    assert!(h.query_by_label("När det är slut tar Studio över.").is_none(), "the used-up account has already handed over");
    assert!(h.query_by_label("När det är slut tar Hemma över.").is_some());
    h.get_by_label("Detaljer: Claude Code Jobb").click();
    settle(&mut h);
    assert!(h.query_by_label_contains("I dag: 182").is_some(), "today's use must show");
    h.get_by_label("demoatlas · engine").click();
    settle(&mut h);
    assert_eq!(h.state().route, Route::Team(env.team_id.clone()));

    h.state_mut().go(Route::Accounts);
    save(&mut h, "30-abonnemang");
    h.state_mut().theme = crate::theme::ThemeChoice::Dark;
    save(&mut h, "30-abonnemang-mork");
}

#[test]
fn the_owner_can_rename_pause_and_reorder_accounts() {
    use jarvis_core::account_choice::{usable, AccountChoice};
    let env = seed();
    let s = seed_accounts(&env);
    let mut h = harness(&env);
    h.set_size(egui::vec2(1500.0, 2300.0));
    h.state_mut().refresh();
    h.state_mut().go(Route::Accounts);
    settle(&mut h);
    let id = |s: &str| Some(s.to_owned());
    assert_eq!(usable(&s, Provider::Codex).unwrap(), [None, id("team")]);
    // Anton picks the order until the owner takes it over.
    h.get_by_label("Min ordning").click();
    settle(&mut h);
    h.get_by_label("Använd tidigare: Codex Studio").click();
    settle(&mut h);
    assert_eq!(usable(&s, Provider::Codex).unwrap(), [id("team"), None]);

    h.get_by_label("Pausa: Claude Code Standard").click();
    settle(&mut h);
    assert!(AccountChoice::load(&s).is_paused(Provider::Claude, None));
    assert!(h.query_by_label("Anton använder inte kontot förrän du återupptar det.").is_some());
    h.get_by_label("Återuppta: Claude Code Standard").click();
    settle(&mut h);
    assert!(!AccountChoice::load(&s).is_paused(Provider::Claude, None));

    h.get_by_label("Detaljer: Codex Studio").click();
    settle(&mut h);
    h.get_by_label("Byt namn").click();
    settle(&mut h);
    // The search field in the sidebar comes first.
    let field = |h: &Harness<'static, JarvisApp>, text: Option<&str>| {
        let field = h.get_all_by_role(egui::accesskit::Role::TextInput).last().unwrap();
        match text { None => field.focus(), Some(text) => field.type_text(text) }
    };
    field(&h, None);
    h.run_steps(2);
    field(&h, Some(" 2"));
    h.run_steps(2);
    h.get_by_label("Spara").click();
    settle(&mut h);
    assert!(s.accounts().unwrap().iter().any(|a| a.id == "team" && a.name.contains('2')), "the new name was not saved");
}

/// Two Claude accounts, one of them the usual sign-in, with the real chooser behind the page.
fn two_claude_accounts(env: &Env) -> (Store, Harness<'static, JarvisApp>) {
    use jarvis_core::quota::{save as keep, AccountQuota, QuotaWindow};
    let s = store(env);
    s.add_account(&Account { id: "second".into(), name: "Konto 2".into(), provider: Provider::Claude, config_dir: String::new(), created_at: now_ms() }).unwrap();
    let now = now_ms();
    for (id, short, week, days) in [(None, 70, 80, 5), (Some("second"), 90, 50, 1)] {
        let w = |label: &str, left, reset| QuotaWindow { label: label.into(), remaining_pct: Some(left), resets_at_ms: Some(reset), status: "allowed".into() };
        keep(&s, &AccountQuota {
            provider: Provider::Claude, account_id: id.map(Into::into), plan: Some("Claude Max 20x".into()), note: None, checked_at_ms: now,
            windows: vec![w("5-timmarsgräns", short, now + 2 * 3_600_000), w("Veckogräns", week, now + days * 86_400_000)],
        });
    }
    let mut h = harness(env);
    h.set_size(egui::vec2(1500.0, 2300.0));
    for id in ["", "second"] {
        h.state_mut().readiness.lock().unwrap().insert(format!("claude:{id}"), jarvis_core::readiness::Readiness {
            provider: Provider::Claude, account: (!id.is_empty()).then(|| id.to_owned()), installed: true, path: None, version: None,
            login: jarvis_core::readiness::Login::SignedIn("Claude Max".into()),
        });
    }
    h.state_mut().refresh();
    h.state_mut().go(Route::Accounts);
    settle(&mut h);
    (s, h)
}

#[test]
fn two_claude_accounts_show_the_order_the_limit_and_the_sign_in_that_anton_uses() {
    use jarvis_core::service_rules::{self, Mode, Rule, Rules, Scope, Service};
    let env = seed();
    let (s, mut h) = two_claude_accounts(&env);
    let place = |h: &Harness<'static, JarvisApp>, name: &str| h.get_by_label(name).rect().top();
    let (usual, second) = ("Detaljer: Claude Code Standard", "Detaljer: Claude Code Konto 2");
    assert!(place(&h, second) < place(&h, usual), "the week that ends first must stand first");
    assert!(h.query_by_label_contains("med 50 % kvar.").is_some_and(|n| n.rect().top() < place(&h, usual)));
    for (dark, name) in [(false, "32-tva-claudekonton-ljus"), (true, "33-tva-claudekonton-mork")] {
        h.state_mut().theme = if dark { crate::theme::ThemeChoice::Dark } else { crate::theme::ThemeChoice::Light };
        settle(&mut h);
        save(&mut h, name);
    }
    h.state_mut().theme = crate::theme::ThemeChoice::Light;
    // The five-hour limit is reached: the other account goes first and the card says why.
    let mut q = jarvis_core::quota::load(&s, Provider::Claude, Some("second")).unwrap();
    (q.windows[0].remaining_pct, q.windows[0].status) = (Some(0), "rejected".into());
    jarvis_core::quota::save(&s, &q);
    h.state_mut().refresh();
    settle(&mut h);
    assert!(place(&h, usual) < place(&h, second), "the full account still stood first");
    save(&mut h, "34-tva-claudekonton-femtimmarsgrans");
    // A turn found that the usual sign-in had expired.
    jarvis_core::supervisor::accounts::note_login(&s, Provider::Claude, None, &jarvis_core::readiness::Login::SignedOut("expired".into()));
    settle(&mut h);
    assert!(h.query_by_label("Inte inloggad").is_some(), "the page said signed in while Anton avoided the account");

    h.get_by_label("Codex: Aldrig").click();
    h.run_steps(2);
    assert_eq!(Rules::load(&s).verdict(&[Scope::All], Service::Codex).mode, Mode::Never);
    service_rules::set(&s, &Scope::Thread(env.team_id.clone()), Rule::only(&[Service::Claude])).unwrap();
    h.run_steps(2);
    h.get_by_label("Regler för projekt och trådar · 1").click();
    settle(&mut h);
    let place = jarvis_core::assistant::chat_name(&s, &s.team(&env.team_id).unwrap()).to_owned();
    h.get_by_label(&format!("Ta bort regeln: {place}")).click();
    h.run_steps(2);
    assert_eq!(Rules::load(&s).get(&Scope::Thread(env.team_id.clone())), Rule::default());
    h.get_by_label("Min ordning").click();
    settle(&mut h);
    assert!(!jarvis_core::supervisor::accounts::automatic(&s));
    h.get_by_label("Automatisk (det som går ut först)").click();
    settle(&mut h);
    assert!(jarvis_core::supervisor::accounts::automatic(&s));
}

/// Stands in for the part that chooses accounts.
struct FakeRules(std::cell::RefCell<crate::accounts::rules::View>);

impl crate::accounts::rules::AccountRules for FakeRules {
    fn view(&self, _: &Store) -> crate::accounts::rules::View { self.0.borrow().clone() }
    fn set_automatic(&self, _: &Store, on: bool) -> anyhow::Result<()> { self.0.borrow_mut().automatic = on; Ok(()) }
    fn set_permission(&self, _: &Store, service: &str, permission: crate::accounts::rules::Permission) -> anyhow::Result<()> {
        self.0.borrow_mut().services.iter_mut().find(|s| s.id == service).unwrap().permission = permission;
        Ok(())
    }
    fn set_limit(&self, _: &Store, service: &str, dollars: Option<f64>) -> anyhow::Result<()> {
        self.0.borrow_mut().services.iter_mut().find(|s| s.id == service).unwrap().money.as_mut().unwrap().limit = dollars;
        Ok(())
    }
    fn remove(&self, _: &Store, rule: &str) -> anyhow::Result<()> { self.0.borrow_mut().rules.retain(|r| r.id != rule); Ok(()) }
}

#[test]
fn the_page_shows_and_changes_how_accounts_are_chosen() {
    use crate::accounts::rules::*;
    let env = seed();
    let _s = seed_accounts(&env);
    let mut h = harness(&env);
    h.set_size(egui::vec2(1500.0, 2400.0));
    h.state_mut().refresh();
    h.state_mut().go(Route::Accounts);
    settle(&mut h);
    h.state_mut().account_rules = None;
    settle(&mut h);
    assert!(h.query_by_label("Min ordning").is_none(), "controls without anything behind them were shown");

    let service = |id: &str, name: &str, permission, billing, money| Service { id: id.into(), name: name.into(), permission, billing, money };
    let credit = Money { balance: None, today: Some(-0.0), month: Some(6.1), limit: Some(20.0), used_for: vec!["demoatlas".into()] };
    let rules = std::rc::Rc::new(FakeRules(std::cell::RefCell::new(View {
        automatic: true,
        services: vec![
            service("claude", "Claude", Permission::Automatic, Billing::Subscription, None),
            service("deepseek", "DeepSeek", Permission::Automatic, Billing::Prepaid, Some(credit)),
            service("openai", "OpenAI API", Permission::WhenAsked, Billing::Afterwards, None),
        ],
        rules: vec![Rule { id: "r1".into(), place: "demoatlas".into(), services: vec!["Claude".into()] }],
        order: [(Provider::Codex, vec![
            Place { account: Some("team".into()), reason: None },
            Place { account: None, reason: None },
        ]), (Provider::Claude, vec![
            Place { account: None, reason: None },
            Place { account: Some("home".into()), reason: None },
            Place { account: Some("job".into()), reason: None },
        ]), (Provider::OpenCode, vec![Place { account: None, reason: None }]),
        (Provider::Antigravity, vec![Place { account: None, reason: None }])].into(),
    })));
    h.state_mut().account_rules = Some(rules.clone());
    settle(&mut h);
    // The reason uses the numbers on the card, also after a new reading.
    let first = |h: &Harness<'static, JarvisApp>, left: u8, reset: i64| {
        let at = chrono::DateTime::from_timestamp_millis(reset).unwrap().with_timezone(&chrono::Local).format("%d/%m %H:%M");
        h.query_by_label(&format!("Används först: Veckogräns återställs {at} med {left} % kvar.")).is_some()
    };
    let week = |h: &Harness<'static, JarvisApp>, p, id| h.state().quota_of(p, id).unwrap().windows.iter()
        .find(|w| w.label == "Veckogräns").unwrap().resets_at_ms.unwrap();
    let (claude, studio) = (week(&h, Provider::Claude, None), week(&h, Provider::Codex, Some("team")));
    assert!(first(&h, 38, claude) && first(&h, 74, studio), "every service must say why its first account goes first");
    assert_eq!(h.query_all_by_label("Används först: enda kontot.").count(), 2);
    let key = jarvis_core::quota::key(Provider::Codex, Some("team"));
    let read = |h: &mut Harness<'static, JarvisApp>, left, reset| {
        let quotas = h.state().quotas.clone();
        let mut quotas = quotas.lock().unwrap();
        let w = &mut quotas.get_mut(&key).unwrap().windows[0];
        (w.remaining_pct, w.resets_at_ms) = (Some(left), Some(reset));
    };
    read(&mut h, 51, studio + 3_600_000);
    h.run_steps(2);
    assert!(first(&h, 51, studio + 3_600_000) && !first(&h, 74, studio), "the reason kept an old reading");
    read(&mut h, 51, now_ms() - 1_000);
    h.run_steps(2);
    assert!(h.query_by_label("Används först: nästa återställning är inte känd än.").is_some(), "a passed reset was still given as the reason");
    read(&mut h, 74, studio);
    h.run_steps(2);
    assert!(h.query_by_label("Drar från ditt förbetalda saldo").is_some() && h.query_by_label("Faktureras i efterhand för varje användning").is_some());
    assert!(h.query_by_label("Saldo kvar: Okänt").is_some(), "an unknown balance must be stated");
    assert!(h.query_by_label("Använt i dag: $0.00 · den här månaden: $6.10").is_some(), "nothing used is a sum of minus zero");
    assert!(h.query_by_label("Utgiftsgräns: $20.00 per månad").is_some());
    assert!(h.query_by_label("Använd tidigare: Codex Studio").is_none(), "arrows belong to the owner's own order");
    let place = |h: &Harness<'static, JarvisApp>, name: &str| h.get_by_label(name).rect().top();
    assert!(place(&h, "Detaljer: Codex Studio") < place(&h, "Detaljer: Codex Standard"), "accounts must be in the order they are used");
    let beside = h.get_by_label("Saldo kvar: Okänt").rect().top() - h.get_by_label("Detaljer: OpenCode Standard").rect().top();
    assert!(beside.abs() < 200.0, "the prepaid service must stand beside the subscriptions");
    save(&mut h, "31-abonnemang-val");

    h.get_by_label("Regler för projekt och trådar · 1").click();
    settle(&mut h);
    h.get_by_label("Ta bort regeln: demoatlas").click();
    h.run_steps(2);
    h.get_by_label("DeepSeek: Aldrig").click();
    h.run_steps(2);
    h.get_by_label("Ändra gräns").click();
    settle(&mut h);
    h.get_all_by_role(egui::accesskit::Role::TextInput).last().unwrap().focus();
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.run_steps(2);
    h.get_all_by_role(egui::accesskit::Role::TextInput).last().unwrap().type_text("12,5");
    h.run_steps(2);
    h.get_by_label("Spara").click();
    h.run_steps(2);
    h.get_by_label("Min ordning").click();
    settle(&mut h);
    let now = rules.0.borrow();
    assert!(now.rules.is_empty() && now.services[1].permission == Permission::Never && !now.automatic);
    assert_eq!(now.services[1].money.as_ref().unwrap().limit, Some(12.5));
    assert!(h.query_by_label("Använd tidigare: Codex Studio").is_some());
}

#[test]
fn a_saved_reset_is_explained_and_never_used_by_one_click() {
    let env = seed();
    let s = seed_accounts(&env);
    let mut h = harness(&env);
    h.set_size(egui::vec2(1500.0, 2300.0));
    h.state_mut().refresh();
    h.state_mut().go(Route::Accounts);
    settle(&mut h);
    assert!(h.query_by_label("Sparade återställningar · 2").is_some());
    assert!(!h.state().prefs.auto_saved_reset, "automatic use must be off from the start");
    assert!(h.query_by_label("Använd nu").is_none());
    h.get_by_label("Använd en sparad återställning").click();
    settle(&mut h);
    assert!(h.query_by_label_contains("förbrukar 1 av 2 sparade återställningar för Standard").is_some());
    h.get_by_label("Avbryt").click();
    settle(&mut h);
    assert!(h.query_by_label("Använd nu").is_none());

    h.get_by_label("Jag har återställt kontot på claude.ai").click();
    settle(&mut h);
    let claude = jarvis_core::quota::load(&s, Provider::Claude, Some("job"));
    assert_eq!(jarvis_core::resets::state(claude.as_ref(), now_ms()), jarvis_core::resets::State::Unknown);

    h.get_by_label("Använd en sparad återställning automatiskt när alla konton är slut").click();
    settle(&mut h);
    assert!(jarvis_core::prefs::Prefs::load(&s).auto_saved_reset, "the choice was not saved");
}

#[test]
fn usage_page_expired_window_is_neutral_and_budget_uses_all_services() {
    let env = seed();
    let s = store(&env);
    let now = now_ms();
    // Expired window with low remaining % must render neutral, never a stale red "12 % kvar".
    jarvis_core::quota::save(
        &s,
        &jarvis_core::quota::AccountQuota {
            provider: Provider::Claude,
            account_id: None,
            plan: Some("Claude Max 20x".into()),
            windows: vec![jarvis_core::quota::QuotaWindow {
                label: "Veckogräns".into(),
                remaining_pct: Some(12),
                resets_at_ms: Some(now - 60_000),
                status: "warning".into(),
            }],
            note: None,
            checked_at_ms: now - 120_000,
        },
    );
    // Spend across both Claude ($20) and OpenCode ($5) against a $50 global monthly budget -> 50 % kvar.
    s.add_spend("demoatlas", "claude", "claude-opus-5-5", "", 20.0, 500_000).unwrap();
    s.add_spend("demoatlas", "opencode", "deepseek/deepseek-flash", "", 5.0, 100_000).unwrap();

    let mut h = harness(&env);
    h.state_mut().prefs.budget_month_usd = 50.0;
    h.state_mut().refresh();
    h.state_mut().go(Route::Settings(SettingsTab::Usage));
    settle(&mut h);

    assert!(
        h.query_by_label("Återställd, uppdateras vid nästa tur").is_some(),
        "expired quota window must show neutral reset text"
    );
    assert!(
        h.query_by_label("12 % kvar").is_none(),
        "expired quota window must not show stale percentage"
    );
    assert!(
        h.query_by_label_contains("Total månadsbudget (alla tjänster): $25.00 av $50").is_some(),
        "monthly budget bar must include Claude + OpenCode spend"
    );
    assert!(
        h.query_by_label("50 % kvar").is_some(),
        "monthly budget remaining must reflect all providers ($25 of $50 = 50%)"
    );
}

#[test]
fn retry_clicks_stay_responsive_and_issue_one_request_per_member() {
    use std::time::{Duration, Instant};
    for tab in [TeamTab::Conversation, TeamTab::Agents] {
        let env = seed();
        let db = store(&env);
        let member = db.member_by_name(&env.team_id, "tester").unwrap().unwrap();
        let key = jarvis_core::control::key(&member.id);
        db.set_meta(&key, "active").unwrap();
        let count = rusqlite::Connection::open(env.dir.join("jarvis.db")).unwrap();
        count.execute_batch(
            "CREATE TABLE retry_calls (member_key TEXT NOT NULL);
             CREATE TRIGGER count_retries AFTER UPDATE ON meta
             BEGIN INSERT INTO retry_calls VALUES(NEW.key); END;"
        ).unwrap();
        let mut h = harness(&env);
        h.state_mut().go(Route::Team(env.team_id.clone()));
        h.state_mut().layout.tab = tab;
        let ctx = h.ctx.clone();
        h.state_mut().start_snapshot_reader(&ctx).unwrap();
        settle(&mut h);
        let retry = "\u{E036} Försök igen";
        assert!(h.query_by_label(retry).is_some());
        let (ready, wait) = std::sync::mpsc::channel();
        let writer = std::thread::spawn(move || {
            db.with_meta("checkpoint", |old| {
                ready.send(()).unwrap();
                std::thread::sleep(Duration::from_millis(750));
                (old, ())
            }).unwrap();
            db
        });
        wait.recv().unwrap();
        let start = Instant::now();
        for _ in 0..2 {
            h.get_by_label(retry).click();
            h.run_steps(3);
        }
        let elapsed = start.elapsed();
        let db = writer.join().unwrap();
        eprintln!("two desktop retry clicks with 750ms SQLite writer: {elapsed:?}");
        assert!(elapsed < Duration::from_millis(250), "retry blocked the desktop");
        let until = Instant::now() + Duration::from_secs(8);
        while h.state().snap.team(&env.team_id).unwrap().rt(&member.id).status == RunStatus::Error {
            assert!(Instant::now() < until, "completed retry never reached the UI");
            h.run_steps(2);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(db.runtime(&member.id).status, RunStatus::Idle);
        let calls: i64 = count.query_row(
            "SELECT count(*) FROM retry_calls WHERE member_key=?1", [key], |r| r.get(0),
        ).unwrap();
        assert_eq!(calls, 1, "two clicks must not reset a later turn");
    }
}

#[test]
fn team_page_and_agent_rows_expose_direct_actions_and_retry() {
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().go(Route::Team(env.team_id.clone()));
    settle(&mut h);
    // Seeded `tester` has RunStatus::Error -> direct retry is visible on the team chat page.
    assert!(h.query_by_label("\u{E036} Försök igen").is_some(), "failed agent retry must appear on team chat");

    // Switching to Agenter shows inline Redigera + Försök igen directly on rows without expanding.
    h.state_mut().layout.tab = TeamTab::Agents;
    settle(&mut h);
    assert!(h.query_all_by_label("Redigera").count() >= 5, "every agent row exposes Redigera");
    assert!(h.query_by_label("\u{E036} Försök igen").is_some(), "failed agent row exposes Försök igen");
    h.get_by_label("\u{E036} Försök igen").click();
    settle(&mut h);
    let tester = store(&env).member_by_name(&env.team_id, "tester").unwrap().unwrap();
    assert_eq!(store(&env).runtime(&tester.id).status, RunStatus::Idle);
}

#[test]
fn team_composer_has_mic_and_routes_voice_to_team_lead() {
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().prefs.voice_input = true;
    h.state_mut().go(Route::Team(env.team_id.clone()));
    settle(&mut h);
    assert!(
        h.query_by_label_contains("Prata med leaden").is_some(),
        "team composer must show the mic button when voice input is enabled"
    );
    // Transcribed speech targeted at this team routes straight to that team's lead.
    h.state_mut().services.voice_target = Some(env.team_id.clone());
    h.state_mut()
        .services
        .voice
        .results
        .lock()
        .unwrap()
        .push(Ok("Kolla ljudet i menyn".into()));
    settle_until(&mut h, "the spoken message", |_| store(&env).messages(&env.team_id, 50).unwrap().iter()
        .any(|m| m.from == USER && m.text == "Kolla ljudet i menyn"));
    let msgs = store(&env).messages(&env.team_id, 50).unwrap();
    assert!(
        msgs.iter().any(|m| m.from == USER && m.to == "lead" && m.text == "Kolla ljudet i menyn"),
        "spoken message should arrive in the active team's lead conversation"
    );
}

/// The writing field of a team while the owner talks into it, after a draft.
fn talking<'a>(env: &'a Env) -> Harness<'static, JarvisApp> {
    let mut h = harness(env);
    h.state_mut().go(Route::Team(env.team_id.clone()));
    settle(&mut h);
    h.state_mut().ui_for(&env.team_id).draft = "Hej.".into();
    h.state_mut().services.voice_target = Some(env.team_id.clone());
    h.state_mut().services.voice.pretend("Kolla ljudet.");
    settle_until(&mut h, "the words in the writing field", |h| h.query_all_by_value("Hej. Kolla ljudet.").next().is_some());
    h
}

#[test]
fn speech_shows_in_the_writing_field_and_waits_there_for_a_last_look() {
    let env = seed();
    let mut h = talking(&env);
    let draft = |h: &mut Harness<'static, JarvisApp>| h.state_mut().ui_for(&env.team_id).draft.clone();
    assert_eq!(draft(&mut h), "Hej.", "the draft must not change before the talking is over");
    h.get_by_label_contains("klicka när du är klar").click();
    settle_until(&mut h, "the text in the draft", |h| h.state().services.voice.phase == crate::voice::Phase::Idle);
    settle(&mut h);
    assert_eq!(draft(&mut h), "Hej. Kolla ljudet.");
    let sent = || store(&env).messages(&env.team_id, 50).unwrap().iter().any(|m| m.text.contains("Kolla ljudet"));
    assert!(!sent(), "it was sent before the owner had looked");
    // The field has the keyboard, so Enter is all that is left.
    h.key_press(egui::Key::Enter);
    settle_until(&mut h, "the sent text", |_| sent());
    assert_eq!(draft(&mut h), "");
}

#[test]
fn enter_sends_speech_and_escape_takes_it_back() {
    let env = seed();
    let mut h = talking(&env);
    h.key_press(egui::Key::Escape);
    settle(&mut h);
    assert_eq!(h.state().services.voice.phase, crate::voice::Phase::Idle);
    assert_eq!(h.state_mut().ui_for(&env.team_id).draft, "Hej.");
    assert!(store(&env).messages(&env.team_id, 50).unwrap().iter().all(|m| !m.text.contains("Kolla ljudet")));
    drop(h);

    let mut h = talking(&env);
    h.key_press(egui::Key::Enter);
    settle_until(&mut h, "the sent text", |_| store(&env).messages(&env.team_id, 50).unwrap().iter()
        .any(|m| m.from == USER && m.to == "lead" && m.text == "Hej. Kolla ljudet."));
    settle(&mut h);
    assert_eq!(h.state_mut().ui_for(&env.team_id).draft, "");
}

#[test]
fn speech_survives_a_lost_microphone_and_a_closed_window() {
    let env = seed();
    let mut h = talking(&env);
    h.state().services.voice.lose_the_microphone();
    settle_until(&mut h, "the text in the draft", |h| h.state().services.voice.phase == crate::voice::Phase::Idle);
    settle(&mut h);
    assert_eq!(h.state_mut().ui_for(&env.team_id).draft, "Hej. Kolla ljudet.");
    assert!(h.state().toasts.iter().any(|t| t.text.contains("borta")));
    drop(h);

    let mut h = talking(&env);
    eframe::App::on_exit(h.state_mut(), None);
    assert_eq!(h.state_mut().ui_for(&env.team_id).draft, "Hej. Kolla ljudet.", "the words are lost or there twice");
    let saved = store(&env).drafts().unwrap().into_iter().find(|(chat, _)| *chat == env.team_id).and_then(|(_, draft)| draft);
    assert_eq!(saved.unwrap().text, "Hej. Kolla ljudet.", "they were not saved");
    assert!(store(&env).messages(&env.team_id, 50).unwrap().iter().all(|m| !m.text.contains("Kolla ljudet")));
}

#[test]
fn voice_mode_sends_also_after_a_recording_that_waited_in_the_field() {
    let env = seed();
    let mut h = talking(&env);
    h.get_by_label_contains("klicka när du är klar").click();
    settle_until(&mut h, "the text in the draft", |h| h.state().services.voice.phase == crate::voice::Phase::Idle);
    settle(&mut h);
    assert_eq!(h.state_mut().ui_for(&env.team_id).draft, "Hej. Kolla ljudet.");

    h.state_mut().prefs.voice_conversation = true;
    h.state_mut().services.voice.pretend_voice_mode("Kör testerna.");
    settle_until(&mut h, "the sentence from voice mode", |_| store(&env).messages(jarvis_core::assistant::ID, 50).unwrap().iter()
        .any(|m| m.from == USER && m.text == "Kör testerna."));
    assert_eq!(h.state().idea, "", "it was left in the writing field");
}

#[test]
fn sidebar_search_finds_messages_and_opens_conversation() {
    let env = seed();
    store(&env)
        .post_display_message(&env.team_id, "lead", USER, "Belysningen i skogsbanan är uppdaterad.")
        .unwrap();
    let mut h = harness(&env);
    h.state_mut().refresh();
    settle(&mut h);

    // Search filters conversations and finds message hits across teams.
    h.state_mut().search = "skogsbanan".into();
    settle(&mut h);
    let hit = h.get_by_label("demoatlas, Lead: Belysningen i skogsbanan är uppdaterad.");
    hit.click();
    settle(&mut h);

    assert_eq!(h.state().route, Route::Team(env.team_id.clone()));
    assert_eq!(h.state().layout.tab, TeamTab::Conversation);
    assert!(h.state().search.is_empty(), "clicking a search hit clears the search box");
}

#[test]
fn round3_undo_restores_moved_task_and_marked_read() {
    let env = seed();
    let mut h = harness(&env);
    let task = h.state().snap.team(&env.team_id).unwrap().tasks[0].clone();
    let prev = task.status;
    let next = if prev == TaskStatus::Done { TaskStatus::Todo } else { TaskStatus::Done };

    h.state_mut().move_task_with_undo(&task.id, task.number, prev, next);
    settle(&mut h);
    assert_eq!(store(&env).tasks(&env.team_id).unwrap().into_iter().find(|t| t.id == task.id).unwrap().status, next);

    // Clicking "Ångra" on the bottom-right toast moves the task right back.
    h.get_by_label("Ångra").click();
    settle(&mut h);
    assert_eq!(store(&env).tasks(&env.team_id).unwrap().into_iter().find(|t| t.id == task.id).unwrap().status, prev);
}

#[test]
fn round3_counts_agree_and_models_have_friendly_names() {
    let env = seed();
    let mut h = harness(&env);
    settle(&mut h);

    // Review tasks belong to the team reviewer, never "Behöver dig".
    assert!(h.query_by_label_contains("Granska #").is_none(), "review tasks must not appear as owner todos");

    // Welcome TL;DR labels pending approvals explicitly so it never clashes with total "saker väntar".
    let tldr = crate::welcome::tldr(h.state(), 0);
    assert!(tldr.iter().any(|(_, s)| s.contains("godkännande")), "{tldr:?}");
    assert!(!tldr.iter().any(|(_, s)| s.contains("sak väntar")), "{tldr:?}");

    // Every provider's suggested model gets a human-readable label.
    for p in Provider::ALL {
        for m in p.suggested_models() {
            let label = crate::dialogs::friendly_model(m);
            assert!(!label.is_empty() && label != *m, "missing friendly label for {m}");
        }
    }
}

#[test]
fn one_click_moves_an_existing_anton_to_opus() {
    let env = seed();
    let mut s = store(&env);
    jarvis_core::assistant::ensure(&mut s, &env.dir).unwrap();
    let mut anton = s.members(jarvis_core::assistant::ID).unwrap().remove(0);
    anton.provider = Provider::OpenCode;
    anton.model = "deepseek/deepseek-flash".into();
    jarvis_core::assistant::configure(&mut s, &anton).unwrap();
    let mut h = harness(&env);
    settle(&mut h);
    assert_eq!(s.member(&anton.id).unwrap(), anton, "never switched silently");
    crate::dialogs::open_edit_member(h.state_mut(), &anton);
    settle(&mut h);
    h.get_by_label("Använd Claude Opus 5.6 för Anton").click();
    settle(&mut h);
    let now = s.member(&anton.id).unwrap();
    assert_eq!((now.provider, now.model.as_str(), &now.prompt), (Provider::Claude, "claude-opus-5-6", &anton.prompt));
    assert!(h.state().dialog.is_none(), "one click is enough");
    crate::dialogs::open_edit_member(h.state_mut(), &now);
    settle(&mut h);
    assert!(h.query_by_label("Använd Claude Opus 5.6 för Anton").is_none());
}

#[test]
fn desktop_search_opens_a_past_message_without_clearing_newer_replies() {
    for direct in [true, false] {
        let env = seed();
        let mut s = store(&env);
        let id = if direct {
            jarvis_core::assistant::ensure(&mut s, &env.dir).unwrap().id
        } else {
            env.team_id.clone()
        };
        // The harness draws the initial Home frame during construction. These
        // replies must arrive after that frame to exercise an unread search hit.
        let mut h = harness(&env);
        h.input_mut().focused = true;
        h.state_mut().go(Route::Settings(SettingsTab::General));
        let reply = if direct { jarvis_core::assistant::NAME } else { "lead" };
        s.post_display_message(&id, reply, USER, "Unique history marker").unwrap();
        s.post_display_message(&id, reply, EVERYONE, "Hidden history marker").unwrap();
        for n in 0..55 {
            s.post_display_message(&id, reply, USER, &format!("Next reply {n}")).unwrap();
        }
        h.state_mut().refresh();
        h.state_mut().idea = "A draft to keep".into();
        h.state_mut().search = "history marker".into();
        if !direct { h.state_mut().ui_for(&id).conversation = EVERYONE.into(); }
        h.run_steps(25);
        assert!(h.query_by_label_contains("Hidden history marker").is_none());
        assert_eq!(h.state().unread_for_user(&id).last().unwrap().text,"Next reply 54");
        h.get_by_label_contains("Unique history marker").click();
        h.run_steps(40);
        let hit = h.query_by_label("Unique history marker");
        assert!(hit.is_some(), "the selected message is missing for direct={direct}");
        let rect = hit.unwrap().rect();
        assert!(rect.top() >= 0. && rect.bottom() < 920.);
        // The overview at the right still lists the unread reply.
        assert!(h.query_all_by_label("Next reply 54").all(|n| n.rect().left() > 1160.), "the newest reply is drawn in the history");
        assert!(!h.state().unread_for_user(&id).is_empty());
        h.get_by_label("Senaste meddelandet").click();
        h.run_steps(40);
        assert!(h.query_all_by_label("Next reply 54").any(|n| n.rect().left() < 1160. && n.rect().bottom() < 920.));
        // A busy disk makes the read mark wait for a later frame.
        settle_until(&mut h, "read mark", |h| h.state().unread_for_user(&id).is_empty());
        assert_eq!(h.state().idea, "A draft to keep");
    }
}

#[test]
fn computer_settings_show_resource_queue_controls_and_missing_temp() {
    let env = seed();
    let mut h = harness(&env);
    h.set_size(egui::vec2(1500.0, 2300.0));
    h.state_mut().go(Route::Settings(SettingsTab::Computer));
    h.state_mut().refresh();
    settle(&mut h);
    h.get_by_label("Detaljer").click();
    settle(&mut h);

    // Resource modes and controls are present, and missing sensor temp shows "saknar mätvärde".
    assert!(h.query_by_label("Tyst").is_some(), "Quiet resource mode button");
    assert!(h.query_by_label("Balanserat").is_some(), "Balanced resource mode button");
    assert!(h.query_by_label("Prestanda").is_some(), "Performance resource mode button");
    assert!(h.query_by_label("Pausa allt tungt").is_some(), "Pause heavy button");
    assert!(h.query_by_label_contains("CPU saknar mätvärde").is_some(), "missing CPU temp label");
    assert!(
        h.query_all_by_label("Stoppa agent").count() >= 1,
        "Stop agent button for busy seeded worker"
    );

    // Click "Pausa allt tungt" -> switches to "Återuppta" and pauses heavy allocator jobs.
    h.get_by_label("Pausa allt tungt").click();
    settle(&mut h);
    assert!(h.state().sup.resource_status().paused_heavy, "heavy jobs must be paused");
    assert!(h.query_by_label("Återuppta").is_some(), "Resume button shown while paused");

    // Click "Återuppta" -> resumes heavy work.
    h.get_by_label("Återuppta").click();
    settle(&mut h);
    assert!(!h.state().sup.resource_status().paused_heavy, "heavy jobs must resume");

    // Switch mode to Prestanda -> persists in prefs and updates allocator.
    h.get_by_label("Prestanda").click();
    settle(&mut h);
    assert_eq!(h.state().prefs.resource_mode, jarvis_core::resources::ResourceMode::Performance);
    assert_eq!(h.state().sup.resource_status().mode, jarvis_core::resources::ResourceMode::Performance);
}


#[test]
fn text_fields_have_a_swedish_right_click_menu() {
    use egui::accesskit::Role;
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().go(Route::Team(env.team_id.clone()));
    settle(&mut h);
    h.state_mut().ui_for(&env.team_id).draft = "Hej teamet".into();
    settle(&mut h);
    let draft_id = egui::Id::unique(("composer", format!("team-{}", env.team_id)));

    // Right-click the text field: all four items are there, in Swedish.
    h.get_by_role(Role::MultilineTextInput).click_secondary();
    settle(&mut h);
    for item in ["Klipp ut", "Kopiera", "Klistra in", "Markera allt"] {
        assert!(h.query_all_by_label(item).next().is_some(), "missing {item}");
    }

    // Select all, then copy puts the whole text on the clipboard.
    h.get_by_label("Markera allt").click();
    settle(&mut h);
    h.get_by_role(Role::MultilineTextInput).click_secondary();
    settle(&mut h);
    // Every message has a button with the same name. The menu's own stands above "Klistra in".
    let menu = h.get_by_label("Klistra in").rect().left();
    h.get_all_by_label("Kopiera").find(|n| (n.rect().left() - menu).abs() < 1.).expect("Kopiera in the menu").click();
    h.step();
    assert!(
        h.output().platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(t) if t == "Hej teamet")),
        "copy did not reach the clipboard"
    );

    // Cut empties the field and copies what was selected.
    h.get_by_role(Role::MultilineTextInput).click_secondary();
    settle(&mut h);
    h.get_by_label("Klipp ut").click();
    h.step();
    assert!(h.state_mut().ui_for(&env.team_id).draft.is_empty(), "cut left the text behind");
    assert!(h.output().platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(t) if t == "Hej teamet")));

    // Paste asks the window for the clipboard, with the field focused.
    h.get_by_role(Role::MultilineTextInput).click_secondary();
    settle(&mut h);
    h.get_by_label("Klistra in").click();
    h.step();
    assert!(h.ctx.memory(|m| m.has_focus(draft_id)), "paste did not focus the field");
    assert!(
        h.output().viewport_output.values().any(|v| v.commands.iter().any(|c| matches!(c, egui::ViewportCommand::RequestPaste))),
        "paste did not ask for the clipboard"
    );
}

/// The graph zooms with the buttons and the scroll wheel, and resets to 100 %.
#[test]
fn graph_zoom_works_from_buttons_and_scroll() {
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().go(Route::Team(env.team_id.clone()));
    h.state_mut().layout.tab = TeamTab::Map;
    settle(&mut h);
    let id = env.team_id.clone();
    assert_eq!(h.state_mut().ui_for(&id).zoom(), 1.0);

    h.get_by_label("+").click();
    settle(&mut h);
    assert!(h.state_mut().ui_for(&id).zoom() > 1.0, "zoom in button");
    save(&mut h, "40-graf-zoom");

    h.get_by_label("125 %").click();
    settle(&mut h);
    assert_eq!(h.state_mut().ui_for(&id).zoom(), 1.0, "reset button");

    h.get_by_label("−").click();
    settle(&mut h);
    assert!(h.state_mut().ui_for(&id).zoom() < 1.0, "zoom out button");
    h.state_mut().ui_for(&id).reset_zoom();
    settle(&mut h);

    // Scrolling over the graph zooms it too.
    h.input_mut().events.push(egui::Event::PointerMoved(egui::pos2(560.0, 240.0)));
    h.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, 120.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(4);
    assert!(h.state_mut().ui_for(&id).zoom() > 1.0, "scroll up zooms in, got {}", h.state_mut().ui_for(&id).zoom());
}

/// Clicking an agent zooms into it: status, model, task, latest tool calls and messages.
#[test]
fn clicking_an_agent_zooms_in_and_shows_what_it_does() {
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().go(Route::Team(env.team_id.clone()));
    h.state_mut().layout.tab = TeamTab::Map;
    settle(&mut h);
    h.get_all_by_label("engine, Jobbar").next().unwrap().click();
    settle(&mut h);
    assert_eq!(h.state_mut().ui_for(&env.team_id).selected.clone().as_deref(), Some("engine"));
    for heading in ["Just nu", "Uppgift", "Senaste verktygsanrop", "Senaste meddelanden"] {
        assert!(h.query_by_label(heading).is_some(), "agent card is missing {heading}");
    }
    for text in [
        "Frame pacing at 144 Hz",
        "Redigerar src/render/frame.rs",
        "claude-sonnet-5-5",
        "Läser src/render/frame.rs",
        "Bra. Lägg till ett test",
    ] {
        assert!(h.query_all_by_label_contains(text).count() >= 1, "agent card is missing {text}");
    }
    save(&mut h, "41-agent-fokus");

    h.get_by_label("Stäng agentkortet").click();
    settle(&mut h);
    assert!(h.state_mut().ui_for(&env.team_id).selected.is_none());
    assert!(h.query_by_label("Senaste verktygsanrop").is_none(), "agent card should close");
}

/// Password and API-key fields have a menu without Kopiera and Klipp ut.
#[test]
fn password_fields_cannot_copy_or_cut_from_the_menu() {
    use egui::accesskit::Role;
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().dialog = Some(Dialog::AddKey { name: "DEEPSEEK_API_KEY".into(), value: "hemlig".into(), share: true });
    settle(&mut h);
    h.get_by_role(Role::PasswordInput).click_secondary();
    settle(&mut h);
    assert!(h.query_by_label("Klistra in").is_some(), "paste is allowed");
    assert!(h.query_by_label("Markera allt").is_some(), "select all is allowed");
    assert!(h.query_by_label("Kopiera").is_none(), "a secret must not be copyable");
    assert!(h.query_by_label("Klipp ut").is_none(), "a secret must not be cuttable");
}

/// The zoom buttons sit in a node-free corner, also when the agent card is open.
#[test]
fn zoom_controls_do_not_cover_any_graph_node() {
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().go(Route::Team(env.team_id.clone()));
    h.state_mut().layout.tab = TeamTab::Map;
    settle(&mut h);
    for card in [false, true] {
        if card {
            h.state_mut().ui_for(&env.team_id).selected = Some("netcode".into());
            settle(&mut h);
        }
        let controls = [
            h.get_by_label("+").rect(),
            h.get_by_label("−").rect(),
            h.get_by_label("100 %").rect(),
        ];
        for label in ["lead, Jobbar", "engine, Jobbar", "netcode, Väntar på ditt OK", "tester, Fel", "reviewer, Redo"] {
            for node in h.get_all_by_label(label) {
                let nr = node.rect();
                for c in controls {
                    assert!(!c.intersects(nr), "{label} at {nr:?} is covered by a zoom control at {c:?} (card={card})");
                }
            }
        }
    }
}

#[test]
fn desktop_older_backup_recovers_to_a_new_folder_without_switching_profiles() {
    let env = seed();
    let mut store = store(&env);
    let path = env.dir.join("jarvis.db");
    let backup = env.dir.join("jarvis.db.pre-v1.bak");
    let mut lead = store.lead(&env.team_id).unwrap();
    lead.prompt = "Keep the original project rules.".into();
    store.update_member(&lead).unwrap();
    let expected = store.tasks(&env.team_id).unwrap();
    let history = store.messages(&env.team_id, 100).unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    db.backup("main", &backup, rusqlite::backup::NO_PROGRESS).unwrap();
    drop(db);
    let archived = std::fs::read(&backup).unwrap();
    store.send_message(&env.team_id, USER, "lead", "Newer live message").unwrap();

    let mut h = harness(&env);
    h.state_mut().prefs.ui_language = "en".into();
    h.state_mut().go(Route::Settings(SettingsTab::About));
    settle(&mut h);
    let lookup = h.get_by_label("Database backups");
    lookup.click();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while h.query_by_label("Restore to a new folder").is_none() {
        assert!(std::time::Instant::now() < deadline, "backup not shown");
        h.step();
    }
    h.get_by_label("Restore to a new folder").scroll_to_me();
    h.run_steps(25);
    h.get_by_label("Restore to a new folder").click();
    while h.query_by_label("Restored database").is_none() {
        assert!(std::time::Instant::now() < deadline, "recovery did not finish");
        h.step();
    }
    let recovered: Vec<_> = std::fs::read_dir(&env.dir).unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.file_name().unwrap().to_string_lossy().starts_with("recovered-"))
        .collect();
    assert_eq!(recovered.len(), 1);
    let recovered = Store::open(&recovered[0].join("jarvis.db")).unwrap();
    let saved = recovered.tasks(&env.team_id).unwrap();
    assert_eq!(saved.len(), expected.len());
    assert!(saved.iter().zip(&expected).all(|(a,b)| a.id == b.id && a.status == b.status));
    assert_eq!(recovered.lead(&env.team_id).unwrap().prompt, lead.prompt);
    assert_eq!(recovered.messages(&env.team_id, 100).unwrap().len(), history.len());
    assert_eq!(std::fs::read(&backup).unwrap(), archived);
    assert_eq!(h.state().store.path(), path);
    assert_eq!(store.messages(&env.team_id, 100).unwrap().len(), history.len()+1);
    assert_eq!(h.state().sup.launched_teams(), vec![env.team_id.clone()]);
}

/// When the saved kit path changes elsewhere, the unfocused About field follows it.
#[test]
fn about_kit_field_follows_the_saved_setting() {
    use egui::accesskit::Role;
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().go(Route::Settings(SettingsTab::About));
    settle(&mut h);
    store(&env).set_meta("agent_kit_path", "R:/ny-mapp").unwrap();
    settle(&mut h);
    let shown = h
        .get_all_by_role(Role::TextInput)
        .find(|n| n.value().as_deref() == Some("R:/ny-mapp"))
        .or_else(|| h.get_all_by_role(Role::TextInput).find(|n| n.value().as_deref().is_some_and(|v| !v.is_empty())))
        .expect("kit field");
    assert_eq!(shown.value().as_deref(), Some("R:/ny-mapp"), "About must show the latest saved kit path, not a frozen draft");
}

/// Typing in the agent kit folder must not write the setting or reapply on every key; only
/// when the field loses focus or the menu changes it.
#[test]
fn typing_in_the_kit_folder_does_not_save_on_every_key() {
    use egui::accesskit::Role;
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().go(Route::Settings(SettingsTab::About));
    settle(&mut h);
    assert!(store(&env).get_meta("agent_kit_path").is_none(), "starts unset");
    let kit_value = |h: &Harness<'static, JarvisApp>| {
        h.get_by_role_and_label(Role::TextInput, "Mapp med profiler:").value().unwrap_or_default()
    };
    assert_eq!(kit_value(&h), h.state().agent_kit_path());
    h.get_by_role_and_label(Role::TextInput, "Mapp med profiler:").focus();
    settle(&mut h);
    h.input_mut().events.push(egui::Event::Text("Q".into()));
    settle(&mut h);
    let shown = kit_value(&h);
    assert!(shown.contains('Q'), "the typed letter must actually land in the About kit field: {shown:?}");
    assert!(store(&env).get_meta("agent_kit_path").is_none(), "typing must not write the setting on each key");

    // The new-team dialog must not reload the kit profile on every key either.
    crate::dialogs::open_new_team_with(h.state_mut(), crate::dialogs::Source::Kit);
    if let Some(Dialog::NewTeam(st)) = &mut h.state_mut().dialog {
        st.kit_path = "R:/finns-inte".into();
        st.kit_profile = "profil".into();
    }
    settle(&mut h);
    h.get_all_by_value("R:/finns-inte").next().expect("kit path field").focus();
    settle(&mut h);
    h.input_mut().events.push(egui::Event::Text("x".into()));
    settle(&mut h);
    match &h.state().dialog {
        Some(Dialog::NewTeam(st)) => {
            assert!(st.kit_path.ends_with('x'), "text was typed into the kit path: {}", st.kit_path);
            assert!(st.error.is_none(), "typing reloaded the kit profile and set an error: {:?}", st.error);
        }
        _ => panic!("new team dialog closed"),
    }
}

mod attention;
mod button_audit;
mod changes;
mod time_machine;
mod two;
mod rights;
mod claude_import;
mod night;
mod point;
mod recipes;
mod threads;

#[test]
fn a_busy_database_never_freezes_the_subscriptions_page() {
    let env = seed();
    let s = seed_accounts(&env);
    let mut h = harness(&env);
    h.set_size(egui::vec2(1500.0, 2300.0));
    h.state_mut().refresh();
    h.state_mut().go(Route::Accounts);
    settle(&mut h);
    let other = rusqlite::Connection::open(env.dir.join("jarvis.db")).unwrap();
    let click = |h: &mut Harness<'static, JarvisApp>, name: &str| {
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let start = std::time::Instant::now();
        h.get_by_label(name).click();
        h.run_steps(2);
        let waited = start.elapsed();
        other.execute_batch("ROLLBACK").unwrap();
        // The connection's own waiting time is ten seconds.
        assert!(waited < std::time::Duration::from_secs(5), "{name} held the window for {waited:?}");
    };
    for name in ["Pausa: Claude Code Standard", "Codex: Aldrig", "Min ordning", "Jag har återställt kontot på claude.ai"] {
        click(&mut h, name);
    }
    assert!(!jarvis_core::account_choice::AccountChoice::load(&s).is_paused(Provider::Claude, None), "a change that failed was saved");
    h.get_by_label("Min ordning").click();
    settle(&mut h);
    click(&mut h, "Använd tidigare: Codex Studio");
    h.get_by_label("Detaljer: Codex Studio").click();
    settle(&mut h);
    h.get_by_label("Byt namn").click();
    settle(&mut h);
    click(&mut h, "Spara");
}

/// The owner's name is saved while it is written. Letters that meet a busy database stay in the
/// field, and are saved when it is free.
#[test]
fn the_owners_name_stays_in_its_field_while_the_database_is_busy() {
    use egui::accesskit::Role;
    let env = seed();
    let s = store(&env);
    let mut h = harness(&env);
    h.state_mut().go(Route::Settings(SettingsTab::General));
    settle(&mut h);
    h.get_by_role_and_label(Role::TextInput, "Namn").focus();
    h.run_steps(2);
    // As in the real window. Without it the first try waits until the click is given up.
    h.state_mut().store.wait_at_most(Some(jarvis_core::store::CLICK_WAIT));
    let other = rusqlite::Connection::open(env.dir.join("jarvis.db")).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    for letters in ["Al", "ex"] {
        h.get_by_role_and_label(Role::TextInput, "Namn").type_text(letters);
        h.run_steps(2);
    }
    let shown = |h: &Harness<'static, JarvisApp>| h.get_by_role_and_label(Role::TextInput, "Namn").value().unwrap_or_default();
    assert_eq!(shown(&h), "Alex");
    assert_eq!(s.get_meta("user_name"), None);
    other.execute_batch("ROLLBACK").unwrap();
    settle_until(&mut h, "the name", |_| s.get_meta("user_name").as_deref() == Some("Alex"));
    assert_eq!(shown(&h), "Alex");
    assert!(h.state().toasts.iter().all(|t| t.kind != crate::app::ToastKind::Error), "nothing failed");
}

/// Counts how often the page asks for everything.
struct Counted(crate::accounts::Connected, std::rc::Rc<std::cell::Cell<usize>>);

impl crate::accounts::rules::AccountRules for Counted {
    fn view(&self, s: &Store) -> crate::accounts::rules::View { self.1.set(self.1.get() + 1); self.0.view(s) }
    fn set_automatic(&self, s: &Store, on: bool) -> anyhow::Result<()> { self.0.set_automatic(s, on) }
    fn set_permission(&self, s: &Store, id: &str, p: crate::accounts::rules::Permission) -> anyhow::Result<()> { self.0.set_permission(s, id, p) }
    fn set_limit(&self, s: &Store, id: &str, d: Option<f64>) -> anyhow::Result<()> { self.0.set_limit(s, id, d) }
    fn remove(&self, s: &Store, id: &str) -> anyhow::Result<()> { self.0.remove(s, id) }
}

#[test]
fn the_subscriptions_page_reads_the_database_only_after_a_change() {
    let env = seed();
    let (s, mut h) = two_claude_accounts(&env);
    let reads = std::rc::Rc::new(std::cell::Cell::new(0));
    let rules = Counted(crate::accounts::Connected(h.state().sup.clone()), reads.clone());
    h.state_mut().account_rules = Some(std::rc::Rc::new(rules));
    let start = now_ms();
    h.run_steps(40);
    let allowed = 2 + ((now_ms() - start) / 1_000) as usize;
    assert!(reads.get() <= allowed, "{} readings in 40 idle frames", reads.get());
    let before = reads.get();
    jarvis_core::account_choice::set_paused(&s, Provider::Claude, Some("second"), true).unwrap();
    h.run_steps(2);
    assert!(reads.get() > before && h.query_by_label_contains("Återuppta: Claude Code Konto 2").is_some(), "the page kept an old answer");
}

#[test]
fn two_accounts_with_one_sign_in_are_not_counted_as_extra_room() {
    let env = seed();
    let (_s, mut h) = two_claude_accounts(&env);
    let sign_in = |h: &mut Harness<'static, JarvisApp>, id: &str, who: &str| {
        h.state().readiness.lock().unwrap().get_mut(&format!("claude:{id}")).unwrap().login = jarvis_core::readiness::Login::SignedIn(who.into());
    };
    let note = "Samma inloggning som Standard. De delar på gränserna, så kontot ger inget extra utrymme.";
    // The name of a plan is not an address.
    assert!(h.query_by_label(note).is_none() && h.query_by_label_contains("2 av 2 konton").is_some());
    sign_in(&mut h, "", "One@example.com");
    sign_in(&mut h, "second", "two@example.com");
    h.run_steps(2);
    assert!(h.query_by_label(note).is_none());
    sign_in(&mut h, "second", "one@example.com");
    h.run_steps(2);
    assert_eq!(h.query_all_by_label(note).count(), 1);
    assert!(h.query_by_label_contains("1 av 1 konton").is_some(), "one sign-in was counted twice");
    save(&mut h, "35-samma-inloggning");
}

#[test]
fn replacing_the_usual_sign_in_is_explained_before_the_window_opens() {
    let env = seed();
    let (_s, mut h) = two_claude_accounts(&env);
    h.get_by_label("Detaljer: Claude Code Standard").click();
    settle(&mut h);
    h.get_by_label("Logga in…").click();
    settle(&mut h);
    assert!(h.query_by_label_contains("Byta inloggning för Claude Code?").is_some(), "the sign-in started without a warning");
    assert!(h.query_by_label_contains("även när du använder det utanför Anton").is_some());
    save(&mut h, "36-byt-inloggning");
    h.get_by_label("Avbryt").click();
    settle(&mut h);
    assert!(h.query_by_label("Byta inloggning för Claude Code?").is_none());
}

#[test]
fn a_new_key_is_not_shared_until_the_owner_says_so() {
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().go(Route::Settings(SettingsTab::Keys));
    settle(&mut h);
    h.get_all_by_label_contains("Lägg till nyckel").next().unwrap().click();
    settle(&mut h);
    assert!(matches!(h.state().dialog, Some(Dialog::AddKey { share: false, .. })), "the box was ticked beforehand");
}

#[test]
fn only_the_account_field_makes_the_account_the_owners_choice() {
    use crate::dialogs::MemberDraft;
    let env = seed();
    let mut s = seed_accounts(&env);
    jarvis_core::assistant::ensure(&mut s, &env.dir).unwrap();
    let mut anton = s.member_by_name(jarvis_core::assistant::ID, jarvis_core::assistant::NAME).unwrap().unwrap();
    (anton.provider, anton.model, anton.account_id) = (Provider::Claude, "opus".into(), Some("job".into()));
    s.update_member(&anton).unwrap();
    let engine = s.member_by_name(&env.team_id, "engine").unwrap().unwrap();
    assert_eq!(engine.account_id.as_deref(), Some("job"));
    let mut h = harness(&env);
    let mut save_again = |m: &Member, was: serde_json::Value, pick: Option<&str>| {
        // Anton moved the agent here, so the account does not count as chosen yet.
        let key = format!("account_home:{}", m.id);
        let now = serde_json::json!({"provider": m.provider, "model": m.model, "effort": m.effort, "account": m.account_id});
        s.set_meta(&key, &serde_json::json!({"was": was, "now": now}).to_string()).unwrap();
        h.state_mut().refresh();
        h.state_mut().dialog = Some(Dialog::EditMember(MemberDraft { member: m.clone(), is_new: false, opened: m.clone(), account_picked: false }));
        settle(&mut h);
        if let Some(name) = pick {
            let shows = |text: Option<String>| text.is_some_and(|text| text.contains(name.trim_start_matches("\u{E4C2} ")));
            h.get_all_by_role(egui::accesskit::Role::ComboBox).find(|n| shows(n.value()) || shows(egui_kittest::kittest::NodeT::accesskit_node(n).label())).unwrap().click();
            settle(&mut h);
            h.get_by_label(name).click();
            settle(&mut h);
        }
        h.get_by_label("Spara").click();
        settle(&mut h);
        assert!(h.state().dialog.is_none(), "{} was not saved", m.name);
        s.get_meta(&key).is_none()
    };
    for m in [&engine, &anton] {
        let was = serde_json::json!({"provider": m.provider, "model": m.model, "effort": m.effort, "account": null});
        assert!(!save_again(m, was.clone(), None), "saving {} for another reason pinned the account", m.name);
        assert!(save_again(m, was, Some("\u{E4C2} Jobb")), "{} still counted as moved by Anton", m.name);
    }
    // The same for a temporary change of service.
    let moved = Member { account_id: None, ..engine };
    s.update_member(&moved).unwrap();
    let was = serde_json::json!({"provider": "codex", "model": "gpt-6.3", "effort": moved.effort, "account": null});
    assert!(!save_again(&moved, was, None));
}

#[test]
fn choices_that_cannot_be_read_can_be_reset_without_allowing_bills() {
    use jarvis_core::account_choice::AccountChoice;
    use jarvis_core::service_rules::{set_mode, Mode, Rules, Scope, Service};
    let env = seed();
    let (s, mut h) = two_claude_accounts(&env);
    assert!(h.query_by_label("Återställ mina val").is_none(), "shown although nothing is wrong");
    let reset = |h: &mut Harness<'static, JarvisApp>, answer: &str| {
        settle(h);
        assert!(h.query_by_label_contains("går inte att läsa, så arbetet väntar").is_some());
        h.get_by_label("Återställ mina val").click();
        settle(h);
        save(h, "37-aterstall-val");
        h.get_by_label(answer).click();
        settle(h);
    };
    s.set_meta("service_rules", "{broken").unwrap();
    s.set_meta("account_choice", "{broken").unwrap();
    reset(&mut h, "Avbryt");
    assert_eq!(s.get_meta("service_rules").as_deref(), Some("{broken"));
    reset(&mut h, "Återställ");
    let mode = |service| Rules::load(&s).verdict(&[Scope::All], service).mode;
    assert_eq!((mode(Service::Claude), mode(Service::OtherApi)), (Mode::Automatic, Mode::Never), "a lost rule opened something that is billed");
    assert_eq!(serde_json::from_str::<AccountChoice>(&s.get_meta("account_choice").unwrap()).unwrap(), AccountChoice::default());
    assert!(h.query_by_label("Återställ mina val").is_none());
    // Only the part that is broken is reset.
    set_mode(&s, &Scope::All, Service::Codex, Some(Mode::Never)).unwrap();
    s.set_meta("account_choice", "{broken").unwrap();
    reset(&mut h, "Återställ");
    assert_eq!(mode(Service::Codex), Mode::Never, "a readable rule was removed");
}

/// Invented answers that use everything an answer can hold.
const ANSWER: &str = r#"## Why the build is slow

The shader step takes **40 of 52 seconds**. It runs *every time*, even when ~~nothing~~ only `README.md` changed. The [cache guide](https://docs.example.com/cache) explains the fix.

1. Read the file list once
2. Compare it with the last build
   - Same list: skip the step
   - New list: build **only** what changed
3. Save the result

| Step | Before | After | Note |
|:-----|-------:|------:|:----:|
| Shaders | 40 s | 3 s | `cached` |
| Link | 9 s | 9 s | same |
| Pack | 3 s | 2 s | see [log](https://ci.example.com/run/81) |

> The numbers come from three runs on the same computer.
> > The first run was left out.

```rust
/// Reads the cached shader, or builds it.
fn shader(path: &Path, cache: &mut Cache) -> Result<Shader> {
    let key = hash(path)?; // 64 bits
    if let Some(found) = cache.get(key) { return Ok(found.clone()); }
    let built = compile(path, "vs_6_0")?;
    cache.insert(key, built.clone());
    Ok(built)
}
```

---

### Next step

Run it once with `--cold` 🚀 and tell me the time. Read [shop.example.com](https://other.example.net/login) before you sign in anywhere, and look in [the log](file:///R:/logs/build.txt)."#;

#[test]
fn answers_are_drawn_as_formatted_text() {
    let env = seed();
    let team = seed_jarvis(&env);
    store(&env).post_display_message(&team, "Anton", USER, ANSWER).unwrap();
    let mut h = harness(&env);
    h.set_size(egui::vec2(1500., 1900.));
    h.state_mut().dirty = true;
    settle(&mut h);
    save(&mut h, "31-svar");
    // The heading without its signs, and one cell of the table.
    for text in ["Why the build is slow", "Shaders"] { h.get_by_label(text); }
    let link = h.get_by_role_and_label(egui::Role::Link, "cache guide");
    link.click();
    settle(&mut h);
    let opened = crate::answer::OPENED.with_borrow_mut(std::mem::take);
    assert_eq!(opened, ["https://docs.example.com/cache"], "the window did not open the link");
    h.state_mut().theme = crate::theme::ThemeChoice::Dark;
    save(&mut h, "31-svar-mork");
    h.state_mut().theme = crate::theme::ThemeChoice::Light;
    h.set_size(egui::vec2(760., 2300.));
    save(&mut h, "31-svar-smal");
    store(&env).post_display_message(&team, "Anton", USER, "## مرحبا بالعالم\n\nهذا نص **عربي** مع `code` ورابط [الدليل](https://docs.example.com/ar) في الجملة.\n\n1. الخطوة الأولى\n2. الخطوة الثانية\n\n| الاسم | الوقت |\n|---|---|\n| بناء | 12 |\n\n## 日本語と绘文字\n\nこれは**「重要」**です 👩‍💻 🎉 한국어 हिन्दी\n\n```\nunfinished code").unwrap();
    h.state_mut().dirty = true;
    h.set_size(egui::vec2(1500., 1100.));
    settle(&mut h);
    save(&mut h, "31-svar-sprak");
}
