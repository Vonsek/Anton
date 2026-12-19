//! Application state, routing and every user action.

mod outbox;
mod stops;
mod resumes;
#[cfg(test)]
mod delivery_tests;

use crate::state::Snapshot;
use crate::theme;
use egui::{Color32, RichText};
use jarvis_core::model::*;
use jarvis_core::readiness::Readiness;
use jarvis_core::store::Store;
use jarvis_core::supervisor::{LaunchOptions, Supervisor};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Route {
    #[default]
    Home,
    Team(String),
    Settings(SettingsTab),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SettingsTab {
    #[default]
    Providers,
    Accounts,
    Keys,
    Migrate,
    Templates,
    About,
    General,
    Memory,
    Voice,
    Computer,
    Connections,
    Budget,
    Usage,
}

/// The views of a team, one at a time. The conversation with the lead comes first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TeamTab {
    #[default]
    Conversation,
    Tasks,
    Agents,
    Map,
    Log,
}

impl TeamTab {
    pub const ALL: [TeamTab; 5] = [TeamTab::Conversation, TeamTab::Tasks, TeamTab::Agents, TeamTab::Map, TeamTab::Log];

    pub fn label(self) -> &'static str {
        match self {
            TeamTab::Conversation => "Conversations",
            TeamTab::Tasks => "Tasks",
            TeamTab::Agents => "Agents",
            TeamTab::Map => "Map",
            TeamTab::Log => "Log",
        }
    }
}

/// How the team view is set up. Saved between runs. Older saved layouts (panes and split
/// sizes) load as the default: the team opens on its conversation.
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Layout {
    pub tab: TeamTab,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Persisted {
    pub route: Route,
    pub layout: Layout,
    pub theme: crate::theme::ThemeChoice,
}

#[derive(Clone, Copy, PartialEq)]
pub enum ToastKind {
    Ok,
    Info,
    Error,
}

#[derive(Clone)]
pub enum UndoAction {
    MoveTask { task_id: String, prev: TaskStatus },
    MarkRead(jarvis_core::receipts::Change),
}

pub struct Toast {
    pub text: String,
    pub kind: ToastKind,
    pub born: Instant,
    pub undo: Option<UndoAction>,
}

/// Per-team UI state (what is typed, selected, filtered).
#[derive(Default)]
pub struct TeamUi {
    pub conversation: String,
    pub show_other_chats: bool,
    pub draft: String,
    pub selected: Option<String>,
    pub log_member: Option<String>,
    pub log_tools: bool,
    pub log_text: bool,
    pub log_errors: bool,
    pub log_thinking: bool,
    /// Zoom in the team graph, kept per team so each graph remembers its view.
    pub graph_zoom: Option<f32>,
    pub graph_pan: egui::Vec2,
}

impl TeamUi {
    pub const ZOOM_MIN: f32 = 0.6;
    pub const ZOOM_MAX: f32 = 2.5;

    pub fn zoom(&self) -> f32 {
        self.graph_zoom.unwrap_or(1.0)
    }

    pub fn set_zoom(&mut self, zoom: f32) {
        let z = zoom.clamp(Self::ZOOM_MIN, Self::ZOOM_MAX);
        self.graph_zoom = Some(z);
        if (z - 1.0).abs() < 0.001 {
            self.graph_zoom = None;
            self.graph_pan = egui::Vec2::ZERO;
        }
    }

    pub fn reset_zoom(&mut self) {
        self.graph_zoom = None;
        self.graph_pan = egui::Vec2::ZERO;
    }
}

pub enum Dialog {
    NewTeam(crate::dialogs::NewTeamState),
    Launch { team_id: String, brief: String, problems: Vec<String> },
    Relaunch(crate::dialogs::RelaunchState),
    EditMember(crate::dialogs::MemberDraft),
    MembersJson { team_id: String, text: String, error: Option<String> },
    EditTeam(Team),
    Task(crate::dialogs::TaskDraft),
    Confirm { title: String, body: String, action: ConfirmAction },
    AddAccount { name: String, provider: Provider },
    AddKey { name: String, value: String, share: bool },
    SaveTemplate { team_id: String, name: String, description: String },
    Diagnostics { team_id: String },
    Shortcuts,
}

pub enum ConfirmAction {
    DeleteTeam(String),
    DeleteMember(String),
    DeleteTask(String),
    DeleteAccount(String),
    DeleteKey(String),
    DeleteTemplate(String),
    ClearLogs(String),
}

pub struct JarvisApp {
    pub store: Store,
    pub sup: Supervisor,
    pub snap: Snapshot,
    pub data_dir: PathBuf,
    last_version: i64,
    local_changes: Option<i64>,
    last_refresh: Instant,
    last_poll: Instant,
    next_frame: Option<Instant>,
    pending_checkpoint: Option<(i64, Instant)>,
    pub dirty: bool,
    pub route: Route,
    pub layout: Layout,
    pub team_ui: HashMap<String, TeamUi>,
    pub dialog: Option<Dialog>,
    pub toasts: Vec<Toast>,
    pub readiness: Arc<Mutex<HashMap<String, Readiness>>>,
    pub checking: Arc<Mutex<bool>>,
    pub quotas: Arc<Mutex<HashMap<String, jarvis_core::quota::AccountQuota>>>,
    pub checking_quotas: Arc<Mutex<bool>>,
    pub quotas_checked_once: bool,
    pub migrate: crate::settings::MigrateState,
    pub route_changed: Instant,
    pub welcome: Option<crate::welcome::WelcomeState>,
    /// Things you just handled, shown briefly as a checkmark before they leave the list.
    pub resolved: Vec<Resolved>,
    /// Which "Att göra" row the keyboard points at (J/K).
    pub todo_focus: usize,
    /// When the last provider check began, so a hanging one can say so.
    pub check_started: std::time::Instant,
    /// False in headless tests: never spawn real provider CLIs from a test.
    pub run_provider_checks: bool,
    /// The owner's settings (Inställningar › Allmänt and friends).
    pub prefs: jarvis_core::prefs::Prefs,
    pub services: crate::services::Services,
    /// The idea box on the master screen (Anton builds itself).
    pub idea: String,
    /// A newer Anton was built by the Anton team and can be restarted into.
    pub(crate) release: crate::snapshot_reader::Release,
    check_updates: bool,
    reader: Option<crate::snapshot_reader::SnapshotReader>,
    stops: stops::Stops,
    resumes: resumes::Resumes,
    outbox: outbox::Outbox,
    /// Ljust, mörkt or as Windows (Inställningar › Allmänt). Saved with the layout.
    pub theme: crate::theme::ThemeChoice,
    /// Files waiting to go with the next message, per composer.
    pub attachments: HashMap<String, Vec<PathBuf>>,
    /// Filter and message search in the sidebar (Ctrl+K).
    pub search: String,
    pub reading: crate::state::Reading,
}

pub struct Resolved {
    pub key: String,
    pub text: String,
    pub color: egui::Color32,
    pub at: Instant,
}

impl JarvisApp {
    pub fn new(cc: &eframe::CreationContext<'_>, data_dir: PathBuf, sup: Supervisor) -> anyhow::Result<JarvisApp> {
        sup.use_single_voice();
        theme::install(&cc.egui_ctx);
        let store = Store::open(&data_dir.join("jarvis.db"))?;
        jarvis_core::status::record_running_build(&store, option_env!("ANTON_BUILD_COMMIT").unwrap_or(""))?;
        let persisted: Persisted = cc.storage.and_then(|s| eframe::get_value(s, eframe::APP_KEY))
            .unwrap_or_else(|| Persisted { theme: theme::ThemeChoice::Dark, ..Default::default() });
        let mut app = JarvisApp {
            snap: Snapshot::default(),
            store,
            sup,
            data_dir,
            last_version: -1,
            local_changes: None,
            last_refresh: Instant::now(),
            last_poll: Instant::now(),
            next_frame: None,
            pending_checkpoint: None,
            dirty: true,
            route: Route::Home,
            layout: persisted.layout,
            team_ui: HashMap::new(),
            dialog: None,
            toasts: vec![],
            readiness: Arc::new(Mutex::new(HashMap::new())),
            checking: Arc::new(Mutex::new(false)),
            quotas: Arc::new(Mutex::new(HashMap::new())),
            checking_quotas: Arc::new(Mutex::new(false)),
            quotas_checked_once: false,
            migrate: Default::default(),
            route_changed: Instant::now(),
            welcome: None,
            resolved: vec![],
            todo_focus: 0,
            check_started: std::time::Instant::now(),
            run_provider_checks: true,
            prefs: Default::default(),
            services: Default::default(),
            idea: String::new(),
            release: Default::default(),
            check_updates: true,
            reader: None,
            stops: Default::default(),
            resumes: Default::default(),
            outbox: Default::default(),
            theme: persisted.theme,
            attachments: HashMap::new(),
            search: String::new(),
            reading: Default::default(),
        };
        app.refresh();
        app.welcome = Some(crate::welcome::WelcomeState::new(app.snap.last_closed));
        if let Route::Team(id) = &app.route {
            if app.snap.team(id).is_none() {
                app.route = Route::Home;
            }
        }
        app.check_providers();
        app.prefs = jarvis_core::prefs::Prefs::load(&app.store);
        app.restore_conversations()?;
        app.start_jarvis_team();
        app.start_snapshot_reader(&cc.egui_ctx)?;
        Ok(app)
    }

    fn restore_conversations(&mut self) -> anyhow::Result<()> {
        let direct = jarvis_core::assistant::ensure(&mut self.store, &self.data_dir);
        if let Some(chat) = self.act(direct) {
            if self.sup.preflight(&chat.id)?.is_empty() {
                let launch = self.sup.launch_automatically(&chat.id);
                self.act(launch);
            }
        }
        self.start_phone_app();
        for problem in self.sup.relaunch_after_update(true) {
            self.toast_err(format!("Kunde inte starta om teamet efter uppdateringen. {problem}"));
        }
        Ok(())
    }

    /// The phone app: a small web server on this PC, reached over Tailscale.
    pub fn start_phone_app(&mut self) {
        if !self.prefs.mobile_on {
            return;
        }
        if self.prefs.mobile_token.len() < 20 {
            self.prefs.ensure_mobile_token();
            let _ = self.prefs.save(&self.store);
        }
        crate::mobile::start(self.data_dir.clone(), self.sup.clone(), self.prefs.mobile_port);
        crate::mobile::setup_tailscale(self.prefs.mobile_port);
    }

    fn start_jarvis_team(&mut self) {
        if !matches!(jarvis_core::monitor::anton_paused(&self.store), Ok(false)) {
            return;
        }
        let Some(source) = jarvis_core::selfbuild::find_source(&self.store) else { return };
        let Ok(team) = jarvis_core::selfbuild::ensure_team(&mut self.store, &source) else { return };
        if let Err(error) = self.sup.launch_automatically(&team.id) {
            self.toast_err(format!("Utvecklingsteamet kunde inte starta. {error:#}"));
        }
        self.dirty = true;
    }

    /// For tests and screenshots: build without an eframe context.
    #[cfg(test)]
    pub fn headless(ctx: &egui::Context, data_dir: PathBuf, sup: Supervisor) -> anyhow::Result<JarvisApp> {
        sup.use_single_voice();
        theme::install(ctx);
        let store = Store::open(&data_dir.join("jarvis.db"))?;
        jarvis_core::status::record_running_build(&store, option_env!("ANTON_BUILD_COMMIT").unwrap_or(""))?;
        let mut app = JarvisApp {
            snap: Snapshot::default(),
            store,
            sup,
            data_dir,
            last_version: -1,
            local_changes: None,
            last_refresh: Instant::now(),
            last_poll: Instant::now(),
            next_frame: None,
            pending_checkpoint: None,
            dirty: true,
            route: Route::Home,
            layout: Layout::default(),
            team_ui: HashMap::new(),
            dialog: None,
            toasts: vec![],
            readiness: Arc::new(Mutex::new(HashMap::new())),
            checking: Arc::new(Mutex::new(false)),
            quotas: Arc::new(Mutex::new(HashMap::new())),
            checking_quotas: Arc::new(Mutex::new(false)),
            quotas_checked_once: true,
            migrate: Default::default(),
            route_changed: Instant::now() - Duration::from_secs(10),
            welcome: None,
            resolved: vec![],
            todo_focus: 0,
            check_started: std::time::Instant::now(),
            run_provider_checks: false,
            prefs: Default::default(),
            services: Default::default(),
            idea: String::new(),
            release: Default::default(),
            check_updates: false,
            reader: None,
            stops: Default::default(),
            resumes: Default::default(),
            outbox: Default::default(),
            theme: crate::theme::ThemeChoice::Light,
            attachments: HashMap::new(),
            search: String::new(),
            reading: Default::default(),
        };
        app.prefs = jarvis_core::prefs::Prefs::load(&app.store);
        // Tests stay quiet: no background computer checks, no speech, no Windows toasts.
        app.prefs.pc_watch = false;
        app.prefs.speak_replies = false;
        app.prefs.desktop_notifications = false;
        app.refresh();
        Ok(app)
    }

    pub fn refresh(&mut self) {
        // Observe writes before the snapshot. A concurrent commit must invalidate the next draw.
        let version = self.store.data_version();
        let changes = self.store.local_changes();
        match Snapshot::load(&self.store, &self.sup.launched_teams(), &self.sup.quick_answering_teams()) {
            Ok(s) => {
                self.snap = s;
                self.last_version = version;
                self.local_changes = changes;
                self.services.scan_pending = true;
            }
            Err(e) => self.toast_err(format!("Kunde inte läsa data: {e:#}")),
        }
        let persisted = jarvis_core::quota::load_all(&self.store, &self.snap.accounts);
        self.apply_quotas(persisted);
        self.last_refresh = Instant::now();
        self.last_poll = self.last_refresh;
        self.dirty = self.reader.is_some();
    }

    fn apply_quotas(&self, persisted: HashMap<String, jarvis_core::quota::AccountQuota>) {
        if let Ok(mut q) = self.quotas.lock() {
            for (k, v) in persisted {
                let newer = q.get(&k).map(|cur| v.checked_at_ms >= cur.checked_at_ms).unwrap_or(true);
                if newer {
                    q.insert(k, v);
                }
            }
        }
    }

    pub(crate) fn start_snapshot_reader(&mut self, ctx: &egui::Context) -> anyhow::Result<()> {
        self.reader = Some(crate::snapshot_reader::SnapshotReader::spawn(
            self.store.path().to_owned(), self.sup.clone(), ctx.clone(),
        )?);
        self.dirty = true;
        Ok(())
    }

    fn poll_reader(&mut self) {
        if let Some(result) = self.reader.as_mut().and_then(|reader| reader.receive()) {
            match result {
                Ok(update) => {
                    if let Some(release) = update.release {
                        self.release = release;
                    }
                    // A local edit after this poll began has already requested
                    // a newer snapshot. Never replace that edit with older rows.
                    if !self.dirty {
                        if let Some(view) = update.view {
                            self.snap = view.snapshot;
                            self.apply_quotas(view.quotas);
                            self.services.scan_pending = true;
                            self.last_refresh = Instant::now();
                        }
                    }
                }
                Err(error) => self.toast_err(format!("Kunde inte uppdatera vyn. {error:#}")),
            }
        }
        if (self.dirty || self.last_poll.elapsed() >= Duration::from_millis(100))
            && self.reader.as_mut().is_some_and(|reader|
                reader.schedule(self.dirty, self.check_updates))
        {
            self.last_poll = Instant::now();
            self.dirty = false;
        }
    }

    /// Stops the agents, starts the hidden swap script and closes Anton; it comes back updated.
    pub fn restart_into_update(&mut self, ctx: &egui::Context) {
        let Some(source) = jarvis_core::selfbuild::find_source(&self.store) else { return };
        let Some(install) = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())) else { return };
        self.sup.stop_all_for_update();
        if self.act(jarvis_core::selfbuild::start_update(&jarvis_core::selfbuild::release_dir(&source), &install)).is_some() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else {
            // The swap never started: take the teams back now, not at the next start.
            for problem in self.sup.relaunch_after_update(false) {
                self.toast_err(format!("Kunde inte starta om teamet. {problem}"));
            }
            self.dirty = true;
        }
    }

    /// Sends to the owner's direct conversation, including on the welcome screen.
    pub fn build_idea(&mut self, text: &str) -> bool {
        self.build_idea_with_files(text, &[])
    }

    /// Same as `build_idea`, with files the owner attached in the Anton box.
    pub fn build_idea_with_files(&mut self, text: &str, files: &[PathBuf]) -> bool {
        let text = text.trim();
        if text.is_empty() && files.is_empty() {
            return false;
        }
        let Some(uploaded) = self.store_uploads(jarvis_core::assistant::ID, files) else { return false };
        let result = jarvis_core::assistant::send(&mut self.store, &self.sup, &self.data_dir, text, uploaded.paths());
        let Some(reply) = self.act(result) else { return false };
        uploaded.commit();
        if self.route == Route::Home { self.reading.latest(); }
        if let Some(reply) = reply.filter(|_| self.route != Route::Home) {
            let first = reply.lines().next().unwrap_or(&reply);
            self.toast_info(crate::conv::humanize_answer(first));
        }
        true
    }

    // Only the newest checkpoint matters. Never wait for an agent to finish
    // writing and never advance "since last time" to the time of a retry.
    fn record_checkpoint(&mut self, at: i64) {
        self.pending_checkpoint = match self.store.try_set_meta("last_closed", &at.to_string()) {
            Ok(true) => None,
            Ok(false) => Some((at, Instant::now() + Duration::from_millis(350))),
            Err(error) => {
                self.toast_err(format!("Kunde inte spara tidpunkten för senaste besöket. {error:#}"));
                None
            }
        };
    }

    fn maybe_refresh(&mut self) {
        self.poll_stops();
        self.poll_resumes();
        self.poll_outbox();
        if let Some((at, retry)) = self.pending_checkpoint {
            if Instant::now() >= retry {
                self.record_checkpoint(at);
            }
        }
        if self.reader.is_some() {
            self.poll_reader();
            return;
        }
        // Synchronous imports and headless rendering need a deterministic view.
        let age = self.last_refresh.elapsed();
        if !self.dirty && self.last_poll.elapsed() < Duration::from_millis(100)
            && self.store.local_changes() == self.local_changes
        {
            return;
        }
        self.last_poll = Instant::now();
        let v = self.store.data_version();
        let runtime_changed = self.snap.chats().any(|t|
            t.quick_answering != self.sup.is_quick_answering(t.id()) || t.launched != self.sup.is_launched(t.id()));
        if self.dirty || v == 0 || v != self.last_version || runtime_changed
            || self.local_changes.is_none() || self.store.local_changes() != self.local_changes
            || age > Duration::from_secs(30) {
            self.refresh();
        }
    }

    pub fn toast(&mut self, text: impl Into<String>) {
        self.toasts.push(Toast { text: text.into(), kind: ToastKind::Ok, born: Instant::now(), undo: None });
    }
    pub fn toast_undo(&mut self, text: impl Into<String>, undo: UndoAction) {
        self.toasts.push(Toast { text: text.into(), kind: ToastKind::Ok, born: Instant::now(), undo: Some(undo) });
    }
    pub fn toast_info(&mut self, text: impl Into<String>) {
        self.toasts.push(Toast { text: text.into(), kind: ToastKind::Info, born: Instant::now(), undo: None });
    }
    pub fn toast_err(&mut self, text: impl Into<String>) {
        self.toasts.push(Toast { text: text.into(), kind: ToastKind::Error, born: Instant::now(), undo: None });
    }

    /// Runs an action, shows its error as a toast, and refreshes.
    pub fn act<T>(&mut self, r: anyhow::Result<T>) -> Option<T> {
        self.dirty = true;
        match r {
            Ok(v) => Some(v),
            Err(e) => {
                self.toast_err(format!("{e:#}"));
                None
            }
        }
    }

    pub fn go(&mut self, r: Route) {
        self.reading.latest();
        if self.route != r {
            self.route = r;
            self.route_changed = Instant::now();
        }
    }

    pub fn ui_for(&mut self, team_id: &str) -> &mut TeamUi {
        if !self.team_ui.contains_key(team_id) {
            let lead = self.snap.team(team_id).and_then(|tv| tv.lead()).map(|m| m.name.clone()).unwrap_or_else(|| "lead".to_string());
            self.team_ui.insert(
                team_id.to_string(),
                TeamUi {
                    conversation: lead,
                    log_tools: true,
                    log_text: true,
                    log_errors: true,
                    log_thinking: false,
                    ..Default::default()
                },
            );
        }
        self.team_ui.get_mut(team_id).unwrap()
    }

    // ---------------- actions ----------------

    pub fn open_launch(&mut self, team_id: &str) {
        let problems = self.sup.preflight(team_id).unwrap_or_else(|e| vec![format!("{e:#}")]);
        self.dialog = Some(Dialog::Launch { team_id: team_id.to_string(), brief: String::new(), problems });
    }

    pub fn launch(&mut self, team_id: &str, opts: LaunchOptions) -> bool {
        if self.check_stopping(team_id) { return false; }
        match self.sup.launch(team_id, opts) {
            Ok(rep) => {
                self.toast("Teamet är igång");
                for w in rep.warnings {
                    self.toast_info(w);
                }
                self.dirty = true;
                true
            }
            Err(e) => {
                self.toast_err(format!("Kunde inte starta: {e:#}"));
                self.dirty = true;
                false
            }
        }
    }

    pub fn send(&mut self, team_id: &str, to: &str, text: &str) -> bool {
        self.send_with_files(team_id, to, text, &[])
    }

    /// Copies picked files into the team's uploads folder. None (and a toast) if one fails.
    fn store_uploads(&mut self, team_id: &str, files: &[PathBuf]) -> Option<jarvis_core::uploads::PendingUploads> {
        let total: u64 = files.iter().filter_map(|f| std::fs::metadata(f).ok()).map(|m| m.len()).sum();
        if total > jarvis_core::uploads::LARGE_COPY_TOAST_BYTES {
            self.toast_info("Kopierar…");
        }
        let result = jarvis_core::uploads::copy_batch(&self.data_dir, team_id, files);
        self.act(result)
    }

    /// Sends a message with files the owner attached. The lead gets a `Bifogad fil:`
    /// line per file so it can read them from disk.
    pub fn send_with_files(&mut self, team_id: &str, to: &str, text: &str, files: &[PathBuf]) -> bool {
        if self.check_stopping(team_id) { return false; }
        let Some(uploaded) = self.store_uploads(team_id, files) else { return false };
        let result=jarvis_core::assistant::send_project(&mut self.store, &self.sup, team_id, to, text, uploaded.paths());
        if self.act(result).is_none() { return false; }
        uploaded.commit();
        true
    }

    pub fn decide(&mut self, perm_id: &str, allow: bool) {
        let what = self
            .snap
            .chats()
            .flat_map(|t| t.perms.iter())
            .find(|p| p.id == perm_id)
            .map(|p| format!("{} · {}", p.member, crate::shell::friendly(&p.tool)))
            .unwrap_or_default();
        let r = self.store.decide_permission(perm_id, allow, if allow { None } else { Some("The user denied this. Ask them via send_message if you need it.") });
        if self.act(r).is_some() {
            let (word, color) = if allow { ("Tillåtet", theme::pal().green) } else { ("Nekat", theme::pal().red) };
            self.resolved.push(Resolved { key: perm_id.to_string(), text: format!("{word}: {what}"), color, at: Instant::now() });
        }
    }

    pub fn unread_for_user(&self, team_id: &str) -> Vec<&Message> {
        self.snap.team(team_id).map(|t| t.seen_user.unread(&t.messages)).unwrap_or_default()
    }

    pub fn mark_read(&mut self, team_id: &str) {
        self.record_read(team_id, false);
    }

    pub fn mark_read_with_undo(&mut self, team_id: &str) {
        self.record_read(team_id, true);
    }

    fn record_read(&mut self, team_id: &str, with_undo: bool) {
        let Some(team) = self.snap.assistant.iter_mut().chain(self.snap.teams.iter_mut())
            .find(|t| t.id() == team_id) else { return };
        let Some(newest) = team.seen_user.unread(&team.messages).last().copied() else { return };
        match jarvis_core::receipts::Receipt::try_advance(&self.store, team_id, &newest.id) {
            Ok(Some(change)) => {
                team.seen_user = change.current.clone();
                if with_undo && change.advanced() {
                    self.toast_undo("Markerad som läst", UndoAction::MarkRead(change));
                }
            }
            Ok(None) if with_undo => self.toast_err("Databasen är upptagen. Försök igen."),
            Ok(None) => {} // Retry while the chat is visible.
            Err(e) => self.toast_err(format!("Läskvittot kunde inte sparas. {e:#}")),
        }
    }

    pub fn create_task(&mut self, team_id: &str, title: &str, desc: &str, assignee: Option<String>) {
        let r = self.store.create_task(team_id, title, desc, assignee.as_deref(), USER);
        if let Some(t) = self.act(r) {
            if let Some(a) = &t.assignee {
                if self.sup.is_launched(team_id) {
                    let _ = self.store.send_message(team_id, USER, a, &format!("I added task #{} for you: {}\n{}", t.number, t.title, t.description));
                }
            }
            self.toast(format!("Uppgift #{} skapad", t.number));
        }
    }

    pub fn move_task(&mut self, task_id: &str, status: TaskStatus) {
        let r = self.store.set_task_status(task_id, status);
        self.act(r);
    }

    pub fn move_task_with_undo(&mut self, task_id: &str, number: i64, prev: TaskStatus, status: TaskStatus) {
        if prev == status {
            return;
        }
        let r = self.store.set_task_status(task_id, status);
        if self.act(r).is_some() {
            self.toast_undo(format!("Flyttade #{number} till {}", status.label()), UndoAction::MoveTask { task_id: task_id.to_string(), prev });
        }
    }

    fn run_undo(&mut self, undo: UndoAction) {
        match undo {
            UndoAction::MoveTask { task_id, prev } => {
                if self.act(self.store.set_task_status(&task_id, prev)).is_some() {
                    self.toast("Ångrat");
                }
            }
            UndoAction::MarkRead(change) => {
                if self.act(change.undo(&self.store)).is_some() {
                    self.toast("Ångrat");
                }
            }
        }
    }

    pub fn confirm(&mut self, action: ConfirmAction) {
        let r: anyhow::Result<&str> = match &action {
            ConfirmAction::DeleteTeam(id) => {
                let _ = self.sup.stop(id);
                self.store.delete_team(id).map(|_| "Teamet är borttaget")
            }
            ConfirmAction::DeleteMember(id) => self.store.delete_member(id).map(|_| "Medlemmen är borttagen"),
            ConfirmAction::DeleteTask(id) => self.store.delete_task(id).map(|_| "Uppgiften är borttagen"),
            ConfirmAction::DeleteAccount(id) => self.store.delete_account(id).map(|_| "Kontot är borttaget"),
            ConfirmAction::DeleteKey(id) => self.store.delete_secret(id).map(|_| "Nyckeln är borttagen"),
            ConfirmAction::DeleteTemplate(id) => self.store.delete_template(id).map(|_| "Mallen är borttagen"),
            ConfirmAction::ClearLogs(id) => self.store.clear_logs(id).map(|_| "Loggen är rensad"),
        };
        if let ConfirmAction::DeleteTeam(id) = &action {
            if self.route == Route::Team(id.clone()) {
                self.go(Route::Home);
            }
        }
        if let Some(msg) = self.act(r) {
            self.toast(msg);
        }
    }

    /// Checks every provider and account in the background.
    pub fn check_providers(&mut self) {
        if !self.run_provider_checks {
            return;
        }
        {
            let mut c = self.checking.lock().unwrap();
            if *c {
                return;
            }
            *c = true;
        }
        self.check_started = std::time::Instant::now();
        let out = self.readiness.clone();
        let checking = self.checking.clone();
        let accounts = self.snap.accounts.clone();
        std::thread::spawn(move || {
            let mut jobs: Vec<std::thread::JoinHandle<(String, Readiness)>> = vec![];
            for p in Provider::ALL {
                jobs.push(std::thread::spawn(move || {
                    let cli = jarvis_core::providers::resolve_cli(jarvis_core::providers::binary_name(p));
                    (format!("{}:", p.as_str()), jarvis_core::readiness::check(p, None, cli))
                }));
            }
            for a in accounts {
                jobs.push(std::thread::spawn(move || {
                    let cli = jarvis_core::providers::resolve_cli(jarvis_core::providers::binary_name(a.provider));
                    (format!("{}:{}", a.provider.as_str(), a.id), jarvis_core::readiness::check(a.provider, Some(&a), cli))
                }));
            }
            for j in jobs {
                if let Ok((k, r)) = j.join() {
                    out.lock().unwrap().insert(k, r);
                }
            }
            *checking.lock().unwrap() = false;
        });
    }

    pub fn readiness_of(&self, p: Provider, account: Option<&str>) -> Option<Readiness> {
        self.readiness.lock().unwrap().get(&format!("{}:{}", p.as_str(), account.unwrap_or(""))).cloned()
    }

    pub fn quota_of(&self, p: Provider, account: Option<&str>) -> Option<jarvis_core::quota::AccountQuota> {
        self.quotas.lock().unwrap().get(&jarvis_core::quota::key(p, account)).cloned()
    }

    pub fn check_quotas(&mut self) {
        {
            let mut c = self.checking_quotas.lock().unwrap();
            if *c {
                return;
            }
            *c = true;
        }
        self.quotas_checked_once = true;
        let out = self.quotas.clone();
        let checking = self.checking_quotas.clone();
        let accounts = self.snap.accounts.clone();
        let db = self.data_dir.join("jarvis.db");
        let existing = out.lock().unwrap().clone();
        std::thread::spawn(move || {
            let mut jobs: Vec<std::thread::JoinHandle<(String, jarvis_core::quota::AccountQuota)>> = vec![];
            for p in Provider::ALL {
                let k = jarvis_core::quota::key(p, None);
                let prev = existing.get(&k).cloned();
                let key_db = db.clone();
                jobs.push(std::thread::spawn(move || {
                    if p == Provider::OpenCode {
                        let key = jarvis_core::store::Store::open(&key_db).ok()
                            .and_then(|s| s.secret_value("OPENCODE_API_KEY"));
                        return (k, jarvis_core::quota::probe_go(key.as_deref()));
                    }
                    let cli = jarvis_core::providers::resolve_cli(jarvis_core::providers::binary_name(p));
                    (k, jarvis_core::quota::probe(p, None, cli, prev))
                }));
            }
            for a in accounts {
                let k = jarvis_core::quota::key(a.provider, Some(&a.id));
                let prev = existing.get(&k).cloned();
                jobs.push(std::thread::spawn(move || {
                    let cli = jarvis_core::providers::resolve_cli(jarvis_core::providers::binary_name(a.provider));
                    (k, jarvis_core::quota::probe(a.provider, Some(&a), cli, prev))
                }));
            }
            let st = Store::open(&db).ok();
            for j in jobs {
                if let Ok((k, q)) = j.join() {
                    let saved = match &st {
                        Some(s) => jarvis_core::quota::save_probe(s, q),
                        None => q,
                    };
                    out.lock().unwrap().insert(k, saved);
                }
            }
            *checking.lock().unwrap() = false;
        });
    }

    /// Opens a console window that signs an account in.
    pub fn login(&mut self, provider: Provider, account: Option<&Account>) {
        let Some(cli) = jarvis_core::providers::resolve_cli(jarvis_core::providers::binary_name(provider)) else {
            self.toast_err(format!("{} är inte installerat. {}", provider.label(), jarvis_core::readiness::install_hint(provider)));
            return;
        };
        let mut c = std::process::Command::new(&cli.program);
        c.args(&cli.prefix_args).args(jarvis_core::providers::login_args(provider));
        if let Some(a) = account {
            let _ = std::fs::create_dir_all(&a.config_dir);
            c.env(jarvis_core::providers::account_env_var(provider), &a.config_dir);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
            c.creation_flags(CREATE_NEW_CONSOLE);
        }
        match c.spawn() {
            Ok(_) => self.toast_info("Ett inloggningsfönster öppnades. Tryck \"Kontrollera igen\" när du är klar."),
            Err(e) => self.toast_err(format!("Kunde inte öppna inloggningen: {e}")),
        }
    }

    pub fn open_folder(&mut self, path: &str) {
        let r = std::process::Command::new("explorer").arg(path).spawn();
        if r.is_err() {
            self.toast_err("Kunde inte öppna mappen");
        }
    }

    pub fn agent_kit_path(&self) -> String {
        self.store.get_meta("agent_kit_path").unwrap_or_default()
    }

    // ---------------- frame ----------------

    pub fn frame(&mut self, ui: &mut egui::Ui) {
        let frame_start = Instant::now();
        let visible = ui.ctx().input(|i| i.viewport().minimized != Some(true));
        self.services.diagnostics.watch(&self.data_dir);
        self.services.diagnostics.frame(frame_start,visible);
        if visible && self.services.diagnostics.update(frame_start) {
            self.toast_info("Antons privata minne har vuxit med minst 128 MiB under tio mätintervall. Se Dator.");
        }
        self.services.diagnostics.phase("refresh");
        self.maybe_refresh();
        let ctx = ui.ctx().clone();
        crate::theme::keep_sharp(&ctx);
        self.theme.apply(&ctx);
        crate::theme::sync(&ctx);
        self.resolved.retain(|r| r.at.elapsed() < Duration::from_millis(1100));
        self.services.diagnostics.phase("settings");
        self.apply_prefs(&ctx);
        self.services.diagnostics.phase("services");
        crate::services::tick(self, &ctx);
        self.services.diagnostics.phase("view");
        crate::shell::shell(self, ui);
        self.services.diagnostics.phase("dialogs");
        crate::dialogs::show(self, &ctx);
        self.show_toasts(&ctx);
        // Anchor animation deadlines to the previous target, not the end of painting.
        // Input can still wake the window between deadlines.
        if ctx.input(|i| i.viewport().minimized == Some(true)) {
            self.next_frame = None;
            ctx.request_repaint_after(Duration::from_millis(350));
        } else {
            let period = Duration::from_secs_f64(1.0 / 120.0);
            let target = match self.next_frame {
                Some(t) if t > frame_start => t,
                Some(t) if t + period > frame_start => t + period,
                _ => frame_start + period,
            };
            self.next_frame = Some(target);
            ctx.request_repaint_after(target.saturating_duration_since(Instant::now()).max(Duration::from_nanos(1)));
        }
        let elapsed_ms = frame_start.elapsed().as_millis().min(u32::MAX as u128) as u32;
        self.sup.record_ui_latency_ms(elapsed_ms);
        self.services.diagnostics.finish_frame();
    }

    /// Saves the settings and applies the ones that change the window itself.
    pub fn save_prefs(&mut self) -> bool {
        let result = self.prefs.save_desktop(&self.store);
        if self.act(result).is_none() {
            self.prefs = jarvis_core::prefs::Prefs::load(&self.store);
            return false;
        }
        true
    }

    fn apply_prefs(&mut self, ctx: &egui::Context) {
        let zoom = self.prefs.ui_scale.clamp(0.75, 2.0);
        if (ctx.zoom_factor() - zoom).abs() > 0.001 {
            ctx.set_zoom_factor(zoom);
        }
        crate::motion::set_forced(self.prefs.reduce_motion);
    }

    fn show_toasts(&mut self, ctx: &egui::Context) {
        self.toasts.retain(|t| {
            let secs = if t.kind == ToastKind::Error { 9 } else if t.undo.is_some() { 6 } else { 4 };
            t.born.elapsed() < Duration::from_secs(secs)
        });
        if self.toasts.is_empty() {
            return;
        }
        let mut y = 20.0;
        let mut close: Option<usize> = None;
        let mut run_undo: Option<(usize, UndoAction)> = None;
        let reduced = crate::motion::reduced();
        for (i, t) in self.toasts.iter().enumerate().rev().take(4) {
            let age = t.born.elapsed().as_secs_f32();
            let life = if t.kind == ToastKind::Error { 9.0 } else if t.undo.is_some() { 6.0 } else { 4.0 };
            let (a, slide) = toast_motion(age, life, reduced);
            let color = match t.kind {
                ToastKind::Ok => theme::pal().green,
                ToastKind::Info => theme::pal().blue,
                ToastKind::Error => theme::pal().red,
            };
            // Bottom-right keeps toasts clear of top header controls ("Detaljer", "Mer") and never clips.
            let area = egui::Area::new(egui::Id::unique(("toast", i)))
                .order(egui::Order::Tooltip)
                .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-20.0, -y + slide))
                .show(ctx, |ui| {
                    ui.set_opacity(a);
                    egui::Frame::new()
                        .fill(theme::pal().raised)
                        .stroke(egui::Stroke::new(1.0, theme::pal().border))
                        .corner_radius(egui::CornerRadius::same(theme::R_MD))
                        .inner_margin(egui::Margin::symmetric(14, 10))
                        .shadow(egui::Shadow { offset: [0, 4], blur: 16, spread: 0, color: Color32::from_black_alpha(if theme::is_dark() { 140 } else { 32 }) })
                        .show(ui, |ui| {
                            ui.set_max_width(440.0);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 10.0;
                                let (r, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                                ui.painter().circle_filled(r.center(), 4.0, color);
                                ui.add(egui::Label::new(RichText::new(&t.text).size(14.0).color(theme::pal().ink)).wrap());
                                if let Some(u) = &t.undo {
                                    if ui.add(theme::secondary("Ångra").min_size(egui::vec2(0.0, 28.0))).clicked() {
                                        run_undo = Some((i, u.clone()));
                                    }
                                }
                                if ui.add(theme::ghost("\u{E4F6}").min_size(egui::vec2(28.0, 28.0))).on_hover_text("Stäng").clicked() {
                                    close = Some(i);
                                }
                            });
                        })
                        .response
                });
            y += area.response.rect.height() + 8.0;
        }
        if let Some((i, u)) = run_undo {
            self.toasts.remove(i);
            self.run_undo(u);
        } else if let Some(i) = close {
            self.toasts.remove(i);
        }
    }
}

/// Opacity and upward offset of a toast `age` seconds into its `life`.
/// It never starts faint: it comes in at 70 % and settles within a fifth
/// of a second, so the text is readable from the first frame. With less
/// motion it neither slides nor fades in.
fn toast_motion(age: f32, life: f32, reduced: bool) -> (f32, f32) {
    let out = ((life - age) / 0.4).clamp(0.0, 1.0);
    if reduced {
        return (if age < life { 1.0 } else { 0.0 }, 0.0);
    }
    let t = (age / 0.2).min(1.0);
    let a = (0.7 + 0.3 * t) * out;
    let slide = (1.0 - (age / 0.25).min(1.0)).powi(3) * 12.0;
    (a, slide)
}

impl eframe::App for JarvisApp {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.services.desktop.attach(frame);
        #[cfg(windows)]
        crate::desktop::shortcut(self, ctx);
        if ctx.input(|i| i.viewport().minimized == Some(true)) {
            self.services.diagnostics.frame(Instant::now(), false);
            crate::services::computer(self);
        }
        // eframe can skip ui entirely while the window is minimized.
        if !crate::services::foreground(ctx) {
            self.maybe_refresh();
            crate::services::notify(self, ctx);
            ctx.request_repaint_after(Duration::from_millis(350));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.frame(ui);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        self.record_checkpoint(now_ms());
        eframe::set_value(storage, eframe::APP_KEY, &Persisted { route: self.route.clone(), layout: self.layout.clone(), theme: self.theme });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.record_checkpoint(now_ms());
        self.outbox.cancel(None);
        self.reader.take();
        // Let the last queued task transitions and profile readers close.
        self.sup.stop_all_and_wait(Duration::from_millis(750));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_read_receipt_cannot_rewind_another_device_or_undo_it() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jarvis.db");
        let sup = Supervisor::new(db.clone(), dir.path().into(), "fixture".into(), Arc::new(|_| None));
        let mut app = JarvisApp::headless(&egui::Context::default(), dir.path().into(), sup).unwrap();
        jarvis_core::assistant::ensure(&mut app.store, dir.path()).unwrap();
        let id = jarvis_core::assistant::ID;
        let s = Store::open(&db).unwrap();
        let old = s.post_display_message(id, "lead", USER, "Visible on desktop").unwrap();
        let key = format!("seen_user:{id}");
        s.set_meta(&key, "0").unwrap();
        app.refresh();
        let future = (old.created_at + 1000).to_string();
        s.set_meta(&key, &future).unwrap();
        app.mark_read(id);
        assert_eq!(s.get_meta(&key), Some(future.clone()), "stale snapshot undid a receipt from the phone");

        s.set_meta(&key, "0").unwrap();
        app.refresh();
        app.mark_read_with_undo(id);
        let undo = app.toasts.last_mut().unwrap().undo.take().unwrap();
        s.set_meta(&key, &future).unwrap();
        app.run_undo(undo);
        assert_eq!(s.get_meta(&key), Some(future), "undo cleared a newer receipt from the phone");
    }

    #[test]
    fn restoring_the_personal_conversation_does_not_clear_stops_or_restart_a_live_turn() {
        for (paused, stopped) in [(true, false), (false, true), (false, false)] {
            let dir = tempfile::tempdir().unwrap();
            let sup = Supervisor::new(dir.path().join("jarvis.db"), dir.path().into(), "fixture".into(),
                Arc::new(|_| Some(jarvis_core::providers::CliCommand::plain("fake-cli"))));
            let mut app = JarvisApp::headless(&egui::Context::default(), dir.path().into(), sup).unwrap();
            app.prefs.mobile_on = false;
            let chat = jarvis_core::assistant::ensure(&mut app.store, dir.path()).unwrap();
            assert!(app.sup.preflight(&chat.id).unwrap().is_empty());
            jarvis_core::monitor::set_anton_paused(&app.store, paused).unwrap();
            jarvis_core::delegation::set_owner_stopped(&app.store, &chat.id, stopped).unwrap();
            app.restore_conversations().unwrap();
            let active = !paused && !stopped;
            assert_eq!(app.sup.is_launched(&chat.id), active, "paused={paused}, stopped={stopped}");
            assert_eq!(jarvis_core::delegation::is_owner_stopped(&app.store, &chat.id), stopped);
            if active {
                let member = app.store.members(&chat.id).unwrap().remove(0);
                app.store.update_runtime(&member.id, |rt| {
                    rt.status = RunStatus::Working;
                    rt.activity = "Checking a draft".into();
                }).unwrap();
                app.restore_conversations().unwrap();
                assert_eq!(app.store.runtime(&member.id).activity, "Checking a draft");
            }
            app.sup.stop_all_and_wait(Duration::from_secs(2));
        }
    }

    #[test]
    fn restoring_an_older_profile_preserves_explicit_project_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jarvis.db");
        let project = Team {
            id: new_id(), name: "Archive".into(), description: String::new(),
            project_path: dir.path().display().to_string(), created_at: now_ms(),
            permission_mode: PermissionMode::Ask, isolate_plugins: false,
        };
        let second = Team {
            id: new_id(), name: "Draft".into(), permission_mode: PermissionMode::AcceptEdits, ..project.clone()
        };
        {
            let mut s = Store::open(&db).unwrap();
            for team in [&project, &second] {
                s.create_team(team, &[Member::new(&team.id,"lead",true)]).unwrap();
            }
        }
        let sup = Supervisor::new(db.clone(), dir.path().into(), "fixture".into(), Arc::new(|_| None));
        let mut app = JarvisApp::headless(&egui::Context::default(), dir.path().into(), sup).unwrap();
        app.prefs.mobile_on = false;
        app.restore_conversations().unwrap();
        let reopened = Store::open(&db).unwrap();
        for team in [&project, &second] {
            assert_eq!(reopened.team(&team.id).unwrap().permission_mode, team.permission_mode);
        }
        assert_eq!(reopened.team(jarvis_core::assistant::ID).unwrap().permission_mode, PermissionMode::Auto);
    }

    #[test]
    fn reopening_anton_respects_the_builders_stop_and_global_pause() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jarvis.db");
        let project = dir.path().join("crates/jarvis-app");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("Cargo.toml"), "").unwrap();
        let sup = Supervisor::new(db, dir.path().into(), "fixture".into(),
            Arc::new(|_| Some(jarvis_core::providers::CliCommand::plain("fake-cli"))));
        let mut app = JarvisApp::headless(&egui::Context::default(), dir.path().into(), sup).unwrap();
        let team = jarvis_core::selfbuild::ensure_team(&mut app.store, dir.path()).unwrap();
        assert!(app.sup.preflight(&team.id).unwrap().is_empty());
        app.sup.stop(&team.id).unwrap();
        app.start_jarvis_team();
        assert!(!app.sup.is_launched(&team.id), "an explicit stop must survive restart");
        assert!(jarvis_core::delegation::is_owner_stopped(&app.store, &team.id));
        jarvis_core::delegation::set_owner_stopped(&app.store, &team.id, false).unwrap();
        jarvis_core::monitor::set_anton_paused(&app.store, true).unwrap();
        app.start_jarvis_team();
        assert!(!app.sup.is_launched(&team.id), "pause must survive restart");
        jarvis_core::monitor::set_anton_paused(&app.store, false).unwrap();
        app.start_jarvis_team();
        assert!(app.sup.is_launched(&team.id));
        app.sup.stop_all();
    }

    #[derive(Default)]
    struct LayoutStorage(HashMap<String, String>);

    impl eframe::Storage for LayoutStorage {
        fn get_string(&self, key: &str) -> Option<String> { self.0.get(key).cloned() }
        fn set_string(&mut self, key: &str, value: String) { self.0.insert(key.to_owned(), value); }
        fn remove_string(&mut self, key: &str) { self.0.remove(key); }
        fn flush(&mut self) {}
    }

    #[test]
    fn autosave_persists_layout_and_retries_the_checkpoint_after_writer_contention() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jarvis.db");
        let sup = Supervisor::new(db.clone(), dir.path().into(), "fixture".into(), Arc::new(|_| None));
        let ctx = egui::Context::default();
        let mut app = JarvisApp::headless(&ctx, dir.path().into(), sup).unwrap();
        app.start_snapshot_reader(&ctx).unwrap();
        app.layout.tab = TeamTab::Tasks;
        app.store.set_meta("last_closed", "1").unwrap();
        let writer = rusqlite::Connection::open(&db).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        let worker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(750));
            writer.execute_batch("ROLLBACK").unwrap();
        });
        let mut layout = LayoutStorage::default();
        let before = now_ms();
        let started = Instant::now();
        eframe::App::save(&mut app, &mut layout);
        let elapsed = started.elapsed();
        let after = now_ms();
        println!("desktop autosave with a 750ms SQLite writer: {elapsed:?}");
        worker.join().unwrap();
        assert!(elapsed < Duration::from_millis(100), "autosave waited for the writer");
        let saved: Persisted = eframe::get_value(&layout, eframe::APP_KEY).unwrap();
        assert_eq!(saved.layout.tab, TeamTab::Tasks);
        let limit = Instant::now() + Duration::from_secs(3);
        loop {
            app.maybe_refresh();
            let stamp: i64 = app.store.get_meta("last_closed").unwrap().parse().unwrap();
            if stamp >= before {
                assert!(stamp <= after, "a retry must preserve the original checkpoint");
                break;
            }
            assert!(Instant::now() < limit, "busy checkpoint lost");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn desktop_settings_do_not_block_on_a_busy_writer() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jarvis.db");
        let sup = Supervisor::new(db.clone(), dir.path().into(), "fixture".into(), Arc::new(|_| None));
        let mut app = JarvisApp::headless(&egui::Context::default(), dir.path().into(), sup).unwrap();
        let writer = rusqlite::Connection::open(&db).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        let worker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(750));
            writer.execute_batch("ROLLBACK").unwrap();
        });
        let previous = app.prefs.ui_scale;
        app.prefs.ui_scale = previous + 0.1;
        app.toasts.clear();
        let started = Instant::now();
        app.save_prefs();
        let elapsed = started.elapsed();
        println!("preferences click with 750ms SQLite writer: {elapsed:?}");
        worker.join().unwrap();
        assert!(elapsed < Duration::from_millis(100));
        assert!(!app.toasts.is_empty());
        assert_eq!(app.prefs.ui_scale, previous);
        app.prefs.ui_scale = previous + 0.1;
        app.save_prefs();
        assert_eq!(jarvis_core::prefs::Prefs::load(&app.store).ui_scale, previous + 0.1);
    }

    #[test]
    fn opening_welcome_renders_the_saved_name_while_an_exclusive_lock_is_held() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jarvis.db");
        let sup = Supervisor::new(db.clone(), dir.path().into(), "fixture".into(), Arc::new(|_| None));
        let ctx = egui::Context::default();
        let mut app = JarvisApp::headless(&ctx, dir.path().into(), sup).unwrap();
        app.store.set_meta("user_name", "Sky North").unwrap();
        app.refresh();
        let mut window = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1500.0, 920.0))
            .with_context_setup(crate::theme::install)
            .build_ui_state(|ui, app: &mut JarvisApp| app.frame(ui), app);
        window.run_steps(3);
        window.state_mut().store = Store::open_in_memory().unwrap();
        let writer = rusqlite::Connection::open(&db).unwrap();
        assert_eq!(writer.query_row("PRAGMA journal_mode=DELETE", [], |row| row.get::<_, String>(0)).unwrap(), "delete");
        window.state_mut().store = Store::open_reader(&db, Duration::from_secs(10)).unwrap();
        window.state_mut().start_snapshot_reader(&ctx).unwrap();
        writer.execute_batch("BEGIN EXCLUSIVE").unwrap();
        writer.execute("UPDATE meta SET value='Other' WHERE key='user_name'", []).unwrap();
        let worker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(750));
            writer.execute_batch("ROLLBACK").unwrap();
        });
        window.state_mut().welcome = Some(crate::welcome::WelcomeState::new(None));
        let started = Instant::now();
        window.run_steps(2);
        let name = crate::welcome::user_name(window.state());
        let elapsed = started.elapsed();
        println!("two 1500x920 welcome frames under a 750ms exclusive lock: {elapsed:?}");
        worker.join().unwrap();
        assert_eq!(name, "Sky");
        assert!(elapsed < Duration::from_millis(200), "reopening the welcome screen waited for SQLite");
    }

    #[test]
    fn background_updates_never_wait_for_an_exclusive_database_lock_on_the_ui_thread() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jarvis.db");
        let sup = Supervisor::new(db.clone(), dir.path().into(), "fixture".into(), Arc::new(|_| None));
        let ctx = egui::Context::default();
        let mut app = JarvisApp::headless(&ctx, dir.path().into(), sup).unwrap();
        // Recreate a reader that cannot advance, independently of WAL or CPU speed.
        // A journal change needs a single connection. Reopen the UI side
        // read-only with the usual 10s lock timeout after selecting the journal.
        app.store = Store::open_in_memory().unwrap();
        let writer = rusqlite::Connection::open(&db).unwrap();
        assert_eq!(writer.query_row("PRAGMA journal_mode=DELETE", [], |row| row.get::<_, String>(0)).unwrap(), "delete");
        app.store = Store::open_reader(&db, Duration::from_secs(10)).unwrap();
        app.start_snapshot_reader(&ctx).unwrap();
        writer.execute_batch("BEGIN EXCLUSIVE").unwrap();
        writer.execute("INSERT INTO teams(id,name,description,project_path,permission_mode,isolate_plugins,created_at)
            VALUES('delayed','Delayed','','','ask',0,1)", []).unwrap();
        let worker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(750));
            writer.execute_batch("COMMIT").unwrap();
        });
        app.dirty = true;
        let started = Instant::now();
        for _ in 0..10 { app.maybe_refresh(); }
        let elapsed = started.elapsed();
        println!("ten desktop refresh polls under a 750ms exclusive lock: {elapsed:?}");
        worker.join().unwrap();
        assert!(elapsed < Duration::from_millis(100), "UI was blocked: {elapsed:?}");
        let limit = Instant::now() + Duration::from_secs(3);
        while Instant::now() < limit && app.snap.team("delayed").is_none() {
            app.maybe_refresh();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(app.snap.team("delayed").is_some(), "refresh must recover without another click");
    }

    #[test]
    fn idle_refresh_tracks_changes_without_reloading_every_second() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jarvis.db");
        let sup = Supervisor::new(db.clone(), dir.path().into(), "fixture".into(), Arc::new(|_| None));
        let mut app = JarvisApp::headless(&egui::Context::default(), dir.path().into(), sup).unwrap();
        let mut reloads = 0;
        for _ in 0..20 {
            let aged = Instant::now() - Duration::from_millis(1100);
            app.last_refresh = aged;
            app.last_poll = aged;
            app.maybe_refresh();
            if app.last_refresh != aged { reloads += 1; }
        }
        println!("idle snapshot reloads in 20 unchanged checks: {reloads}");
        assert_eq!(reloads, 0);
        app.last_poll = app.last_refresh;
        app.store.set_meta("local_probe","1").unwrap();
        app.maybe_refresh();
        assert!(app.last_refresh.elapsed() < Duration::from_secs(1));
        let other = Store::open(&db).unwrap();
        other.set_meta("remote_probe","1").unwrap();
        let aged = Instant::now() - Duration::from_millis(500);
        app.last_refresh = aged;
        app.last_poll = aged;
        app.maybe_refresh();
        assert_ne!(app.last_refresh, aged);
    }

    #[test]
    fn desktop_stop_buttons_do_not_wait_for_a_busy_writer_and_eventually_stop() {
        let mut timings = Vec::new();
        for stop_team in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let db = dir.path().join("jarvis.db");
            let project = dir.path().join("crates/jarvis-app");
            std::fs::create_dir_all(&project).unwrap();
            std::fs::write(project.join("Cargo.toml"), "").unwrap();
            let sup = Supervisor::new(db.clone(), dir.path().into(), "fixture".into(),
                Arc::new(|_| Some(jarvis_core::providers::CliCommand::plain("fake-cli"))));
            let ctx = egui::Context::default();
            let mut app = JarvisApp::headless(&ctx, dir.path().into(), sup).unwrap();
            let team = jarvis_core::selfbuild::ensure_team(&mut app.store, dir.path()).unwrap();
            app.sup.launch(&team.id, LaunchOptions::default()).unwrap();
            let lead = app.store.lead(&team.id).unwrap();
            app.store.update_runtime(&lead.id, |rt| rt.status = RunStatus::Working).unwrap();
            app.refresh();
            app.start_snapshot_reader(&ctx).unwrap();
            let writer = rusqlite::Connection::open(&db).unwrap();
            writer.execute_batch("BEGIN IMMEDIATE").unwrap();
            let worker = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(750));
                writer.execute_batch("ROLLBACK").unwrap();
            });
            let started = Instant::now();
            if stop_team { app.stop(&team.id); } else { app.stop_work(&team.id); }
            let elapsed = started.elapsed();
            println!("desktop stop (whole team = {stop_team}) with 750ms SQLite writer: {elapsed:?}");
            worker.join().unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            while app.store.runtime(&lead.id).status.is_busy() && Instant::now() < deadline {
                app.maybe_refresh();
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(!app.store.runtime(&lead.id).status.is_busy());
            assert_eq!(app.sup.is_launched(&team.id), !stop_team);
            assert_eq!(jarvis_core::delegation::is_owner_stopped(&app.store, &team.id), stop_team);
            app.sup.stop_all_and_wait(Duration::from_secs(4));
            timings.push(elapsed);
        }
        assert!(timings.iter().all(|t| *t < Duration::from_millis(150)), "stop blocked the desktop: {timings:?}");
    }

    /// A toast is readable from its first frame (it never starts faint), and with
    /// less motion it shows at full strength without sliding.
    #[test]
    fn toasts_are_readable_from_the_first_frame() {
        let (a, _) = toast_motion(0.0, 4.0, false);
        assert!(a >= 0.7, "a new toast starts at {a}");
        assert_eq!(toast_motion(0.0, 4.0, true), (1.0, 0.0));
        assert_eq!(toast_motion(1.0, 4.0, false), (1.0, 0.0));
        assert_eq!(toast_motion(5.0, 4.0, false).0, 0.0);
    }

    /// Saved layouts from before the tabbed team view (panes, split sizes, a schema version)
    /// still load: the team simply opens on its conversation, and the theme follows Windows.
    #[test]
    fn old_persisted_layouts_load_into_the_tabbed_team_view() {
        let old_json = r#"{"route":"Home","layout":{"graph":true,"chat":true,"board":true,"logs":true,"members":true,"sidebar":true,"members_w":250.0,"chat_w":390.0,"bottom_h":300.0,"chat_frac":0.6}}"#;
        let p: Persisted = serde_json::from_str(old_json).unwrap();
        assert_eq!(p.layout.tab, TeamTab::Conversation);
        assert_eq!(p.theme, crate::theme::ThemeChoice::System);
        let v2_json = r#"{"route":"Home","layout":{"v":2,"chat_frac":0.5}}"#;
        let p: Persisted = serde_json::from_str(v2_json).unwrap();
        assert_eq!(p.layout.tab, TeamTab::Conversation);
        let now = serde_json::to_string(&Persisted { route: Route::Home, layout: Layout { tab: TeamTab::Tasks }, theme: crate::theme::ThemeChoice::Dark }).unwrap();
        let back: Persisted = serde_json::from_str(&now).unwrap();
        assert_eq!((back.layout.tab, back.theme), (TeamTab::Tasks, crate::theme::ThemeChoice::Dark));
    }
}
