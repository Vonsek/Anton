//! Native window, real snapshot reader and synthetic load only.
//! Never starts the production ticker, model CLI, phone listener or updater.
#![allow(dead_code)] // The alternate entry point intentionally leaves production services dormant.

include!("desktop_modules.rs");

use anyhow::{anyhow, ensure, Result};
use app::{JarvisApp, Route, TeamTab};
use jarvis_core::{
    assistant,
    model::{new_id, now_ms, Member, PermissionMode, Provider, RunStatus, Team},
    providers::CliCommand,
    store::Store,
    supervisor::{LaunchOptions, Supervisor},
};
use rusqlite::{params, Connection};
use std::{
    path::{Path, PathBuf},
    sync::{mpsc, Arc},
    time::{Duration, Instant},
};

#[path = "desktop_probe/open.rs"]
mod open;

const TEAMS: usize = 6;
const TASKS: usize = 1_500;
const MESSAGES: usize = 10_000;
const VIEWS: [&str; 5] = ["welcome", "home", "conversation", "board", "map"];

fn seed(dir: &Path) -> Result<(Supervisor, Vec<String>)> {
    let path = dir.join("jarvis.db");
    let mut store = Store::open(&path)?;
    let unavailable = dir.join("unavailable-provider");
    let sup = Supervisor::new(
        path.clone(),
        dir.into(),
        dir.join("unavailable-mcp"),
        Arc::new(move |_| {
            Some(CliCommand {
                program: unavailable.clone(),
                prefix_args: vec![],
            })
        }),
    );
    sup.use_single_voice();
    assistant::ensure(&mut store, dir)?;
    let mut ids = Vec::new();
    let mut db = Connection::open(path)?;
    for index in 0..TEAMS {
        let root = dir.join(format!("project-{index}"));
        std::fs::create_dir(&root)?;
        let team = Team {
            id: new_id(),
            name: format!("Project {}", index + 1),
            description: String::new(),
            project_path: root.display().to_string(),
            created_at: now_ms(),
            permission_mode: PermissionMode::Ask,
            isolate_plugins: true,
        };
        let members = ["lead", "developer", "reviewer"].map(|name| {
            let mut member = Member::new(&team.id, name, name == "lead");
            member.provider = Provider::OpenCode;
            member.model = jarvis_core::adaptive::FLASH.into();
            member
        });
        store.create_team(&team, &members)?;
        sup.launch(&team.id, LaunchOptions::default())?;
        for member in &members {
            store.update_runtime(&member.id, |rt| {
                rt.status = RunStatus::Working;
                rt.activity = "Checking the latest changes".to_owned();
            })?;
        }
        let tx = db.transaction()?;
        tx.execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<?2)
             INSERT INTO tasks(id,team_id,number,title,description,status,assignee,created_by,created_at,updated_at)
             SELECT ?1||'-task-'||i,?1,i,'Review item '||i,hex(zeroblob(128)),
                 CASE WHEN i<4 THEN 'in_progress' ELSE 'done' END,'developer','lead',i,i FROM n",
            params![team.id,i64::try_from(TASKS)?],
        )?;
        tx.commit()?;
        ids.push(team.id);
    }
    for id in ids.iter().map(String::as_str).chain([assistant::ID]) {
        let lead = if id == assistant::ID {
            assistant::NAME
        } else {
            "lead"
        };
        db.execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<?2)
             INSERT INTO messages(id,team_id,sender,recipient,text,created_at)
             SELECT ?1||'-msg-'||i,?1,?3,'user','Spot check '||i||' is ready for review.',?4+i FROM n",
            params![id,i64::try_from(MESSAGES)?,lead,now_ms()-60_000],
        )?;
    }
    ensure!(sup.launched_teams().len() == TEAMS, "Missing test team");
    Ok((sup, ids))
}

// Periodic contention uses real SQLite locks, never sleeps on the render thread.
fn writer(path: PathBuf, ids: Vec<String>, stop: mpsc::Receiver<()>) -> Result<(usize, usize)> {
    let mut db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(3))?;
    let (mut writes, mut locks) = (0, 0);
    while matches!(
        stop.recv_timeout(Duration::from_millis(220)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ) {
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if writes % 20 == 10 {
            std::thread::sleep(Duration::from_millis(750));
            locks += 1;
        }
        let id = &ids[writes % ids.len()];
        tx.execute(
            "INSERT INTO messages(id,team_id,sender,recipient,text,created_at)
             VALUES(?1,?2,'lead','user',?3,?4)",
            params![new_id(), id, format!("Update {}", writes), now_ms()],
        )?;
        tx.commit()?;
        writes += 1;
    }
    Ok((writes, locks))
}

#[derive(Default)]
struct Capture {
    frames: Vec<(u64, &'static str, u128, u128)>,
    samples: Vec<(u128, usize, u64)>,
    ui_resources: Vec<(u128, usize, usize, usize)>,
    slow_draws: Vec<(u64, Vec<(&'static str, u128)>)>,
    capture_capacity: usize,
    finished: bool,
    error: Option<String>,
}

impl Capture {
    fn for_duration(seconds: u64) -> Result<Self> {
        // Charge the measurement buffer to the initial reading. Growing a
        // dynamic frame log mid-run would look like application memory growth.
        let seconds = usize::try_from(seconds)?;
        let mut frames = vec![(0, "", 0, 0); seconds * 180 + 1];
        frames.clear();
        Ok(Self {
            capture_capacity: frames.capacity(),
            frames,
            samples: Vec::with_capacity(seconds + 1),
            ui_resources: Vec::with_capacity(seconds + 1),
            ..Default::default()
        })
    }

    fn sample_ui(&mut self, ctx: &egui::Context, at: u128) {
        let objects = ctx.data(|d| d.len());
        let manager = ctx.tex_manager();
        let textures = manager.read();
        let bytes = textures
            .allocated()
            .map(|(_, item)| item.bytes_used())
            .sum();
        self.ui_resources
            .push((at, objects, textures.num_allocated(), bytes));
    }
}

struct Probe {
    app: JarvisApp,
    team: String,
    capture: Capture,
    done: mpsc::Sender<Capture>,
    start: Instant,
    duration: Duration,
    phase: Option<usize>,
    last_frame: Option<u64>,
}

impl eframe::App for Probe {
    fn raw_input_hook(&mut self, _: &egui::Context, input: &mut egui::RawInput) {
        input.events.clear();
        input.dropped_files.clear();
        input.hovered_files.clear();
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let begin = Instant::now();
        let elapsed = begin.duration_since(self.start);
        let at = elapsed.as_micros();
        let frame = ui.ctx().cumulative_frame_nr();
        if self.last_frame != Some(frame) {
            self.last_frame = Some(frame);
            let phase = usize::try_from((elapsed.as_secs() / 5) % 5).expect("phase in 0..5");
            if self.phase != Some(phase) {
                self.phase = Some(phase);
                self.app.welcome = (phase == 0).then(|| welcome::WelcomeState::new(None));
                self.app.go(if phase <= 1 {
                    Route::Home
                } else {
                    Route::Team(self.team.clone())
                });
                self.app.layout.tab = match phase {
                    3 => TeamTab::Tasks,
                    4 => TeamTab::Map,
                    _ => TeamTab::Conversation,
                };
            }
            if self
                .capture
                .samples
                .last()
                .is_none_or(|(t, _, _)| at - t >= 1_000_000)
            {
                #[cfg(windows)]
                match diagnostics::process() {
                    Ok((bytes, ticks)) => {
                        self.capture.samples.push((at, bytes, ticks));
                        self.capture.sample_ui(ui.ctx(), at);
                    }
                    Err(err) => self.capture.error = Some(err.to_string()),
                }
            }
        }
        self.app.frame(ui);
        let view = VIEWS[self.phase.expect("initialized before the first draw")];
        let draw = begin.elapsed().as_micros();
        self.capture.frames.push((frame, view, at, draw));
        if draw >= 33_000 {
            self.capture.slow_draws.push((frame, self.app.services.diagnostics.phases.clone()));
        }
        if elapsed >= self.duration || self.capture.error.is_some() {
            self.capture.finished = elapsed >= self.duration;
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        self.app.on_exit(gl);
        if self.done.send(std::mem::take(&mut self.capture)).is_err() {
            eprintln!("Probe receiver disconnected");
        }
    }
}

fn main() -> Result<()> {
    ensure!(cfg!(windows), "Native process sampling requires Windows");
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["profile", dir, threads, messages] => return open::profile(dir.as_ref(), threads.parse()?, messages.parse()?),
        ["open", dir, seconds, page, place, launched] =>
            return open::open(dir.into(), seconds.parse()?, page, place == "front", launched.parse()?),
        _ => {}
    }
    let seconds = std::env::args()
        .nth(1)
        .ok_or_else(|| anyhow!("Pass a duration in seconds"))?
        .parse::<u64>()?;
    ensure!(
        (25..=1800).contains(&seconds),
        "Valid duration is 25 to 1800 seconds"
    );
    motion::init();
    let root = tempfile::Builder::new().prefix("anton-probe-").tempdir()?;
    let dir = root.path().to_path_buf();
    let (sup, ids) = seed(&dir)?;
    let team = ids[0].clone();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Anton · Local UI test")
            .with_active(false)
            .with_window_level(egui::WindowLevel::AlwaysOnBottom)
            .with_inner_size([1500., 920.]),
        persistence_path: Some(dir.join("ui.ron")),
        dithering: true,
        ..Default::default()
    };
    let (stop, signal) = mpsc::channel();
    let path = dir.join("jarvis.db");
    let writer = std::thread::spawn(move || writer(path, ids, signal));
    let (done, results) = mpsc::channel();
    let result = eframe::run_native(
        "Anton local UI test",
        options,
        Box::new(move |cc| {
            let mut app = JarvisApp::headless(&cc.egui_ctx, dir, sup)?;
            app.prefs.voice_input = false;
            app.prefs.voice_conversation = false;
            app.prefs.self_install = false;
            app.prefs.phone_push = false;
            app.prefs.ui_language = "en".into();
            app.start_snapshot_reader(&cc.egui_ctx)?;
            Ok(Box::new(Probe {
                app,
                team,
                capture: Capture::for_duration(seconds)?,
                done,
                start: Instant::now(),
                duration: Duration::from_secs(seconds),
                phase: None,
                last_frame: None,
            }))
        }),
    );
    drop(stop);
    let (writes, locks) = writer.join().map_err(|_| anyhow!("Writer panicked"))??;
    result.map_err(|e| anyhow!("{e}"))?;
    let capture = results.recv_timeout(Duration::from_secs(3))?;
    if let Some(error) = capture.error {
        anyhow::bail!("{error}");
    }
    ensure!(
        capture.frames.len() <= capture.capture_capacity,
        "The probe outgrew its recording buffer"
    );
    let report = serde_json::json!({
        "capture_capacity": capture.capture_capacity, "ui_resources": capture.ui_resources,
        "slow_draws": capture.slow_draws,
        "workload": { "teams": TEAMS, "tasks": TEAMS * TASKS, "messages": (TEAMS + 1) * MESSAGES },
        "writes": writes, "locks": locks, "threads": std::thread::available_parallelism()?.get(),
        "frames": capture.frames, "samples": capture.samples, "finished": capture.finished,
    });
    println!("{report}");
    root.close()?;
    Ok(())
}
