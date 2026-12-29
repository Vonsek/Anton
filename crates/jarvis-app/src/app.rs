//! Application state, routing and every user action.

mod approvals;
mod clicks;
pub(crate) use clicks::explain;
mod drafts;
mod links;
mod outbox;
pub(crate) use outbox::answer_key;
mod saving;
mod starts;
pub(crate) mod search;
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
use jarvis_core::supervisor::Supervisor;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Route {
    #[default]
    Home,
    Team(String),
    Accounts,
    /// The night's queue and what came of it. Never saved, so an older version can read the rest.
    Night,
    Settings(SettingsTab),
}

impl Route {
    /// The kind of page, without which team or thread it shows.
    fn kind(&self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Team(id) if jarvis_core::threads::is_thread(id) => "thread",
            Self::Team(_) => "team",
            Self::Accounts => "accounts",
            Self::Night => "night",
            Self::Settings(_) => "settings",
        }
    }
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
    SelfWork,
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
    /// The owner hid the overview beside Anton's chats.
    pub hide_overview: bool,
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
    ArchiveThread(String),
    /// Not an undo: the same place offers another try.
    StartTeam(String),
    /// A recording that could not be turned into text, and the team it was meant for.
    RetryVoice { wav: Arc<Vec<u8>>, target: Option<String> },
    DiscardChanges { id: String, saved: String },
    /// The version the files had before the owner went back in time.
    GoBack { id: String, saved: String },
}

pub struct Toast {
    pub text: String,
    pub kind: ToastKind,
    pub born: Instant,
    pub undo: Option<UndoAction>,
}

impl Toast {
    /// Seconds on screen. A kept recording waits for the owner to come back.
    fn life(&self) -> f32 {
        match (&self.undo, self.kind) {
            (Some(UndoAction::RetryVoice { .. }), _) => 30.0 * 60.0,
            (Some(UndoAction::StartTeam(_)), _) => 60.0,
            (_, ToastKind::Error) => 9.0,
            (Some(_), _) => 6.0,
            _ => 4.0,
        }
    }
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
    RenameThread { id: String, name: String },
    Recipe(Box<crate::recipes::Edit>),
    RunRecipe(Box<crate::recipes::Ask>),
    Changes(crate::changes::View),
    MemoryMap(Box<crate::memory_map::View>),
    Time(Box<crate::time_machine::View>),
    StartTwo(Box<crate::two::Start>),
    Two(Box<crate::two::View>),
    Find(Box<crate::finder::View>),
    Task(crate::dialogs::TaskDraft),
    Confirm { title: String, body: String, action: ConfirmAction },
    AddAccount { name: String, provider: Provider },
    AddKey { name: String, value: String, share: bool },
    SaveTemplate { team_id: String, name: String, description: String },
    Diagnostics { team_id: String },
    Shortcuts,
    Crop(crate::dialogs::crop::CropState),
    Point(Box<crate::point::View>),
    Replay(Box<crate::replay::View>),
}

pub enum ConfirmAction {
    DeleteTeam(String),
    /// A conversation that was brought in from Claude.
    RemoveImported(String),
    DeleteMember(String),
    DeleteTask(String),
    DeleteAccount(String),
    DeleteKey(String),
    DeleteTemplate(String),
    ClearLogs(String),
    /// A clean-up from the computer page, by its place in the list.
    CleanUp(usize),
    /// A program on the computer, by number and name.
    CloseProgram(u32, String),
    /// Replace the sign-in that the service also uses outside Anton.
    SignIn(Provider),
    /// Rules, pauses and an order of accounts that cannot be read.
    ResetChoices,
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
    /// When the owner last moved the mouse, clicked or wrote.
    used_at: Instant,
    pending_checkpoint: Option<(i64, Instant)>,
    /// The owner has been told that the end of a turn waits to be saved.
    end_waits: bool,
    pub dirty: bool,
    pub route: Route,
    pub layout: Layout,
    pub team_ui: HashMap<String, TeamUi>,
    pub dialog: Option<Dialog>,
    /// Optional companion to the active chat. Never persisted across profiles.
    pub(crate) memory_panel: Option<Box<crate::memory_map::View>>,
    /// "Se direkt": the page shown beside a thread.
    pub preview: Option<crate::preview::Panel>,
    /// What the wish that is being written would take.
    pub price: crate::price::State,
    pub toasts: Vec<Toast>,
    window_place: crate::window_place::WindowPlace,
    pub readiness: Arc<Mutex<HashMap<String, Readiness>>>,
    pub checking: Arc<Mutex<bool>>,
    pub quotas: Arc<Mutex<HashMap<String, jarvis_core::quota::AccountQuota>>>,
    pub checking_quotas: Arc<Mutex<bool>>,
    pub quotas_checked_once: bool,
    /// How accounts are chosen, for the Subscriptions page.
    pub account_rules: Option<std::rc::Rc<dyn crate::accounts::rules::AccountRules>>,
    pub account_page: Option<std::rc::Rc<crate::accounts::Stored>>,
    pub migrate: crate::settings::MigrateState,
    pub route_changed: Instant,
    pub welcome: Option<crate::welcome::WelcomeState>,
    /// Things you just handled, shown briefly as a checkmark before they leave the list.
    pub resolved: Vec<Resolved>,
    /// Which "Att göra" row the keyboard points at (J/K): its key, and its place for when it is gone.
    pub todo_focus: (String, usize),
    /// When the last provider check began, so a hanging one can say so.
    pub check_started: std::time::Instant,
    /// False in headless tests: never spawn real provider CLIs from a test.
    pub run_provider_checks: bool,
    /// The owner's settings (Inställningar › Allmänt and friends).
    pub prefs: jarvis_core::prefs::Prefs,
    pub(crate) saving: saving::Saving,
    /// What the open dialog started from, to notice unsaved text.
    pub(crate) dialog_start: Option<crate::dialogs::unsaved::Start>,
    /// The loop that moves work forward. None in tests and probes.
    pub engine: Option<Arc<crate::engine::Pulse>>,
    pub(crate) engine_silent: Option<Instant>,
    pub services: crate::services::Services,
    /// The idea box on the master screen (Anton builds itself).
    pub idea: String,
    /// A newer Anton was built by the Anton team and can be restarted into.
    pub(crate) release: crate::snapshot_reader::Release,
    check_updates: bool,
    version_confirmed: bool,
    /// The main chat, the threads and the phone server have been started.
    begun: bool,
    /// The change of version that the owner or Anton has begun, while the database is busy.
    swap: Option<Swap>,
    /// A new version is on trial. No agent, team or phone server starts before it is confirmed,
    /// because what they write would be lost if Anton goes back.
    pub(crate) held: Arc<AtomicBool>,
    /// The window is gone, and Anton only finishes. Another start waits for that.
    pub(crate) closing: Arc<AtomicBool>,
    /// The last sign of life from the window, also when it is minimized or behind others.
    pub(crate) alive: Arc<Mutex<Instant>>,
    /// Suggestions ticked to be built as one update.
    pub(crate) picked: std::collections::BTreeSet<i64>,
    reader: Option<crate::snapshot_reader::SnapshotReader>,
    clicks: clicks::Clicks,
    stops: stops::Stops,
    resumes: resumes::Resumes,
    starts: starts::Starts,
    approvals: approvals::Approvals,
    outbox: outbox::Outbox,
    drafts: drafts::Drafts,
    /// Ljust, mörkt or as Windows (Inställningar › Allmänt). Saved with the layout.
    pub theme: crate::theme::ThemeChoice,
    /// Files waiting to go with the next message, per composer.
    pub attachments: HashMap<String, Vec<PathBuf>>,
    /// Filter and message search in the sidebar (Ctrl+K).
    pub search: String,
    pub found: search::Found,
    pub reading: crate::state::Reading,
    pub night: crate::night::Form,
    pub point: crate::point::Point,
}

pub struct Resolved {
    pub key: String,
    pub text: String,
    pub color: egui::Color32,
    pub at: Instant,
}

type QuotaUpdate = (String, jarvis_core::quota::AccountQuota);
type QuotaProbe = Box<dyn FnOnce() -> QuotaUpdate + Send>;

fn read_quota(
    db: &std::path::Path, p: Provider, account: Option<&Account>, prev: Option<jarvis_core::quota::AccountQuota>,
) -> jarvis_core::quota::AccountQuota {
    match Store::open(db) {
        Ok(s) => jarvis_core::resets::probe(&s, p, account, prev),
        Err(e) => {
            eprintln!("Quota check: {e:#}");
            jarvis_core::quota::probe(p, account, None, prev)
        }
    }
}

/// How long the start waits for a database that another program holds, for example a backup.
const STARTUP_WAIT: Duration = Duration::from_secs(20);

/// The database of the start, with a word to the owner while it is held.
pub(crate) fn open_database(data_dir: &std::path::Path) -> anyhow::Result<Store> {
    // While an update is confirmed nobody may wait for an answer: the update goes back by itself.
    let trial = install_dir().is_some_and(|dir| dir.join("jarvis.exe.verifying").is_file());
    let db = data_dir.join("jarvis.db");
    let mut waiting = crate::waiting::Waiting::begin(&db);
    open_store(data_dir, STARTUP_WAIT, |e| {
        waiting.hide();
        let again = !trial && ask_to_retry(data_dir, e);
        if again { waiting = crate::waiting::Waiting::begin(&db); }
        again
    })
}

/// Without its database Anton has no window to show an error in, so try again and then ask.
fn open_store(data_dir: &std::path::Path, patience: Duration, mut ask: impl FnMut(&anyhow::Error) -> bool) -> anyhow::Result<Store> {
    use jarvis_core::profile_backup::rescue;
    let mut start = Instant::now();
    loop {
        match rescue::open(&data_dir.join("jarvis.db"), build_commit()) {
            // Waiting does not repair damage.
            Err(e) if start.elapsed() < patience && !rescue::is_damage(&e) => std::thread::sleep(Duration::from_millis(250)),
            Err(e) if ask(&e) => start = Instant::now(),
            result => return result,
        }
    }
}

fn ask_to_retry(data_dir: &std::path::Path, error: &anyhow::Error) -> bool {
    use crate::language::tr;
    use jarvis_core::profile_backup::rescue;
    if rescue::is_damage(error) {
        if let Err(e) = rescue::offer_at_next_start(&data_dir.join("jarvis.db")) {
            eprintln!("The next start may not offer a copy: {e:#}");
        }
        rfd::MessageDialog::new().set_title("Anton").set_level(rfd::MessageLevel::Error)
            .set_description(crate::language::current().text("Anton's database is damaged. Close Anton and open him again. He then looks for a good copy that you can use.")).show();
        return false;
    }
    let text = format!("{}\n\n{error:#}\n\n{}", tr("Anton kan inte öppna sin databas. Inget är borttaget."),
        tr("OK försöker igen. Avbryt stänger Anton."));
    rfd::MessageDialog::new().set_title("Anton").set_description(text)
        .set_level(rfd::MessageLevel::Error).set_buttons(rfd::MessageButtons::OkCancel).show() == rfd::MessageDialogResult::Ok
}

#[test]
fn a_database_that_is_held_for_a_moment_does_not_stop_the_start() {
    let dir = tempfile::tempdir().unwrap();
    // A folder in the way of the file is an error that goes away without a restart.
    let blocked = dir.path().join("jarvis.db");
    std::fs::create_dir(&blocked).unwrap();
    let path = blocked.clone();
    let other = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(600));
        std::fs::remove_dir(path).unwrap();
    });
    open_store(dir.path(), Duration::from_secs(30), |e| panic!("asked although it was over soon: {e:#}")).unwrap();
    other.join().unwrap();

    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("jarvis.db")).unwrap();
    let mut asked = 0;
    let result = open_store(dir.path(), Duration::ZERO, |_| { asked += 1; asked < 3 });
    assert!(result.is_err());
    assert_eq!(asked, 3);
}

#[test]
fn a_damaged_database_is_not_waited_for() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("jarvis.db"), vec![0; 4096]).unwrap();
    let mut asked = 0;
    // An hour of patience would never end.
    assert!(open_store(dir.path(), Duration::from_secs(3600), |_| { asked += 1; false }).is_err());
    assert_eq!(asked, 1);
}

fn quota_updates(probes: Vec<QuotaProbe>) -> impl Iterator<Item = QuotaUpdate> {
    let (send, receive) = std::sync::mpsc::channel();
    for probe in probes {
        let send = send.clone();
        std::thread::spawn(move || {
            if send.send(probe()).is_err() {
                eprintln!("The quota collector closed before a probe finished.");
            }
        });
    }
    drop(send);
    receive.into_iter()
}

impl JarvisApp {
    pub fn new(cc: &eframe::CreationContext<'_>, data_dir: PathBuf, sup: Supervisor) -> anyhow::Result<JarvisApp> {
        sup.use_single_voice();
        theme::install(&cc.egui_ctx);
        let store = open_database(&data_dir)?;
        let held = install_dir().is_some_and(|dir| {
            use jarvis_core::selfbuild::release::{started, Start};
            started(store.path(), &dir) != Start::Normal
        });
        let persisted: Persisted = cc.storage.and_then(|s| eframe::get_value(s, eframe::APP_KEY))
            .unwrap_or_else(|| Persisted { theme: theme::ThemeChoice::Dark, ..Default::default() });
        let mut app = JarvisApp {
            snap: Snapshot::default(),
            store,
            sup: sup.clone(),
            data_dir,
            last_version: -1,
            local_changes: None,
            last_refresh: Instant::now(),
            last_poll: Instant::now(),
            next_frame: None,
            used_at: Instant::now(),
            pending_checkpoint: None,
            end_waits: false,
            dirty: true,
            route: Route::Home,
            layout: persisted.layout,
            team_ui: HashMap::new(),
            dialog: None,
            memory_panel: None,
            preview: None,
            price: Default::default(),
            toasts: vec![],
            window_place: crate::window_place::WindowPlace::read(cc.storage),
            readiness: Arc::new(Mutex::new(HashMap::new())),
            checking: Arc::new(Mutex::new(false)),
            quotas: Arc::new(Mutex::new(HashMap::new())),
            checking_quotas: Arc::new(Mutex::new(false)),
            quotas_checked_once: false,
            account_rules: Some(std::rc::Rc::new(crate::accounts::Connected(sup.clone()))),
            account_page: None,
            migrate: Default::default(),
            route_changed: Instant::now(),
            welcome: None,
            resolved: vec![],
            todo_focus: Default::default(),
            check_started: std::time::Instant::now(),
            run_provider_checks: true,
            prefs: Default::default(),
            saving: Default::default(),
            dialog_start: None,
            engine: None,
            engine_silent: None,
            services: Default::default(),
            idea: String::new(),
            release: Default::default(),
            check_updates: true,
            version_confirmed: false,
            begun: false,
            swap: None,
            held: Arc::new(AtomicBool::new(held)),
            closing: Default::default(),
            alive: Arc::new(Mutex::new(Instant::now())),
            picked: Default::default(),
            reader: None,
            clicks: Default::default(),
            stops: Default::default(),
            resumes: Default::default(),
            starts: Default::default(),
            approvals: Default::default(),
            outbox: Default::default(),
            drafts: Default::default(),
            theme: persisted.theme,
            attachments: HashMap::new(),
            search: String::new(),
            found: Default::default(),
            reading: Default::default(),
            night: Default::default(),
            point: Default::default(),
        };
        app.refresh();
        app.restore_drafts(&cc.egui_ctx);
        app.welcome = Some(crate::welcome::WelcomeState::new(app.snap.last_closed));
        if let Route::Team(id) = &app.route {
            if app.snap.team(id).is_none() {
                app.route = Route::Home;
            }
        }
        app.check_providers();
        app.read_prefs();
        if !held {
            crate::voice::clear_leftovers(&app.data_dir);
        }
        // With the reader there, the start of all work goes on beside the window.
        app.start_snapshot_reader(&cc.egui_ctx)?;
        app.begin_work();
        app.store.wait_at_most(Some(jarvis_core::store::CLICK_WAIT)); // From here on the window writes for clicks.
        Ok(app)
    }

    /// The phone app: a small web server on this PC, reached over Tailscale.
    pub fn start_phone_app(&mut self) {
        if self.saving.problem.is_none() && !self.prefs.mobile_on {
            return;
        }
        if !self.phone_key_ready() {
            return;
        }
        crate::mobile::start(self.data_dir.clone(), self.sup.clone(), self.prefs.mobile_port);
        crate::mobile::setup_tailscale(self.prefs.mobile_port);
    }

    /// For tests and screenshots: build without an eframe context.
    #[cfg(any(test, feature = "desktop-probe"))]
    pub fn headless(ctx: &egui::Context, data_dir: PathBuf, sup: Supervisor) -> anyhow::Result<JarvisApp> {
        sup.use_single_voice();
        theme::install(ctx);
        let store = Store::open(&data_dir.join("jarvis.db"))?;
        jarvis_core::status::record_running_build(&store, build_commit())?;
        let mut app = JarvisApp {
            snap: Snapshot::default(),
            store,
            sup: sup.clone(),
            data_dir,
            last_version: -1,
            local_changes: None,
            last_refresh: Instant::now(),
            last_poll: Instant::now(),
            next_frame: None,
            used_at: Instant::now(),
            pending_checkpoint: None,
            end_waits: false,
            dirty: true,
            route: Route::Home,
            layout: Layout::default(),
            team_ui: HashMap::new(),
            dialog: None,
            memory_panel: None,
            preview: None,
            price: Default::default(),
            toasts: vec![],
            window_place: Default::default(),
            readiness: Arc::new(Mutex::new(HashMap::new())),
            checking: Arc::new(Mutex::new(false)),
            quotas: Arc::new(Mutex::new(HashMap::new())),
            checking_quotas: Arc::new(Mutex::new(false)),
            quotas_checked_once: true,
            account_rules: Some(std::rc::Rc::new(crate::accounts::Connected(sup.clone()))),
            account_page: None,
            migrate: Default::default(),
            route_changed: Instant::now() - Duration::from_secs(10),
            welcome: None,
            resolved: vec![],
            todo_focus: Default::default(),
            check_started: std::time::Instant::now(),
            run_provider_checks: false,
            prefs: Default::default(),
            saving: Default::default(),
            dialog_start: None,
            engine: None,
            engine_silent: None,
            services: Default::default(),
            idea: String::new(),
            release: Default::default(),
            check_updates: false,
            version_confirmed: false,
            begun: true,
            swap: None,
            held: Default::default(),
            closing: Default::default(),
            alive: Arc::new(Mutex::new(Instant::now())),
            picked: Default::default(),
            reader: None,
            clicks: Default::default(),
            stops: Default::default(),
            resumes: Default::default(),
            starts: Default::default(),
            approvals: Default::default(),
            outbox: Default::default(),
            drafts: Default::default(),
            theme: crate::theme::ThemeChoice::Light,
            attachments: HashMap::new(),
            search: String::new(),
            found: Default::default(),
            reading: Default::default(),
            night: Default::default(),
            point: Default::default(),
        };
        app.read_prefs();
        app.quiet_prefs();
        app.refresh();
        app.restore_drafts(ctx);
        Ok(app)
    }

    /// A hint for open views that use their own read-only database connection.
    pub(crate) fn snapshot_time(&self) -> Instant { self.last_refresh }

    pub fn refresh(&mut self) {
        // Observe writes before the snapshot. A concurrent commit must invalidate the next draw.
        let version = self.store.data_version();
        let changes = self.store.local_changes();
        // The window waits here, so keep every chat that has not changed.
        let mut cache = self.snap.cache.clone();
        match Snapshot::load_with(&self.store, &self.sup.launched_teams(), &self.sup.quick_answering_teams(), &mut cache) {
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
                    if let Some(Err(error)) = update.older.map(|older| self.reading.receive(older)) {
                        self.toast_err(format!("Kunde inte uppdatera vyn. {error:#}"));
                    }
                    if let Some(view) = update.view {
                        // A newer local edit takes priority over an older read.
                        // Release either discarded view on the reader's thread.
                        let retired = if self.dirty {
                            view.snapshot
                        } else {
                            let old = std::mem::replace(&mut self.snap, view.snapshot);
                            self.apply_quotas(view.quotas);
                            self.services.scan_pending = true;
                            self.confirm_version();
                            self.last_refresh = Instant::now();
                            old
                        };
                        if let Some(reader) = &self.reader {
                            reader.retire(retired);
                        }
                    }
                }
                Err(error) => self.toast_err(format!("Kunde inte uppdatera vyn. {error:#}")),
            }
        }
        if (self.dirty || self.last_poll.elapsed() >= Duration::from_millis(100))
            && self.reader.as_mut().is_some_and(|reader|
                reader.schedule(self.dirty, self.check_updates, self.reading.wanted()))
        {
            self.last_poll = Instant::now();
            self.dirty = false;
        }
    }

    /// The profile is read and the window answers. An update that gets this far has worked. It
    /// does not have to be drawn: the first view also arrives on a locked or minimized screen.
    fn confirm_version(&mut self) {
        if let Some(install) = install_dir().filter(|_| !self.version_confirmed) { self.patiently(|app| app.confirm_version_in(&install)); }
    }

    fn confirm_version_in(&mut self, install: &std::path::Path) {
        use jarvis_core::selfbuild::release;
        // Too late: the swap script is already going back to the previous version.
        if !release::confirm_start(self.store.path(), install) { return; }
        self.version_confirmed = true;
        let settled = release::settle(&self.store, build_commit(), install);
        self.act(settled);
        self.held.store(false, Ordering::Release);
        self.begin_work();
    }

    /// Stops the agents, starts the hidden swap script and closes Anton; it comes back updated.
    pub fn restart_into_update(&mut self, ctx: &egui::Context) {
        if self.update_must_wait() { return; }
        let waiting = jarvis_core::selfbuild::release::waiting(&self.store);
        if let Some(change) = self.act(waiting).flatten() {
            self.begin_swap(ctx, change.id, change.release.map(|r| r.commit), false);
        }
    }

    /// The way back from the newest update, in the same guarded way.
    pub fn undo_update(&mut self, ctx: &egui::Context, id: i64) {
        if self.update_must_wait() { return; }
        let change = jarvis_core::selfbuild::changes::get(&self.store, id);
        if let Some(change) = self.act(change) {
            self.begin_swap(ctx, id, change.previous.map(|r| r.commit).filter(|c| !c.is_empty()), true);
        }
    }

    fn begin_swap(&mut self, ctx: &egui::Context, id: i64, expected: Option<String>, undo: bool) {
        let Some(install) = install_dir() else { return };
        self.swap = Some(Swap { id, expected, undo, install, since: Instant::now(), told: false });
        self.poll_swap(ctx);
    }

    /// Its first write is tried again in the next frames, like a click. Nothing has stopped before
    /// that is saved, and what the owner sends meanwhile goes first.
    pub(crate) fn poll_swap(&mut self, ctx: &egui::Context) {
        // The owner can start a draft between a busy checkpoint and its retry.
        if self.swap.is_some() && self.night.has_unsent_job() {
            self.swap = None;
            self.take_starts_back();
            self.toast_info(UNSENT_NIGHT_JOB);
            return;
        }
        if self.something_is_saved() {
            // Nothing has stopped for it yet, and much later the restart would come as a surprise.
            if self.swap.as_ref().is_some_and(|swap| swap.since.elapsed() >= clicks::GIVE_UP) {
                self.swap = None;
                self.take_starts_back();
                self.toast_info(STILL_SAVING);
            }
            return;
        }
        let Some(mut swap) = self.swap.take() else { return };
        self.end_starts();
        let checkpoint = self.sup.stop_all_for_update(swap.expected.clone());
        let waited = swap.since.elapsed();
        if waited < clicks::GIVE_UP && checkpoint.as_ref().is_err_and(jarvis_core::store::is_busy_anyhow) {
            self.sup.hold_starts(false);
            if waited >= clicks::SHOW && !swap.told {
                self.toast_info("Databasen är tillfälligt upptagen.");
                swap.told = true;
            }
            self.swap = Some(swap);
        } else if self.act(checkpoint).is_none() {
            self.take_starts_back();
        } else {
            self.patiently(|app| app.swap_version(ctx, swap));
        }
    }

    fn swap_version(&mut self, ctx: &egui::Context, swap: Swap) {
        use jarvis_core::selfbuild::release;
        let Swap { id, expected, undo, install, .. } = swap;
        crate::services::update_started(self, expected.as_deref());
        let prepared = if undo {
            release::prepare_undo(&self.store, &self.data_dir, &install, id)
        } else {
            release::prepare_install(&self.store, &self.data_dir, &install, id)
        };
        let notice = crate::language::Words::new(&self.prefs.ui_language).text(NO_WAY_BACK)
            .replace("{path}", &self.store.path().display().to_string());
        let started = self.act(prepared).is_some_and(|swap| {
            let started = self.act(release::start(&swap, &install, &notice)).is_some();
            if !started {
                let back = release::cancel(&self.store, &swap);
                self.act(back);
            }
            started
        });
        if started {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else {
            // The swap never started: take the teams back now, not at the next start.
            self.take_starts_back();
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
        self.idea_sent(reply);
        true
    }

    /// An answer that came at once is shown also when the owner is on another page.
    pub(crate) fn idea_sent(&mut self, reply: Option<String>) {
        if self.route == Route::Home { self.reading.latest(); }
        if let Some(reply) = reply.filter(|_| self.route != Route::Home) {
            let first = reply.lines().next().unwrap_or(&reply);
            self.toast_info(crate::conv::humanize_answer(first, &self.snap.names));
        }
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

    /// New data only when a frame begins. egui draws a frame once more when the first pass moved what the owner
    /// reads, to put it back. With more messages in that pass, it would be somewhere else again.
    fn refresh_in(&mut self, ctx: &egui::Context) {
        if ctx.current_pass_index() == 0 { self.maybe_refresh(); }
    }

    fn maybe_refresh(&mut self) {
        self.begin_work();
        self.poll_clicks();
        self.poll_stops();
        self.poll_resumes();
        self.poll_starts();
        self.poll_approvals();
        self.poll_outbox();
        self.settle_prefs();
        // Until then the agent looks as if it works or is done, and nothing else says why.
        let end_waits = self.sup.an_end_waits(Duration::from_secs(10));
        if end_waits && !self.end_waits {
            self.toast_err("Det sista från en agent är inte sparat än. Databasen är upptagen eller disken full. Anton försöker igen av sig själv.");
        }
        self.end_waits = end_waits;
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
        self.toasts.push(Toast { text: crate::language::tr_text(text.into()), kind: ToastKind::Ok, born: Instant::now(), undo: None });
    }
    pub fn toast_undo(&mut self, text: impl Into<String>, undo: UndoAction) {
        self.toasts.push(Toast { text: crate::language::tr_text(text.into()), kind: ToastKind::Ok, born: Instant::now(), undo: Some(undo) });
    }
    /// The team did not start. Offer another try.
    fn toast_start(&mut self, team: Option<String>, text: String) {
        self.toast_err(text);
        if let Some(toast) = self.toasts.last_mut() {
            toast.undo = team.map(UndoAction::StartTeam);
        }
    }
    /// An error the owner can do something about right in the message.
    pub fn toast_retry(&mut self, text: impl Into<String>, retry: UndoAction) {
        self.toasts.push(Toast { text: crate::language::tr_text(text.into()), kind: ToastKind::Error, born: Instant::now(), undo: Some(retry) });
    }
    pub fn toast_info(&mut self, text: impl Into<String>) {
        self.toasts.push(Toast { text: crate::language::tr_text(text.into()), kind: ToastKind::Info, born: Instant::now(), undo: None });
    }
    pub fn toast_err(&mut self, text: impl Into<String>) {
        self.toasts.push(Toast { text: crate::language::tr_text(text.into()), kind: ToastKind::Error, born: Instant::now(), undo: None });
    }

    /// Runs an action, shows its error as a toast, and refreshes.
    pub fn act<T>(&mut self, r: anyhow::Result<T>) -> Option<T> {
        self.dirty = true;
        self.account_page = None;
        match r {
            Ok(v) => Some(v),
            Err(e) => {
                self.toast_err(explain(&e));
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
        let result = if jarvis_core::assistant::is_direct(team_id) {
            jarvis_core::assistant::send_to(&mut self.store, &self.sup, &self.data_dir, team_id, text, uploaded.paths())
        } else {
            jarvis_core::assistant::send_project(&mut self.store, &self.sup, team_id, to, text, uploaded.paths())
        };
        if self.act(result).is_none() { return false; }
        uploaded.commit();
        true
    }

    /// Opens an empty conversation, in a project folder when one is given.
    /// False leaves the current conversation in place.
    pub fn new_thread(&mut self, ctx: &egui::Context, project: Option<&str>) -> bool {
        let created = jarvis_core::threads::create(&mut self.store, &self.data_dir, "", project);
        let Some(team) = self.act(created) else { return false };
        self.refresh();
        crate::conv::focus(ctx, &team.id);
        self.go(Route::Team(team.id));
        true
    }

    /// Asks before a conversation from Claude is removed, and says what would be lost.
    pub fn ask_remove_imported(&mut self, thread: &str, name: &str) {
        let written = jarvis_core::claude_import::written_since(&self.store, thread);
        let Some(written) = self.act(written) else { return };
        let words = crate::language::Words::new(&self.prefs.ui_language);
        let mut body = words.text("Work in progress stops, and the conversation and what Anton has stored about it are removed. The chat in Claude, your files and Anton's memory are kept. Backups of the database and the AI program's own session files can still hold the text.").to_owned();
        if written > 0 {
            body.push_str("\n\n");
            body.push_str(&words.text("You have written here since you brought it in. Your messages ({count}) and Anton's answers are removed too, and they are not in Claude.").replace("{count}", &written.to_string()));
        }
        let title = words.text("Remove {name} from Anton?").replace("{name}", &crate::home::title(words, name));
        self.dialog = Some(Dialog::Confirm { title, body, action: ConfirmAction::RemoveImported(thread.to_owned()) });
    }

    /// Brings an archived thread back to the list, and then shows it.
    pub fn restore_thread(&mut self, id: &str) {
        let id = id.to_owned();
        let thread = id.clone();
        let from = self.route.clone();
        self.save_click(move |s| s.write(|| jarvis_core::threads::set_archived(s, &thread, false)), move |app| {
            app.refresh();
            // He can have begun something else while the click waited.
            if app.route == from { app.go(Route::Team(id)); }
        });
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
        let Some(team) = self.snap.assistant.iter_mut().chain(self.snap.threads.iter_mut()).chain(self.snap.teams.iter_mut())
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

    pub fn create_task(&mut self, draft: &Task) -> Option<Task> {
        let result = self.store.create_board_task(draft, self.sup.is_launched(&draft.team_id));
        self.act(result)
    }

    pub fn move_task(&mut self, task_id: &str, status: TaskStatus) {
        self.move_card(task_id, status, |_| {});
    }

    /// The task dialog, an agent or the phone can change the card while the click waits.
    fn move_card(&mut self, task_id: &str, status: TaskStatus, saved: impl FnOnce(&mut Self) + 'static) {
        let (card, id) = (task_id.to_owned(), task_id.to_owned());
        self.save_click_on(task_id, move |s| Ok(s.task(&card)?.status), move |s| s.set_task_status(&id, status), saved);
    }

    pub fn move_task_with_undo(&mut self, task_id: &str, number: i64, prev: TaskStatus, status: TaskStatus) {
        if prev == status {
            return;
        }
        let id = task_id.to_owned();
        self.move_card(task_id, status, move |app| {
            app.toast_undo(format!("Flyttade #{number} till {}", status.label()), UndoAction::MoveTask { task_id: id, prev });
        });
    }

    /// The owner does not want what Anton saved from a message.
    pub fn undo_note(&mut self, note: &str) {
        use jarvis_core::memory::private;
        // The same Undo once more takes back the first one, so two clicks on a busy database count as one.
        let (id, about) = (note.to_owned(), format!("note:{note}"));
        let shown = move |s: &Store| Ok(private::saved(s)?.into_values().flat_map(|chat| chat.into_values().flatten()).find(|n| n.id == id));
        let id = note.to_owned();
        self.save_click_on(&about, shown, move |s| private::undo(s, &id), |app| {
            app.toast("Ångrat");
            app.refresh();
        });
    }

    fn run_undo(&mut self, undo: UndoAction) {
        match undo {
            UndoAction::DiscardChanges { id, saved } => crate::changes::start(self, &id, crate::changes::Job::Undo(saved)),
            UndoAction::GoBack { id, saved } => crate::changes::start(self, &id, crate::changes::Job::Back(None, saved)),
            UndoAction::MoveTask { task_id, prev } => {
                self.move_card(&task_id, prev, |app| app.toast("Ångrat"));
            }
            UndoAction::ArchiveThread(id) => self.restore_thread(&id),
            UndoAction::StartTeam(id) => self.start_again(id),
            UndoAction::RetryVoice { wav, target } => crate::services::retry_voice(self, wav, target),
            UndoAction::MarkRead(change) => {
                if self.act(change.undo(&self.store)).is_some() {
                    self.toast("Ångrat");
                }
            }
        }
    }

    fn remove_saved(&mut self, id: &str, remove: fn(&Store, &str) -> anyhow::Result<()>, done: &'static str) {
        let id = id.to_owned();
        self.save_click(move |s| remove(s, &id), move |app| app.toast(done));
    }

    pub fn confirm(&mut self, action: ConfirmAction) {
        match &action {
            ConfirmAction::SignIn(p) => self.open_login(*p, None),
            ConfirmAction::CleanUp(i) => {
                let i = *i;
                self.services.job(&self.sup, move || jarvis_core::syswatch::cleanup(i));
            }
            ConfirmAction::CloseProgram(pid, name) => {
                let (pid, name) = (*pid, name.clone());
                self.services.job(&self.sup, move || {
                    jarvis_core::syswatch::kill(pid, &name).map(|()| format!("{name} är stängt"))
                });
            }
            ConfirmAction::DeleteTeam(id) => self.delete_team(id),
            ConfirmAction::RemoveImported(id) => self.remove_imported(id),
            ConfirmAction::DeleteMember(id) => {
                let member = id.clone();
                self.work(&format!("remove:{id}"), move |sup| sup.remove_member(&member), |app, result| {
                    if app.act(result).is_some() { app.toast("Medlemmen är borttagen"); }
                });
            }
            ConfirmAction::DeleteTask(id) => self.remove_saved(id, Store::delete_task, "Uppgiften är borttagen"),
            ConfirmAction::DeleteAccount(id) => self.remove_saved(id, Store::delete_account, "Kontot är borttaget"),
            ConfirmAction::DeleteKey(id) => self.remove_saved(id, Store::delete_secret, "Nyckeln är borttagen"),
            ConfirmAction::DeleteTemplate(id) => self.remove_saved(id, Store::delete_template, "Mallen är borttagen"),
            ConfirmAction::ClearLogs(id) => self.remove_saved(id, Store::clear_logs, "Loggen är rensad"),
            ConfirmAction::ResetChoices => {
                let reset = self.store.try_interactive_write(|| jarvis_core::supervisor::accounts::reset_choices(&self.store));
                if self.act(reset).is_some() { self.toast("Dina val är återställda"); }
            }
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
        let db = self.data_dir.join("jarvis.db");
        std::thread::spawn(move || {
            let mut jobs: Vec<std::thread::JoinHandle<(String, Option<String>, Readiness)>> = vec![];
            for p in Provider::ALL {
                jobs.push(std::thread::spawn(move || {
                    let cli = jarvis_core::providers::resolve_cli(jarvis_core::providers::binary_name(p));
                    (format!("{}:", p.as_str()), None, jarvis_core::readiness::check(p, None, cli))
                }));
            }
            for a in accounts {
                jobs.push(std::thread::spawn(move || {
                    let cli = jarvis_core::providers::resolve_cli(jarvis_core::providers::binary_name(a.provider));
                    (format!("{}:{}", a.provider.as_str(), a.id), Some(a.id.clone()), jarvis_core::readiness::check(a.provider, Some(&a), cli))
                }));
            }
            let store = Store::open(&db).ok();
            for j in jobs {
                if let Ok((k, account, r)) = j.join() {
                    if let Some(s) = &store {
                        if account.is_none() {
                            jarvis_core::supervisor::accounts::note_installed(s, r.provider, r.installed);
                        }
                        jarvis_core::supervisor::accounts::note_login(s, r.provider, account.as_deref(), &r.login);
                    }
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
            let mut probes: Vec<QuotaProbe> = vec![];
            for p in Provider::ALL {
                let k = jarvis_core::quota::key(p, None);
                let prev = existing.get(&k).cloned();
                let db = db.clone();
                probes.push(Box::new(move || (k, read_quota(&db, p, None, prev))));
            }
            for a in accounts {
                let k = jarvis_core::quota::key(a.provider, Some(&a.id));
                let prev = existing.get(&k).cloned();
                let db = db.clone();
                probes.push(Box::new(move || (k, read_quota(&db, a.provider, Some(&a), prev))));
            }
            let updates = quota_updates(probes);
            let st = Store::open(&db).ok();
            if let Some(s) = &st {
                jarvis_core::credits::refresh(s);
            }
            for (k, q) in updates {
                let saved = match &st {
                    Some(s) => jarvis_core::quota::save_probe(s, q),
                    None => q,
                };
                out.lock().unwrap().insert(k, saved);
            }
            *checking.lock().unwrap() = false;
        });
    }

    /// Opens a console window that signs an account in.
    pub fn login(&mut self, provider: Provider, account: Option<&Account>) {
        // The usual sign-in belongs to the service itself, so a new one changes it everywhere.
        if account.is_none() && matches!(provider, Provider::Claude | Provider::Codex) && !crate::accounts::signed_out(self, provider, None) {
            let words = crate::language::Words::new(&self.prefs.ui_language);
            let text = |key| words.text(key).replace("{service}", provider.label());
            self.dialog = Some(Dialog::Confirm {
                title: text("Replace the {service} sign-in?"),
                body: text("Default uses the same sign-in as {service} on this computer. If you sign in with another account, it is replaced there too, even when you use it outside Anton. To keep both, choose Add account."),
                action: ConfirmAction::SignIn(provider),
            });
            return;
        }
        self.open_login(provider, account);
    }

    fn open_login(&mut self, provider: Provider, account: Option<&Account>) {
        if !self.run_provider_checks {
            return;
        }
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
            Ok(mut child) => {
                let key = format!("{}:{}", provider.as_str(), account.map_or("", |a| a.id.as_str()));
                let account = account.cloned();
                let (db, quotas) = (self.data_dir.join("jarvis.db"), self.quotas.clone());
                recheck_after_login(self.readiness.clone(), self.checking.clone(), key,
                    move || { let _ = child.wait(); },
                    move || {
                        let now = jarvis_core::readiness::check(provider, account.as_ref(), Some(cli));
                        after_login(db, quotas, provider, account, &now.login);
                        now
                    });
                self.toast_info("Ett inloggningsfönster öppnades. Statusen uppdateras av sig själv när du är klar.")
            }
            Err(e) => self.toast_err(format!("Kunde inte öppna inloggningen: {e}")),
        }
    }

    pub fn open_folder(&mut self, path: &str) {
        let r = std::process::Command::new("explorer").arg(path).spawn();
        if r.is_err() {
            self.toast_err("Kunde inte öppna mappen");
        }
    }

    /// Points at a file in Explorer. Never opens it, since a file in a project can be a program.
    pub fn show_in_folder(&mut self, path: &std::path::Path) {
        if !path.is_file() {
            self.toast_err("Filen finns inte längre");
            return;
        }
        let mut c = std::process::Command::new("explorer");
        let path = path.to_string_lossy().replace('/', "\\");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // Explorer reads its own command line. A file name cannot hold a quotation mark.
            c.raw_arg(format!("/select,\"{path}\""));
        }
        #[cfg(not(windows))]
        c.arg(path);
        if c.spawn().is_err() { self.toast_err("Kunde inte öppna mappen"); }
    }

    pub fn agent_kit_path(&self) -> String {
        self.store.get_meta("agent_kit_path").unwrap_or_default()
    }

    // ---------------- frame ----------------

    pub fn frame(&mut self, ui: &mut egui::Ui) {
        let frame_start = Instant::now();
        crate::language::set_current(crate::language::Words::new(&self.prefs.ui_language));
        // egui marks and copies the wrong words of text that is read from the right, see `rtl`.
        let marks = !["ar", "ur"].contains(&self.prefs.ui_language.as_str());
        if ui.ctx().global_style().interaction.selectable_labels != marks {
            ui.ctx().all_styles_mut(|style| style.interaction.selectable_labels = marks);
        }
        ui.style_mut().interaction.selectable_labels = marks;
        let visible = ui.ctx().input(|i| i.viewport().minimized != Some(true));
        self.services.diagnostics.watch(&self.data_dir);
        self.services.diagnostics.route = self.route.kind();
        self.services.diagnostics.frame(frame_start,visible);
        if visible && self.services.diagnostics.update(frame_start) {
            self.toast_info("Antons privata minne har vuxit med minst 128 MiB under tio mätintervall. Se Dator.");
        }
        self.services.diagnostics.phase("refresh");
        self.refresh_in(ui.ctx());
        let ctx = ui.ctx().clone();
        crate::conv::set_agent_names(&ctx, &self.snap.names);
        crate::theme::keep_sharp(&ctx);
        self.theme.apply(&ctx);
        crate::theme::sync(&ctx);
        self.resolved.retain(|r| r.at.elapsed() < Duration::from_millis(1100));
        self.services.diagnostics.phase("settings");
        self.apply_prefs(&ctx);
        self.services.diagnostics.phase("services");
        // With several accounts, a sign-in that expired matters before the next turn. `resets` reads the limits.
        if self.run_provider_checks && !self.snap.accounts.is_empty() && self.check_started.elapsed() > Duration::from_secs(30 * 60) {
            self.check_providers();
        }
        crate::services::tick(self, &ctx);
        crate::unanswered::frame(self, &ctx);
        self.services.diagnostics.phase("view");
        crate::shell::shell(self, ui);
        self.services.diagnostics.phase("dialogs");
        crate::dialogs::show(self, &ctx);
        self.open_links(&ctx);
        self.poll_drafts(&ctx);
        self.show_toasts(&ctx);
        // Anchor animation deadlines to the previous target, not the end of painting.
        // Input can still wake the window between deadlines.
        if ctx.input(|i| i.viewport().minimized == Some(true)) {
            self.next_frame = None;
            ctx.request_repaint_after(Duration::from_millis(350));
        } else {
            if ctx.input(|i| !i.events.is_empty()) { self.used_at = frame_start; }
            let resting = self.used_at.elapsed() > Duration::from_secs(5) && !self.snap.assistant.iter().chain(&self.snap.threads).chain(&self.snap.teams).any(|t| t.working() > 0);
            let period = frame_period(crate::motion::reduced(), ctx.input(|i| i.focused), resting);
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

    fn apply_prefs(&mut self, ctx: &egui::Context) {
        let zoom = self.prefs.ui_scale.clamp(0.75, 2.0);
        if (ctx.zoom_factor() - zoom).abs() > 0.001 {
            ctx.set_zoom_factor(zoom);
        }
        crate::motion::set_forced(self.prefs.reduce_motion);
    }

    fn show_toasts(&mut self, ctx: &egui::Context) {
        self.toasts.retain(|t| t.born.elapsed().as_secs_f32() < t.life());
        if self.toasts.is_empty() {
            return;
        }
        // Stay above a writing field at the bottom, so a warning never covers Send.
        let screen = ctx.content_rect();
        let mut y = crate::conv::composer_top(ctx)
            .filter(|top| *top > screen.center().y)
            .map_or(20.0, |top| screen.bottom() - top + 20.0);
        let mut close: Option<usize> = None;
        let mut run_undo: Option<(usize, UndoAction)> = None;
        let reduced = crate::motion::reduced();
        for (i, t) in self.toasts.iter().enumerate().rev().take(4) {
            let age = t.born.elapsed().as_secs_f32();
            let (a, slide) = toast_motion(age, t.life(), reduced);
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
                        .stroke(egui::Stroke::new(1.0, theme::pal().rule))
                        .corner_radius(egui::CornerRadius::same(theme::R_MD))
                        .inner_margin(egui::Margin::symmetric(14, 10))
                        .shadow(egui::Shadow { offset: [0, 4], blur: 16, spread: 0, color: Color32::from_black_alpha(if theme::is_dark() { 140 } else { 32 }) })
                        .show(ui, |ui| {
                            ui.set_max_width(440.0);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 10.0;
                                let (r, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                                ui.painter().circle_filled(r.center(), 4.0, color);
                                // Long words wrap beside the buttons and never push them out of a narrow window.
                                let width = (screen.width() - 80.0).min(440.0) - if t.undo.is_some() { 190.0 } else { 60.0 };
                                ui.scope(|ui| {
                                    ui.set_max_width(width.max(120.0));
                                    ui.add(egui::Label::new(RichText::new(&t.text).size(14.0).color(theme::pal().ink)).wrap());
                                });
                                if let Some(u) = &t.undo {
                                    let label = if matches!(u, UndoAction::StartTeam(_) | UndoAction::RetryVoice { .. }) { "Försök igen" } else { "Ångra" };
                                    if ui.add(theme::secondary(label).min_size(egui::vec2(0.0, 28.0))).clicked() {
                                        run_undo = Some((i, u.clone()));
                                    }
                                }
                                let shut = ui.add(theme::ghost("\u{E4F6}").min_size(egui::vec2(28.0, 28.0))).on_hover_text(crate::language::tr("Stäng"));
                                shut.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, crate::language::tr("Stäng meddelandet")));
                                if shut.clicked() {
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

const STILL_SAVING: &str = "Något startar eller sparas fortfarande. Försök igen om en stund.";
const UNSENT_NIGHT_JOB: &str = "Lägg nattjobbet i kön eller töm utkastet innan du startar om Anton.";
/// The swap script shows it if it can neither finish nor go back.
pub(crate) const NO_WAY_BACK: &str = "Anton could not go back after an update that failed, so he has not started. Nothing has been deleted. Restart the computer and open Anton again. If that does not help, install Anton again. Your data is here: {path}";

/// A change of version, forward or back.
struct Swap {
    id: i64,
    /// The commit that Anton should have afterwards.
    expected: Option<String>,
    undo: bool,
    install: PathBuf,
    since: Instant,
    /// The owner knows that it waits.
    told: bool,
}

pub(crate) fn install_dir() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(PathBuf::from)
}

/// How long the window may rest between frames when nothing asks for one sooner.
/// Input and running animations still wake it at once. With less motion nothing moves
/// by itself, and behind another window the glow needs no more than its own 24 frames.
/// `resting`: the owner has not touched the window for a while and nobody works. Glöd moves so
/// slowly then that half the frames look the same and cost half as much.
fn frame_period(reduced: bool, focused: bool, resting: bool) -> Duration {
    Duration::from_secs_f64(match (reduced, focused) {
        (true, _) => 1.0 / 10.0,
        (false, true) if resting => 1.0 / 60.0,
        (false, true) => 1.0 / 120.0,
        (false, false) => 1.0 / 24.0,
    })
}

/// The running revision, or empty for a build with local changes. black_box keeps
/// the mark in the executable, where `stamped_commit` reads it before an update.
pub fn build_commit() -> &'static str {
    std::hint::black_box(concat!("anton-build-commit:", env!("ANTON_BUILD_COMMIT")))
        .trim_start_matches(jarvis_core::selfbuild::BUILD_MARK)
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
        *self.alive.lock().unwrap() = Instant::now();
        self.services.desktop.attach(frame);
        self.window_place.repair(ctx);
        #[cfg(windows)]
        crate::desktop::shortcut(self, ctx);
        // A test must never take keys or pictures from the computer that it runs on.
        #[cfg(all(windows, not(test)))]
        crate::point::tick(self, ctx);
        let minimized = ctx.input(|i| i.viewport().minimized == Some(true));
        if minimized { self.services.diagnostics.frame(Instant::now(), false); }
        // eframe can skip ui entirely while the window is minimized.
        let foreground = crate::services::foreground(ctx);
        // A version on trial must not depend on being drawn, whatever the window believes.
        if foreground && self.held.load(Ordering::Acquire) { self.refresh_in(ctx); }
        if !foreground {
            self.refresh_in(ctx);
            self.poll_drafts(ctx);
            // The rest comes with the frame, and a minimized window has none.
            if minimized { crate::services::tick(self, ctx); } else { crate::services::notify(self, ctx); }
            ctx.request_repaint_after(Duration::from_millis(350));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.frame(ui);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        self.record_checkpoint(now_ms());
        eframe::set_value(storage, eframe::APP_KEY, &Persisted {
            route: if self.route == Route::Night { Route::Home } else { self.route.clone() },
            layout: self.layout.clone(), theme: self.theme,
        });
        self.window_place.keep(storage);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.closing.store(true, Ordering::Release);
        // The microphone closes, and the last words are read while the rest closes.
        let mut spoken = crate::services::keep_last_words(self);
        let words_by = Instant::now() + Duration::from_secs(2);
        // Nothing may keep the agents at work. All that waits for the database then shares one time,
        // and what the owner wrote comes first.
        let teams = self.sup.end_all_turns();
        let until = Instant::now() + stops::CLOSING;
        self.save_drafts(Some(until));
        self.flush_prefs(until);
        self.finish_clicks(until);
        self.record_checkpoint(now_ms());
        self.cancel_deliveries(None);
        // Windows can end Anton while he waits below. A message that got away takes this draft with it.
        self.save_drafts(Some(until));
        // The browser and the project beside a thread end with Anton, and so does a search.
        self.preview = None;
        if matches!(self.dialog, Some(Dialog::Find(_))) { self.dialog = None; }
        // A merge that has begun is done in a moment. If not, the next start repairs it.
        crate::changes::finish(self);
        // It can have taken all the time that the agents' work needs to be saved.
        let until = until.max(Instant::now() + stops::CLOSING);
        // Let the last queued task transitions and profile readers close. What the owner asked for
        // gets longer.
        let patience = if self.owner_waits() { stops::CLOSING } else { stops::MOMENT };
        let (sup, reader) = (self.sup.clone(), self.reader.take());
        stops::finish_by(until + stops::MOMENT, move || {
            sup.finish_shutdown(teams, patience, until);
            drop(reader);
        });
        crate::services::swap_last_words(self, &mut spoken);
        // A message that got away in time has no draft left, and one that did not gets it back. Its worker
        // was told to end, and can need longer than the others to say which.
        self.poll_outbox();
        while !self.outbox.pending.is_empty() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
            self.poll_outbox();
        }
        // Those before can have used all the time, and a free database needs only a moment.
        let last = until.max(Instant::now() + stops::MOMENT);
        self.poll_resumes();
        crate::services::keep_unsent_speech(self);
        self.keep_unsent_briefs();
        self.save_drafts(Some(last));
        self.flush_prefs(last);
        self.finish_queued_team_stops(last);
        // All else is saved. The words read so far are too, so the rest of them is worth only a short wait.
        if spoken.is_some() {
            crate::services::swap_last_words(self, &mut spoken);
            while spoken.is_some() && Instant::now() < words_by {
                std::thread::sleep(Duration::from_millis(10));
                crate::services::swap_last_words(self, &mut spoken);
            }
            self.save_drafts(Some(Instant::now() + stops::MOMENT));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jarvis_core::supervisor::LaunchOptions;

    #[test]
    fn night_page_has_its_own_route_kind() {
        assert_eq!(Route::Night.kind(), "night");
    }

    #[test]
    fn ready_go_quota_is_published_before_a_delayed_claude_probe() {
        use std::sync::mpsc;

        fn result(provider: Provider) -> QuotaUpdate {
            let quota = jarvis_core::quota::AccountQuota {
                provider, account_id: None, plan: None, windows: vec![], note: None, checked_at_ms: 10,
            };
            (jarvis_core::quota::key(provider, None), quota)
        }

        let (release, wait) = mpsc::channel();
        let (publish, received) = mpsc::channel();
        let collector = std::thread::spawn(move || {
            let probes: Vec<QuotaProbe> = vec![
                Box::new(move || {
                    wait.recv().unwrap();
                    result(Provider::Claude)
                }),
                Box::new(|| result(Provider::OpenCode)),
            ];
            for update in quota_updates(probes) {
                publish.send(update).unwrap();
            }
        });
        let first = received.recv_timeout(Duration::from_secs(2));
        release.send(()).unwrap();
        collector.join().unwrap();
        assert_eq!(first.expect("Go waited for Claude"), result(Provider::OpenCode));
        assert_eq!(received.try_recv().unwrap(), result(Provider::Claude));
        assert!(received.try_recv().is_err(), "each probe must publish only once");
    }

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
            app.start_work();
            let active = !paused && !stopped;
            assert_eq!(app.sup.is_launched(&chat.id), active, "paused={paused}, stopped={stopped}");
            assert_eq!(jarvis_core::delegation::is_owner_stopped(&app.store, &chat.id), stopped);
            if active {
                let member = app.store.members(&chat.id).unwrap().remove(0);
                app.store.update_runtime(&member.id, |rt| {
                    rt.status = RunStatus::Working;
                    rt.activity = "Checking a draft".into();
                }).unwrap();
                app.start_work();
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
        app.start_work();
        let reopened = Store::open(&db).unwrap();
        for team in [&project, &second] {
            assert_eq!(reopened.team(&team.id).unwrap().permission_mode, team.permission_mode);
        }
        assert_eq!(reopened.team(jarvis_core::assistant::ID).unwrap().permission_mode, PermissionMode::Auto);
    }

    #[test]
    fn a_version_on_trial_starts_no_agents_until_it_is_confirmed_even_if_nothing_is_drawn() {
        let dir = tempfile::tempdir().unwrap();
        let (db, install) = (dir.path().join("jarvis.db"), dir.path().join("program"));
        std::fs::create_dir(&install).unwrap();
        let sup = Supervisor::new(db.clone(), dir.path().into(), "fixture".into(),
            Arc::new(|_| Some(jarvis_core::providers::CliCommand::plain("fake-cli"))));
        let mut app = JarvisApp::headless(&egui::Context::default(), dir.path().into(), sup).unwrap();
        app.prefs.mobile_on = false;
        let chat = jarvis_core::assistant::ensure(&mut app.store, dir.path()).unwrap();
        app.begun = false;
        app.held.store(true, Ordering::Release);
        // The script has given up on this version and holds its record open.
        let journal = dir.path().join("jarvis.db.update-journal");
        std::fs::write(&journal, "start\n").unwrap();
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let _script = std::fs::File::options().read(true).write(true).share_mode(1).open(&journal).unwrap();
            app.confirm_version_in(&install);
            assert!(app.held.load(Ordering::Acquire) && !app.version_confirmed);
            assert!(!app.sup.is_launched(&chat.id), "work started on data that is about to be replaced");
        }
        std::fs::write(install.join("jarvis.exe.verifying"), "").unwrap();
        app.confirm_version_in(&install);
        assert!(install.join("jarvis.exe.healthy").is_file());
        assert!(app.version_confirmed && !app.held.load(Ordering::Acquire));
        assert!(app.sup.is_launched(&chat.id));
        app.sup.stop_all_and_wait(Duration::from_secs(2));

        // Only the logic runs while Windows does not draw the window, with and without focus.
        for focused in [true, false] {
            let ctx = egui::Context::default();
            ctx.run_ui(egui::RawInput { focused, ..Default::default() }, |_| {}).textures_delta.clear();
            app.held.store(true, Ordering::Release);
            app.version_confirmed = false;
            app.start_snapshot_reader(&ctx).unwrap();
            std::fs::remove_file(&journal).ok();
            let until = Instant::now() + Duration::from_secs(20);
            while !app.version_confirmed && Instant::now() < until {
                eframe::App::logic(&mut app, &ctx, &mut eframe::Frame::_new_kittest());
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(app.version_confirmed, "focused: {focused}");
        }
        app.sup.stop_all_and_wait(Duration::from_secs(2));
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
        app.prefs.mobile_on = false;
        let team = jarvis_core::selfbuild::ensure_team(&mut app.store, dir.path()).unwrap();
        assert!(app.sup.preflight(&team.id).unwrap().is_empty());
        app.sup.stop(&team.id).unwrap();
        app.start_work();
        assert!(!app.sup.is_launched(&team.id), "an explicit stop must survive restart");
        assert!(jarvis_core::delegation::is_owner_stopped(&app.store, &team.id));
        jarvis_core::delegation::set_owner_stopped(&app.store, &team.id, false).unwrap();
        jarvis_core::monitor::set_anton_paused(&app.store, true).unwrap();
        app.start_work();
        assert!(!app.sup.is_launched(&team.id), "pause must survive restart");
        jarvis_core::monitor::set_anton_paused(&app.store, false).unwrap();
        app.start_work();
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
    fn executable_carries_the_revision_it_reports() {
        let exe = std::env::current_exe().unwrap();
        assert_eq!(jarvis_core::selfbuild::stamped_commit(&exe).unwrap_or_default(), build_commit());
    }

    #[test]
    fn desktop_snapshot_releases_large_replaced_views_off_the_ui_thread() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jarvis.db");
        let sup = Supervisor::new(db, dir.path().into(), "fixture".into(), Arc::new(|_| None));
        let ctx = egui::Context::default();
        let mut app = JarvisApp::headless(&ctx, dir.path().into(), sup).unwrap();
        app.start_snapshot_reader(&ctx).unwrap();
        let mut samples = Vec::new();
        let mut on_ui = 0;
        for _ in 0..9 {
            app.snap.teams.push(crate::state::TeamView {
                messages: (0..9000).map(|row| jarvis_core::model::Message {
                    id: format!("msg-{row}"),
                    team_id: "fixture".into(),
                    from: "owner".into(),
                    to: "anton".into(),
                    text: "Working message. ".repeat(24),
                    created_at: row,
                }).collect::<Vec<_>>().into(),
                ..Default::default()
            });
            let (sender, release) = std::sync::mpsc::channel();
            app.snap.release_probe = Some(Arc::new(crate::state::SnapshotReleaseProbe(sender)));
            let refreshed = app.last_refresh;
            app.dirty = true;
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let start = Instant::now();
                app.poll_reader();
                let elapsed = start.elapsed();
                if app.last_refresh != refreshed {
                    samples.push(elapsed);
                    break;
                }
                assert!(Instant::now() < deadline, "reader did not deliver the next view");
                std::thread::sleep(Duration::from_millis(1));
            }
            if release.recv_timeout(Duration::from_secs(3)).unwrap() == std::thread::current().id() {
                on_ui += 1;
            }
        }
        samples.sort_unstable();
        eprintln!("9 x 9000 messages, UI drops={on_ui}, median swap={:?}", samples[4]);
        assert_eq!(on_ui, 0, "the owner thread must only exchange the snapshots");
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
        // SQLite refuses this change at once while a background reader is still closing.
        let until = std::time::Instant::now() + Duration::from_secs(10);
        while !writer.query_row("PRAGMA journal_mode=DELETE", [], |row| row.get::<_, String>(0)).is_ok_and(|mode| mode == "delete") {
            assert!(std::time::Instant::now() < until, "a reader kept the profile open");
            std::thread::sleep(Duration::from_millis(20));
        }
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
    fn new_data_waits_for_the_next_frame_while_one_is_drawn_again() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jarvis.db");
        let sup = Supervisor::new(db.clone(), dir.path().into(), "fixture".into(), Arc::new(|_| None));
        let ctx = egui::Context::default();
        let mut app = JarvisApp::headless(&ctx, dir.path().into(), sup).unwrap();
        let other = rusqlite::Connection::open(&db).unwrap();
        let mut seen = Vec::new();
        for _ in 0..2 {
            ctx.run_ui(egui::RawInput::default(), |ui| {
                app.frame(ui);
                let pass = ui.ctx().current_pass_index();
                seen.push((pass, app.snap.team("late").is_some()));
                if seen.len() > 1 { return; }
                // It arrives between the two passes of the first frame.
                other.execute("INSERT INTO teams(id,name,description,project_path,permission_mode,isolate_plugins,created_at)
                    VALUES('late','Late','','','ask',0,1)", []).unwrap();
                app.dirty = true;
                ui.ctx().request_discard("test");
            }).textures_delta.clear();
        }
        assert_eq!(seen[..2], [(0, false), (1, false)], "the second pass showed something else than the first");
        assert!(seen[2..].iter().all(|(_, late)| *late) && seen.len() > 2, "{seen:?}");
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
    fn a_window_that_shows_no_motion_rests_between_frames() {
        let hz = |reduced, focused, resting| (1.0 / frame_period(reduced, focused, resting).as_secs_f64()).round() as u32;
        assert_eq!([hz(false, true, false), hz(false, false, false), hz(true, true, false), hz(true, false, false)], [120, 24, 10, 10]);
        assert_eq!([hz(false, true, true), hz(false, false, true), hz(true, true, true)], [60, 24, 10]);
    }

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
        let now = serde_json::to_string(&Persisted { route: Route::Home, layout: Layout { tab: TeamTab::Tasks, hide_overview: true }, theme: crate::theme::ThemeChoice::Dark }).unwrap();
        let back: Persisted = serde_json::from_str(&now).unwrap();
        assert_eq!((back.layout.tab, back.layout.hide_overview, back.theme), (TeamTab::Tasks, true, crate::theme::ThemeChoice::Dark));
    }
}

/// The sign-in happens in its own window. What Anton knew from before it opened is wrong
/// as soon as the window closes, so ask the service again then.
/// The account can work again at once. Its limits are read in the background.
fn after_login(
    db: std::path::PathBuf, quotas: Arc<Mutex<HashMap<String, jarvis_core::quota::AccountQuota>>>,
    p: Provider, account: Option<Account>, login: &jarvis_core::readiness::Login,
) {
    let id = account.as_ref().map(|a| a.id.clone());
    match Store::open(&db) {
        Ok(s) => jarvis_core::supervisor::accounts::note_login(&s, p, id.as_deref(), login),
        Err(e) => return eprintln!("Sign-in: {e:#}"),
    }
    if !matches!(login, jarvis_core::readiness::Login::SignedIn(_)) {
        return;
    }
    std::thread::spawn(move || {
        let key = jarvis_core::quota::key(p, id.as_deref());
        let old = quotas.lock().unwrap().get(&key).cloned();
        let read = read_quota(&db, p, account.as_ref(), old);
        match Store::open(&db) {
            Ok(s) => {
                let saved = jarvis_core::quota::save_probe(&s, read);
                quotas.lock().unwrap().insert(key, saved);
            }
            Err(e) => eprintln!("Limits after the sign-in: {e:#}"),
        }
    });
}

fn recheck_after_login(
    readiness: Arc<Mutex<HashMap<String, Readiness>>>, checking: Arc<Mutex<bool>>, key: String,
    closed: impl FnOnce() + Send + 'static, check: impl FnOnce() -> Readiness + Send + 'static,
) {
    std::thread::spawn(move || {
        closed();
        // A check that began before the sign-in must not overwrite this one with an old answer.
        let limit = Instant::now() + Duration::from_secs(60);
        while *checking.lock().unwrap() && Instant::now() < limit {
            std::thread::sleep(Duration::from_millis(50));
        }
        let now = check();
        readiness.lock().unwrap().insert(key, now);
    });
}

#[cfg(test)]
mod login_tests {
    use super::*;
    use jarvis_core::readiness::Login;

    fn state(login: Login) -> Readiness {
        Readiness { provider: Provider::Claude, account: None, installed: true, path: None, version: None, login }
    }

    #[test]
    fn a_finished_sign_in_lets_waiting_work_use_the_account() {
        use jarvis_core::supervisor::accounts::{note_login, status, Status};
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jarvis.db");
        let s = Store::open(&db).unwrap();
        let now = |s: &Store| status(s, Provider::Claude, Some("work"), jarvis_core::model::now_ms());
        note_login(&s, Provider::Claude, Some("work"), &Login::SignedOut("expired".into()));
        assert_eq!(now(&s), Status::SignedOut);
        let account = Account { id: "work".into(), name: "Work".into(), provider: Provider::Claude, config_dir: String::new(), created_at: 0 };
        after_login(db.clone(), Default::default(), Provider::Claude, Some(account.clone()), &Login::SignedOut("closed the window".into()));
        assert_eq!(now(&s), Status::SignedOut);
        note_login(&s, account.provider, Some(&account.id), &Login::SignedIn("me".into()));
        assert_eq!(now(&s), Status::Open(None));
    }

    #[test]
    fn a_finished_sign_in_shows_without_pressing_check_again() {
        let key = "claude:work".to_string();
        let readiness = Arc::new(Mutex::new(HashMap::from([(key.clone(), state(Login::SignedOut(String::new())))])));
        let checking = Arc::new(Mutex::new(true));
        let (close, closed) = std::sync::mpsc::channel::<()>();
        recheck_after_login(readiness.clone(), checking.clone(), key.clone(), move || { let _ = closed.recv(); }, || state(Login::SignedIn("me".into())));
        let login = || readiness.lock().unwrap()[&key].login.clone();
        std::thread::sleep(Duration::from_millis(150));
        assert!(matches!(login(), Login::SignedOut(_)), "the window is still open");
        close.send(()).unwrap();
        std::thread::sleep(Duration::from_millis(150));
        assert!(matches!(login(), Login::SignedOut(_)), "an older check is still running");
        *checking.lock().unwrap() = false;
        let until = Instant::now() + Duration::from_secs(10);
        while !matches!(login(), Login::SignedIn(_)) {
            assert!(Instant::now() < until, "Anton still shows the account as signed out");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
