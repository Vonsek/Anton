//! The main chat, the threads and the builders start beside the window. A checkout of a large
//! project takes minutes, and the owner has to see and stop things in the meantime.
use super::JarvisApp;
use jarvis_core::supervisor::{update::Problem, Supervisor, IN_TRANSITION};
use jarvis_core::{assistant, claude_import, monitor, selfbuild, store::Store, threads};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::Arc;

#[derive(Default)]
pub(super) struct Starts {
    /// Open for as long as something is being started.
    problems: Option<Receiver<Problem>>,
    ended: Arc<AtomicBool>,
}

struct Work {
    sup: Supervisor,
    db: PathBuf,
    told: Sender<Problem>,
    /// False when an update did not come and the old version goes on.
    updated: bool,
    ended: Arc<AtomicBool>,
}

impl JarvisApp {
    /// Once, when the version is confirmed and the supervisor has cleaned up after the last run.
    pub(super) fn begin_work(&mut self) {
        if self.begun || self.held.load(Ordering::Acquire) || self.sup.starts_held() { return; }
        self.begun = true;
        self.patiently(Self::start_work);
    }

    /// Only for a version that is confirmed, and after this build is recorded as the running one.
    pub(super) fn start_work(&mut self) {
        let direct = assistant::ensure(&mut self.store, &self.data_dir);
        let chat = self.act(direct).map(|chat| chat.id);
        // Before anything can make a new thread, whose folder comes before its row.
        let finished = claude_import::finish_removals(&self.store, &self.data_dir);
        self.act(finished);
        self.start_phone_app();
        self.run_starts(chat, true);
    }

    pub(crate) fn still_starting(&self) -> bool {
        self.starts.problems.is_some()
    }

    /// An update begins. What was not started yet starts in the new version.
    pub(super) fn end_starts(&mut self) {
        self.starts.ended.store(true, Ordering::Release);
        self.sup.hold_starts(true);
    }

    /// The update did not come, so everything that it stopped starts here again.
    pub(super) fn take_starts_back(&mut self) {
        self.sup.hold_starts(false);
        self.run_starts(Some(assistant::ID.to_owned()), false);
    }

    fn run_starts(&mut self, chat: Option<String>, updated: bool) {
        self.poll_starts();
        self.starts.ended.store(true, Ordering::Release);
        self.starts.ended = Arc::default();
        let (told, problems) = channel();
        self.starts.problems = Some(problems);
        let work = Work { sup: self.sup.clone(), db: self.store.path().to_owned(), told, updated, ended: self.starts.ended.clone() };
        if self.reader.is_none() {
            // Synchronous imports and headless rendering have no worker loop.
            work.run(chat);
            self.poll_starts();
        } else {
            self.sup.spawn_worker(move || work.run(chat));
        }
    }

    pub(super) fn poll_starts(&mut self) {
        let Some(problems) = self.starts.problems.take() else { return };
        let over = loop {
            match problems.try_recv() {
                Ok(problem) => self.toast_start(problem.team, problem.text),
                Err(TryRecvError::Empty) => break false,
                Err(TryRecvError::Disconnected) => break true,
            }
        };
        if over { self.dirty = true; } else { self.starts.problems = Some(problems); }
    }
}

impl Work {
    fn run(self, chat: Option<String>) {
        let mut store = match Store::open(&self.db) {
            Ok(store) => store,
            Err(error) => return self.tell(None, format!("{error:#}")),
        };
        // Beside the starts, because those who wait for it wait by themselves. An update waits for it too.
        let (sup, busy) = (self.sup.clone(), self.told.clone());
        self.sup.spawn_worker(move || {
            if let Err(error) = sup.repair_changes() { eprintln!("Changes that were cut off: {error:#}"); }
            drop(busy);
        });
        let open: Vec<String> = threads::list(&store).unwrap_or_default().into_iter()
            .map(|t| t.id).filter(|id| !threads::archived(&store, id)).collect();
        if let Some(chat) = chat {
            match self.sup.preflight(&chat) {
                Ok(problems) if problems.is_empty() => self.launch(&chat, ""),
                Ok(_) => {}
                Err(error) => self.tell(None, format!("{error:#}")),
            }
        }
        if self.over() { return; }
        for problem in self.sup.relaunch_after_update(self.updated) {
            self.tell(problem.team, if self.updated {
                format!("Kunde inte starta om teamet efter uppdateringen. {}", problem.text)
            } else {
                format!("Kunde inte starta om teamet. {}", problem.text)
            });
        }
        self.stop_archived(&store, &open);
        if self.over() { return; }
        match threads::resume(&store, |id| self.sup.has_started(id)) {
            Ok(waiting) => for id in waiting {
                // It can have been archived while the ones before it started.
                if threads::archived(&store, &id) { continue; }
                if self.over() { return; }
                self.launch(&id, "");
                self.stop_archived(&store, &open);
            },
            Err(error) => self.tell(None, format!("{error:#}")),
        }
        if self.over() { return; }
        self.builders(&mut store);
        // After the starts, because both hold the same checkouts.
        if let Err(error) = self.sup.recover_checkouts() {
            eprintln!("Checkouts: {error:#}");
        }
        self.stop_archived(&store, &open);
    }

    /// An update has begun, or Anton closes.
    fn over(&self) -> bool {
        self.ended.load(Ordering::Acquire) || self.sup.starts_held()
    }

    fn launch(&self, id: &str, what: &str) {
        match self.sup.launch_automatically(id) {
            // The owner starts or stops it at this moment, and that is what counts.
            Err(error) if error.to_string() == IN_TRANSITION => {}
            Err(error) => self.tell(None, format!("{what}{error:#}")),
            Ok(_) => {}
        }
    }

    /// Those that the owner has archived since the start began.
    fn stop_archived(&self, store: &Store, open: &[String]) {
        for id in open.iter().filter(|id| self.sup.is_launched(id) && threads::archived(store, id)) {
            if let Err(error) = self.sup.stop(id) { self.tell(None, format!("{error:#}")); }
        }
    }

    fn builders(&self, store: &mut Store) {
        if !matches!(monitor::anton_paused(store), Ok(false)) { return; }
        let Some(source) = selfbuild::find_source(store) else { return };
        let Ok(team) = selfbuild::ensure_team(store, &source) else { return };
        self.launch(&team.id, "Utvecklingsteamet kunde inte starta. ");
    }

    fn tell(&self, team: Option<String>, text: String) {
        // Then it failed because it was ended.
        if self.over() { return; }
        if let Err(unheard) = self.told.send(Problem { team, text }) {
            eprintln!("A start failed while the window closed: {}", unheard.0.text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{kittest::Queryable, Harness};
    use jarvis_core::{delegation, providers::CliCommand};
    use std::sync::{Condvar, Mutex};
    use std::time::{Duration, Instant};

    /// Looking for the programs takes as long as the gate is shut, like the checkout of a large project.
    #[derive(Default)]
    struct Gate { shut: Mutex<bool>, opened: Condvar, reached: AtomicBool }

    impl Gate {
        fn pass(&self) {
            let shut = self.shut.lock().unwrap();
            if *shut { self.reached.store(true, Ordering::Release); }
            drop(self.opened.wait_timeout_while(shut, Duration::from_secs(20), |shut| *shut).unwrap());
        }
        fn set(&self, shut: bool) {
            *self.shut.lock().unwrap() = shut;
            self.opened.notify_all();
        }
    }

    fn until(what: &str, mut done: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(30);
        while !done() {
            assert!(Instant::now() < end, "{what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A profile with one thread that has a message waiting.
    fn waiting(dir: &std::path::Path) -> (JarvisApp, Arc<Gate>, String) {
        let gate = Arc::new(Gate::default());
        let sup = Supervisor::new(dir.join("jarvis.db"), dir.into(), "fixture".into(), {
            let gate = gate.clone();
            Arc::new(move |_| { gate.pass(); Some(CliCommand::plain("fake-cli")) })
        });
        let mut app = JarvisApp::headless(&egui::Context::default(), dir.into(), sup).unwrap();
        app.prefs.mobile_on = false;
        assistant::ensure(&mut app.store, dir).unwrap();
        let id = threads::create(&mut app.store, dir, "Resan", None).unwrap().id;
        app.store.send_owner_message(&id, assistant::NAME, "Boka tåget").unwrap();
        app.refresh();
        (app, gate, id)
    }

    /// The start without the main chat, so the first thing at the gate is the thread.
    fn starting(app: &JarvisApp, gate: &Gate) -> std::thread::JoinHandle<()> {
        gate.set(true);
        let work = Work { sup: app.sup.clone(), db: app.store.path().to_owned(), told: channel().0, updated: true, ended: app.starts.ended.clone() };
        let worker = std::thread::spawn(move || work.run(None));
        until("the thread never started", || gate.reached.load(Ordering::Acquire));
        worker
    }

    #[test]
    fn the_window_does_not_wait_for_the_threads_and_they_start_all_the_same() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, gate, id) = waiting(dir.path());
        app.start_snapshot_reader(&egui::Context::default()).unwrap();
        gate.set(true);
        app.start_work();
        assert!(!app.sup.is_launched(&id), "the window waited until everything had started");
        gate.set(false);
        until("the thread never started", || app.sup.is_launched(assistant::ID) && app.sup.is_launched(&id));
        app.reader.take();
        app.sup.stop_all_and_wait(Duration::from_secs(10));
    }

    #[test]
    fn a_merge_that_was_cut_off_is_repaired_before_everything_has_started() {
        let dir = tempfile::tempdir().unwrap();
        let (app, gate, id) = waiting(dir.path());
        // One that cannot be repaired, so the owner is told.
        let change = dir.path().join("worktrees").join(&id).join(".change-1");
        std::fs::create_dir_all(&change).unwrap();
        std::fs::write(change.join("journal.json"), "{}").unwrap();
        rusqlite::Connection::open(app.store.path()).unwrap().execute("UPDATE members SET worktree=1 WHERE team_id=?1", [&id]).unwrap();
        let worker = starting(&app, &gate);
        until("the repair waits for the starts", || threads::changes::note(&app.store, &id).is_some());
        assert!(*gate.shut.lock().unwrap(), "the starts were over already");
        gate.set(false);
        worker.join().unwrap();
        app.sup.stop_all_and_wait(Duration::from_secs(10));
    }

    #[test]
    fn the_work_begins_once_when_nothing_holds_the_starts() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _, id) = waiting(dir.path());
        app.begun = false;
        app.sup.hold_starts(true);
        app.maybe_refresh();
        assert!(!app.begun && !app.sup.is_launched(&id));
        app.sup.hold_starts(false);
        app.maybe_refresh();
        assert!(app.sup.is_launched(assistant::ID) && app.sup.is_launched(&id), "the work never begins");
        app.sup.stop(&id).unwrap();
        app.maybe_refresh();
        assert!(!app.sup.is_launched(&id), "it begins again and again");
        app.sup.stop_all_and_wait(Duration::from_secs(10));
    }

    #[test]
    fn a_thread_that_is_archived_while_it_starts_stays_archived_and_still() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, gate, id) = waiting(dir.path());
        let worker = starting(&app, &gate);
        app.archive_thread(&id);
        gate.set(false);
        worker.join().unwrap();
        assert!(threads::archived(&app.store, &id));
        assert!(!app.sup.is_launched(&id), "an archived thread works on");
    }

    #[test]
    fn a_stop_while_it_starts_wins() {
        let dir = tempfile::tempdir().unwrap();
        let (app, gate, id) = waiting(dir.path());
        let worker = starting(&app, &gate);
        let stop = std::thread::spawn({
            let (sup, id) = (app.sup.clone(), id.clone());
            move || sup.stop(&id)
        });
        until("the stop waited for the start", || delegation::is_owner_stopped(&app.store, &id));
        assert!(*gate.shut.lock().unwrap(), "the start was over already");
        gate.set(false);
        worker.join().unwrap();
        stop.join().unwrap().unwrap();
        assert!(!app.sup.is_launched(&id));
        assert!(!app.store.logs_since(&id, 0, 50).unwrap().iter().any(|l| l.text == "Teamet startades"), "it started although he had stopped it");
    }

    #[test]
    fn a_message_to_a_thread_that_is_being_started_is_taken_and_waits_for_it() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, gate, id) = waiting(dir.path());
        let worker = starting(&app, &gate);
        assistant::send_to(&mut app.store, &app.sup, dir.path(), &id, "Ta hotellet också", &[]).expect("the message was refused");
        assert!(*gate.shut.lock().unwrap(), "the start was over already");
        // If this start comes to nothing, the engine makes another one.
        assert_eq!(delegation::requested_starts(&app.store).unwrap(), [id.clone()]);
        gate.set(false);
        worker.join().unwrap();
        assert!(app.sup.is_launched(&id));
        let me = app.store.member_by_name(&id, assistant::NAME).unwrap().unwrap();
        let waits: Vec<_> = app.store.pending_inbox(&me.id).unwrap().into_iter().map(|m| m.text).collect();
        assert_eq!(waits, ["Boka tåget", "Ta hotellet också"]);
    }

    #[test]
    fn a_message_after_a_stop_does_not_start_the_thread_again() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, gate, id) = waiting(dir.path());
        let worker = starting(&app, &gate);
        let stop = std::thread::spawn({
            let (sup, id) = (app.sup.clone(), id.clone());
            move || sup.stop(&id)
        });
        until("the stop waited for the start", || delegation::is_owner_stopped(&app.store, &id));
        assert!(assistant::send_to(&mut app.store, &app.sup, dir.path(), &id, "Ta hotellet också", &[]).is_err());
        assert!(delegation::requested_starts(&app.store).unwrap().is_empty());
        gate.set(false);
        worker.join().unwrap();
        stop.join().unwrap().unwrap();
        assert!(!app.sup.is_launched(&id));
    }

    #[test]
    fn a_stop_does_not_wait_for_a_start_while_anton_closes() {
        let dir = tempfile::tempdir().unwrap();
        let (app, gate, id) = waiting(dir.path());
        let worker = starting(&app, &gate);
        app.sup.shutdown(Duration::ZERO);
        app.sup.stop(&id).unwrap();
        assert!(*gate.shut.lock().unwrap(), "the window stood still until the start was over");
        assert!(delegation::is_owner_stopped(&app.store, &id), "the thread starts again with Anton");
        gate.set(false);
        worker.join().unwrap();
        assert!(!app.sup.is_launched(&id));
    }

    #[test]
    fn an_update_ends_the_starts_and_they_begin_again_if_it_does_not_come() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, gate, first) = waiting(dir.path());
        let second = threads::create(&mut app.store, dir.path(), "Huset", None).unwrap().id;
        app.store.send_owner_message(&second, assistant::NAME, "Ring målaren").unwrap();
        let worker = starting(&app, &gate);
        app.end_starts();
        app.sup.stop_all_for_update(None).unwrap();
        // The profile is copied from here on.
        gate.set(false);
        worker.join().unwrap();
        assert!(app.sup.launched_teams().is_empty(), "it started in a profile that had been copied");
        for id in [&first, &second] {
            assert!(!app.store.logs_since(id, 0, 50).unwrap().iter().any(|l| l.text == "Teamet startades"));
        }
        app.take_starts_back();
        assert!(app.sup.is_launched(&first) && app.sup.is_launched(&second), "the old version does not go on");
        app.sup.stop_all_and_wait(Duration::from_secs(10));
    }

    #[test]
    fn an_update_waits_for_a_busy_database_without_stopping_anyone() {
        use crate::app::Swap;
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _, id) = waiting(dir.path());
        let ctx = egui::Context::default();
        app.sup.launch(&id, Default::default()).unwrap();
        app.toasts.clear();
        let writer = rusqlite::Connection::open(dir.path().join("jarvis.db")).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        let start = Instant::now();
        app.swap = Some(Swap { id: 1, expected: None, undo: false, install: dir.path().into(), since: start, told: false });
        app.poll_swap(&ctx);
        assert!(start.elapsed() < Duration::from_secs(8), "the window stood still for {:?}", start.elapsed());
        assert!(app.sup.is_launched(&id) && !app.sup.starts_held(), "the work was stopped for an update that waits");
        assert!(app.work_under_way(), "the wait for a quiet moment begins again");
        assert!(app.services.update_tried.is_none() && app.toasts.iter().all(|t| t.kind != crate::app::ToastKind::Error));

        writer.execute_batch("ROLLBACK").unwrap();
        until("the owner has to click again", || { app.poll_swap(&ctx); app.services.update_tried.is_some() });
        // There is no such update here, so the old version goes on.
        assert!(app.swap.is_none() && !app.sup.starts_held() && app.sup.is_launched(&id));
        app.sup.stop_all_and_wait(Duration::from_secs(10));
    }

    fn night_window(dir: &std::path::Path) -> Harness<'static, JarvisApp> {
        let sup = Supervisor::new(dir.join("jarvis.db"), dir.into(), "fixture".into(), Arc::new(|_| None));
        let mut app = JarvisApp::headless(&egui::Context::default(), dir.into(), sup).unwrap();
        app.prefs.global_anton = false;
        app.prefs.pc_watch = false;
        app.prefs.mobile_on = false;
        app.prefs.self_install = false;
        app.go(crate::app::Route::Night);
        let morning = jarvis_core::night::morning_after(jarvis_core::model::now_ms()).unwrap();
        app.night.clock = Some(jarvis_core::night::evening_before(morning).unwrap());
        Harness::builder().with_size(egui::vec2(1500.0, 1200.0)).with_context_setup(crate::theme::install)
            .build_ui_state(|ui, app: &mut JarvisApp| crate::night::page(app, ui), app)
    }

    const JOB: &str = "Kontrollera exporten före morgonen";

    fn write_night_job(h: &mut Harness<'static, JarvisApp>) {
        h.run_steps(4);
        h.query_by_role(egui::Role::MultilineTextInput).unwrap().focus();
        h.run_steps(2);
        h.input_mut().events.push(egui::Event::Text(JOB.into()));
        h.run_steps(4);
        assert!(h.state().night.has_unsent_job());
        h.state_mut().go(crate::app::Route::Home);
    }

    #[test]
    fn pending_swap_checks_the_night_draft_again_while_minimized() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = night_window(dir.path());
        let ctx = h.ctx.clone();
        let writer = rusqlite::Connection::open(dir.path().join("jarvis.db")).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        // A missing update exercises the checkpoint and retry without an installable release.
        h.state_mut().swap = Some(crate::app::Swap {
            id: 1, expected: None, undo: false, install: dir.path().into(), since: Instant::now(), told: false,
        });
        h.state_mut().poll_swap(&ctx);
        assert!(h.state().swap.is_some() && h.state().services.update_tried.is_none());
        write_night_job(&mut h);
        writer.execute_batch("ROLLBACK").unwrap();

        let app = h.state_mut();
        let mut input = egui::RawInput::default();
        input.viewports.get_mut(&input.viewport_id).unwrap().minimized = Some(true);
        ctx.run_ui(input, |_| eframe::App::logic(app, &ctx, &mut eframe::Frame::_new_kittest())).textures_delta.clear();
        assert!(app.services.update_tried.is_none(), "the pending restart bypassed the new night draft");
        assert!(!app.sup.starts_held());
        assert!(app.night.has_unsent_job());
        assert!(jarvis_core::night::queue(&app.store).unwrap().is_empty());
        app.sup.stop_all_and_wait(Duration::from_secs(5));
    }

    #[test]
    fn pending_swap_manual_update_and_undo_respect_the_night_draft_after_navigation() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = night_window(dir.path());
        let ctx = h.ctx.clone();
        write_night_job(&mut h);
        let app = h.state_mut();
        app.toasts.clear();
        app.restart_into_update(&ctx);
        app.undo_update(&ctx, 1);
        assert_eq!(app.toasts.len(), 2, "both actions should tell the owner about the unsent job");
        assert!(app.toasts.iter().all(|t| t.kind == crate::app::ToastKind::Info));
        assert!(app.swap.is_none() && app.services.update_tried.is_none());
        assert!(jarvis_core::night::queue(&app.store).unwrap().is_empty());

        app.go(crate::app::Route::Night);
        h.run_steps(4);
        h.get_by_label("Lägg i kön").click();
        h.run_steps(4);
        let app = h.state_mut();
        let jobs = jarvis_core::night::queue(&app.store).unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].text, JOB);
        assert!(!app.update_must_wait(), "a queued job should release manual updates");
    }

    #[test]
    fn a_restart_that_has_waited_too_long_does_not_come_as_a_surprise() {
        use crate::app::{clicks::GIVE_UP, Swap};
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _, id) = waiting(dir.path());
        let ctx = egui::Context::default();
        app.sup.launch(&id, Default::default()).unwrap();
        app.resumes.pending.insert("a long start".into(), Box::new(|_| false));
        let swap = |since| Some(Swap { id: 1, expected: None, undo: false, install: dir.path().into(), since, told: false });
        app.swap = swap(Instant::now());
        app.poll_swap(&ctx);
        assert!(app.swap.is_some(), "it did not wait for what is saved");
        app.toasts.clear();
        app.swap = swap(Instant::now().checked_sub(GIVE_UP).unwrap());
        app.poll_swap(&ctx);
        assert_eq!(app.toasts.len(), 1, "the owner is not told");
        app.resumes.pending.clear();
        app.poll_swap(&ctx);
        assert!(app.swap.is_none() && app.services.update_tried.is_none() && app.sup.is_launched(&id));
        app.sup.stop_all_and_wait(Duration::from_secs(10));
    }

    #[test]
    fn an_update_by_itself_waits_until_everything_has_started() {
        use crate::services::auto_update;
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _, id) = waiting(dir.path());
        let ctx = egui::Context::default();
        app.prefs.self_install = true;
        app.release.ready = true;
        let mut team = crate::state::TeamView { quick_answering: true, ..Default::default() };
        team.team = Some(app.store.team(&id).unwrap());
        app.snap.teams = vec![team];
        assert!(app.snap.any_busy());
        let (told, problems) = channel();
        app.starts.problems = Some(problems);
        auto_update(&mut app, &ctx);
        assert!(!app.sup.is_draining(), "the update began while the threads were being started");
        drop(told);
        app.poll_starts();
        auto_update(&mut app, &ctx);
        assert!(app.sup.is_draining(), "the update never comes");
    }

    #[test]
    fn a_start_that_fails_beside_the_window_is_told() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _, _) = waiting(dir.path());
        let (told, problems) = channel();
        app.starts.problems = Some(problems);
        told.send(Problem { team: Some("team".into()), text: "Det gick inte".into() }).unwrap();
        app.poll_starts();
        assert!(app.toasts.last().is_some_and(|t| t.text == "Det gick inte" && t.undo.is_some()));
        assert!(app.starts.problems.is_some(), "it stopped listening too early");
        drop(told);
        app.poll_starts();
        assert!(app.starts.problems.is_none());
    }
}
