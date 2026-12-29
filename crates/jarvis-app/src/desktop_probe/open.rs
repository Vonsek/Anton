//! Opens a large made-up profile in a fresh process and reports the start, the idle cost and the memory.
//! `profile DIR THREADS MESSAGES` writes it, `open DIR SECONDS home|chat front|behind LAUNCHED` measures it.
use super::*;
use jarvis_core::{model::{LogKind, USER}, threads};

const LOGS: usize = 600;

/// Every eighth message is a long answer with a heading, a list and code.
fn text(i: usize) -> String {
    let line = "The build reads the **current** settings from `settings.json` and keeps the old file until the new one is complete. ";
    match i % 8 {
        0 | 2 | 6 => format!("Can you look at step {i} again?"),
        3 => format!("## Result {i}\n\n{}\n- First point\n- Second point with `code`\n\n```\n{}```\n{}",
            line.repeat(12), "let value = read(path)?;\n".repeat(20), line.repeat(18)),
        _ => format!("{i}: {}", line.repeat(4)),
    }
}

/// No AI service can be found from here, so nothing the profile holds can start one.
fn supervisor(dir: &Path) -> Supervisor {
    let missing = dir.join("unavailable-provider");
    let sup = Supervisor::new(dir.join("jarvis.db"), dir.into(), dir.join("unavailable-mcp"),
        Arc::new(move |_| Some(CliCommand { program: missing.clone(), prefix_args: vec![] })));
    sup.use_single_voice();
    sup
}

pub fn profile(dir: &Path, count: usize, messages: usize) -> Result<()> {
    ensure!(!dir.join("jarvis.db").exists(), "The folder already has a profile");
    std::fs::create_dir_all(dir)?;
    let mut store = Store::open(&dir.join("jarvis.db"))?;
    assistant::ensure(&mut store, dir)?;
    let mut ids = vec![assistant::ID.to_owned()];
    for n in 0..count {
        ids.push(threads::create(&mut store, dir, &format!("Thread {n} about the import"), None)?.id);
    }
    let mut db = Connection::open(dir.join("jarvis.db"))?;
    db.execute_batch("PRAGMA synchronous=OFF")?;
    let start = now_ms() - 60 * 86_400_000;
    for id in &ids {
        let tx = db.transaction()?;
        for i in 0..messages {
            let (from, to) = if i % 2 == 0 { (USER, assistant::NAME) } else { (assistant::NAME, USER) };
            tx.execute("INSERT INTO messages(id,team_id,sender,recipient,text,created_at) VALUES(?1,?2,?3,?4,?5,?6)",
                params![format!("{id}-{i}"), id, from, to, text(i), start + i64::try_from(i)? * 60_000])?;
        }
        for i in 0..LOGS {
            let kind = if i % 2 == 0 { LogKind::Tool } else { LogKind::ToolResult };
            tx.execute("INSERT INTO logs(team_id,member,kind,text,created_at) VALUES(?1,?2,?3,?4,?5)",
                params![id, assistant::NAME, kind.as_str(), "x".repeat(300), start + i64::try_from(i)?])?;
        }
        tx.commit()?;
    }
    for id in &ids { jarvis_core::receipts::Receipt::record(&store, id, None)?; }
    println!("{}", serde_json::json!({ "threads": count, "messages": messages, "bytes": std::fs::metadata(dir.join("jarvis.db"))?.len() }));
    Ok(())
}

#[cfg(windows)]
fn since_process_start() -> Result<Duration> {
    use windows_sys::Win32::{Foundation::FILETIME, System::Threading::{GetCurrentProcess, GetProcessTimes}};
    let [mut start, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: the pseudo-handle is always valid and the four results are owned here.
    ensure!(unsafe { GetProcessTimes(GetCurrentProcess(), &mut start, &mut end, &mut kernel, &mut user) } != 0, "No process times");
    let ticks = u64::from(start.dwHighDateTime) << 32 | u64::from(start.dwLowDateTime);
    let started = std::time::UNIX_EPOCH + Duration::from_micros(ticks / 10 - 11_644_473_600_000_000);
    Ok(std::time::SystemTime::now().duration_since(started)?)
}

#[cfg(windows)]
fn handles() -> u32 {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};
    let mut count = 0;
    // SAFETY: the pseudo-handle is always valid and the result is owned here.
    unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut count) };
    count
}

struct Opened {
    app: JarvisApp,
    route: Route,
    front: bool,
    seconds: u64,
    first: Option<Instant>,
    frames: usize,
    draws: Vec<u128>,
    before: Option<(Instant, u64, usize, u32)>,
    report: serde_json::Value,
}

/// The start itself, fonts and the first views are left out of the idle figures.
const SETTLE: Duration = Duration::from_secs(6);

impl eframe::App for Opened {
    fn raw_input_hook(&mut self, _: &egui::Context, input: &mut egui::RawInput) {
        input.events.clear();
        input.dropped_files.clear();
        input.hovered_files.clear();
        // The measuring window stays behind the owner's windows, so it is only told that it is in front.
        input.focused = self.front;
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let begin = Instant::now();
        self.app.frame(ui);
        let first = *self.first.get_or_insert_with(|| {
            self.report["first_frame_ms"] = (since_process_start().unwrap_or_default().as_secs_f64() * 1000.).into();
            self.app.welcome = None;
            self.app.go(self.route.clone());
            begin
        });
        if first.elapsed() < SETTLE { return; }
        self.draws.push(begin.elapsed().as_micros());
        self.frames += 1;
        #[cfg(windows)]
        if let Ok((bytes, ticks)) = diagnostics::process() {
            let Some((at, old, frames, old_handles)) = self.before else {
                self.before = Some((Instant::now(), ticks, self.frames, handles()));
                return;
            };
            if at.elapsed() < Duration::from_secs(self.seconds) { return; }
            let time = at.elapsed().as_secs_f64();
            self.draws.sort_unstable();
            self.report["frames_per_second"] = ((self.frames - frames) as f64 / time).into();
            self.report["percent_of_one_core"] = ((ticks - old) as f64 / 100_000. / time).into();
            self.report["frame_p50_us"] = (self.draws[self.draws.len() / 2] as u64).into();
            self.report["frame_p99_us"] = (self.draws[self.draws.len() * 99 / 100] as u64).into();
            self.report["private_mib"] = (bytes / 1_048_576).into();
            self.report["handles"] = serde_json::json!([old_handles, handles()]);
            println!("{}", self.report);
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            self.before = Some((Instant::now() + Duration::from_secs(3600), 0, 0, 0));
        }
    }
}

pub fn open(dir: PathBuf, seconds: u64, page: &str, front: bool, launched: usize) -> Result<()> {
    let mut report = serde_json::json!({ "page": page, "front": front, "launched": launched });
    report["main_ms"] = (since_process_start()?.as_secs_f64() * 1000.).into();
    let mut at = Instant::now();
    let mut step = |report: &mut serde_json::Value, name: &str| {
        report[name] = (at.elapsed().as_micros() as f64 / 1000.).into();
        at = Instant::now();
    };
    motion::init();
    let path = dir.join("jarvis.db");
    let ids: Vec<_> = Store::open(&path)?.workspaces()?.into_iter().map(|t| t.id).collect();
    step(&mut report, "open_store_ms");
    let sup = supervisor(&dir);
    sup.recover()?;
    step(&mut report, "recover_ms");
    let route = if page == "home" { Route::Home } else { Route::Team(ids.last().ok_or_else(|| anyhow!("No thread"))?.clone()) };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("Anton · Local UI test").with_active(false)
            .with_window_level(egui::WindowLevel::AlwaysOnBottom).with_inner_size([1500., 920.]),
        persistence_path: Some(dir.join("ui.ron")),
        dithering: true,
        ..Default::default()
    };
    eframe::run_native("Anton local UI test", options, Box::new(move |cc| {
        step(&mut report, "window_ms");
        let mut app = JarvisApp::headless(&cc.egui_ctx, dir, sup.clone())?;
        step(&mut report, "app_ms");
        app.prefs.voice_input = false;
        app.prefs.voice_conversation = false;
        app.prefs.self_install = false;
        app.prefs.phone_push = false;
        app.prefs.ui_language = "en".into();
        app.start_snapshot_reader(&cc.egui_ctx)?;
        for id in ids.iter().take(launched) { sup.launch(id, LaunchOptions::default())?; }
        step(&mut report, "launch_ms");
        // The same loop as in main.rs, without the watcher for limits, which asks the services.
        let (ctx, work, pulse) = (cc.egui_ctx.clone(), sup.subscribe_work(), engine::Pulse::default());
        std::thread::spawn(move || loop {
            let wait = pulse.step(|| sup.tick());
            ctx.request_repaint();
            std::thread::sleep(wait);
            if let Err(mpsc::RecvTimeoutError::Disconnected) = work.recv_timeout(Duration::from_millis(300)) { break; }
        });
        Ok(Box::new(Opened { app, route, front, seconds, first: None, frames: 0, draws: vec![], before: None, report }))
    })).map_err(|e| anyhow!("{e}"))
}
