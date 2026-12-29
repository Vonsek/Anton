//! Starts, stops and removals are ordered per team. Process shutdown, Git and SQLite writes
//! can take seconds, so the desktop receives the result on a later frame.
use super::{explain, Dialog, JarvisApp, Route, UndoAction};
use jarvis_core::supervisor::{LaunchOptions, Supervisor};
use jarvis_core::{claude_import, store::Store, threads};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant};

/// How long all that a closing window saves may wait for the database, together.
pub(super) const CLOSING: Duration = Duration::from_secs(4);

/// What is done when that time is over.
pub(super) const MOMENT: Duration = Duration::from_millis(750);

#[derive(Clone, Debug)]
pub(super) enum Request {
    Start(LaunchOptions),
    /// The flag says whether the team was running.
    Restart(LaunchOptions, bool),
    /// True for an agent that the owner stopped by itself. New orders to the lead do not start that one.
    Turns(HashMap<String, bool>),
    Team,
    /// Stop a thread and then hide it. A thread that did not stop stays in the list.
    Archive(PathBuf),
    /// Stop the team and then delete it from this database. A team that did not stop is kept.
    Delete(PathBuf),
    /// The same for a conversation that was brought in from Claude. The last path is the data folder.
    RemoveImported(PathBuf, PathBuf),
}

impl Request {
    /// Returns what the owner should know although it worked.
    fn run(&self, sup: &Supervisor, team: &str) -> anyhow::Result<Vec<String>> {
        match self {
            Self::Start(opts) => return Ok(sup.launch(team, opts.clone())?.warnings),
            Self::Restart(opts, _) => return Ok(sup.relaunch(team, opts.clone())?.warnings),
            Self::Team => sup.stop(team)?,
            Self::Archive(db) => {
                sup.stop(team)?;
                let store = Store::open(db)?;
                store.write(|| threads::set_archived(&store, team, true))?;
            }
            Self::Delete(db) => {
                sup.stop(team)?;
                Store::open(db)?.delete_team(team)?;
            }
            // A turn that is still running would write to a conversation that is gone.
            Self::RemoveImported(db, data_dir) => {
                sup.stop(team)?;
                claude_import::remove(&Store::open(db)?, data_dir, team)?;
            }
            Self::Turns(ids) => {
                let failures: Vec<_> = ids.iter()
                    .filter_map(|(id, alone)| if *alone { sup.owner_stop(id) } else { sup.interrupt(id) }.err())
                    .map(|error| format!("{error:#}"))
                    .collect();
                anyhow::ensure!(failures.is_empty(), "{}", failures.join("\n"));
            }
        }
        Ok(Vec::new())
    }

    fn success(&self, team: &str) -> &'static str {
        match self {
            Self::Start(_) | Self::Restart(_, false) => "Teamet är igång",
            Self::Restart(_, true) => "Teamet startades om",
            Self::Team => "Teamet är stoppat",
            Self::Archive(_) => "Tråden är arkiverad",
            Self::Delete(_) => "Teamet är borttaget",
            Self::RemoveImported(..) => "Samtalet är borttaget",
            Self::Turns(_) if jarvis_core::assistant::is_direct(team) => "Anton har stannat.",
            Self::Turns(_) => "Arbetet har stoppats.",
        }
    }

    fn failure(&self, why: &str) -> String {
        use crate::language::tr;
        match self {
            Self::Start(_) => format!("Kunde inte starta: {why}"),
            Self::Delete(_) => format!("{} {why}", tr("Teamet finns kvar, eftersom det inte kunde stoppas och tas bort.")),
            Self::Team | Self::Turns(_) => format!("{} {why}", tr("Kunde inte stoppa arbetet.")),
            Self::Restart(..) | Self::Archive(_) | Self::RemoveImported(..) => why.to_owned(),
        }
    }

    fn starts(&self) -> bool {
        matches!(self, Self::Start(_) | Self::Restart(..))
    }

    /// How much ends. What ends more makes the smaller request unnecessary.
    fn strength(&self) -> u8 {
        match self {
            Self::Start(_) | Self::Restart(..) => 0,
            Self::Turns(_) => 1,
            Self::Team => 2,
            Self::Archive(_) => 3,
            Self::Delete(_) | Self::RemoveImported(..) => 4,
        }
    }

    fn covers(&self, other: &Request) -> bool {
        self.strength() > other.strength() || (self.strength() == other.strength() && !matches!(other, Self::Turns(_)))
    }
}

struct Pending {
    active: Request,
    next: Option<Request>,
    result: Receiver<anyhow::Result<Vec<String>>>,
}

impl Pending {
    // A second click cannot interrupt a future turn. A full stop takes priority
    // over any individual turns that have not yet been interrupted.
    fn extend(&mut self, request: Request) {
        if self.active.covers(&request) || self.next.as_ref().is_some_and(|next| next.covers(&request)) { return; }
        let Request::Turns(mut more) = request else {
            self.next = Some(request);
            return;
        };
        if let Request::Turns(active) = &self.active { more.retain(|id, alone| !active.get(id).is_some_and(|was| *was >= *alone)); }
        if more.is_empty() { return; }
        match &mut self.next {
            Some(Request::Turns(ids)) => for (id, alone) in more { *ids.entry(id).or_default() |= alone; },
            next => *next = Some(Request::Turns(more)),
        }
    }
}

/// Runs the last work of a window that closes. Another program can hold the database for as long as
/// it likes, and nothing here is worth a window that does not go away.
pub(super) fn finish_by(until: Instant, work: impl FnOnce() + Send + 'static) {
    let (done, wait) = channel::<()>();
    std::thread::spawn(move || {
        work();
        drop(done);
    });
    let left = until.saturating_duration_since(Instant::now());
    if wait.recv_timeout(left) == Err(RecvTimeoutError::Timeout) { eprintln!("Closing before everything was done."); }
}

#[derive(Default)]
pub(super) struct Stops {
    pending: HashMap<String, Pending>,
}

impl JarvisApp {
    /// True when the team runs. None when that is not known yet: `poll_stops` tells the owner later.
    pub fn launch(&mut self, team_id: &str, opts: LaunchOptions) -> Option<bool> {
        if self.check_stopping(team_id) { return Some(false); }
        self.request(team_id, Request::Start(opts))
    }

    pub fn relaunch(&mut self, team_id: &str, opts: LaunchOptions, was_launched: bool) -> Option<bool> {
        if self.check_stopping(team_id) { return Some(false); }
        self.request(team_id, Request::Restart(opts, was_launched))
    }

    pub fn stop(&mut self, team_id: &str) {
        self.request(team_id, Request::Team);
    }

    /// Hides a thread and keeps its history. Work in progress stops first.
    pub fn archive_thread(&mut self, id: &str) {
        if self.sup.is_launched(id) || self.stops.pending.contains_key(id) { return self.stop_and_archive(id); }
        self.cancel_deliveries(Some(id));
        let thread = id.to_owned();
        let seen = move |s: &Store| anyhow::Ok(s.messages(&thread, 1)?.pop().map(|m| m.id));
        // Anton can start it while the click waits. That work would go on in a thread that nobody sees.
        let (sup, thread) = (self.sup.clone(), id.to_owned());
        let write = move |s: &Store| if sup.is_launched(&thread) { Ok(()) } else { threads::set_archived(s, &thread, true) };
        let thread = id.to_owned();
        self.save_click_on(id, seen, write, move |app| {
            if threads::archived(&app.store, &thread) { app.archived(&thread) } else { app.stop_and_archive(&thread) }
        });
    }

    fn stop_and_archive(&mut self, id: &str) {
        if self.request(id, Request::Archive(self.store.path().to_owned())).is_none() { self.leave(id); }
    }

    fn archived(&mut self, id: &str) {
        self.leave(id);
        self.toast_undo("Tråden är arkiverad", UndoAction::ArchiveThread(id.to_owned()));
    }

    /// Stops the team first, in the background. The team is kept if that fails.
    pub fn delete_team(&mut self, team_id: &str) {
        self.leave(team_id);
        self.request(team_id, Request::Delete(self.store.path().to_owned()));
    }

    pub(super) fn remove_imported(&mut self, thread: &str) {
        if self.request(thread, Request::RemoveImported(self.store.path().to_owned(), self.data_dir.clone())).is_none() { self.leave(thread); }
    }

    fn leave(&mut self, team: &str) {
        if self.route == Route::Team(team.to_owned()) { self.go(Route::Home); }
    }

    pub fn interrupt_member(&mut self, team_id: &str, member_id: &str) {
        self.request(team_id, Request::Turns(HashMap::from([(member_id.to_owned(), true)])));
    }

    pub fn stop_work(&mut self, team_id: &str) {
        let Some(team) = self.snap.team(team_id) else { return };
        let busy: HashMap<_, _> = team.members.iter().filter(|m| team.rt(&m.id).status.is_busy())
            .map(|m| (m.id.clone(), false)).collect();
        if !busy.is_empty() {
            self.request(team_id, Request::Turns(busy));
        }
    }

    pub fn check_stopping(&mut self, team: &str) -> bool {
        let Some(pending) = self.stops.pending.get(team) else { return false };
        self.toast_info(if pending.active.starts() { "Startar" } else { "Stopp pågår. Vänta ett ögonblick." });
        true
    }

    pub(crate) fn starting(&self, team: &str) -> bool {
        self.stops.pending.get(team).is_some_and(|pending| pending.active.starts())
    }

    /// A message that is on its way to this team, or to any, stays in the writing field instead.
    pub(super) fn cancel_deliveries(&self, team: Option<&str>) {
        self.outbox.cancel(team);
        crate::services::cancel_spoken(self, team);
    }

    /// Whether it worked, or None when a worker does it.
    fn request(&mut self, team: &str, request: Request) -> Option<bool> {
        if !request.starts() { self.cancel_deliveries(Some(team)); }
        if let Some(pending) = self.stops.pending.get_mut(team) {
            pending.extend(request);
            return None;
        }
        // Synchronous imports and headless rendering have no background reader.
        if self.reader.is_none() {
            let result = request.run(&self.sup, team);
            return Some(self.settle(team, &request, true, result));
        }
        let (tx, result) = channel();
        let supervisor = self.sup.clone();
        let id = team.to_owned();
        let work = request.clone();
        self.sup.spawn_worker(move || {
            // The receiver only disappears if the window closes.
            if let Err(std::sync::mpsc::SendError(Err(error))) = tx.send(work.run(&supervisor, &id)) {
                eprintln!("Request failed during shutdown: {error:#}");
            }
        });
        self.stops.pending.insert(team.to_owned(), Pending { active: request, next: None, result });
        None
    }

    /// Tells the owner how it went. `last` is false when another request for the team follows.
    fn settle(&mut self, team: &str, request: &Request, last: bool, result: anyhow::Result<Vec<String>>) -> bool {
        self.dirty = true;
        self.account_page = None;
        let notes = match result {
            Ok(notes) => notes,
            Err(error) => {
                self.toast_err(request.failure(&explain(&error)));
                return false;
            }
        };
        if let Request::RemoveImported(..) = request {
            self.migrate.claude.forget(team);
            self.leave(team);
        }
        match request {
            _ if !last => {}
            Request::Archive(_) => self.archived(team),
            _ => self.toast(request.success(team)),
        }
        for note in notes { self.toast_info(note); }
        true
    }

    pub(super) fn poll_stops(&mut self) {
        if self.stops.pending.is_empty() { return; }
        let mut finished = Vec::new();
        self.stops.pending.retain(|team, pending| {
            let result = match pending.result.try_recv() {
                Err(TryRecvError::Empty) => return true,
                Err(TryRecvError::Disconnected) if pending.active.starts() => Err(anyhow::anyhow!("Försöket avbröts oväntat.")),
                Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("Stoppet avbröts oväntat.")),
                Ok(result) => result,
            };
            finished.push((team.clone(), pending.active.clone(), pending.next.take(), result));
            false
        });
        for (team, request, next, result) in finished {
            let done = self.settle(&team, &request, next.is_none(), result);
            self.answer_dialog(&team, &request, done);
            if let Some(more) = next { self.request(&team, more); }
        }
    }

    /// The dialog that asked for a start waits for the answer, because it holds the owner's text.
    fn answer_dialog(&mut self, team: &str, request: &Request, done: bool) {
        let open = match (&self.dialog, request) {
            (Some(Dialog::Launch { team_id, .. }), Request::Start(_)) => team_id == team,
            (Some(Dialog::Relaunch(st)), Request::Restart(..)) => st.team_id == team,
            _ => false,
        };
        if open && done {
            self.dialog = None;
            if let Request::Start(_) = request { self.go(Route::Team(team.to_owned())); }
        } else if let (Request::Start(opts), false) = (request, done) {
            if !open {
                self.keep_brief(team, opts);
                if opts.brief.is_some() { self.toast_info("Din text ligger kvar i skrivfältet."); }
                return;
            }
            let found = self.sup.preflight(team).unwrap_or_default();
            if let Some(Dialog::Launch { brief, problems, .. }) = &mut self.dialog {
                *problems = found;
                // The owner closed the dialog and opened it again, which gave him an empty field.
                if brief.is_empty() { *brief = opts.brief.clone().unwrap_or_default(); }
            }
        }
    }

    /// The owner has closed the dialog, so the brief goes to the writing field of the team.
    fn keep_brief(&mut self, team: &str, opts: &LaunchOptions) {
        if let Some(brief) = &opts.brief { self.return_to_field(team, brief, "\n\n"); }
    }

    /// The window is closing. A brief that may not have reached its team is saved as a draft.
    pub(super) fn keep_unsent_briefs(&mut self) {
        let unsure: Vec<_> = self.stops.pending.iter().filter_map(|(team, pending)| match &pending.active {
            Request::Start(opts) if !matches!(pending.result.try_recv(), Ok(Ok(_))) => Some((team.clone(), opts.clone())),
            _ => None,
        }).collect();
        for (team, opts) in unsure { self.keep_brief(&team, &opts); }
    }

    /// Something the owner asked for is done by a worker right now.
    pub(super) fn owner_waits(&self) -> bool {
        !self.stops.pending.is_empty() || !self.resumes.pending.is_empty()
    }

    /// An update that begins now would miss it: a team that the owner starts now is not among those
    /// that start again, and a click that waits is not in the copy of the data to go back to. A
    /// message or an answer on its way would be refused. What he says is among `resumes`.
    pub(crate) fn work_under_way(&self) -> bool {
        self.swap.is_some() || self.something_is_saved()
    }

    pub(super) fn something_is_saved(&self) -> bool {
        self.owner_waits() || !self.clicks.waiting.is_empty() || !self.outbox.pending.is_empty() || !self.approvals.pending.is_empty()
            || self.services.changes.works()
    }

    pub(super) fn update_must_wait(&mut self) -> bool {
        if self.night.has_unsent_job() {
            self.toast_info(super::UNSENT_NIGHT_JOB);
            return true;
        }
        let wait = self.work_under_way();
        if wait { self.toast_info(super::STILL_SAVING); }
        wait
    }

    // Global shutdown already interrupts every turn. A full stop queued behind
    // an interrupt still needs to block automatic restart, even without another frame.
    // A worker that did not get done ends with the process, and the owner has already
    // seen the thread go away. Everything that can be done again is done here.
    pub(super) fn finish_queued_team_stops(&mut self, until: Instant) {
        let waiting: Vec<_> = self.stops.pending.drain().filter_map(|(team, pending)| {
            let answer = pending.result.try_recv();
            let request = match pending.next {
                Some(next) if !matches!(next, Request::Turns(_)) => next,
                _ if pending.active.strength() >= Request::Team.strength() && !matches!(answer, Ok(Ok(_))) => pending.active,
                _ => return None,
            };
            // The worker can have removed it without getting to say so.
            self.store.team(&team).is_ok().then_some((team, request))
        }).collect();
        if waiting.is_empty() { return; }
        let sup = self.sup.clone();
        finish_by(until, move || for (team, request) in waiting {
            if let Err(error) = request.run(&sup, &team) {
                eprintln!("Queued team stop failed during shutdown: {error:#}");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::TeamTab;
    use egui_kittest::kittest::Queryable;
    use jarvis_core::delegation;
    use jarvis_core::model::{new_id, now_ms, Member, PermissionMode, RunStatus, Team};
    use jarvis_core::providers::CliCommand;
    use std::sync::Arc;

    fn open(dir: &std::path::Path, installed: bool) -> JarvisApp {
        let sup = Supervisor::new(dir.join("jarvis.db"), dir.into(), "fixture".into(),
            Arc::new(move |_| installed.then(|| CliCommand::plain("fake-cli"))));
        JarvisApp::headless(&egui::Context::default(), dir.into(), sup).unwrap()
    }

    fn team(app: &mut JarvisApp, dir: &std::path::Path) -> String {
        let team = Team {
            id: new_id(), name: "Fixture".into(), description: String::new(), created_at: now_ms(),
            project_path: dir.display().to_string(), permission_mode: PermissionMode::Ask, isolate_plugins: true,
        };
        let mut lead = Member::new(&team.id, "lead", true);
        lead.model = "fixture".into();
        app.store.create_team(&team, &[lead]).unwrap();
        app.refresh();
        team.id
    }

    fn until(mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while !done() {
            assert!(Instant::now() < deadline, "it never ended");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn wait_for_answer(app: &mut JarvisApp, team: &str) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while app.stops.pending.contains_key(team) {
            assert!(Instant::now() < deadline, "the request never finished");
            app.poll_stops();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn archiving_a_running_thread_does_not_hold_the_window() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = open(dir.path(), true);
        let id = threads::create(&mut app.store, dir.path(), "Thread", None).unwrap().id;
        app.sup.launch(&id, LaunchOptions::default()).unwrap();
        app.refresh();
        app.go(Route::Team(id.clone()));
        app.start_snapshot_reader(&egui::Context::default()).unwrap();
        app.toasts.clear();
        let writer = rusqlite::Connection::open(dir.path().join("jarvis.db")).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        let start = Instant::now();
        app.archive_thread(&id);
        assert!(start.elapsed() < Duration::from_secs(5), "the window waited {:?}", start.elapsed());
        assert!(app.route == Route::Home);
        assert!(app.toasts.is_empty() && !threads::archived(&app.store, &id), "nothing is done yet");
        writer.execute_batch("ROLLBACK").unwrap();
        wait_for_answer(&mut app, &id);
        assert!(threads::archived(&app.store, &id) && !app.sup.is_launched(&id));
        assert!(matches!(&app.toasts.last().unwrap().undo, Some(UndoAction::ArchiveThread(thread)) if *thread == id));
    }

    #[test]
    fn a_thread_that_anton_started_while_the_archive_waited_is_stopped_and_archived() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = open(dir.path(), true);
        let id = threads::create(&mut app.store, dir.path(), "Thread", None).unwrap().id;
        app.refresh();
        app.store.wait_at_most(Some(jarvis_core::store::CLICK_WAIT));
        let writer = rusqlite::Connection::open(dir.path().join("jarvis.db")).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        app.archive_thread(&id);
        assert!(app.work_under_way(), "the click does not wait");
        writer.execute_batch("ROLLBACK").unwrap();
        app.sup.launch(&id, LaunchOptions::default()).unwrap();
        app.toasts.clear();
        app.poll_clicks();
        assert!(threads::archived(&app.store, &id) && !app.sup.is_launched(&id));
        assert_eq!(app.toasts.len(), 1);
        assert!(matches!(&app.toasts[0].undo, Some(UndoAction::ArchiveThread(thread)) if *thread == id));
    }

    #[test]
    fn an_update_waits_for_messages_and_answers_that_are_on_their_way() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = open(dir.path(), false);
        let (id, ctx) = (team(&mut app, dir.path()), egui::Context::default());
        app.start_snapshot_reader(&ctx).unwrap();
        let writer = rusqlite::Connection::open(dir.path().join("jarvis.db")).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert!(!app.update_must_wait());
        let sent_to = |app: &JarvisApp, id: &str| -> Vec<String> {
            app.store.messages(id, 10).unwrap().into_iter().filter(|m| m.from == jarvis_core::model::USER).map(|m| m.text).collect()
        };
        let sent = crate::conv::Sent { text: "Order more paint".into(), files: Vec::new(), crop: None };
        app.submit_composer(&ctx, "message", "Order more paint", sent, Some((&id, "lead")));
        assert!(app.update_must_wait(), "the message would have been refused");
        writer.execute_batch("ROLLBACK").unwrap();
        until(|| { app.poll_outbox(); !app.sending("message") });
        assert!(!app.update_must_wait());
        assert_eq!(sent_to(&app, &id), ["Order more paint"]);
        app.decide("question", true);
        assert!(app.update_must_wait(), "the answer to an agent would have been refused");
        until(|| { app.poll_approvals(); !app.deciding("question") });
        assert!(!app.update_must_wait());
        crate::services::deliver_voice(&mut app, Some(&id), "And two brushes");
        crate::services::deliver_voice(&mut app, Some(&id), "And a bucket");
        assert!(app.update_must_wait(), "what he said would have been refused");
        until(|| { app.poll_resumes(); !app.update_must_wait() });
        assert_eq!(sent_to(&app, &id), ["Order more paint", "And two brushes", "And a bucket"]);
    }

    #[test]
    fn closing_finishes_what_was_being_archived_or_removed() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = open(dir.path(), true);
        let thread = threads::create(&mut app.store, dir.path(), "Thread", None).unwrap().id;
        let project = team(&mut app, dir.path());
        let db = app.store.path().to_owned();
        // The answers never come, as when the process ends before the workers are done.
        let (_worker, result) = channel();
        app.stops.pending.insert(thread.clone(), Pending { active: Request::Archive(db.clone()), next: None, result });
        let (_other, result) = channel();
        app.stops.pending.insert(project.clone(), Pending { active: Request::Delete(db), next: None, result });
        eframe::App::on_exit(&mut app, None);
        assert!(threads::archived(&app.store, &thread) && app.store.team(&thread).is_ok());
        assert!(app.store.team(&project).is_err());
    }

    /// The database is free as soon as no agent runs, as when an agent holds it.
    #[test]
    fn closing_ends_the_agents_before_it_waits_for_anything() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = open(dir.path(), true);
        let id = team(&mut app, dir.path());
        app.sup.launch(&id, LaunchOptions::default()).unwrap();
        app.store.wait_at_most(Some(jarvis_core::store::CLICK_WAIT));
        let writer = rusqlite::Connection::open(dir.path().join("jarvis.db")).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        app.save_click(|s| s.set_meta("click", "saved"), |_| {});
        assert!(app.work_under_way(), "the click does not wait");
        let sup = app.sup.clone();
        let agents = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(60);
            while !sup.launched_teams().is_empty() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            writer.execute_batch("ROLLBACK").unwrap();
        });
        eframe::App::on_exit(&mut app, None);
        agents.join().unwrap();
        assert_eq!(app.store.get_meta("click").as_deref(), Some("saved"), "the agents ended after the wait");
    }

    #[test]
    fn a_start_that_fails_keeps_the_brief() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = open(dir.path(), false);
        let id = team(&mut app, dir.path());
        app.start_snapshot_reader(&egui::Context::default()).unwrap();
        let opts = LaunchOptions { brief: Some("A long brief".into()), ..Default::default() };
        app.dialog = Some(Dialog::Launch { team_id: id.clone(), brief: "A long brief".into(), problems: vec![] });
        assert_eq!(app.launch(&id, opts.clone()), None);
        assert!(app.starting(&id));
        wait_for_answer(&mut app, &id);
        assert!(matches!(&app.dialog, Some(Dialog::Launch { brief, problems, .. }) if brief == "A long brief" && !problems.is_empty()));

        // The owner closed the dialog and opened it again before the answer came.
        app.dialog = None;
        app.launch(&id, opts.clone());
        app.open_launch(&id);
        assert!(app.starting(&id));
        wait_for_answer(&mut app, &id);
        assert!(matches!(&app.dialog, Some(Dialog::Launch { brief, .. }) if brief == "A long brief"));
        assert!(app.ui_for(&id).draft.is_empty(), "the brief is kept in one place");

        // The owner closed the dialog before the answer came.
        app.dialog = None;
        app.launch(&id, opts.clone());
        wait_for_answer(&mut app, &id);
        assert_eq!(app.ui_for(&id).draft, "A long brief");
        assert_eq!(app.toasts.last().unwrap().text, crate::language::tr_text("Din text ligger kvar i skrivfältet."));

        // The window closes before the answer comes.
        app.ui_for(&id).draft = "Mine".into();
        app.launch(&id, opts);
        app.keep_unsent_briefs();
        assert_eq!(app.ui_for(&id).draft, "Mine\n\nA long brief");
    }

    #[test]
    fn a_start_that_works_closes_its_dialog_and_shows_the_team() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = open(dir.path(), true);
        let id = team(&mut app, dir.path());
        app.start_snapshot_reader(&egui::Context::default()).unwrap();
        app.dialog = Some(Dialog::Launch { team_id: id.clone(), brief: String::new(), problems: vec![] });
        app.launch(&id, LaunchOptions::default());
        wait_for_answer(&mut app, &id);
        assert!(app.dialog.is_none() && app.route == Route::Team(id.clone()));
        assert!(app.sup.is_launched(&id));

        crate::dialogs::open_relaunch(&mut app, &id);
        assert_eq!(app.relaunch(&id, LaunchOptions::default(), true), None);
        wait_for_answer(&mut app, &id);
        assert!(app.dialog.is_none() && app.sup.is_launched(&id));
    }

    #[test]
    fn the_strongest_waiting_request_wins() {
        let turns = |ids: &[&str]| Request::Turns(ids.iter().map(|id| (id.to_string(), false)).collect());
        let pending = |active| Pending { active, next: None, result: channel().1 };
        let mut start = pending(Request::Start(LaunchOptions::default()));
        for (request, expected) in [
            (turns(&["a"]), 1), (turns(&["b"]), 1), (Request::Team, 2), (turns(&["a"]), 2),
            (Request::Archive(PathBuf::new()), 3), (Request::Team, 3), (Request::Delete(PathBuf::new()), 4), (Request::Archive(PathBuf::new()), 4),
        ] {
            start.extend(request);
            assert_eq!(start.next.as_ref().unwrap().strength(), expected);
        }
        let mut interrupt = pending(turns(&["a"]));
        interrupt.extend(turns(&["a"]));
        assert!(interrupt.next.is_none(), "the same turn is interrupted twice");
        interrupt.extend(turns(&["a", "b"]));
        interrupt.extend(turns(&["c"]));
        assert!(matches!(&interrupt.next, Some(Request::Turns(ids)) if ids.len() == 2 && !ids.contains_key("a")));
        interrupt.extend(Request::Turns(HashMap::from([("a".into(), true), ("b".into(), true)])));
        interrupt.extend(turns(&["b"]));
        assert!(matches!(&interrupt.next, Some(Request::Turns(ids)) if ids["a"] && ids["b"] && !ids["c"]), "a stop of one agent was lost");
        let mut stop = pending(Request::Team);
        stop.extend(Request::Team);
        stop.extend(turns(&["a"]));
        assert!(stop.next.is_none());
    }

    #[test]
    fn a_team_that_cannot_be_stopped_is_not_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jarvis.db");
        let sup = Supervisor::new(db.clone(), dir.path().into(), "fixture".into(), Arc::new(|_| None));
        let mut app = JarvisApp::headless(&egui::Context::default(), dir.path().into(), sup).unwrap();
        let team = new_id();
        let kept = Team {
            id: team.clone(), name: "Kept".into(), description: String::new(), created_at: now_ms(),
            project_path: dir.path().display().to_string(), permission_mode: PermissionMode::Ask, isolate_plugins: true,
        };
        app.store.create_team(&kept, &[Member::new(&team, "lead", true)]).unwrap();
        // The stop is stored before anything else, and this makes that fail.
        let raw = rusqlite::Connection::open(&db).unwrap();
        raw.execute_batch("CREATE TRIGGER refuse_insert BEFORE INSERT ON meta BEGIN SELECT RAISE(ABORT,'refused'); END;
            CREATE TRIGGER refuse_update BEFORE UPDATE ON meta BEGIN SELECT RAISE(ABORT,'refused'); END;").unwrap();
        app.confirm(crate::app::ConfirmAction::DeleteTeam(team.clone()));
        assert!(app.store.team(&team).is_ok(), "deleted a team that may still be working");
        raw.execute_batch("DROP TRIGGER refuse_insert; DROP TRIGGER refuse_update;").unwrap();

        // With a window the same work happens in the background.
        app.start_snapshot_reader(&egui::Context::default()).unwrap();
        app.confirm(crate::app::ConfirmAction::DeleteTeam(team.clone()));
        assert!(app.check_stopping(&team));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while app.stops.pending.contains_key(&team) && std::time::Instant::now() < deadline {
            app.poll_stops();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(app.store.team(&team).is_err());
    }

    #[test]
    fn closing_after_team_stop_keeps_owner_intent_behind_a_pending_interrupt() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jarvis.db");
        let sup = Supervisor::new(db.clone(), dir.path().into(), "fixture".into(),
            Arc::new(|_| Some(CliCommand::plain("fake-cli"))));
        let mut app = JarvisApp::headless(&egui::Context::default(), dir.path().into(), sup).unwrap();
        let team = Team {
            id: new_id(), name: "Stop fixture".into(), description: String::new(),
            project_path: dir.path().display().to_string(), created_at: now_ms(),
            permission_mode: PermissionMode::Ask, isolate_plugins: true,
        };
        let mut lead = Member::new(&team.id, "lead", true);
        lead.model = "fixture".into();
        app.store.create_team(&team, std::slice::from_ref(&lead)).unwrap();
        app.sup.launch(&team.id, LaunchOptions::default()).unwrap();
        let inbox = app.store.send_owner_message(&team.id, "lead", "Keep this request").unwrap();
        app.store.update_runtime(&lead.id, |rt| rt.status = RunStatus::Working).unwrap();
        assert!(delegation::can_auto_start(&app.store, &team.id).unwrap());
        app.refresh();
        app.go(Route::Team(team.id.clone()));
        app.layout.tab = TeamTab::Agents;
        let mut window = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1500.0, 920.0))
            .with_context_setup(crate::theme::install)
            .build_ui_state(|ui, app: &mut JarvisApp| app.frame(ui), app);
        let ctx = window.ctx.clone();
        window.state_mut().start_snapshot_reader(&ctx).unwrap();
        window.run_steps(8);

        // Hold the real interrupt worker in SQLite until both controls have been pressed.
        let writer = rusqlite::Connection::open(&db).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        window.get_by_label("Avbryt").click();
        window.step();
        assert!(matches!(&window.state().stops.pending[&team.id].active,
            Request::Turns(ids) if ids.contains_key(&lead.id)));
        let pos = window.get_by_label("\u{E46C}  Stoppa").rect().center();
        window.hover_at(pos);
        window.drag_at(pos);
        window.step();
        // Queue only the release. A synthetic pointer-leave would render an extra frame.
        window.input_mut().events.push(egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE,
        });
        window.step();
        writer.execute_batch("ROLLBACK").unwrap();
        eframe::App::on_exit(window.state_mut(), None);
        drop(window);

        let reopened = Store::open(&db).unwrap();
        assert!(delegation::is_owner_stopped(&reopened, &team.id), "the queued full stop disappeared on exit");
        assert!(!delegation::can_auto_start(&reopened, &team.id).unwrap());
        assert_eq!(reopened.runtime(&lead.id).status, RunStatus::Offline);
        assert_eq!(reopened.pending_inbox(&lead.id).unwrap()[0].id, inbox.id);
    }
}
