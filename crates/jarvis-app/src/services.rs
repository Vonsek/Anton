//! What Anton does on its own while the window is open: watches the computer, tells the
//! phone and the desktop when something needs the owner, takes answers back from the phone,
//! listens and speaks, and swaps in a new build of itself when nothing is working.

use crate::app::JarvisApp;
use jarvis_core::connect::{self, PhoneAction, PhoneReply};
use jarvis_core::model::*;
use jarvis_core::syswatch::{self, Snapshot};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub struct Services {
    #[cfg(windows)]
    pub shortcut: Option<crate::desktop::Shortcut>,
    pub diagnostics: crate::diagnostics::Diagnostics,
    pub sys: Arc<Mutex<Option<Snapshot>>>,
    sys_busy: Arc<AtomicBool>,
    sys_at: Option<Instant>,
    res_busy: Arc<AtomicBool>,
    res_at: Option<Instant>,
    observations_at: Option<Instant>,
    pub observations_error: Arc<Mutex<Option<String>>>,
    /// Ask for a fresh snapshot soon (the Dator page is open).
    pub sys_fast: bool,
    warned: HashMap<String, Instant>,
    phone_rx: Option<std::sync::mpsc::Receiver<anyhow::Result<connect::PhonePoll>>>,
    phone_at: Instant,
    phone_cursor: connect::PhoneReplyCursor,
    phone_topic: String,
    phone_warned: bool,
    seen: Option<SeenNotices>,
    pub scan_pending: bool,
    pub desktop: crate::desktop::Notifications,
    spoken_after: i64,
    idle_since: Option<Instant>,
    pub voice: crate::voice::Voice,
    pub voice_target: Option<String>,
    voice_key_down: bool,
    voice_key_capture: bool,
    /// Upcoming events for the morning brief, fetched once at start.
    pub calendar: Arc<Mutex<Option<Vec<jarvis_core::connect::Event>>>>,
    calendar_asked: bool,
}

impl Default for Services {
    fn default() -> Self {
        Services {
            #[cfg(windows)]
            shortcut: None,
            diagnostics: Default::default(),
            sys: Arc::default(),
            sys_busy: Arc::default(),
            sys_at: None,
            res_busy: Arc::default(),
            res_at: None,
            observations_at: None,
            observations_error: Default::default(),
            sys_fast: false,
            warned: HashMap::new(),
            phone_rx: None,
            phone_at: Instant::now(),
            phone_cursor: connect::PhoneReplyCursor::new(chrono::Utc::now().timestamp()),
            phone_topic: String::new(),
            phone_warned: false,
            seen: None,
            scan_pending: true,
            desktop: Default::default(),
            spoken_after: now_ms(),
            idle_since: None,
            voice: Default::default(),
            voice_target: None,
            voice_key_down: false,
            voice_key_capture: false,
            calendar: Arc::default(),
            calendar_asked: false,
        }
    }
}

/// Runs once per frame. Cheap: anything slow happens on worker threads.
pub fn tick(app: &mut JarvisApp, ctx: &egui::Context) {
    if app.prefs.blocked_tools.contains("calendar") || app.prefs.calendar_ics.trim().is_empty() {
        if app.services.calendar_asked {
            app.services.calendar = Default::default();
            app.services.calendar_asked = false;
        }
    } else if !app.services.calendar_asked {
        app.services.calendar_asked = true;
        let (url, out) = (app.prefs.calendar_ics.clone(), app.services.calendar.clone());
        std::thread::spawn(move || {
            if let Ok(ev) = connect::calendar(&url, 2) {
                *out.lock().unwrap() = Some(ev);
            }
        });
    }
    computer(app);
    notify(app, ctx);
    voice(app, ctx);
    speak_replies(app);
    auto_update(app, ctx);
}

fn start_system_sample(
    services: &Services,
    supervisor: &jarvis_core::supervisor::Supervisor,
    collect: impl FnOnce() -> Snapshot + Send + 'static,
) {
    let out = services.sys.clone();
    let busy = services.sys_busy.clone();
    let sup = supervisor.clone();
    supervisor.spawn_worker(move || {
        let snap = collect();
        sup.record_learning_sys_sample(&snap);
        *out.lock().unwrap() = Some(snap);
        busy.store(false, Ordering::SeqCst);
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
    let mut run = || {
        let mut input = egui::RawInput::default();
        input.viewports.get_mut(&input.viewport_id).unwrap().minimized = Some(true);
        let mut output = ctx.run_ui(input, |_| {
            eframe::App::logic(&mut app, &ctx, &mut eframe::Frame::_new_kittest());
        });
        output.textures_delta.clear();
        (app.services.res_at, app.services.observations_at, app.services.sys_at)
    };
    let first = run();
    let second = run();
    sup.stop_all_and_wait(Duration::from_secs(5));
    assert!(first.0.is_some(), "game lock and resource limits went stale while minimized");
    assert!(first.1.is_some(), "the observation worker never got a refresh opportunity");
    assert!(first.2.is_none(), "full system monitoring was disabled");
    assert_eq!(second, first, "a second frame should reuse the in-flight sample");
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

pub(crate) fn computer(app: &mut JarvisApp) {
    let s = &mut app.services;
    // The Dator page sets this every frame it is open.
    let fast = std::mem::take(&mut s.sys_fast);
    // Keep the local resource control loop fed off the UI thread (zero model calls).
    let res_every = if fast { Duration::from_secs(3) } else { Duration::from_secs(10) };
    if s.res_at.map(|t| t.elapsed() > res_every).unwrap_or(true) && !s.res_busy.swap(true, Ordering::SeqCst) {
        s.res_at = Some(Instant::now());
        let sup = app.sup.clone();
        let busy = s.res_busy.clone();
        let refresh = s.observations_at.is_none_or(|at| at.elapsed() >= Duration::from_secs(30));
        if refresh { s.observations_at = Some(Instant::now()); }
        let error = s.observations_error.clone();
        app.sup.spawn_worker(move || {
            sup.poll_resources();
            if refresh {
                *error.lock().unwrap() = sup.update_observations().err().map(|e| e.to_string());
            }
            busy.store(false, Ordering::SeqCst);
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
    let warnings = s.sys.lock().unwrap().as_ref().map(|x| x.warnings(app.prefs.disk_warn_gb, app.prefs.ram_warn_pct)).unwrap_or_default();
    for w in warnings {
        if s.warned.get(&w).map(|t| t.elapsed() < Duration::from_secs(3600)).unwrap_or(false) {
            continue;
        }
        app.services.warned.insert(w.clone(), Instant::now());
        app.toast_info(format!("Datorn: {w}"));
        if app.prefs.phone_push {
            let topic = app.prefs.phone_topic.clone();
            std::thread::spawn(move || {
                let _ = connect::phone_push(&topic, "Datorn", &w, &[]);
            });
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

fn completion_notice(id: &str) -> crate::home::PushItem {
    #[cfg(test)]
    COMPLETION_NOTICES.with(|count| count.set(count.get() + 1));
    crate::home::PushItem {
        key: format!("completed:{id}"),
        title: "Uppgift klar på tavlan".into(),
        detail: "Öppna Anton för att se resultatet.".into(),
        actions: Vec::new(),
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
        &mut self, team: &crate::state::TeamView, initial: bool,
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
                fresh.push(completion_notice(id));
            }
        }
        *previous = done.map(str::to_owned).collect();
    }
}

pub fn notify(app: &mut JarvisApp, ctx: &egui::Context) {
    // This entry point also runs during minimized frames without a UI pass.
    phone_answers(app);
    if let Some(error) = app.services.desktop.error() {
        app.toast_err(error);
    }
    if !std::mem::take(&mut app.services.scan_pending) {
        return;
    }
    let items = crate::home::push_items(app);
    let initial = app.services.seen.is_none();
    let seen = app.services.seen.get_or_insert_with(SeenNotices::default);
    let keys = items.iter().map(|item| item.key.clone()).collect();
    let mut fresh: Vec<_> = items.into_iter()
        .filter(|item| !initial && !seen.contains(&item.key)).collect();
    seen.actions = keys;
    seen.completed.retain(|id, _| app.snap.teams.iter().any(|team| team.id() == id));
    for team in &app.snap.teams {
        seen.update_board(team, initial, &mut fresh);
    }
    if fresh.is_empty() {
        return;
    }
    if app.prefs.desktop_notifications && !foreground(ctx) {
        let first = &fresh[0];
        let title = if fresh.len() == 1 { first.title.clone() }
            else { format!("{} (+{} till)", first.title, fresh.len() - 1) };
        if let Err(error) = app.services.desktop.send(&title, &first.detail) {
            app.toast_err(error);
        }
    }
    for item in fresh.into_iter().take(3) {
        if app.prefs.phone_push && !app.prefs.phone_topic.is_empty() {
            let topic = app.prefs.phone_topic.clone();
            let acts: Vec<PhoneAction> = item.actions.iter().map(|(l, r)| PhoneAction { label: l.clone(), reply: r.clone() }).collect();
            let (title, detail) = (item.title.clone(), item.detail.clone());
            std::thread::spawn(move || {
                let _ = connect::phone_push(&topic, &title, &detail, &acts);
            });
        }
    }
}

/// A pending response belongs only to the channel that requested it.
fn phone_answers(app: &mut JarvisApp) {
    use std::sync::mpsc::{channel, TryRecvError};
    let topic = if app.prefs.phone_push { app.prefs.phone_topic.trim() } else { "" };
    let s = &mut app.services;
    if s.phone_topic != topic {
        s.phone_topic = topic.to_owned();
        s.phone_rx = None;
        s.phone_at = Instant::now();
        s.phone_warned = false;
        s.phone_cursor = connect::PhoneReplyCursor::new(chrono::Utc::now().timestamp());
        return;
    }
    if topic.is_empty() {
        return;
    }
    let Some(receiver) = &s.phone_rx else {
        if s.phone_at.elapsed() >= Duration::from_secs(5) {
            let topic = s.phone_topic.clone();
            let since = s.phone_cursor.since();
            let (sender, receiver) = channel();
            s.phone_rx = Some(receiver);
            s.phone_at = Instant::now();
            std::thread::spawn(move || {
                if sender.send(connect::phone_replies(&topic, since)).is_err() {
                    // The owner changed channels, disabled replies or closed the app.
                    return;
                }
            });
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
    for reply in s.phone_cursor.accept(poll) {
        match reply {
            PhoneReply::Allow(id) => app.decide(&id, true),
            PhoneReply::Deny(id) => app.decide(&id, false),
            PhoneReply::Retry(ticket) => {
                let shown = app.snap.chats()
                    .find(|t| t.members.iter().any(|member| member.id == ticket.member))
                    .map(|t| t.rt(&ticket.member));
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
            PhoneReply::Say(msg) => {
                if app.build_idea(&msg) {
                    app.toast_info(format!("Från telefonen: {}", jarvis_core::supervisor::one_line(&msg, 80)));
                }
            }
        }
    }
}

pub(crate) fn voice(app: &mut JarvisApp, ctx: &egui::Context) {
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
        if !app.services.voice.is_conversation() {
            if let Err(e) = app.services.voice.start_conversation() {
                app.toast_err(e);
                app.prefs.voice_conversation = false;
                app.save_prefs();
                return;
            }
        }
        let prefs = app.prefs.clone();
        let _interrupted = app
            .services
            .voice
            .tick_conversation_with_sup(&prefs, &app.data_dir, Some(app.sup.clone()));
    } else {
        let key = egui::Key::from_name(&app.prefs.voice_key).unwrap_or(egui::Key::F9);
        let down = ctx.input(|i| i.key_down(key));
        if down && !app.services.voice_key_down && app.services.voice.phase == crate::voice::Phase::Idle {
            let target = match &app.route {
                crate::app::Route::Team(id) => Some(id.clone()),
                _ => None,
            };
            start_listening(app, target);
            app.services.voice_key_capture = matches!(app.services.voice.phase, crate::voice::Phase::Listening(_));
        } else if !down && app.services.voice_key_capture {
            stop_listening(app);
        }
        app.services.voice_key_down = down;
    }
    if let Some(r) = app.services.voice.take_result() {
        let target = app.services.voice_target.take();
        match r {
            Ok(text) => deliver_voice(app, target.as_deref(), &text),
            Err(e) => app.toast_err(e),
        }
    }
}

/// Routes a transcribed voice message either to the targeted team's lead or to Anton home.
pub fn deliver_voice(app: &mut JarvisApp, target_team: Option<&str>, text: &str) {
    if let Some(team_id) = target_team {
        let lead = app
            .snap
            .team(team_id)
            .and_then(|t| t.lead())
            .map(|l| l.name.clone())
            .unwrap_or_else(|| "lead".into());
        let team_name = app
            .snap
            .team(team_id)
            .map(|t| t.team().name.clone())
            .unwrap_or_else(|| "teamet".into());
        if app.send(team_id, &lead, text) {
            app.toast_info(format!(
                "Du sa till {team_name}: {}",
                jarvis_core::supervisor::one_line(text, 80)
            ));
        }
    } else if app.build_idea(text) {
        app.toast_info(format!("Du sa: {}", jarvis_core::supervisor::one_line(text, 90)));
    }
}

pub fn start_listening(app: &mut JarvisApp, target_team: Option<String>) {
    if !app.prefs.voice_input || app.prefs.voice_conversation || app.services.voice.phase != crate::voice::Phase::Idle {
        return;
    }
    app.services.voice_target = target_team;
    if let Err(e) = app.services.voice.start() {
        app.services.voice_target = None;
        app.toast_err(e);
    }
}

pub fn stop_listening(app: &mut JarvisApp) {
    app.services.voice_key_capture = false;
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
        .filter(|m| m.to == USER && m.created_at > after)
        .max_by_key(|m| m.created_at)
        .map(|m| (m.created_at, m.text.clone()));
    if let Some((at, text)) = latest {
        app.services.spoken_after = at;
        let (voice, rate) = (app.prefs.voice_name.clone(), app.prefs.voice_rate);
        app.services.voice.speak(&text, voice.split(" (").next().unwrap_or(""), rate);
    }
}

/// A new build of Anton waits and no agent has worked for two minutes: restart into it.
fn auto_update(app: &mut JarvisApp, ctx: &egui::Context) {
    if !app.prefs.auto_update || !app.release.ready || app.dialog.is_some() {
        app.services.idle_since = None;
        return;
    }
    if app.snap.any_busy() || app.services.voice.phase != crate::voice::Phase::Idle {
        app.services.idle_since = None;
        return;
    }
    let since = *app.services.idle_since.get_or_insert_with(Instant::now);
    if since.elapsed() > Duration::from_secs(120) {
        app.services.idle_since = None;
        app.restart_into_update(ctx);
    }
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
