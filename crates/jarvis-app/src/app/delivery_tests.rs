//! Drive the real desktop composer with the background reader enabled.
use super::*;
use egui_kittest::{kittest::Queryable, Harness};
use jarvis_core::assistant;

struct Conversation {
    window: Harness<'static, JarvisApp>,
    directory: tempfile::TempDir,
}

impl Conversation {
    fn new(cold: bool) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let db = directory.path().join("jarvis.db");
        let sup = Supervisor::new(
            db,
            directory.path().into(),
            "fixture".into(),
            Arc::new(|_| None),
        );
        let ctx = egui::Context::default();
        let mut app = JarvisApp::headless(&ctx, directory.path().into(), sup).unwrap();
        if !cold {
            assistant::ensure(&mut app.store, directory.path()).unwrap();
        }
        app.prefs.ui_language = "en".into();
        app.refresh();
        app.start_snapshot_reader(&ctx).unwrap();
        let window = Harness::builder()
            .with_size(egui::vec2(1500.0, 920.0))
            .with_context_setup(crate::theme::install)
            .build_ui_state(|ui, app: &mut JarvisApp| app.frame(ui), app);
        Self { window, directory }
    }

    fn send(&mut self, welcome: bool) -> Duration {
        let h = &mut self.window;
        h.state_mut().idea = "Vad är klockan?".into();
        if welcome {
            let mut start = crate::welcome::WelcomeState::new(None);
            start.started = Instant::now() - Duration::from_secs(3);
            h.state_mut().welcome = Some(start);
        }
        h.run_steps(6);
        let writer = rusqlite::Connection::open(self.directory.path().join("jarvis.db")).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        let blocker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(750));
            writer.execute_batch("ROLLBACK").unwrap();
        });
        let start = Instant::now();
        h.get_by_label("Send \u{E396}").click();
        h.run_steps(3);
        let elapsed = start.elapsed();
        println!("Send and three frames under a 750ms writer (welcome={welcome}): {elapsed:?}");
        let draft = h.state().idea.clone();
        let leaving = h.state().welcome.as_ref().and_then(|w| w.leaving);
        if !welcome {
            h.state_mut().idea = "Another draft".into();
        }
        blocker.join().unwrap();
        assert!(
            elapsed < Duration::from_millis(200),
            "send waited for the writer: {elapsed:?}"
        );
        assert_eq!(
            draft, "Vad är klockan?",
            "draft disappeared before delivery"
        );
        assert!(leaving.is_none(), "welcome closed before delivery");
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            h.run_steps(2);
            if h.state().store.messages(assistant::ID, 10).unwrap().len() >= 2
                && (!welcome || h.state().idea.is_empty())
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        h.run_steps(4);
        let messages = h.state().store.messages(assistant::ID, 10).unwrap();
        assert_eq!(messages.len(), 2, "one local answer and one request");
        assert_eq!(
            messages
                .iter()
                .filter(|m| m.from == USER && m.text == "Vad är klockan?")
                .count(),
            1
        );
        assert_eq!(h.state().idea, if welcome { "" } else { "Another draft" });
        assert!(!h.state().sup.is_launched(assistant::ID));
        if welcome {
            assert!(h
                .state()
                .welcome
                .as_ref()
                .is_none_or(|w| w.leaving.is_some()));
        }
        elapsed
    }
}

#[test]
fn desktop_delivery_never_blocks_chat_or_discards_a_new_draft() {
    Conversation::new(false).send(false);
}

#[test]
fn desktop_delivery_waits_for_confirmation_before_leaving_welcome() {
    Conversation::new(true).send(true);
}

#[test]
fn desktop_delivery_keeps_all_picks_and_no_partial_copy_when_a_file_disappears() {
    let mut chat = Conversation::new(false);
    let source = chat.directory.path().join("notes.txt");
    std::fs::write(&source, b"example").unwrap();
    let picks = vec![source.clone(), chat.directory.path().join("gone.txt")];
    let h = &mut chat.window;
    h.state_mut().idea = "Read these".to_owned();
    h.state_mut()
        .attachments
        .insert("home".to_owned(), picks.clone());
    h.run_steps(5);
    h.get_by_label("Send \u{E396}").click();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        h.run_steps(2);
        if h.state().toasts.iter().any(|t| t.text.contains("gone.txt")) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(h.state().toasts.iter().any(|t| t.text.contains("gone.txt")));
    assert_eq!(h.state().idea, "Read these");
    assert_eq!(h.state().attachments["home"], picks);
    assert_eq!(std::fs::read(source).unwrap(), b"example");
    assert!(h
        .state()
        .store
        .messages(assistant::ID, 10)
        .unwrap()
        .is_empty());
    let uploads = jarvis_core::uploads::uploads_dir(chat.directory.path(), assistant::ID);
    assert!(
        !uploads.exists() || std::fs::read_dir(uploads).unwrap().next().is_none(),
        "orphaned copy"
    );
}

impl Conversation {
    fn open_project(&mut self) -> String {
        let project = Team {
            id: new_id(),
            name: "Fjord".into(),
            description: String::new(),
            project_path: self.directory.path().display().to_string(),
            permission_mode: PermissionMode::Ask,
            isolate_plugins: false,
            created_at: now_ms(),
        };
        let lead = Member::new(&project.id, "Riley", true);
        let app = self.window.state_mut();
        app.store.create_team(&project, &[lead]).unwrap();
        app.refresh();
        app.go(Route::Team(project.id.clone()));
        self.window.run_steps(12);
        project.id
    }
}

#[test]
fn desktop_delivery_while_switching_projects_keeps_the_next_draft_and_sends_only_once() {
    let mut chat = Conversation::new(false);
    let id = chat.open_project();
    let key = format!("team-{id}");
    let h = &mut chat.window;
    let first = chat.directory.path().join("first.txt");
    let later = chat.directory.path().join("later.txt");
    std::fs::write(&first, b"example").unwrap();
    std::fs::write(&later, b"next").unwrap();
    h.state_mut().ui_for(&id).draft = "Review the file".into();
    h.state_mut().attachments.insert(key.clone(), vec![first]);
    h.run_steps(4);
    let writer = rusqlite::Connection::open(chat.directory.path().join("jarvis.db")).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    h.get_by_label("Send \u{E396}").click();
    h.run_steps(4);
    assert!(h.state().sending(&key));
    assert!(h.query_by_label("Send \u{E396}").is_none());
    h.state_mut().ui_for(&id).draft = "Next draft".into();
    h.state_mut()
        .attachments
        .get_mut(&key)
        .unwrap()
        .push(later.clone());
    h.state_mut().go(Route::Home);
    h.state_mut().idea = "Personal".into();
    writer.execute_batch("ROLLBACK").unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while h.state().sending(&key) {
        assert!(Instant::now() < until, "background send never returned");
        h.run_steps(2);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(h.state().route, Route::Home);
    assert_eq!(h.state().idea, "Personal");
    assert_eq!(h.state_mut().ui_for(&id).draft, "Next draft");
    assert_eq!(h.state().attachments[&key], [later]);
    let messages = h.state().store.messages(&id, 10).unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].to, "Riley");
    assert!(messages[0].text.contains("first.txt"));
    assert!(!messages[0].text.contains("later.txt"));
    let lead = h.state().store.lead(&id).unwrap();
    assert_eq!(h.state().store.pending_inbox(&lead.id).unwrap().len(), 1);
}

#[test]
fn desktop_delivery_cancelled_while_waiting_does_not_send_or_leave_an_orphan() {
    let mut chat = Conversation::new(false);
    let id = chat.open_project();
    let key = format!("team-{id}");
    let source = chat.directory.path().join("private.txt");
    std::fs::write(&source, b"example").unwrap();
    let uploads = jarvis_core::uploads::uploads_dir(chat.directory.path(), &id);
    let h = &mut chat.window;
    h.state_mut().ui_for(&id).draft = "Wait".into();
    h.state_mut()
        .attachments
        .insert(key.clone(), vec![source.clone()]);
    h.run_steps(3);
    let writer = rusqlite::Connection::open(chat.directory.path().join("jarvis.db")).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    h.get_by_label("Send \u{E396}").click();
    h.run_steps(3);
    let until = Instant::now() + Duration::from_secs(2);
    while !uploads.exists() || std::fs::read_dir(&uploads).unwrap().next().is_none() {
        assert!(Instant::now() < until, "copy did not start");
        std::thread::sleep(Duration::from_millis(5));
    }
    h.state_mut().stop(&id);
    writer.execute_batch("ROLLBACK").unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while h.state().sending(&key) {
        assert!(Instant::now() < until, "cancel never completed");
        h.run_steps(2);
        std::thread::sleep(Duration::from_millis(10));
    }
    h.state().sup.stop_all_and_wait(Duration::from_secs(3));
    assert!(h.state().store.messages(&id, 10).unwrap().is_empty());
    assert_eq!(h.state_mut().ui_for(&id).draft, "Wait");
    assert_eq!(h.state().attachments[&key], [source.clone()]);
    assert_eq!(std::fs::read(source).unwrap(), b"example");
    assert!(
        std::fs::read_dir(uploads).unwrap().next().is_none(),
        "cancel left an orphan"
    );
}

impl Conversation {
    fn start_edit(&mut self, team: &str) -> Message {
        let h = &mut self.window;
        let direct = team == assistant::ID;
        let to = if direct { "Anton" } else { "Riley" };
        let row = h.state().store.post_display_message(team, USER, to, "First version").unwrap();
        h.state_mut().refresh();
        if direct {
            h.state_mut().idea = "Unsent draft".into();
        } else {
            h.state_mut().ui_for(team).draft = "Unsent draft".into();
        }
        h.run_steps(10);
        h.get_by_label("Edit").click();
        h.run_steps(4);
        let draft = if direct { &mut h.state_mut().idea } else { &mut h.state_mut().ui_for(team).draft };
        assert_eq!(*draft, "First version");
        *draft = "Saved version".into();
        h.run_steps(4);
        row
    }

    fn wait_for_edit(&mut self, key: &str) {
        let h = &mut self.window;
        let deadline = Instant::now() + Duration::from_secs(5);
        while h.state().sending(key) {
            assert!(Instant::now() < deadline, "edit worker did not report back");
            h.run_steps(2);
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

#[test]
fn desktop_edit_waits_for_the_writer_without_holding_the_composer() {
    let mut chat = Conversation::new(false);
    let row = chat.start_edit(assistant::ID);
    let h = &mut chat.window;
    let writer = rusqlite::Connection::open(h.state().store.path()).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    let blocker = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(750));
        writer.execute_batch("ROLLBACK").unwrap();
    });
    let started = Instant::now();
    h.get_by_label("Save changes").click();
    h.run_steps(4);
    let elapsed = started.elapsed();
    let pending = h.state().sending("home");
    let draft = h.state().idea.clone();
    blocker.join().unwrap();
    chat.wait_for_edit("home");
    let app = chat.window.state();
    let saved = app.store.message(&row.id).unwrap().unwrap();
    eprintln!("Save and four frames under a 750ms writer: {elapsed:?}, pending={pending}, saved={}", saved.text);
    assert!(elapsed < Duration::from_millis(200));
    assert_eq!(draft, "Saved version");
    assert_eq!(saved.text, "Saved version", "the Save action was lost behind a writer");
    assert!(pending);
    assert_eq!(app.idea, "Unsent draft");
    assert_eq!(app.store.messages(assistant::ID, 10).unwrap().len(), 1);
    let anton = app.store.members(assistant::ID).unwrap().remove(0);
    assert!(app.store.pending_inbox(&anton.id).unwrap().is_empty());
}

#[test]
fn desktop_edit_keeps_new_typing_and_the_previous_draft_across_navigation() {
    let mut chat = Conversation::new(false);
    let team = chat.open_project();
    let key = format!("team-{team}");
    let row = chat.start_edit(&team);
    let h = &mut chat.window;
    let writer = rusqlite::Connection::open(h.state().store.path()).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    h.get_by_label("Save changes").click();
    h.run_steps(4);
    h.state_mut().ui_for(&team).draft = "Another correction".into();
    h.state_mut().go(Route::Home);
    h.state_mut().idea = "Different conversation".into();
    writer.execute_batch("ROLLBACK").unwrap();
    chat.wait_for_edit(&key);
    let h = &mut chat.window;
    assert_eq!(h.state().store.message(&row.id).unwrap().unwrap().text, "Saved version");
    assert_eq!(h.state().route, Route::Home);
    assert_eq!(h.state().idea, "Different conversation");
    assert_eq!(h.state_mut().ui_for(&team).draft, "Another correction");
    h.state_mut().go(Route::Team(team.clone()));
    h.run_steps(8);
    h.get_by_label("Save changes").click();
    h.run_steps(4);
    chat.wait_for_edit(&key);
    let h = &mut chat.window;
    assert_eq!(h.state().store.message(&row.id).unwrap().unwrap().text, "Another correction");
    assert_eq!(h.state_mut().ui_for(&team).draft, "Unsent draft");
    assert_eq!(h.state().store.messages(&team, 10).unwrap().len(), 1);
}

#[test]
fn desktop_edit_rejects_a_concurrent_change_and_keeps_both_drafts() {
    let mut chat = Conversation::new(false);
    let row = chat.start_edit(assistant::ID);
    let h = &mut chat.window;
    let writer = rusqlite::Connection::open(h.state().store.path()).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    h.get_by_label("Save changes").click();
    h.run_steps(4);
    let pending = h.state().sending("home");
    writer.execute("UPDATE messages SET text='From phone' WHERE id=?1", [&row.id]).unwrap();
    writer.execute_batch("COMMIT").unwrap();
    chat.wait_for_edit("home");
    let h = &mut chat.window;
    assert!(pending);
    assert_eq!(h.state().store.message(&row.id).unwrap().unwrap().text, "From phone");
    assert_eq!(h.state().idea, "Saved version");
    h.get_by_label("Cancel").click();
    h.run_steps(4);
    assert_eq!(h.state().idea, "Unsent draft");
}
