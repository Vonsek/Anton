//! A click that meets a busy database is kept and tried again in the next frames, in the order of
//! the clicks. The window does not stand still for it, and the owner does not have to click again.
use super::JarvisApp;
use jarvis_core::store::{is_busy_anyhow, Store};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// After this the owner hears that the change was not saved.
pub(super) const GIVE_UP: Duration = Duration::from_secs(15);

/// Most writes are over before this. After it the owner wonders if he hit the button.
pub(super) const SHOW: Duration = Duration::from_millis(500);

const CHANGED: &str = "Det här ändrades innan ditt klick hann sparas, så inget gjordes. Titta och försök igen.";

pub(super) struct Click {
    /// The thing it changes, when a newer click on the same thing takes its place.
    about: Option<String>,
    write: Box<dyn Fn(&Store) -> anyhow::Result<()>>,
    saved: Box<dyn FnOnce(&mut JarvisApp)>,
    since: Instant,
}

#[derive(Default)]
pub(super) struct Clicks {
    pub(super) waiting: VecDeque<Click>,
    /// The owner knows that clicks wait.
    told: bool,
}

/// The error as the owner reads it. SQLite's own words for a busy database say nothing to him.
pub(crate) fn explain(error: &anyhow::Error) -> String {
    if is_busy_anyhow(error) { jarvis_core::store::NOT_SAVED.into() } else { format!("{error:#}") }
}

impl JarvisApp {
    /// `write` can run several times, so it saves everything or nothing. `saved` runs once, after it.
    pub(crate) fn save_click(
        &mut self, write: impl Fn(&Store) -> anyhow::Result<()> + 'static, saved: impl FnOnce(&mut JarvisApp) + 'static,
    ) {
        self.queue_click(None, write, saved);
    }

    /// For a click that must not undo something newer. `seen` reads what the owner acts on. If that
    /// changes while the click waits, the change counts and the owner hears about it.
    pub(crate) fn save_click_on<T: PartialEq + 'static>(
        &mut self, about: &str, seen: impl Fn(&Store) -> anyhow::Result<T> + 'static,
        write: impl Fn(&Store) -> anyhow::Result<()> + 'static, saved: impl FnOnce(&mut JarvisApp) + 'static,
    ) {
        let before = seen(&self.store);
        let Some(before) = self.act(before) else { return };
        self.clicks.waiting.retain(|click| click.about.as_deref() != Some(about));
        self.queue_click(Some(about.to_owned()), move |s| s.write(|| {
            anyhow::ensure!(seen(s)? == before, CHANGED);
            write(s)
        }), saved);
    }

    fn queue_click(
        &mut self, about: Option<String>, write: impl Fn(&Store) -> anyhow::Result<()> + 'static,
        saved: impl FnOnce(&mut JarvisApp) + 'static,
    ) {
        let first = self.clicks.waiting.is_empty();
        self.clicks.waiting.push_back(Click { about, write: Box::new(write), saved: Box::new(saved), since: Instant::now() });
        if first { self.settle_click(); }
    }

    /// The project the owner works in comes first in the list of projects.
    pub(crate) fn used_project(&mut self, path: &str) {
        let path = path.to_owned();
        self.save_click(move |s| s.touch_project(&path), |_| {});
    }

    /// True when the first click in line is saved or has failed, false when it still waits.
    fn settle_click(&mut self) -> bool {
        let Some(click) = self.clicks.waiting.pop_front() else { return false };
        let result = (click.write)(&self.store);
        if click.since.elapsed() < GIVE_UP && result.as_ref().is_err_and(is_busy_anyhow) {
            self.clicks.waiting.push_front(click);
            return false;
        }
        if self.act(result).is_some() { (click.saved)(self); }
        true
    }

    pub(crate) fn poll_clicks(&mut self) {
        if self.clicks.waiting.is_empty() { return; }
        // The next frame tries again, so this one does not wait at all.
        let limit = self.store.wait_at_most(Some(Duration::ZERO));
        while self.settle_click() {}
        self.store.wait_at_most(limit);
        let slow = self.clicks.waiting.front().is_some_and(|click| click.since.elapsed() >= SHOW);
        if slow && !self.clicks.told { self.toast_info("Databasen är tillfälligt upptagen."); }
        self.clicks.told = slow;
    }

    /// The window is closing. All that still wait share the time that is left.
    pub(super) fn finish_clicks(&mut self, until: Instant) {
        let mut lost = 0;
        for click in std::mem::take(&mut self.clicks.waiting) {
            self.store.wait_at_most(Some(until.saturating_duration_since(Instant::now())));
            match (click.write)(&self.store) {
                Ok(()) => (click.saved)(self),
                Err(_) => lost += 1,
            }
        }
        if lost > 0 { eprintln!("Clicks not saved while closing: {lost}"); }
    }

    /// For work that is not a click and must not stop halfway because of a busy database.
    pub(crate) fn patiently<T>(&mut self, work: impl FnOnce(&mut Self) -> T) -> T {
        let limit = self.store.wait_at_most(None);
        let result = work(self);
        self.store.wait_at_most(limit);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{ToastKind, UndoAction};
    use jarvis_core::model::{new_id, now_ms, Member, PermissionMode, Task, TaskStatus, Team, USER};
    use jarvis_core::store::CLICK_WAIT;
    use jarvis_core::supervisor::Supervisor;
    use std::sync::Arc;

    /// Far below the 10 seconds that one of these clicks could wait before.
    const SOON: Duration = Duration::from_secs(5);

    fn open(dir: &std::path::Path) -> (JarvisApp, Task) {
        let sup = Supervisor::new(dir.join("jarvis.db"), dir.into(), "fixture".into(), Arc::new(|_| None));
        let mut app = JarvisApp::headless(&egui::Context::default(), dir.into(), sup).unwrap();
        let team = Team {
            id: new_id(), name: "Board".into(), description: String::new(), created_at: now_ms(),
            project_path: dir.display().to_string(), permission_mode: PermissionMode::Ask, isolate_plugins: true,
        };
        app.store.create_team(&team, &[Member::new(&team.id, "lead", true)]).unwrap();
        let task = app.store.create_task(&team.id, "Card", "", None, USER).unwrap();
        jarvis_core::assistant::ensure(&mut app.store, dir).unwrap();
        app.store.wait_at_most(Some(CLICK_WAIT));
        app.refresh();
        app.toasts.clear();
        (app, task)
    }

    fn hold(dir: &std::path::Path) -> rusqlite::Connection {
        let writer = rusqlite::Connection::open(dir.join("jarvis.db")).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        writer
    }

    #[test]
    fn a_card_moved_while_the_database_is_busy_moves_without_a_new_click() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, task) = open(dir.path());
        let writer = hold(dir.path());
        let start = Instant::now();
        app.move_task_with_undo(&task.id, task.number, task.status, TaskStatus::InProgress);
        // The card has not moved on the screen yet, so the next move begins where the first one did.
        app.move_task_with_undo(&task.id, task.number, task.status, TaskStatus::Done);
        app.poll_clicks();
        assert!(start.elapsed() < SOON, "the window waited {:?}", start.elapsed());
        assert!(app.toasts.iter().all(|t| t.kind == ToastKind::Info), "nothing is saved yet, and nothing has failed");
        assert_eq!(app.store.task_by_number(&task.team_id, task.number).unwrap().status, task.status);

        writer.execute_batch("ROLLBACK").unwrap();
        app.toasts.clear();
        app.poll_clicks();
        assert_eq!(app.store.task_by_number(&task.team_id, task.number).unwrap().status, TaskStatus::Done, "the last move counts");
        assert_eq!(app.toasts.len(), 1);
        assert!(matches!(&app.toasts[0].undo, Some(UndoAction::MoveTask { prev, .. }) if *prev == task.status));
    }

    #[test]
    fn a_card_that_was_changed_while_its_move_waited_keeps_the_newer_status() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, task) = open(dir.path());
        let writer = hold(dir.path());
        app.move_task_with_undo(&task.id, task.number, task.status, TaskStatus::InProgress);
        writer.execute_batch("ROLLBACK").unwrap();
        // The task dialog saves on its own.
        app.store.set_task_status(&task.id, TaskStatus::Done).unwrap();
        app.poll_clicks();
        assert!(app.clicks.waiting.is_empty());
        assert_eq!(app.store.task(&task.id).unwrap().status, TaskStatus::Done);
        assert_eq!(app.toasts.len(), 1);
        assert!(app.toasts[0].kind == ToastKind::Error && app.toasts[0].text == crate::language::tr_text(CHANGED));
    }

    #[test]
    fn a_thread_with_a_newer_message_is_not_archived_by_a_click_that_waited() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _) = open(dir.path());
        let id = jarvis_core::threads::create(&mut app.store, dir.path(), "Thread", None).unwrap().id;
        app.store.post_display_message(&id, USER, "Anton", "Old").unwrap();
        app.refresh();
        let writer = hold(dir.path());
        app.archive_thread(&id);
        app.archive_thread(&id);
        assert_eq!(app.clicks.waiting.len(), 1, "a second click replaces the first");
        app.toasts.clear();
        writer.execute_batch("ROLLBACK").unwrap();
        let phone = Store::open(&dir.path().join("jarvis.db")).unwrap();
        phone.post_display_message(&id, USER, "Anton", "New").unwrap();
        app.poll_clicks();
        assert!(app.clicks.waiting.is_empty() && !jarvis_core::threads::archived(&app.store, &id));
        assert_eq!(app.toasts.len(), 1);
        assert!(app.toasts[0].kind == ToastKind::Error && app.toasts[0].text == crate::language::tr_text(CHANGED));

        app.archive_thread(&id);
        assert!(jarvis_core::threads::archived(&app.store, &id), "a new click has seen the message");
    }

    /// The first Undo of a note that Anton took away brings it back, and one more would take it away again.
    #[test]
    fn two_clicks_on_undo_while_the_database_is_busy_count_as_one() {
        use jarvis_core::{assistant::{ID, NAME}, memory::private};
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _) = open(dir.path());
        let anton = app.store.member_by_name(ID, NAME).unwrap().unwrap();
        let said = app.store.post_display_message(ID, USER, NAME, "I am off on Fridays. No, forget that.").unwrap();
        let note = private::add_from_anton(&app.store, &anton, "I am off on Fridays.", &said.id, None).unwrap();
        rusqlite::Connection::open(dir.path().join("jarvis.db")).unwrap().execute_batch(&format!(
            "UPDATE anton_notes SET active=0; INSERT INTO anton_notes_removed(note_id,source_message_id) VALUES('{}','{}');", note.id, said.id)).unwrap();
        let known = |app: &JarvisApp| private::all(&app.store).unwrap().iter().any(|n| n.id == note.id);
        assert!(!known(&app));
        let writer = hold(dir.path());
        app.undo_note(&note.id);
        app.undo_note(&note.id);
        assert_eq!(app.clicks.waiting.len(), 1);
        app.toasts.clear();
        writer.execute_batch("ROLLBACK").unwrap();
        app.poll_clicks();
        assert!(app.clicks.waiting.is_empty() && known(&app), "the second click took back the first");
        assert_eq!(app.toasts.len(), 1);
        assert!(app.toasts[0].kind == ToastKind::Ok);

        // Somebody else, such as the phone, is faster than the click that waits.
        let writer = hold(dir.path());
        app.undo_note(&note.id);
        app.toasts.clear();
        writer.execute_batch("ROLLBACK").unwrap();
        private::undo(&app.store, &note.id).unwrap();
        app.poll_clicks();
        assert!(app.clicks.waiting.is_empty() && !known(&app));
        assert!(app.toasts.len() == 1 && app.toasts[0].text == crate::language::tr_text(CHANGED));
    }

    #[test]
    fn a_click_that_waits_is_shown_once_and_does_not_take_the_owner_away() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, task) = open(dir.path());
        let id = jarvis_core::threads::create(&mut app.store, dir.path(), "Thread", None).unwrap().id;
        jarvis_core::threads::set_archived(&app.store, &id, true).unwrap();
        app.refresh();
        let writer = hold(dir.path());
        app.restore_thread(&id);
        app.go(crate::app::Route::Team(task.team_id.clone()));
        app.toasts.clear();
        app.clicks.waiting[0].since = Instant::now().checked_sub(SHOW).unwrap();
        app.poll_clicks();
        app.poll_clicks();
        assert_eq!(app.toasts.len(), 1);
        assert_eq!(app.toasts[0].text, crate::language::tr_text("Databasen är tillfälligt upptagen."));
        writer.execute_batch("ROLLBACK").unwrap();
        app.poll_clicks();
        assert!(!jarvis_core::threads::archived(&app.store, &id));
        assert!(app.route == crate::app::Route::Team(task.team_id), "the owner has moved on");
    }

    #[test]
    fn an_update_waits_for_a_click_that_is_not_saved() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, task) = open(dir.path());
        assert!(!app.work_under_way());
        let writer = hold(dir.path());
        app.move_task(&task.id, TaskStatus::Done);
        assert!(app.work_under_way());
        app.restart_into_update(&egui::Context::default());
        app.undo_update(&egui::Context::default(), 1);
        assert_eq!(app.toasts.len(), 2);
        assert!(app.toasts.iter().all(|t| t.kind == ToastKind::Info), "the owner is told to wait");
        writer.execute_batch("ROLLBACK").unwrap();
        app.poll_clicks();
        assert!(!app.work_under_way());
    }

    #[test]
    fn a_click_that_never_got_through_says_that_nothing_was_saved() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, task) = open(dir.path());
        let _writer = hold(dir.path());
        app.move_task(&task.id, TaskStatus::Done);
        app.clicks.waiting[0].since = Instant::now().checked_sub(GIVE_UP).unwrap();
        app.poll_clicks();
        assert!(app.clicks.waiting.is_empty());
        let toast = app.toasts.last().unwrap();
        assert!(toast.kind == ToastKind::Error && toast.undo.is_none());
        assert_eq!(toast.text, crate::language::tr_text("Databasen är upptagen. Ändringen sparades inte. Försök igen."));
        assert_eq!(app.store.task_by_number(&task.team_id, task.number).unwrap().status, task.status);
    }

    #[test]
    fn new_things_fail_soon_and_leave_nothing_half_made() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, task) = open(dir.path());
        let route = app.route.clone();
        let writer = hold(dir.path());
        let start = Instant::now();
        app.new_thread(&egui::Context::default(), Some(&dir.path().display().to_string()));
        assert!(app.create_task(&Task { id: new_id(), title: "New".into(), ..task.clone() }).is_none());
        assert!(start.elapsed() < SOON, "the window waited {:?}", start.elapsed());
        writer.execute_batch("ROLLBACK").unwrap();
        assert_eq!(app.toasts.len(), 2);
        assert!(app.toasts.iter().all(|t| t.kind == ToastKind::Error && t.text == app.toasts[0].text), "both say that nothing was saved");
        assert!(app.route == route);
        assert!(jarvis_core::threads::list(&app.store).unwrap().is_empty());
        assert_eq!(app.store.tasks(&task.team_id).unwrap().len(), 1);
    }

    #[test]
    fn a_click_that_waits_is_saved_when_the_window_closes() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, task) = open(dir.path());
        let writer = hold(dir.path());
        app.move_task(&task.id, TaskStatus::Done);
        let agent = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            writer.execute_batch("ROLLBACK").unwrap();
        });
        app.finish_clicks(Instant::now() + Duration::from_secs(60));
        agent.join().unwrap();
        assert_eq!(app.store.task_by_number(&task.team_id, task.number).unwrap().status, TaskStatus::Done);
    }

    /// What waits for the database is lost with it: these clicks, and what was typed since the last
    /// autosave. Nobody has been told that it was saved.
    #[test]
    fn closing_does_not_wait_long_for_a_database_that_is_never_free() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, task) = open(dir.path());
        let _writer = hold(dir.path());
        for number in 0..8 { app.ui_for(&format!("chat{number}")).draft = "Typed just now".into(); }
        for number in 0..3 {
            let card = task.id.clone();
            app.save_click(move |s| s.set_meta(&format!("click{number}"), &card), |_| panic!("nothing can be saved"));
        }
        assert_eq!(app.clicks.waiting.len(), 3);
        let start = Instant::now();
        eframe::App::on_exit(&mut app, None);
        // About 5 seconds. Each draft had a second of its own before, and that twice.
        assert!(start.elapsed() < Duration::from_secs(12), "closing took {:?}", start.elapsed());
        assert!(app.clicks.waiting.is_empty());
    }
}
