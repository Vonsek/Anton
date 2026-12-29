//! What Anton does on its own while the window is open: watches the computer, tells the
//! phone and the desktop when something needs the owner, takes answers back from the phone,
//! listens and speaks, and swaps in a new build of itself when nothing is working.

use crate::app::JarvisApp;
use jarvis_core::connect::{self, PhoneReply};
use jarvis_core::model::*;
use jarvis_core::syswatch::{self, Snapshot};
use jarvis_core::{assistant, store::Store};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

mod phone;

pub struct Services {
    #[cfg(windows)]
    pub shortcut: Option<crate::desktop::Shortcut>,
    /// The keys could not be registered. Tried again at the next start or when switched on.
    pub shortcut_failed: bool,
    pub diagnostics: crate::diagnostics::Diagnostics,
    pub sys: Arc<Mutex<Option<Snapshot>>>,
    sys_busy: Arc<AtomicBool>,
    /// Slow work the owner asked for, and what it said when it was done.
    jobs: Arc<AtomicUsize>,
    job_results: Arc<Mutex<Vec<Result<String, String>>>>,
    sys_at: Option<Instant>,
    res_busy: Arc<AtomicBool>,
    res_at: Option<Instant>,
    observations_at: Option<Instant>,
    pub observations_error: Arc<Mutex<Option<String>>>,
    backup_at: Option<Instant>,
    backup_busy: Arc<AtomicBool>,
    backup_error: Arc<Mutex<Option<String>>>,
    /// Why there is no new backup, for as long as that is so.
    pub backup_problem: Arc<Mutex<Option<String>>>,
    /// Ask for a fresh snapshot soon (the Dator page is open).
    pub sys_fast: bool,
    warned: HashMap<String, Instant>,
    /// Said once, so it must also reach an owner who works in another program.
    news: Vec<String>,
    phone_rx: Option<std::sync::mpsc::Receiver<anyhow::Result<connect::PhonePoll>>>,
    phone_at: Instant,
    phone_cursor: connect::PhoneReplyCursor,
    phone_topic: String,
    /// The channel from the settings has been opened. One that is chosen later begins from then.
    phone_opened: bool,
    phone_warned: bool,
    /// Pushes that never got through, for the owner to hear about.
    phone_lost: Arc<AtomicBool>,
    seen: Option<SeenNotices>,
    started: i64,
    pub scan_pending: bool,
    pub desktop: crate::desktop::Notifications,
    #[cfg(test)]
    captured_notices: Option<Vec<(String, String)>>,
    spoken_after: i64,
    idle_since: Option<Instant>,
    /// When agents were asked to finish because an update waits.
    drain_since: Option<i64>,
    /// When an update was last installed without being asked for, and which build.
    pub(crate) update_tried: Option<(i64, String)>,
    pub voice: crate::voice::Voice,
    pub voice_target: Option<String>,
    /// What was said goes out by itself. Otherwise it waits in the writing field for a last look.
    voice_send: bool,
    /// The writing field that shows what is being said, and the frame that drew it.
    voice_field: Option<(String, u64)>,
    /// The writing field that sends itself, now that the talking is over, and the frame that said so.
    pub voice_submit: Option<(String, u64)>,
    /// When the talking stopped. Nobody expects a message to leave long after that.
    voice_stopped: Option<Instant>,
    /// This recording has been read once more with the other model.
    voice_spared: bool,
    /// What the owner said, until it is sent. The first one is on its way.
    spoken: VecDeque<Spoken>,
    voice_key_down: bool,
    voice_key_capture: bool,
    /// Upcoming events for the morning brief, from the address in `calendar_url`.
    pub calendar: Arc<Mutex<Option<Vec<jarvis_core::connect::Event>>>>,
    calendar_url: String,
    calendar_rx: Option<std::sync::mpsc::Receiver<anyhow::Result<Vec<jarvis_core::connect::Event>>>>,
    calendar_next: Instant,
    pub(crate) changes: crate::changes::State,
}

impl Default for Services {
    fn default() -> Self {
        Services {
            #[cfg(windows)]
            shortcut: None,
            shortcut_failed: false,
            diagnostics: Default::default(),
            sys: Arc::default(),
            sys_busy: Arc::default(),
            jobs: Arc::default(),
            job_results: Arc::default(),
            sys_at: None,
            res_busy: Arc::default(),
            res_at: None,
            observations_at: None,
            observations_error: Default::default(),
            backup_at: None,
            backup_busy: Default::default(),
            backup_error: Default::default(),
            backup_problem: Default::default(),
            sys_fast: false,
            warned: HashMap::new(),
            news: Vec::new(),
            phone_rx: None,
            phone_at: Instant::now(),
            phone_cursor: connect::PhoneReplyCursor::new(chrono::Utc::now().timestamp()),
            phone_topic: String::new(),
            phone_opened: false,
            phone_warned: false,
            phone_lost: Arc::default(),
            seen: None,
            started: now_ms(),
            scan_pending: true,
            desktop: Default::default(),
            #[cfg(test)]
            captured_notices: None,
            spoken_after: now_ms(),
            idle_since: None,
            drain_since: None,
            update_tried: None,
            voice: Default::default(),
            voice_target: None,
            voice_send: true,
            voice_field: None,
            voice_submit: None,
            voice_stopped: None,
            voice_spared: false,
            spoken: VecDeque::new(),
            voice_key_down: false,
            voice_key_capture: false,
            calendar: Arc::default(),
            calendar_url: String::new(),
            calendar_rx: None,
            calendar_next: Instant::now(),
            changes: Default::default(),
        }
    }
}

/// Runs once per frame, and a few times a second while the window is minimized and has none.
/// Cheap: anything slow happens on worker threads.
pub fn tick(app: &mut JarvisApp, ctx: &egui::Context) {
    calendar(app);
    computer(app);
    crate::changes::tick(app);
    // Not in headless tests, which count the files in their profile.
    if app.run_provider_checks {
        backup(app);
    }
    notify(app, ctx);
    voice(app, ctx);
    speak_replies(app);
    app.poll_swap(ctx);
    auto_update(app, ctx);
}

const CALENDAR_EVERY: Duration = Duration::from_secs(30 * 60);
const CALENDAR_RETRY: Duration = Duration::from_secs(2 * 60);

/// Fetches the meetings again now and then, for a new day, a moved meeting and a link that was down.
fn calendar(app: &mut JarvisApp) {
    use std::sync::mpsc::TryRecvError;
    let url = if app.prefs.blocked_tools.contains("calendar") { "" } else { app.prefs.calendar_ics.trim() };
    let s = &mut app.services;
    if s.calendar_url != url {
        s.calendar_url = url.to_owned();
        *s.calendar.lock().unwrap() = None;
        // An answer for the old address must not be shown.
        s.calendar_rx = None;
        // The address may still be being typed.
        s.calendar_next = Instant::now() + Duration::from_secs(2);
    }
    if let Some(receiver) = &s.calendar_rx {
        let fetched = match receiver.try_recv() {
            Err(TryRecvError::Empty) => return,
            fetched => fetched,
        };
        s.calendar_rx = None;
        // The last known meetings stay when a fetch fails.
        let wait = if let Ok(Ok(events)) = fetched {
            *s.calendar.lock().unwrap() = Some(events);
            CALENDAR_EVERY
        } else {
            CALENDAR_RETRY
        };
        s.calendar_next = Instant::now() + wait;
    } else if !url.is_empty() && Instant::now() >= s.calendar_next {
        s.calendar_next = Instant::now() + CALENDAR_RETRY;
        let url = url.to_owned();
        s.calendar_rx = jarvis_core::background::result(move || connect::calendar(&url, 2)).ok();
    }
}

#[test]
fn the_calendar_is_fetched_again_and_survives_a_link_that_is_down() {
    use jarvis_core::supervisor::Supervisor;
    let dir = tempfile::tempdir().unwrap();
    let sup = Supervisor::new(dir.path().join("jarvis.db"), dir.path().into(), "fixture".into(), Arc::new(|_| None));
    let mut app = JarvisApp::headless(&egui::Context::default(), dir.path().into(), sup).unwrap();
    // One answer at a time, given by the test. None is a server with trouble.
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let base = format!("http://{}", server.server_addr().to_ip().unwrap());
    let next = || server.recv_timeout(Duration::from_secs(30)).unwrap().expect("the calendar was not fetched");
    let answer = |request: tiny_http::Request, meeting: Option<&str>| {
        let start = (chrono::Local::now() + chrono::Duration::hours(1)).format("%Y%m%dT%H%M%S");
        let _ = match meeting {
            Some(name) => request.respond(tiny_http::Response::from_string(format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:1\r\nDTSTART:{start}\r\nSUMMARY:{name}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"))),
            None => request.respond(tiny_http::Response::from_string("").with_status_code(503)),
        };
    };
    let shown = |app: &JarvisApp| -> Vec<String> {
        app.services.calendar.lock().unwrap().iter().flatten().map(|e| e.summary.clone()).collect()
    };
    let due = |app: &mut JarvisApp| {
        app.services.calendar_next = Instant::now();
        calendar(app);
        assert!(app.services.calendar_rx.is_some(), "nothing was asked");
    };
    let received = |app: &mut JarvisApp| {
        let start = Instant::now();
        while app.services.calendar_rx.is_some() {
            assert!(start.elapsed() < Duration::from_secs(30), "the answer never came");
            std::thread::sleep(Duration::from_millis(5));
            calendar(app);
        }
        app.services.calendar_next.saturating_duration_since(Instant::now())
    };

    calendar(&mut app);
    assert!(app.services.calendar_rx.is_none(), "no address, nothing to ask");
    app.prefs.calendar_ics = format!("{base}/mine.ics");
    calendar(&mut app);
    assert!(app.services.calendar_rx.is_none(), "an address that is being typed was asked at once");
    due(&mut app);
    answer(next(), None);
    assert!(received(&mut app) <= CALENDAR_RETRY, "a link that was down must be tried again soon");
    assert!(shown(&app).is_empty());

    due(&mut app);
    answer(next(), Some("Dentist"));
    let wait = received(&mut app);
    assert!(wait > CALENDAR_RETRY && wait <= CALENDAR_EVERY);
    assert_eq!(shown(&app), ["Dentist"]);
    due(&mut app);
    answer(next(), None);
    received(&mut app);
    assert_eq!(shown(&app), ["Dentist"], "a failed fetch must not empty the day");
    due(&mut app);
    answer(next(), Some("Dentist moved"));
    received(&mut app);
    assert_eq!(shown(&app), ["Dentist moved"]);

    // The address changes while the old one is still being read.
    due(&mut app);
    let old = next();
    app.prefs.calendar_ics = format!("{base}/other.ics");
    calendar(&mut app);
    assert!(shown(&app).is_empty() && app.services.calendar_rx.is_none());
    answer(old, Some("Old address"));
    due(&mut app);
    let request = next();
    assert_eq!(request.url(), "/other.ics");
    answer(request, Some("New address"));
    received(&mut app);
    assert_eq!(shown(&app), ["New address"]);
    app.prefs.blocked_tools.insert("calendar".into());
    calendar(&mut app);
    assert!(shown(&app).is_empty(), "a calendar that Anton may not read was still shown");
}

const RESTORE_FAILED: &str = "The restore could not be verified.";

/// Checks the daily copy at most once an hour, on the same worker that makes it.
fn backup(app: &mut JarvisApp) {
    let failed = app.services.backup_error.lock().unwrap().take();
    if let Some(reason) = failed {
        app.toast_err(backup_text(crate::language::Words::new(&app.prefs.ui_language), &reason));
    }
    if app.services.backup_at.is_some_and(|at| at.elapsed() < Duration::from_secs(3600))
        || app.services.backup_busy.swap(true, Ordering::SeqCst)
    {
        return;
    }
    let busy = Busy(app.services.backup_busy.clone());
    app.services.backup_at = Some(Instant::now());
    let words = crate::language::Words::new(&app.prefs.ui_language);
    let (db, out, problem) = (app.store.path().to_owned(), app.services.backup_error.clone(), app.services.backup_problem.clone());
    app.sup.spawn_worker(move || {
        let _busy = busy;
        if let Some(reason) = make_backup(&db, &problem, words, jarvis_core::resources::drive_free_bytes) {
            *out.lock().unwrap() = Some(reason);
        }
    });
}

/// Returns what the owner has to hear now. Damage stays, so he hears about it once in each start.
fn make_backup(
    db: &std::path::Path, problem: &Mutex<Option<String>>, words: crate::language::Words,
    free_bytes: impl FnOnce(&std::path::Path) -> Option<u64>,
) -> Option<String> {
    use jarvis_core::profile_backup::{daily, rescue};
    let result = Store::open(db).and_then(|s| {
        // Also a copy that failed right before an update restarted Anton.
        let earlier = daily::problem(&s).filter(|why| why != daily::DAMAGED);
        let today = chrono::Local::now().date_naive();
        let made = daily::run(&s, today);
        if let Err(e) = rescue::tell_repaired(&s, words.text("My database was damaged, and I have repaired it. If something is missing, it may still be in the database from before the repair. That file is kept here: {path}")) {
            eprintln!("Database repair: {e:#}");
        }
        let copied = made?;
        let mut now = daily::problem(&s);
        if now.is_none() {
            let warned = problem.lock().unwrap().as_deref() == Some(RESTORE_FAILED);
            match daily::check_restore(&s, today, copied, free_bytes) {
                Ok(daily::RestoreCheck::Verified | daily::RestoreCheck::Unchanged) => {}
                Ok(daily::RestoreCheck::Deferred) => now = warned.then(|| RESTORE_FAILED.to_owned()),
                Err(e) => {
                    eprintln!("Daily restore check: {e:#}");
                    if warned || !jarvis_core::store::is_busy_anyhow(&e) {
                        now = Some(RESTORE_FAILED.to_owned());
                    }
                }
            }
        }
        Ok((earlier, now))
    });
    let (earlier, now) = result.unwrap_or_else(|e| (None, Some(format!("{e:#}"))));
    let before = std::mem::replace(&mut *problem.lock().unwrap(), now.clone());
    earlier.or(now).filter(|why| {
        let persistent = why == daily::DAMAGED || why == RESTORE_FAILED;
        !persistent || before.as_ref() != Some(why)
    })
}

pub(crate) fn backup_text(words: crate::language::Words, reason: &str) -> String {
    use jarvis_core::profile_backup::daily::DAMAGED;
    if reason == DAMAGED { return words.text(DAMAGED).to_owned(); }
    if reason == RESTORE_FAILED { return words.text(RESTORE_FAILED).to_owned(); }
    words.text("The database backup failed. {reason}").replace("{reason}", reason)
}

/// No update can be installed, because the copy that it needs for the way back is not sound.
fn database_is_damaged(app: &JarvisApp) -> bool {
    app.services.backup_problem.lock().unwrap().as_deref() == Some(jarvis_core::profile_backup::daily::DAMAGED)
}

#[cfg(test)]
fn sufficient_space(_: &std::path::Path) -> Option<u64> { Some(1 << 30) }

#[test]
fn the_open_app_makes_todays_backup_and_shows_a_failure() {
    use jarvis_core::profile_backup::available;
    use jarvis_core::supervisor::Supervisor;
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let sup = Supervisor::new(dir.path().join("jarvis.db"), dir.path().into(), "fixture".into(), Arc::new(|_| None));
    let mut app = JarvisApp::headless(&ctx, dir.path().into(), sup.clone()).unwrap();
    backup(&mut app);
    let start = Instant::now();
    while available(dir.path()).unwrap().is_empty() {
        assert!(start.elapsed() < Duration::from_secs(20), "no backup was made");
        std::thread::sleep(Duration::from_millis(10));
    }
    *app.services.backup_error.lock().unwrap() = Some("disk full".into());
    backup(&mut app);
    assert!(app.toasts.iter().any(|t| t.text.contains("disk full")));
    *app.services.backup_error.lock().unwrap() = Some(jarvis_core::profile_backup::daily::DAMAGED.into());
    backup(&mut app);
    assert!(app.toasts.last().unwrap().text.starts_with("En del av Antons databas är skadad"));
    drop(app);
    sup.stop_all_and_wait(Duration::from_secs(5));
    // Damage from an earlier day is told again in this start, but only once, and Settings go on showing it.
    use jarvis_core::profile_backup::daily::DAMAGED;
    let (db, problem, words) = (dir.path().join("jarvis.db"), Mutex::new(None), crate::language::Words::new("sv"));
    Store::open(&db).unwrap().set_meta("backup_error", DAMAGED).unwrap();
    assert_eq!(make_backup(&db, &problem, words, sufficient_space).as_deref(), Some(DAMAGED));
    assert_eq!(make_backup(&db, &problem, words, sufficient_space), None);
    assert_eq!(problem.lock().unwrap().as_deref(), Some(DAMAGED));
}

#[test]
fn an_overdue_poll_never_starts_another_backup_while_one_is_busy() {
    let dir = tempfile::tempdir().unwrap();
    let sup = jarvis_core::supervisor::Supervisor::new(
        dir.path().join("jarvis.db"), dir.path().into(), "fixture".into(), Arc::new(|_| None),
    );
    let mut app = JarvisApp::headless(&egui::Context::default(), dir.path().into(), sup.clone()).unwrap();
    app.services.backup_busy.store(true, Ordering::SeqCst);
    backup(&mut app);
    assert!(app.services.backup_at.is_none(), "a second job took the next polling slot");
    drop(Busy(app.services.backup_busy.clone()));
    backup(&mut app);
    assert!(app.services.backup_at.is_some());
    sup.stop_all_and_wait(Duration::from_secs(5));
    assert!(!app.services.backup_busy.load(Ordering::SeqCst));
}

#[test]
fn a_restore_warning_follows_the_selected_language_without_repeating_the_alert() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("jarvis.db");
    let store = Store::open(&db).unwrap();
    let today = chrono::Local::now().date_naive();
    for day in [today, today.succ_opt().unwrap()] {
        std::fs::write(dir.path().join(format!("jarvis.db.day-{day}.bak")), b"broken").unwrap();
    }
    let sv = crate::language::Words::new("sv");
    let en = crate::language::Words::new("en");
    let problem = Mutex::new(None);
    let alert = make_backup(&db, &problem, sv, sufficient_space).unwrap();
    assert_eq!(backup_text(sv, &alert), sv.text(RESTORE_FAILED));
    let current = problem.lock().unwrap().clone().unwrap();
    assert_eq!(backup_text(en, &current), en.text(RESTORE_FAILED));
    assert_eq!(backup_text(en, &alert), en.text(RESTORE_FAILED));
    assert_eq!(make_backup(&db, &problem, en, sufficient_space), None);
    assert!(store.read_meta("daily_restore_checked").unwrap().is_none());
}

#[test]
fn a_restore_warning_survives_a_language_change_on_a_deferred_check() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("jarvis.db");
    let store = Store::open(&db).unwrap();
    let today = chrono::Local::now().date_naive();
    for day in [today, today.succ_opt().unwrap()] {
        assert!(jarvis_core::profile_backup::daily::run(&store, day).unwrap());
    }
    let sv = crate::language::Words::new("sv");
    let en = crate::language::Words::new("en");
    let problem = Mutex::new(None);
    let alert = make_backup(&db, &problem, sv, |_| Some(0)).unwrap();
    assert_eq!(backup_text(sv, &alert), sv.text(RESTORE_FAILED));
    assert_eq!(make_backup(&db, &problem, en, |_| None), None);
    let current = problem.lock().unwrap().clone().expect("a language change cleared the warning");
    assert_eq!(current, RESTORE_FAILED);
    assert_eq!(backup_text(en, &current), en.text(RESTORE_FAILED));
}

#[test]
fn a_restore_warning_clears_after_the_daily_copy_is_closed_again() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("jarvis.db");
    let mut store = Store::open(&db).unwrap();
    jarvis_core::assistant::ensure(&mut store, dir.path()).unwrap();
    let today = chrono::Local::now().date_naive();
    let journals = [today, today.succ_opt().unwrap()].map(|day| {
        assert!(jarvis_core::profile_backup::daily::run(&store, day).unwrap());
        dir.path().join(format!("jarvis.db.day-{day}.bak-journal"))
    });
    let words = crate::language::Words::new("sv");
    let problem = Mutex::new(None);
    assert_eq!(make_backup(&db, &problem, words, sufficient_space), None);
    for journal in &journals { std::fs::write(journal, b"active").unwrap(); }
    let warning = make_backup(&db, &problem, words, sufficient_space).unwrap();
    assert_eq!(warning, RESTORE_FAILED);
    assert_eq!(backup_text(words, &warning), words.text(RESTORE_FAILED));
    for journal in journals { std::fs::remove_file(journal).unwrap(); }
    assert_eq!(make_backup(&db, &problem, words, sufficient_space), None);
    assert!(problem.lock().unwrap().is_none());
}

#[test]
fn a_deferred_restore_check_keeps_the_warning_until_verified() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("jarvis.db");
    let mut store = Store::open(&db).unwrap();
    jarvis_core::assistant::ensure(&mut store, dir.path()).unwrap();
    let words = crate::language::Words::new("sv");
    let problem = Mutex::new(Some(RESTORE_FAILED.to_owned()));
    let start = chrono::Local::now().date_naive();
    assert_eq!(make_backup(&db, &problem, words, sufficient_space), None);
    let current = problem.lock().unwrap().clone().unwrap();
    assert_eq!(current, RESTORE_FAILED);
    assert_eq!(backup_text(words, &current), words.text(RESTORE_FAILED));
    assert_eq!(make_backup(&db, &problem, words, sufficient_space), None);
    if chrono::Local::now().date_naive() != start {
        assert_eq!(make_backup(&db, &problem, words, sufficient_space), None);
    }
    assert!(problem.lock().unwrap().is_none());
}

#[test]
fn an_unusable_daily_copy_is_reported_without_replacing_it_or_the_live_database() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("jarvis.db");
    let store = Store::open(&db).unwrap();
    store.set_meta("owner_marker", "keep").unwrap();
    let today = chrono::Local::now().date_naive();
    // Cover a midnight rollover between arranging the copies and the worker's date check.
    let copies = [today, today.succ_opt().unwrap()].map(|day| dir.path().join(format!("jarvis.db.day-{day}.bak")));
    for file in &copies {
        std::fs::write(file, b"not a database").unwrap();
    }

    let problem = Mutex::new(None);
    let words = crate::language::Words::new("sv");
    let warning = make_backup(&db, &problem, words, sufficient_space).expect("an unusable daily backup went unnoticed");
    assert_eq!(warning, RESTORE_FAILED);
    assert_eq!(backup_text(words, &warning), words.text("The restore could not be verified."));
    assert_eq!(make_backup(&db, &problem, words, sufficient_space), None, "the same warning was repeated");
    assert_ne!(problem.lock().unwrap().as_deref(), Some(jarvis_core::profile_backup::daily::DAMAGED));
    for file in copies {
        assert_eq!(std::fs::read(file).unwrap(), b"not a database");
    }
    assert_eq!(Store::open(&db).unwrap().get_meta("owner_marker").as_deref(), Some("keep"));
}

/// Frees its place when the work is done, also when the work panics.
struct Busy(Arc<AtomicBool>);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl Services {
    /// Runs slow work off the UI thread. Its answer is shown when it is done.
    pub fn job(
        &self, sup: &jarvis_core::supervisor::Supervisor,
        work: impl FnOnce() -> anyhow::Result<String> + Send + 'static,
    ) {
        self.jobs.fetch_add(1, Ordering::SeqCst);
        let (jobs, results) = (self.jobs.clone(), self.job_results.clone());
        sup.spawn_worker(move || {
            // The owner waits for an answer, so a panic must give one too.
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Försöket avbröts oväntat.")))
                .map_err(|e| format!("{e:#}"));
            results.lock().unwrap().push(result);
            jobs.fetch_sub(1, Ordering::SeqCst);
        });
    }

    pub fn jobs_running(&self) -> bool {
        self.jobs.load(Ordering::SeqCst) > 0
    }
}

fn start_system_sample(
    services: &Services,
    supervisor: &jarvis_core::supervisor::Supervisor,
    collect: impl FnOnce() -> Snapshot + Send + 'static,
) {
    let out = services.sys.clone();
    let busy = Busy(services.sys_busy.clone());
    let sup = supervisor.clone();
    supervisor.spawn_worker(move || {
        let _busy = busy;
        let snap = collect();
        sup.record_learning_sys_sample(&snap);
        *out.lock().unwrap() = Some(snap);
    });
}

#[test]
fn minimized_logic_keeps_resource_admission_fresh_without_repolling_each_frame() {
    use jarvis_core::supervisor::Supervisor;
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let sup = Supervisor::new(dir.path().join("jarvis.db"), dir.path().into(), "fixture".into(), Arc::new(|_| None));
    let mut app = JarvisApp::headless(&ctx, dir.path().into(), sup.clone()).unwrap();
    app.prefs.global_anton = false;
    app.prefs.pc_watch = false;
    app.prefs.phone_push = false;
    app.prefs.desktop_notifications = false;
    let alive = app.alive.clone();
    let mut run = || {
        let mut input = egui::RawInput::default();
        input.viewports.get_mut(&input.viewport_id).unwrap().minimized = Some(true);
        let mut output = ctx.run_ui(input, |_| {
            eframe::App::logic(&mut app, &ctx, &mut eframe::Frame::_new_kittest());
        });
        output.textures_delta.clear();
        (app.services.res_at, app.services.observations_at, app.services.sys_at)
    };
    let still = Instant::now() - Duration::from_secs(31);
    *alive.lock().unwrap() = still;
    let first = run();
    let second = run();
    assert!(*alive.lock().unwrap() > still, "a second start is told that the minimized window hangs");
    sup.stop_all_and_wait(Duration::from_secs(5));
    assert!(first.0.is_some(), "game lock and resource limits went stale while minimized");
    assert!(first.1.is_some(), "the observation worker never got a refresh opportunity");
    assert!(first.2.is_none(), "full system monitoring was disabled");
    assert_eq!(second, first, "a second frame should reuse the in-flight sample");
}

#[test]
fn work_that_panics_does_not_block_the_next_sample_or_look_busy_for_ever() {
    use jarvis_core::supervisor::Supervisor;
    let dir = tempfile::tempdir().unwrap();
    let sup = Supervisor::new(dir.path().join("jarvis.db"), dir.path().into(), "fixture".into(), Arc::new(|_| None));
    let services = Services::default();
    services.sys_busy.store(true, Ordering::SeqCst);
    start_system_sample(&services, &sup, || panic!("expected in this test"));
    services.job(&sup, || panic!("expected in this test"));
    let start = Instant::now();
    while services.sys_busy.load(Ordering::SeqCst) || services.jobs_running() {
        assert!(start.elapsed() < Duration::from_secs(30), "the place was never given back");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(matches!(services.job_results.lock().unwrap().as_slice(), [Err(_)]), "the job disappeared without a word");
    sup.stop_all_and_wait(Duration::from_secs(5));
}

#[test]
fn closing_profile_waits_for_a_pending_computer_sample() {
    use jarvis_core::supervisor::{learning_db_path_for, Supervisor};
    use std::sync::mpsc::{channel, RecvTimeoutError};

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("jarvis.db");
    drop(jarvis_core::store::Store::open(&db).unwrap());
    let sup = Supervisor::new(db, dir.path().into(), "fixture".into(), Arc::new(|_| None));
    let services = Services::default();
    let (release, collect) = channel();
    let (entered, waiting) = channel();
    let (closing, start) = channel();
    let (done, returned) = channel();
    let timeout = Duration::from_secs(4);
    start_system_sample(&services, &sup, move || {
        entered.send(()).unwrap();
        collect.recv_timeout(timeout).unwrap();
        Snapshot { taken_ms: 42, ..Snapshot::default() }
    });
    waiting.recv_timeout(timeout).unwrap();
    let shutdown = std::thread::spawn(move || {
        closing.send(()).unwrap();
        sup.stop_all_and_wait(timeout);
        done.send(()).unwrap();
    });
    start.recv_timeout(timeout).unwrap();
    let early = returned.recv_timeout(Duration::from_millis(120));
    release.send(()).unwrap();
    shutdown.join().unwrap();
    assert_eq!(early, Err(RecvTimeoutError::Timeout), "profile closed while sample was held");
    returned.recv_timeout(timeout).unwrap();
    assert_eq!(services.sys.lock().unwrap().as_ref().unwrap().taken_ms, 42);
    let (path, _) = learning_db_path_for(dir.path());
    let db = rusqlite::Connection::open(path).unwrap();
    let count: i64 = db.query_row("SELECT count(*) FROM learn_events WHERE kind='sys'", [], |r| r.get(0)).unwrap();
    assert_eq!(count, 1);
    drop(db);
    dir.close().unwrap();
}

fn computer(app: &mut JarvisApp) {
    let done = std::mem::take(&mut *app.services.job_results.lock().unwrap());
    for result in done {
        match result {
            Ok(text) => app.toast(text),
            Err(e) => app.toast_err(e),
        }
        app.dirty = true;
    }
    let s = &mut app.services;
    // The Dator page sets this every frame it is open.
    let fast = std::mem::take(&mut s.sys_fast);
    // Keep the local resource control loop fed off the UI thread (zero model calls).
    let res_every = if fast { Duration::from_secs(3) } else { Duration::from_secs(10) };
    if s.res_at.map(|t| t.elapsed() > res_every).unwrap_or(true) && !s.res_busy.swap(true, Ordering::SeqCst) {
        s.res_at = Some(Instant::now());
        let sup = app.sup.clone();
        let busy = Busy(s.res_busy.clone());
        let refresh = s.observations_at.is_none_or(|at| at.elapsed() >= Duration::from_secs(30));
        if refresh { s.observations_at = Some(Instant::now()); }
        let error = s.observations_error.clone();
        app.sup.spawn_worker(move || {
            let _busy = busy;
            sup.poll_resources();
            if refresh {
                *error.lock().unwrap() = sup.update_observations().err().map(|e| e.to_string());
            }
        });
    }
    if !app.prefs.pc_watch && !fast {
        return;
    }
    let every = if fast { Duration::from_secs(4) } else { Duration::from_secs(60) };
    if s.sys_at.map(|t| t.elapsed() > every).unwrap_or(true) && !s.sys_busy.swap(true, Ordering::SeqCst) {
        s.sys_at = Some(Instant::now());
        start_system_sample(s, &app.sup, syswatch::snapshot);
    }
    // Each warning at most once an hour.
    let (warnings, once) = s.sys.lock().unwrap().as_ref()
        .map(|x| (x.warnings(app.prefs.disk_warn_gb, app.prefs.ram_warn_pct), x.notices.len())).unwrap_or_default();
    // What is said once comes last in the sample.
    let lasting = warnings.len() - once;
    for (i, w) in warnings.into_iter().enumerate() {
        if s.warned.get(&w).map(|t| t.elapsed() < Duration::from_secs(3600)).unwrap_or(false) {
            continue;
        }
        app.services.warned.insert(w.clone(), Instant::now());
        // Before the heading, which a phrase that starts with a name would take for part of the name.
        let w = crate::language::tr_text(w);
        app.toast_info(format!("Datorn: {w}"));
        if i >= lasting {
            app.services.news.push(w.clone());
        }
        if app.prefs.phone_push {
            let warning = crate::home::PushItem { key: String::new(), title: "Datorn".into(), detail: w, request: None, actions: Vec::new(), whole: None, reminded: 0 };
            let notes = phone::notes(crate::language::Words::new(&app.prefs.ui_language), vec![warning], app.prefs.phone_titles_only);
            phone::send(app.prefs.phone_topic.clone(), notes, app.services.phone_lost.clone());
        }
        break;
    }
}

pub fn foreground(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.focused && i.viewport().minimized != Some(true))
}

#[cfg(test)]
thread_local! {
    static COMPLETION_NOTICES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn completion_notice(words: crate::language::Words, id: &str) -> crate::home::PushItem {
    #[cfg(test)]
    COMPLETION_NOTICES.with(|count| count.set(count.get() + 1));
    crate::home::PushItem {
        key: format!("completed:{id}"),
        title: words.text("Task marked done on the board").into(),
        detail: words.text("Open Anton to see the result.").into(),
        request: None,
        actions: Vec::new(),
        whole: None,
        reminded: 0,
    }
}

#[derive(Default)]
struct SeenNotices {
    actions: HashSet<String>,
    completed: HashMap<String, Vec<String>>,
}

impl SeenNotices {
    fn contains(&self, key: &str) -> bool {
        if let Some(id) = key.strip_prefix("completed:") {
            return self.completed.values().flatten().any(|old| old == id);
        }
        self.actions.contains(key)
    }

    fn update_board(
        &mut self, words: crate::language::Words, team: &crate::state::TeamView, initial: bool,
        fresh: &mut Vec<crate::home::PushItem>,
    ) {
        let done = team.tasks.iter().filter(|task| task.status == TaskStatus::Done)
            .map(|task| task.id.as_str());
        // Boards are ordered by task number. New messages and edits usually
        // leave this sequence intact, so compare borrowed IDs before allocating.
        let previous = self.completed.entry(team.id().to_owned()).or_default();
        if previous.iter().map(String::as_str).eq(done.clone()) {
            return;
        }
        if !initial {
            let old: HashSet<_> = previous.iter().map(String::as_str).collect();
            for id in done.clone().filter(|id| !old.contains(id)) {
                fresh.push(completion_notice(words, id));
            }
        }
        *previous = done.map(str::to_owned).collect();
    }
}

fn desktop_notice(app: &mut JarvisApp, title: String, text: &str) {
    #[cfg(test)]
    if let Some(notices) = &mut app.services.captured_notices {
        // Record the final payload without contacting Windows or the phone.
        notices.push((title, text.to_owned()));
        return;
    }
    if let Err(error) = app.services.desktop.send(&title, text) {
        app.toast_err(error);
    }
}

pub fn notify(app: &mut JarvisApp, ctx: &egui::Context) {
    // This entry point also runs during minimized frames without a UI pass.
    phone_answers(app, connect::phone_replies);
    let words = crate::language::Words::new(&app.prefs.ui_language);
    for text in std::mem::take(&mut app.services.news) {
        if app.prefs.desktop_notifications && !foreground(ctx) {
            desktop_notice(app, words.text("Computer").into(), &text);
        }
    }
    if let Some(error) = app.services.desktop.error() {
        app.toast_err(error);
    }
    if app.services.desktop.missed(foreground(ctx)) {
        app.toast_err(words.text(crate::desktop::TURNED_OFF));
    }
    if app.services.phone_lost.swap(false, Ordering::SeqCst) {
        app.toast_err(words.text("Some notifications did not reach the phone."));
    }
    if !std::mem::take(&mut app.services.scan_pending) {
        return;
    }
    let items = crate::home::push_items(app);
    let (initial, started) = (app.services.seen.is_none(), app.services.started);
    let seen = app.services.seen.get_or_insert_with(SeenNotices::default);
    let keys = items.iter().map(|item| item.key.clone()).collect();
    // What waited before the start is old news. A reminder that was missed comes just after it.
    let mut fresh: Vec<_> = items.into_iter()
        .filter(|item| (!initial || item.reminded >= started) && !seen.contains(&item.key)).collect();
    seen.actions = keys;
    seen.completed.retain(|id, _| app.snap.teams.iter().any(|team| team.id() == id));
    for team in &app.snap.teams {
        seen.update_board(words, team, initial, &mut fresh);
    }
    if fresh.is_empty() {
        return;
    }
    if app.prefs.desktop_notifications && !foreground(ctx) {
        let first = &fresh[0];
        let title = if fresh.len() == 1 { first.title.clone() }
            else {
                let more = words.text("+{count} more").replace("{count}", &(fresh.len() - 1).to_string());
                format!("{} ({more})", first.title)
            };
        desktop_notice(app, title, &first.detail);
        #[cfg(test)]
        if app.services.captured_notices.is_some() {
            return;
        }
    }
    if app.prefs.phone_push && !app.prefs.phone_topic.is_empty() {
        phone::send(app.prefs.phone_topic.clone(), phone::notes(words, fresh, app.prefs.phone_titles_only), app.services.phone_lost.clone());
    }
}

/// A pending response belongs only to the channel that requested it.
fn phone_answers(
    app: &mut JarvisApp,
    ask: impl FnOnce(&str, connect::PhoneSince) -> anyhow::Result<connect::PhonePoll> + Send + 'static,
) {
    use std::sync::mpsc::TryRecvError;
    // What comes now is read by the Anton that goes on.
    if app.held.load(Ordering::Acquire) || app.closing.load(Ordering::Acquire) || app.sup.starts_held() {
        return;
    }
    let topic = if app.prefs.phone_push { app.prefs.phone_topic.trim() } else { "" };
    let in_the_field = app.phone_text_waits();
    let s = &mut app.services;
    let opened = s.phone_opened;
    s.phone_opened |= app.saving.problem.is_none();
    if s.phone_topic != topic {
        s.phone_topic = topic.to_owned();
        s.phone_rx = None;
        s.phone_at = Instant::now();
        s.phone_warned = false;
        let now = chrono::Utc::now().timestamp();
        s.phone_cursor = if opened { connect::PhoneReplyCursor::begin(&app.store, topic, now) } else { connect::PhoneReplyCursor::open(&app.store, topic, now) };
        return;
    }
    if topic.is_empty() {
        return;
    }
    let Some(receiver) = &s.phone_rx else {
        if s.phone_at.elapsed() >= Duration::from_secs(5) {
            let topic = s.phone_topic.clone();
            let since = s.phone_cursor.since();
            // What is on its way has not been taken yet. A busy database gets its turn next time.
            if !in_the_field && s.spoken.iter().all(|said| said.phone.is_none()) { let _ = s.phone_cursor.keep(&app.store); }
            s.phone_at = Instant::now();
            // Nobody takes the answer if the owner changes channels, disables replies or closes the app.
            s.phone_rx = jarvis_core::background::result(move || ask(&topic, since)).ok();
        }
        return;
    };
    let result = match receiver.try_recv() {
        Ok(result) => result,
        Err(TryRecvError::Empty) => return,
        Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("The phone reply worker stopped.")),
    };
    s.phone_rx = None;
    let poll = match result {
        Ok(poll) => poll,
        Err(error) => {
            if !s.phone_warned {
                s.phone_warned = true;
                app.toast_err(error.to_string());
            }
            return;
        }
    };
    s.phone_warned = false;
    for (reply, place) in s.phone_cursor.take(poll) {
        match reply {
            PhoneReply::Allow(id) => app.decide(&id, true),
            PhoneReply::Deny(id) => app.decide(&id, false),
            PhoneReply::Retry(ticket) => {
                let shown = app.snap.chats()
                    .find(|t| t.members.iter().any(|member| member.id == ticket.member))
                    .and_then(|t| t.notification_retry(&ticket.member));
                // resume_member also checks this version under the database writer lock.
                if shown.is_some_and(|rt| (rt.status, rt.updated_at) == (ticket.status, ticket.updated_at)) {
                    app.resume_member(&ticket.member);
                } else {
                    app.toast_err("The notification has expired. Check the current interruption.");
                }
            }
            PhoneReply::ExpiredRetry => {
                app.toast_err("The notification has expired. Check the current interruption.");
            }
            PhoneReply::Say(text) => say(app, Spoken { team: None, text, cancelled: Arc::default(), phone: Some(place) }),
        }
    }
}

pub(crate) fn voice(app: &mut JarvisApp, ctx: &egui::Context) {
    for (wav, chat) in app.services.voice.take_unread() {
        let retry = crate::app::UndoAction::RetryVoice { wav, target: target_of(chat) };
        app.toast_retry("Inspelningen lästes inte klart och finns kvar.", retry);
    }
    if app.services.voice.is_conversation() && !app.prefs.voice_conversation {
        app.services.voice.stop_conversation();
    }
    if !app.prefs.voice_input || app.prefs.voice_conversation {
        // A disabled or replaced session must not deliver into the next one.
        if !app.services.voice.is_conversation() {
            app.services.voice.cancel_input();
        }
        app.services.voice_target = None;
        app.services.voice_key_capture = false;
        // A key held through a mode change must be released before recording.
        app.services.voice_key_down = true;
        if !app.prefs.voice_conversation {
            return;
        }
    }
    if app.prefs.voice_conversation {
        let started = if app.services.voice.is_conversation() {
            Ok(())
        } else {
            crate::voice::words::learn(&app.store);
            begin_speech(app);
            app.services.voice.start_conversation()
        };
        if let Err(e) = started.and_then(|()| app.services.voice.poll_mic()) {
            app.toast_err(e);
            app.prefs.voice_conversation = false;
            app.save_choice();
            return;
        }
        let prefs = app.prefs.clone();
        let _interrupted = app
            .services
            .voice
            .tick_conversation_with_sup(&prefs, &app.data_dir, Some(app.sup.clone()));
    } else {
        if let Err(e) = app.services.voice.poll_mic() {
            app.services.voice_target = None;
            app.services.voice_key_capture = false;
            app.toast_err(e);
        }
        let key = egui::Key::from_name(&app.prefs.voice_key).unwrap_or(egui::Key::F9);
        let down = ctx.input(|i| i.key_down(key));
        if down && !app.services.voice_key_down && app.services.voice.is_idle() {
            let target = match &app.route {
                crate::app::Route::Team(id) => Some(id.clone()),
                _ => None,
            };
            start_listening(app, target);
            app.services.voice_key_capture = !app.services.voice.is_idle();
        } else if app.services.voice.recording_over() {
            // The owner did not end it, so it is never sent by itself.
            let why = app.services.voice.microphone_lost();
            app.toast_err(why.unwrap_or_else(|| "Inspelningen stoppades efter 10 minuter och har inte skickats.".into()));
            stop_to_edit(app);
        } else if app.services.voice.forgotten() {
            app.toast_err("Inspelningen stoppades efter 2 minuters tystnad och har inte skickats.");
            stop_to_edit(app);
        } else if !down && app.services.voice_key_capture {
            if let Some(reason) = app.services.voice.microphone_lost() {
                app.toast_err(reason);
            }
            stop_listening(app);
        }
        app.services.voice_key_down = down;
    }
    if let Some(trouble) = app.services.voice.trouble() {
        app.toast_err(trouble);
    }
    let now = ctx.cumulative_pass_nr();
    // A field that was not drawn right away must not send itself when it is opened later.
    let _ = app.services.voice_submit.take_if(|(_, pass)| *pass + 3 <= now);
    if !app.services.voice.is_idle() {
        // The words and the ring follow the voice without a mouse that moves.
        ctx.request_repaint_after(std::time::Duration::from_millis(80));
    }
    if let Some(r) = app.services.voice.take_result() {
        let keep = app.services.voice.take_kept_for();
        let mut target = app.services.voice_target.take();
        if let Some(chat) = &keep {
            target = target_of(chat.clone());
        }
        if r.is_ok() {
            app.services.voice_spared = false;
        }
        // Voice mode sends what is said in it. What was decided about a recording before it does not count there.
        let send = keep.is_none() && (app.services.voice.is_conversation()
            || (app.services.voice_send && app.services.voice_stopped.take().is_none_or(|at| at.elapsed() < SEND_WITHIN)));
        let field = app.services.voice_field.take().filter(|(_, pass)| pass + 3 > now).map(|(key, _)| key);
        match r {
            Ok(text) => match field {
                Some(key) => {
                    let draft = draft_of(app, target.as_deref());
                    *draft = crate::conv::with_speech(draft, &text);
                    crate::conv::focus_end(ctx, &key, draft.chars().count());
                    app.services.voice_submit = send.then_some((key, now));
                }
                None if send => deliver_voice(app, target.as_deref(), &text),
                None => leave_in_field(app, target.as_deref().unwrap_or(assistant::ID), &text),
            },
            Err(e) => match app.services.voice.take_failed() {
                // The model turned out to be damaged. The other one can read this until it is back.
                Some(wav) if !app.services.voice_spared && spare_ready(app) => {
                    app.services.voice_spared = true;
                    read_again(app, wav, target, keep);
                }
                Some(wav) => app.toast_retry(e, crate::app::UndoAction::RetryVoice { wav, target }),
                None => app.toast_err(e),
            },
        }
    }
    if let Some(reason) = app.services.voice.microphone_gone() {
        stop_listening(app);
        app.toast_err(reason);
    }
}

/// A text that took longer than this, such as while the model was fetched, waits for a last look.
const SEND_WITHIN: Duration = Duration::from_secs(30);

fn spare_ready(app: &JarvisApp) -> bool {
    let key = crate::voice::key_name(&app.prefs.stt_service).and_then(|k| app.store.secret_value(k));
    crate::voice::spare_ready(&app.prefs, key, &app.data_dir)
}

/// What had been read when the window began to close, and where it is in the draft.
pub(crate) struct LastWords {
    chat: String,
    heard: String,
    at: usize,
}

/// Anton closes while the owner talks. What has been read is put in the draft at once, and is some
/// of what was said until `swap_last_words` has all of it.
pub(crate) fn keep_last_words(app: &mut JarvisApp) -> Option<LastWords> {
    if !app.services.voice.close_microphone() {
        return None;
    }
    let mut words = LastWords {
        chat: app.services.voice_target.take().unwrap_or_else(|| assistant::ID.to_owned()),
        heard: app.services.voice.heard(),
        at: 0,
    };
    app.change_draft(&words.chat, |draft| {
        *draft = crate::conv::with_speech(draft, &words.heard);
        words.at = draft.len() - words.heard.len();
    });
    Some(words)
}

/// Puts the whole text in the place of what was read before, once it has come.
pub(crate) fn swap_last_words(app: &mut JarvisApp, words: &mut Option<LastWords>) {
    if words.is_none() { return; }
    let Some(read) = app.services.voice.last_words() else { return };
    let (Some(LastWords { chat, heard, at }), Ok(text)) = (words.take(), read) else { return };
    app.change_draft(&chat, |draft| {
        // Something else can have been put back in the field meanwhile.
        let Some((before, rest)) = draft.split_at_checked(at) else { return };
        let Some(after) = rest.strip_prefix(heard.as_str()) else { return };
        // A message restored into an empty draft did not get a leading newline.
        let gap = if !text.is_empty() && !after.is_empty()
            && !text.ends_with(['\n', '\r']) && !after.starts_with(['\n', '\r']) { "\n" } else { "" };
        *draft = format!("{}{gap}{after}", crate::conv::with_speech(before, &text));
    });
}

/// The owner asked to read a kept recording again. That can be long after, so it waits for a last look.
pub fn retry_voice(app: &mut JarvisApp, wav: Arc<Vec<u8>>, target: Option<String>) {
    let keep = target.clone().unwrap_or_else(|| assistant::ID.to_owned());
    read_again(app, wav, target, Some(keep));
}

/// The conversation with Anton has no target of its own.
fn target_of(chat: String) -> Option<String> {
    (chat != assistant::ID).then_some(chat)
}

fn read_again(app: &mut JarvisApp, wav: Arc<Vec<u8>>, target: Option<String>, keep: Option<String>) {
    let prefs = app.prefs.clone();
    let key = crate::voice::key_name(&prefs.stt_service).and_then(|k| app.store.secret_value(k));
    if app.services.voice.transcribe_again(&wav, keep, prefs, key, app.data_dir.clone(), Some(app.sup.clone())) {
        app.services.voice_target = target;
    } else {
        app.toast_retry("Vänta tills den andra inspelningen är klar.", crate::app::UndoAction::RetryVoice { wav, target });
    }
}

fn draft_of<'a>(app: &'a mut JarvisApp, team: Option<&str>) -> &'a mut String {
    match team {
        Some(id) => &mut app.ui_for(id).draft,
        None => &mut app.idea,
    }
}

/// The draft of this writing field with what is being said into it right now.
pub fn spoken_into(app: &mut JarvisApp, ctx: &egui::Context, key: &str, team: Option<&str>, draft: &str) -> Option<String> {
    let voice = &app.services.voice;
    if voice.phase == crate::voice::Phase::Idle || voice.is_conversation() || app.services.voice_target.as_deref() != team {
        return None;
    }
    let text = crate::conv::with_speech(draft, &voice.heard());
    if app.services.voice_field.is_none() {
        // Enter sends and Esc takes it back, also when the talking began with the mouse.
        crate::conv::focus(ctx, key);
    }
    app.services.voice_field = Some((key.to_owned(), ctx.cumulative_pass_nr()));
    Some(text)
}

/// Nothing that was decided about the recording before counts for the next one.
fn begin_speech(app: &mut JarvisApp) {
    app.services.voice_send = true;
    app.services.voice_submit = None;
    app.services.voice_stopped = None;
    app.services.voice_spared = false;
}

/// Stops the recording. The text stays in the writing field, so it can be changed first.
pub fn stop_to_edit(app: &mut JarvisApp) {
    stop_listening(app);
    app.services.voice_send = false;
}

/// Takes back what is being said. The draft from before is left as it was.
pub fn forget_speech(app: &mut JarvisApp) {
    app.services.voice.cancel_input();
    app.services.voice_target = None;
    app.services.voice_field = None;
    app.services.voice_stopped = None;
    app.services.voice_key_capture = false;
}

/// What was said but not sent stays in the writing field.
fn leave_in_field(app: &mut JarvisApp, chat: &str, text: &str) {
    app.return_to_field(chat, text, "\n");
    let shown = match &app.route {
        crate::app::Route::Team(open) => open == chat,
        crate::app::Route::Home => chat == assistant::ID,
        _ => false,
    };
    if shown {
        return app.toast_info("Det du sa ligger kvar i skrivfältet.");
    }
    let name = app.snap.team(chat).map_or_else(|| "Anton".to_owned(), |t| t.chat_name.clone());
    app.toast_info(format!("Det du sa ligger i skrivfältet i {name}."));
}

#[derive(Clone)]
struct Spoken {
    /// None is the conversation with Anton.
    team: Option<String>,
    text: String,
    cancelled: Arc<AtomicBool>,
    /// He wrote it on his phone. The place in that channel right after it.
    phone: Option<connect::PhoneReplyCursor>,
}

impl Spoken {
    fn chat(&self) -> &str {
        self.team.as_deref().unwrap_or(assistant::ID)
    }
}

/// Routes a transcribed voice message either to the targeted team's lead or to Anton home.
/// What he says next waits for it, so the order is kept.
pub fn deliver_voice(app: &mut JarvisApp, target_team: Option<&str>, text: &str) {
    say(app, Spoken { team: target_team.map(str::to_owned), text: text.to_owned(), cancelled: Arc::default(), phone: None });
}

fn say(app: &mut JarvisApp, said: Spoken) {
    app.services.spoken.push_back(said);
    if app.services.spoken.len() == 1 { send_spoken(app); }
}

/// The start of a conversation can wait for Git and the database, so a worker does it.
fn send_spoken(app: &mut JarvisApp) {
    if app.closing.load(Ordering::Acquire) { return; }
    let Some(said) = app.services.spoken.front().cloned() else { return };
    let chat = said.chat().to_owned();
    if said.cancelled.load(Ordering::Acquire) || app.check_stopping(&chat) {
        keep_spoken(app);
        return send_spoken(app);
    }
    let Spoken { text, cancelled, phone, .. } = said;
    let lead = app.snap.team(&chat).and_then(|t| t.lead()).map(|l| l.name.clone()).unwrap_or_else(|| "lead".into());
    let (db, dir) = (app.store.path().to_owned(), app.data_dir.clone());
    app.work("spoken", move |sup| {
        let mut store = Store::open_delivery(&db, cancelled)?;
        if let Some(place) = phone { store.take_from_phone_when_sent(place); }
        if assistant::is_direct(&chat) {
            assistant::send_to(&mut store, sup, &dir, &chat, text.trim(), &[])
        } else {
            assistant::send_project(&mut store, sup, &chat, &lead, &text, &[])
        }
    }, |app, result| {
        match app.act(result) {
            Some(reply) => spoken_sent(app, reply),
            None => keep_spoken(app),
        }
        send_spoken(app);
    });
}

/// A stop also counts for what is on its way. It all goes to the writing field, in the order it was said.
pub(crate) fn cancel_spoken(app: &JarvisApp, chat: Option<&str>) {
    for said in app.services.spoken.iter().filter(|said| chat.is_none_or(|id| id == said.chat())) {
        said.cancelled.store(true, Ordering::Release);
    }
}

fn spoken_sent(app: &mut JarvisApp, reply: Option<String>) {
    let Some(Spoken { team, text, phone, .. }) = app.services.spoken.pop_front() else { return };
    let Some(team) = team else {
        app.idea_sent(reply);
        if phone.is_some() { return app.toast_info(format!("Från telefonen: {}", jarvis_core::supervisor::one_line(&text, 80))); }
        return app.toast_info(format!("Du sa: {}", jarvis_core::supervisor::one_line(&text, 90)));
    };
    let name = app.snap.team(&team).map(|t| t.chat_name.clone()).unwrap_or_else(|| "teamet".into());
    app.toast_info(format!("Du sa till {name}: {}", jarvis_core::supervisor::one_line(&text, 80)));
}

/// What was said but not sent stays in the writing field.
fn keep_spoken(app: &mut JarvisApp) {
    let Some(said) = app.services.spoken.pop_front() else { return };
    if let Some(place) = said.phone {
        app.return_from_phone(&said.text, place);
        return app.toast_info("Din text ligger kvar i skrivfältet.");
    }
    leave_in_field(app, said.chat(), &said.text);
}

/// The window is closing. What may not have been sent is saved as a draft.
pub(crate) fn keep_unsent_speech(app: &mut JarvisApp) {
    while !app.services.spoken.is_empty() { keep_spoken(app); }
}

pub fn start_listening(app: &mut JarvisApp, target_team: Option<String>) {
    // The button already says that it ends hands-free while the microphone is being opened.
    if app.services.voice.is_conversation() { return stop_listening(app); }
    if !app.prefs.voice_input || app.prefs.voice_conversation || !app.services.voice.is_idle() {
        return;
    }
    app.services.voice_target = target_team;
    app.services.voice_field = None;
    begin_speech(app);
    crate::voice::words::learn(&app.store);
    let key = crate::voice::key_name(&app.prefs.stt_service).and_then(|k| app.store.secret_value(k));
    let reader = crate::voice::live_reader(&app.prefs, key, &app.data_dir);
    app.services.voice.start(reader);
}

/// Stops the recording and sends what was said.
pub fn stop_listening(app: &mut JarvisApp) {
    app.services.voice_key_capture = false;
    app.services.voice_send = true;
    if app.services.voice.is_conversation() {
        app.services.voice.stop_conversation();
        app.services.voice_target = None;
        app.services.voice_key_down = true;
        app.prefs.voice_conversation = false;
        if !app.save_prefs() {
            // save_prefs reports the error and restores the disk settings.
            // Keep the mic off even if the stored preference is still on.
            app.prefs.voice_conversation = false;
        }
        return;
    }
    if !app.prefs.voice_input {
        app.services.voice.cancel_input();
        app.services.voice_target = None;
        return;
    }
    app.services.voice_stopped = Some(Instant::now());
    let prefs = app.prefs.clone();
    let key = crate::voice::key_name(&prefs.stt_service).and_then(|k| app.store.secret_value(k));
    app.services
        .voice
        .finish_with_sup(prefs, key, app.data_dir.clone(), Some(app.sup.clone()));
    if app.services.voice.phase == crate::voice::Phase::Idle {
        app.services.voice_target = None;
    }
}

/// Only read the conversation with Anton aloud.
fn speak_replies(app: &mut JarvisApp) {
    if !app.prefs.speak_replies && !app.prefs.voice_conversation {
        return;
    }
    let after = app.services.spoken_after;
    let latest = app
        .snap
        .assistant
        .iter()
        .flat_map(|t| t.messages.iter())
        .filter(|m| m.to == USER && m.created_at > after && !jarvis_core::claude_import::is_history(m))
        .max_by_key(|m| m.created_at)
        .map(|m| (m.created_at, m.text.clone()));
    if let Some((at, text)) = latest {
        app.services.spoken_after = at;
        let (voice, rate) = (app.prefs.voice_name.clone(), app.prefs.voice_rate);
        app.services.voice.speak(&text, voice.split(" (").next().unwrap_or(""), rate);
    }
}

/// Agents get this long to finish. The rest are cut off and continue in the new version.
const DRAIN_MS: i64 = 30 * 60_000;

fn stop_draining(app: &mut JarvisApp) {
    if app.services.drain_since.take().is_some() {
        app.sup.set_draining(false);
    }
}

/// True when the wait is over. With many threads there is never a quiet moment by itself.
fn drained(app: &mut JarvisApp, now: i64) -> bool {
    if let Some(since) = app.services.drain_since {
        return now - since >= DRAIN_MS;
    }
    app.services.drain_since = Some(now);
    app.sup.set_draining(true);
    let words = crate::language::Words::new(&app.prefs.ui_language);
    app.toast_info(words.text("A new version is ready. The agents finish what they are doing, then Anton restarts.").to_owned());
    false
}

#[test]
fn a_waiting_update_lets_busy_agents_finish_and_never_waits_for_ever() {
    use jarvis_core::supervisor::Supervisor;
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let sup = Supervisor::new(dir.path().join("jarvis.db"), dir.path().into(), "fixture".into(), Arc::new(|_| None));
    let mut app = JarvisApp::headless(&ctx, dir.path().into(), sup.clone()).unwrap();
    app.prefs.self_install = true;
    app.release.ready = true;
    let mut team = crate::state::TeamView { quick_answering: true, ..Default::default() };
    team.team = Some(Team {
        id: "busy".into(), name: "Busy".into(), description: String::new(), project_path: String::new(),
        permission_mode: PermissionMode::Ask, isolate_plugins: false, created_at: 0,
    });
    app.snap.teams = vec![team];
    assert!(app.snap.any_busy());
    auto_update(&mut app, &ctx);
    assert!(sup.is_draining(), "busy agents hold the update for ever");
    let since = app.services.drain_since.unwrap();
    assert!(!drained(&mut app, since + DRAIN_MS - 1));
    assert!(drained(&mut app, since + DRAIN_MS));
    app.release.ready = false;
    auto_update(&mut app, &ctx);
    assert!(!sup.is_draining(), "agents wait for an update that is gone");
}

#[test]
fn agents_that_wait_for_an_update_go_on_although_the_window_is_minimized() {
    use jarvis_core::supervisor::Supervisor;
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let sup = Supervisor::new(dir.path().join("jarvis.db"), dir.path().into(), "fixture".into(), Arc::new(|_| None));
    let mut app = JarvisApp::headless(&ctx, dir.path().into(), sup.clone()).unwrap();
    app.prefs.global_anton = false;
    app.prefs.pc_watch = false;
    app.prefs.self_install = true;
    app.release.ready = true;
    let team = Team {
        id: "busy".into(), name: "Busy".into(), description: String::new(), project_path: String::new(),
        permission_mode: PermissionMode::Ask, isolate_plugins: false, created_at: 0,
    };
    let lead = Member::new(&team.id, "lead", true);
    app.store.create_team(&team, std::slice::from_ref(&lead)).unwrap();
    app.store.update_runtime(&lead.id, |rt| rt.status = RunStatus::Working).unwrap();
    app.refresh();
    assert!(app.snap.any_busy());
    let minimized = |app: &mut JarvisApp| {
        let mut input = egui::RawInput::default();
        input.viewports.get_mut(&input.viewport_id).unwrap().minimized = Some(true);
        ctx.run_ui(input, |_| eframe::App::logic(app, &ctx, &mut eframe::Frame::_new_kittest())).textures_delta.clear();
    };
    minimized(&mut app);
    assert!(sup.is_draining(), "an update never comes while the window is minimized");
    app.services.drain_since = Some(now_ms() - DRAIN_MS);
    minimized(&mut app);
    assert!(!sup.is_draining(), "the agents stand still until the window is opened");
    sup.stop_all_and_wait(Duration::from_secs(5));
}

const UPDATE_TRIED: &str = "auto_update_tried";
/// An update that did not take effect stops everybody's work, so it is not tried again at once.
const UPDATE_RETRY_MS: i64 = 6 * 3_600_000;

fn update_failed_lately(app: &mut JarvisApp, now: i64) -> bool {
    let (store, services) = (&app.store, &mut app.services);
    let (at, build) = services.update_tried.get_or_insert_with(|| {
        store.get_meta(UPDATE_TRIED).and_then(|raw| serde_json::from_str(&raw).ok()).unwrap_or_default()
    });
    now - *at < UPDATE_RETRY_MS && build != crate::app::build_commit()
}

/// Everybody's work has been stopped for an update. Remember it in case the update does not take effect.
pub fn update_started(app: &mut JarvisApp, build: Option<&str>) {
    let tried = (now_ms(), build.unwrap_or_default().to_owned());
    if let Ok(raw) = serde_json::to_string(&tried) {
        let _ = app.store.set_meta(UPDATE_TRIED, &raw);
    }
    app.services.update_tried = Some(tried);
}

#[test]
fn an_update_that_failed_waits_before_the_next_try() {
    use jarvis_core::supervisor::Supervisor;
    let dir = tempfile::tempdir().unwrap();
    let sup = Supervisor::new(dir.path().join("jarvis.db"), dir.path().into(), "fixture".into(), Arc::new(|_| None));
    let mut app = JarvisApp::headless(&egui::Context::default(), dir.path().into(), sup).unwrap();
    let now = now_ms();
    assert!(!update_failed_lately(&mut app, now));
    // Kept over a restart, also when the old version came back.
    app.store.set_meta(UPDATE_TRIED, &serde_json::json!([now, "another build"]).to_string()).unwrap();
    app.services.update_tried = None;
    assert!(update_failed_lately(&mut app, now + UPDATE_RETRY_MS - 1));
    assert!(!update_failed_lately(&mut app, now + UPDATE_RETRY_MS));
    app.services.update_tried = Some((now, crate::app::build_commit().into()));
    assert!(!update_failed_lately(&mut app, now), "the update worked, so the next one may come at once");
}

/// An approved update waits, the owner lets those install by themselves, and no agent has worked for two minutes: restart into it.
pub(crate) fn auto_update(app: &mut JarvisApp, ctx: &egui::Context) {
    if !app.prefs.self_install || !app.release.ready || app.dialog.is_some() || update_failed_lately(app, now_ms()) || database_is_damaged(app) {
        app.services.idle_since = None;
        stop_draining(app);
        return;
    }
    // Chat drafts survive a restart. Open edits and unqueued night jobs live only in the window.
    // Let agents resume while the owner finishes those edits or keeps typing for a long time.
    let editing = app.editing(ctx) || app.night.has_unsent_job();
    let talking = !app.services.voice.is_idle();
    if editing || talking || app.typing() || app.still_starting() || app.work_under_way() {
        if editing || app.services.drain_since.is_some_and(|since| now_ms() - since >= DRAIN_MS) {
            stop_draining(app);
        }
        app.services.idle_since = None;
        return;
    }
    if app.snap.any_busy() && drained(app, now_ms()) {
        app.services.idle_since = None;
        stop_draining(app);
        app.restart_into_update(ctx);
        return;
    }
    if app.snap.any_busy() {
        app.services.idle_since = None;
        return;
    }
    let since = *app.services.idle_since.get_or_insert_with(Instant::now);
    if since.elapsed() > Duration::from_secs(120) {
        app.services.idle_since = None;
        stop_draining(app);
        app.restart_into_update(ctx);
    }
}

#[test]
fn an_update_never_restarts_anton_while_the_owner_types() {
    use jarvis_core::supervisor::Supervisor;
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let sup = Supervisor::new(dir.path().join("jarvis.db"), dir.path().into(), "fixture".into(), Arc::new(|_| None));
    let mut app = JarvisApp::headless(&ctx, dir.path().into(), sup.clone()).unwrap();
    app.prefs.self_install = true;
    app.release.ready = true;
    let mut team = crate::state::TeamView { quick_answering: true, ..Default::default() };
    team.team = Some(Team {
        id: "busy".into(), name: "Busy".into(), description: String::new(), project_path: String::new(),
        permission_mode: PermissionMode::Ask, isolate_plugins: false, created_at: 0,
    });
    app.snap.teams = vec![team];
    auto_update(&mut app, &ctx);
    app.services.drain_since = Some(now_ms() - DRAIN_MS + 60_000);
    let long_ago = Instant::now() - Duration::from_secs(121);
    app.services.idle_since = Some(long_ago);
    app.set_typed(Instant::now());
    auto_update(&mut app, &ctx);
    assert!(sup.is_draining(), "the restart began under the owner's hands");
    assert!(app.services.idle_since.is_none(), "typing does not count as activity");
    // The agents have waited long enough. They work again until the owner pauses.
    app.services.drain_since = Some(now_ms() - DRAIN_MS);
    for _ in 0..2 {
        auto_update(&mut app, &ctx);
        assert!(!sup.is_draining(), "the agents stand still for as long as the owner types");
    }
    app.set_typed(long_ago);
    auto_update(&mut app, &ctx);
    assert!(sup.is_draining(), "the update never begins again");
    app.services.drain_since = Some(now_ms() - DRAIN_MS);
    auto_update(&mut app, &ctx);
    assert!(!sup.is_draining(), "an old draft holds the update for ever");
    auto_update(&mut app, &ctx);
    app.services.idle_since = Some(long_ago);
    app.store.wait_at_most(Some(jarvis_core::store::CLICK_WAIT));
    let other = rusqlite::Connection::open(dir.path().join("jarvis.db")).unwrap();
    other.execute_batch("BEGIN IMMEDIATE").unwrap();
    app.used_project("project");
    app.toasts.clear();
    auto_update(&mut app, &ctx);
    assert!(sup.is_draining(), "a short wait lets the agents begin again");
    assert!(app.services.idle_since.is_none(), "a click does not count as activity");
    app.services.drain_since = Some(now_ms() - DRAIN_MS);
    auto_update(&mut app, &ctx);
    assert!(app.toasts.is_empty(), "the restart was tried before a click was saved");
    assert!(!sup.is_draining(), "the agents stand still for as long as something waits");
    other.execute_batch("ROLLBACK").unwrap();
    app.poll_clicks();
    auto_update(&mut app, &ctx);
    assert!(sup.is_draining(), "the update never begins again after a click");
    app.services.voice.phase = crate::voice::Phase::Listening(Instant::now());
    app.services.drain_since = Some(now_ms() - DRAIN_MS);
    auto_update(&mut app, &ctx);
    assert!(!sup.is_draining(), "the agents stand still for as long as the owner talks");
    app.services.voice.phase = crate::voice::Phase::Idle;
    auto_update(&mut app, &ctx);
    assert!(sup.is_draining());
    *app.services.backup_problem.lock().unwrap() = Some(jarvis_core::profile_backup::daily::DAMAGED.into());
    auto_update(&mut app, &ctx);
    assert!(!sup.is_draining(), "the agents stop for an update that cannot be installed");
}

#[test]
fn closing_the_profile_waits_for_the_resource_monitor() {
    use jarvis_core::supervisor::Supervisor;
    let dir = tempfile::tempdir().unwrap();
    let sup = Supervisor::new(dir.path().join("jarvis.db"), dir.path().into(), "fixture".into(), Arc::new(|_| None));
    let mut app = JarvisApp::headless(&egui::Context::default(), dir.path().into(), sup.clone()).unwrap();
    // Hold the final hand-off so a fast computer cannot mask an untracked worker.
    let errors = app.services.observations_error.clone();
    let hold = errors.lock().unwrap();
    let busy = app.services.res_busy.clone();
    computer(&mut app);
    assert!(busy.load(Ordering::SeqCst));
    drop(app);
    let (tx, rx) = std::sync::mpsc::channel();
    let waiter = std::thread::spawn(move || {
        sup.stop_all_and_wait(Duration::from_secs(5));
        tx.send(busy.load(Ordering::SeqCst)).unwrap();
    });
    let too_early = rx.recv_timeout(Duration::from_millis(250));
    drop(hold);
    waiter.join().unwrap();
    assert!(matches!(too_early, Err(std::sync::mpsc::RecvTimeoutError::Timeout)),
            "shutdown returned while the monitor could still reopen the profile: {too_early:?}");
    assert!(!rx.recv().unwrap());
    dir.close().unwrap();
}

#[test]
fn notification_scan_does_not_rebuild_nine_thousand_old_completions() {
    use jarvis_core::supervisor::Supervisor;
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let sup = Supervisor::new(dir.path().join("jarvis.db"),dir.path().into(),"fixture".into(),Arc::new(|_|None));
    let mut app = JarvisApp::headless(&ctx,dir.path().into(),sup).unwrap();
    app.prefs.phone_push = false;
    app.prefs.desktop_notifications = false;
    let writer = rusqlite::Connection::open(app.store.path()).unwrap();
    for n in 0..6 {
        let team = Team {
            id:format!("board-{n}"), name:format!("Board {n}"), description:String::new(), project_path:String::new(),
            permission_mode:PermissionMode::Ask, isolate_plugins:false, created_at:now_ms(),
        };
        app.store.create_team(&team,&[Member::new(&team.id,"lead",true)]).unwrap();
        writer.execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<1500)
             INSERT INTO tasks(id,team_id,number,title,description,status,assignee,created_by,created_at,updated_at)
             SELECT ?1||'-task-'||i,?1,i,'Task','', 'done','lead','lead',i,i FROM n", [&team.id],
        ).unwrap();
    }
    app.refresh();
    notify(&mut app, &ctx);
    COMPLETION_NOTICES.with(|count| count.set(0));
    let mut times = Vec::new();
    for _ in 0..40 {
        app.services.scan_pending = true;
        let start = Instant::now();
        notify(&mut app, &ctx);
        times.push(start.elapsed().as_micros());
    }
    times.sort_unstable();
    let rebuilt = COMPLETION_NOTICES.with(|count| count.replace(0));
    println!("Desktop notifications, 9000 done tasks, 40 scans: {rebuilt} notices rebuilt, median {} us, p95 {} us", times[19], times[37]);
    assert_eq!(rebuilt, 0, "an unrelated message must not rebuild completed notifications");
    for (status, expected) in [("in_progress", 0), ("done", 1), ("done", 0)] {
        assert_eq!(writer.execute(
            "UPDATE tasks SET status=?1,updated_at=updated_at+1 WHERE id='board-4-task-1200'", [status],
        ).unwrap(), 1);
        app.refresh();
        notify(&mut app, &ctx);
        assert_eq!(COMPLETION_NOTICES.with(|count| count.replace(0)), expected);
    }
}

/// Rows from the owner's channel, as if Anton had asked for them. Each has an id, a second and a text.
#[cfg(test)]
pub(crate) fn from_phone(app: &mut JarvisApp, rows: &[(&str, i64, &str)]) {
    let nothing = |_: &str, _: connect::PhoneSince| Ok(connect::PhonePoll::parse(""));
    phone_answers(app, nothing);
    app.services.phone_rx = None;
    app.services.phone_at = Instant::now() - Duration::from_secs(6);
    phone_answers(app, nothing);
    let page: Vec<_> = rows.iter()
        .map(|(id, second, text)| serde_json::json!({"event": "message", "id": id, "time": second, "message": text}).to_string()).collect();
    let (sender, receiver) = std::sync::mpsc::channel();
    app.services.phone_rx = Some(receiver);
    assert!(sender.send(Ok(connect::PhonePoll::parse(&page.join("\n")))).is_ok());
    phone_answers(app, nothing);
}

#[test]
fn asking_for_phone_answers_again_and_again_reuses_threads() {
    use jarvis_core::supervisor::Supervisor;
    let dir = tempfile::tempdir().unwrap();
    let sup = Supervisor::new(dir.path().join("jarvis.db"), dir.path().into(), "fixture".into(), Arc::new(|_| None));
    let mut app = JarvisApp::headless(&egui::Context::default(), dir.path().into(), sup).unwrap();
    app.prefs.phone_push = true;
    app.prefs.phone_topic = "fixture".into();
    let threads: Arc<Mutex<HashSet<_>>> = Arc::default();
    let ask = |app: &mut JarvisApp| {
        let threads = threads.clone();
        phone_answers(app, move |_, _| {
            threads.lock().unwrap().insert(std::thread::current().id());
            Ok(connect::PhonePoll::parse(""))
        });
    };
    ask(&mut app);
    for _ in 0..100 {
        app.services.phone_at = Instant::now() - Duration::from_secs(6);
        ask(&mut app);
        assert!(app.services.phone_rx.is_some(), "nothing was asked");
        let start = Instant::now();
        while app.services.phone_rx.is_some() {
            assert!(start.elapsed() < Duration::from_secs(30), "no answer");
            std::thread::sleep(Duration::from_millis(1));
            ask(&mut app);
        }
    }
    // Other tests share the pool, so leave room for theirs.
    let used = threads.lock().unwrap().len();
    assert!(used < 50, "{used} threads for 100 questions");
}

#[test]
fn phone_notifications_discard_old_channels_and_retry_once_without_a_visible_frame() {
    use jarvis_core::supervisor::Supervisor;
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let sup = Supervisor::new(dir.path().join("jarvis.db"), dir.path().into(), "fixture".into(), Arc::new(|_| None));
    let mut app = JarvisApp::headless(&ctx, dir.path().into(), sup).unwrap();
    let team = Team {
        id: new_id(), name: "Batch".into(), description: String::new(), project_path: String::new(),
        permission_mode: PermissionMode::Ask, isolate_plugins: false, created_at: now_ms(),
    };
    let member = Member::new(&team.id, "lead", true);
    app.store.create_team(&team, std::slice::from_ref(&member)).unwrap();
    let at = app.store.update_runtime(&member.id, |rt| rt.status = RunStatus::Error).unwrap().updated_at;
    app.refresh();
    app.prefs.phone_push = true;
    app.prefs.phone_topic = "fixture-one".into();
    app.services.scan_pending = false;
    notify(&mut app, &ctx);
    let inject = |app: &mut JarvisApp, id: &str, paused: bool, timestamp: i64| {
        let row = serde_json::json!({
            "event": "message", "id": id, "time": chrono::Utc::now().timestamp() + 60,
            "message": connect::PhoneRetry::button(&member.id, paused, timestamp),
        });
        let (sender, receiver) = std::sync::mpsc::channel();
        app.services.phone_rx = Some(receiver);
        assert!(sender.send(Ok(connect::PhonePoll::parse(&row.to_string()))).is_ok());
    };
    inject(&mut app, "one", false, at);
    app.prefs.phone_topic = "fixture-two".into();
    notify(&mut app, &ctx);
    assert!(app.services.phone_rx.is_none());
    assert_eq!(app.store.runtime(&member.id).status, RunStatus::Error);
    inject(&mut app, "two", false, at);
    app.prefs.phone_push = false;
    notify(&mut app, &ctx);
    assert!(app.services.phone_rx.is_none());
    assert_eq!(app.store.runtime(&member.id).status, RunStatus::Error);
    app.prefs.phone_push = true;
    notify(&mut app, &ctx);
    for (id, paused, version) in [("three", true, at), ("four", false, at - 1)] {
        inject(&mut app, id, paused, version);
        notify(&mut app, &ctx);
        assert_eq!(app.store.runtime(&member.id).status, RunStatus::Error);
    }
    inject(&mut app, "five", false, at);
    notify(&mut app, &ctx);
    assert_eq!(app.store.runtime(&member.id).status, RunStatus::Idle);
}

#[test]
fn phone_notifications_bind_a_button_to_the_displayed_interruption() {
    use jarvis_core::supervisor::Supervisor;
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let sup = Supervisor::new(dir.path().join("jarvis.db"), dir.path().into(), "fixture".into(), Arc::new(|_| None));
    let mut app = JarvisApp::headless(&ctx, dir.path().into(), sup).unwrap();
    let team = Team {
        id: new_id(), name: "Batch".into(), description: String::new(), project_path: String::new(),
        permission_mode: PermissionMode::Ask, isolate_plugins: false, created_at: now_ms(),
    };
    let member = Member::new(&team.id, "lead", true);
    app.store.create_team(&team, std::slice::from_ref(&member)).unwrap();
    let mut buttons = std::collections::HashSet::new();
    for status in [RunStatus::Error, RunStatus::Paused] {
        let rt = app.store.update_runtime(&member.id, |rt| rt.status = status).unwrap();
        app.refresh();
        app.snap.teams.iter_mut().find(|t| t.id() == team.id).unwrap().launched = true;
        let item = crate::home::push_items(&app).into_iter().find(|i| i.key.starts_with("fix:")).unwrap();
        assert_eq!(item.actions[0].1, format!("retry:{}:{}:{}", status.as_str(), rt.updated_at, member.id));
        assert!(buttons.insert(item.key), "a new interruption needs a new button");
    }
}

#[test]
fn notification_scan_tracks_finished_tasks_without_replaying_edits() {
    use jarvis_core::supervisor::Supervisor;
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let sup = Supervisor::new(dir.path().join("jarvis.db"),dir.path().into(),"fixture".into(),Arc::new(|_|None));
    let mut app = JarvisApp::headless(&ctx,dir.path().into(),sup).unwrap();
    app.prefs.phone_push = false;
    app.prefs.desktop_notifications = false;
    let team = Team {
        id:new_id(),name:"Test".into(),description:String::new(),project_path:String::new(),
        permission_mode:PermissionMode::Ask,isolate_plugins:false,created_at:now_ms(),
    };
    app.store.create_team(&team,&[Member::new(&team.id,"lead",true)]).unwrap();
    let mut task = app.store.create_task(&team.id,"Private","",None,"lead").unwrap();
    let key = format!("completed:{}",task.id);
    for status in [TaskStatus::Todo,TaskStatus::Done,TaskStatus::Done,TaskStatus::InProgress,TaskStatus::Done] {
        task.status = status;
        task.title.push('!');
        app.store.update_task(&task).unwrap();
        app.refresh();
        notify(&mut app,&ctx);
        assert_eq!(app.services.seen.as_ref().unwrap().contains(&key),status==TaskStatus::Done);
    }
}

#[test]
fn a_crash_is_told_once_in_the_owners_language_also_outside_the_window() {
    use jarvis_core::{supervisor::Supervisor, syswatch::Notice};
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let sup = Supervisor::new(dir.path().join("jarvis.db"), dir.path().into(), "fixture".into(), Arc::new(|_| None));
    let mut app = JarvisApp::headless(&ctx, dir.path().into(), sup).unwrap();
    ctx.input_mut(|input| input.focused = false);
    app.services.captured_notices = Some(Vec::new());
    app.prefs.phone_push = false;
    app.prefs.desktop_notifications = true;
    app.prefs.pc_watch = true;
    app.services.scan_pending = false;
    // Only the made-up sample, never this computer.
    app.services.res_busy.store(true, Ordering::SeqCst);
    app.services.sys_at = Some(Instant::now());
    let at_ms = now_ms();
    let time = syswatch::watch::clock(at_ms);
    let notices = vec![
        Notice::Crashed { name: "Editor {time}".into(), at_ms },
        Notice::Busy { name: "Miner".into(), gpu: false, minutes: 20 },
        Notice::Busy { name: "Miner".into(), gpu: true, minutes: 21 },
    ];
    let shown = |app: &mut JarvisApp, language: &str| {
        app.prefs.ui_language = language.into();
        crate::language::set_current(crate::language::Words::new(language));
        // Low memory is an ordinary warning and stays in the window.
        *app.services.sys.lock().unwrap() = Some(Snapshot { ram_used_gb: 19.0, ram_total_gb: 20.0, notices: notices.clone(), ..Default::default() });
        for _ in 0..6 {
            computer(app);
            notify(app, &ctx);
        }
        let toasts: Vec<_> = app.toasts.drain(..).map(|t| t.text).collect();
        (toasts, std::mem::take(app.services.captured_notices.as_mut().unwrap()))
    };
    let english = [
        format!("Editor {{time}} crashed at {time}"),
        "Miner has used a lot of the processor for 20 minutes".into(),
        "Miner has used a lot of the graphics card for 21 minutes".into(),
    ];
    let (toasts, outside) = shown(&mut app, "en");
    assert_eq!(toasts[0], "Computer: Memory usage is 95%");
    assert_eq!(toasts[1..], english.each_ref().map(|t| format!("Computer: {t}")));
    assert_eq!(outside, english.map(|t| ("Computer".to_owned(), t)));
    let (toasts, outside) = shown(&mut app, "sv");
    assert!(toasts.is_empty() && outside.is_empty(), "told again: {toasts:?} {outside:?}");
    app.services.warned.clear();
    let (_, outside) = shown(&mut app, "sv");
    assert_eq!(outside[0], ("Dator".into(), format!("Editor {{time}} kraschade klockan {time}")));
    crate::language::set_current(crate::language::Words::new("sv"));
}

#[test]
fn a_missed_reminder_gives_a_notice_when_anton_starts() {
    use jarvis_core::{assistant::{self, ID, NAME}, mcp, supervisor::Supervisor};
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let db = dir.path().join("jarvis.db");
    let sup = Supervisor::new(db.clone(), dir.path().into(), "fixture".into(), Arc::new(|_| None));
    let mut store = jarvis_core::store::Store::open(&db).unwrap();
    assistant::ensure(&mut store, dir.path()).unwrap();
    let anton = mcp::McpContext { db, team_id: ID.into(), member: NAME.into(), approval_timeout: Duration::ZERO };
    let mut comes = |text: &str| {
        let set = mcp::call_tool(&anton, &mut store, "remind_owner", &serde_json::json!({"text":text,"in_minutes":0.01}));
        assert_eq!(set["isError"], false, "{set}");
        sup.tick_at(now_ms() + 1000).unwrap();
        std::thread::sleep(Duration::from_millis(5));
    };
    comes("gammal");
    let mut app = JarvisApp::headless(&ctx, dir.path().into(), sup.clone()).unwrap();
    ctx.input_mut(|input| input.focused = false);
    app.services.captured_notices = Some(Vec::new());
    app.prefs.phone_push = false;
    app.prefs.desktop_notifications = true;
    app.prefs.ui_language = "en".into();
    let scan = |app: &mut JarvisApp| {
        app.refresh();
        notify(app, &ctx);
        std::mem::take(app.services.captured_notices.as_mut().unwrap())
    };
    comes("tea");
    comes("bread");
    let first = scan(&mut app);
    assert_eq!(first.len(), 1, "{first:?}");
    assert!(first[0].0.ends_with("(+1 more)") && !first[0].1.contains("gammal"), "{first:?}");
    // The phone gets one notice for each, with its own text.
    let own: Vec<_> = crate::home::push_items(&app).into_iter().filter(|i| i.reminded >= app.services.started).map(|i| i.detail).collect();
    assert!(own.len() == 2 && ["tea", "bread"].iter().all(|text| own.iter().any(|d| d.ends_with(text))), "{own:?}");
    assert!(scan(&mut app).is_empty());
    let long = format!("milk {}", "and bread ".repeat(30));
    comes(&long);
    assert!(scan(&mut app)[0].1.contains("milk"));
    assert!(crate::home::push_items(&app).into_iter().any(|i| i.whole.is_some_and(|whole| whole.ends_with(long.trim()))), "the phone got only the first line");
}

#[test]
fn board_notifications_follow_language_without_replay_or_private_titles() {
    use jarvis_core::supervisor::Supervisor;
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let sup = Supervisor::new(dir.path().join("jarvis.db"), dir.path().into(), "fixture".into(), Arc::new(|_| None));
    let mut app = JarvisApp::headless(&ctx, dir.path().into(), sup).unwrap();
    ctx.input_mut(|input| input.focused = false);
    app.services.captured_notices = Some(Vec::new());
    app.prefs.phone_push = false;
    app.prefs.desktop_notifications = true;
    app.prefs.ui_language = "en".into();
    let team = Team {
        id: new_id(), name: "Private project".into(), description: String::new(), project_path: String::new(),
        permission_mode: PermissionMode::Ask, isolate_plugins: false, created_at: now_ms(),
    };
    app.store.create_team(&team, &[Member::new(&team.id, "lead", true)]).unwrap();
    let tasks = ["Private one", "Private two", "Private three"].map(|title| {
        app.store.create_task(&team.id, title, "", None, USER).unwrap()
    });
    let scan = |app: &mut JarvisApp| {
        app.refresh();
        notify(app, &ctx);
        std::mem::take(app.services.captured_notices.as_mut().unwrap())
    };
    assert!(scan(&mut app).is_empty());
    app.store.set_task_status(&tasks[0].id, TaskStatus::Done).unwrap();
    assert_eq!(scan(&mut app), vec![("Task marked done on the board".into(), "Open Anton to see the result.".into())]);
    for task in &tasks[1..] {
        app.store.set_task_status(&task.id, TaskStatus::Done).unwrap();
    }
    assert_eq!(scan(&mut app), vec![("Task marked done on the board (+1 more)".into(), "Open Anton to see the result.".into())]);
    app.prefs.ui_language = "sv".into();
    assert!(scan(&mut app).is_empty(), "a language change must not replay old completions");
    for task in &tasks {
        app.store.set_task_status(&task.id, TaskStatus::InProgress).unwrap();
    }
    assert!(scan(&mut app).is_empty());
    for task in &tasks {
        app.store.set_task_status(&task.id, TaskStatus::Done).unwrap();
    }
    assert_eq!(scan(&mut app), vec![("Uppgift klar på tavlan (+2 till)".into(), "Öppna Anton för att se resultatet.".into())]);
}
