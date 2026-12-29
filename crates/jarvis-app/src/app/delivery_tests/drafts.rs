//! A half-written message survives a restart, and a sent one never comes back.
//! Each restart is a second app on the same data folder.
use super::*;
use jarvis_core::threads;

fn reopen(dir: &std::path::Path) -> JarvisApp {
    let sup = Supervisor::new(dir.join("jarvis.db"), dir.into(), "fixture".into(), Arc::new(|_| None));
    JarvisApp::headless(&egui::Context::default(), dir.into(), sup).unwrap()
}

fn saved_rows(dir: &std::path::Path, chat: &str) -> i64 {
    rusqlite::Connection::open(dir.join("jarvis.db")).unwrap()
        .query_row("SELECT count(*) FROM meta WHERE key='draft:'||?1", [chat], |r| r.get(0)).unwrap()
}

impl Conversation {
    /// Draw for as long as it takes to save what was typed.
    fn pause(&mut self) {
        let begun = Instant::now();
        // A frame can take long on a busy computer. Some tests keep the draft from being saved.
        while begun.elapsed() < Duration::from_millis(900)
            || begun.elapsed() < Duration::from_secs(4) && !self.window.state().drafts.all_saved() {
            self.window.step();
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn open_thread(&mut self) -> String {
        let app = self.window.state_mut();
        let id = threads::create(&mut app.store, self.directory.path(), "Resan", None).unwrap().id;
        app.refresh();
        app.go(Route::Team(id.clone()));
        self.window.run_steps(12);
        id
    }

    /// Send, and wait for the messages in the database without drawing, so the window never
    /// hears of it. Another writer holds the first try, so nothing is done before that.
    fn send_unseen(&mut self, chat: &str, count: usize) {
        let writer = rusqlite::Connection::open(self.directory.path().join("jarvis.db")).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        // A file that was just attached moves the button for a moment.
        self.window.run_steps(3);
        self.window.get_by_label("Send \u{E396}").click();
        self.window.run_steps(4);
        let key = if chat == assistant::ID { "home".to_owned() } else { format!("team-{chat}") };
        assert!(self.window.state().sending(&key), "Send was not pressed");
        writer.execute_batch("ROLLBACK").unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while self.window.state().store.messages(chat, 10).unwrap().len() < count {
            assert!(Instant::now() < until, "the message was never sent");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

#[test]
fn a_crash_keeps_the_draft_and_the_files_of_every_chat() {
    let mut chat = Conversation::new(false);
    let project = chat.open_project();
    let thread = chat.open_thread();
    let dir = chat.directory.path().to_owned();
    let (kept, gone) = (dir.join("kvar.txt"), dir.join("borta.txt"));
    for file in [&kept, &gone] { std::fs::write(file, b"example").unwrap(); }
    let app = chat.window.state_mut();
    app.idea = "Hej Anton,\nkan du".into();
    app.ui_for(&project).draft = "Bygg kartan".into();
    app.ui_for(&thread).draft = "Boka resan".into();
    app.attachments.insert(format!("team-{project}"), vec![kept.clone(), gone.clone()]);
    chat.pause();
    std::fs::remove_file(&gone).unwrap();

    // Nothing is closed in order here.
    let mut app = reopen(&dir);
    assert_eq!(app.idea, "Hej Anton,\nkan du");
    assert_eq!(app.ui_for(&project).draft, "Bygg kartan");
    assert_eq!(app.ui_for(&project).conversation, "Riley");
    assert_eq!(app.ui_for(&thread).draft, "Boka resan");
    assert_eq!(app.attachments[&format!("team-{project}")], [kept, gone]);
    assert!(!jarvis_core::uploads::uploads_dir(&dir, &project).exists(), "an attachment was copied before it was sent");

    // The file that is gone says so, and leaves when the owner removes it.
    app.go(Route::Team(project.clone()));
    let mut h = Harness::builder().with_size(egui::vec2(1500.0, 920.0))
        .with_context_setup(crate::theme::install)
        .build_ui_state(|ui, app: &mut JarvisApp| app.frame(ui), app);
    let until = Instant::now() + Duration::from_secs(5);
    while h.query_by_label("\u{E39A} borta.txt · Saknas").is_none() {
        assert!(Instant::now() < until, "a missing file looks like the others");
        h.run_steps(2);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(h.query_by_label("\u{E39A} kvar.txt").is_some());
}

#[test]
fn closing_right_after_the_last_letter_keeps_it() {
    let mut chat = Conversation::new(false);
    chat.window.run_steps(3);
    chat.window.state_mut().idea = "Sista ordet".into();
    chat.window.step();
    eframe::App::on_exit(chat.window.state_mut(), None);
    assert_eq!(reopen(chat.directory.path()).idea, "Sista ordet");
}

#[test]
fn a_draft_is_saved_before_closing_waits_for_the_reader() {
    let mut chat = Conversation::new(false);
    let dir = chat.directory.path().to_owned();
    let (tell, saved) = std::sync::mpsc::channel();
    let profile = dir.clone();
    chat.window.state_mut().reader = Some(crate::snapshot_reader::SnapshotReader::at_close(move || {
        tell.send(saved_rows(&profile, assistant::ID)).unwrap();
    }));
    chat.window.state_mut().idea = "Sista ordet".into();
    eframe::App::on_exit(chat.window.state_mut(), None);
    assert_eq!(saved.recv_timeout(Duration::from_secs(20)), Ok(1), "closing waited for the reader first");
    assert_eq!(reopen(&dir).idea, "Sista ordet");
}

#[test]
fn a_sent_message_never_returns_as_a_draft_after_a_crash() {
    let mut chat = Conversation::new(false);
    let project = chat.open_project();
    let key = format!("team-{project}");
    let dir = chat.directory.path().to_owned();
    let file = dir.join("karta.txt");
    std::fs::write(&file, b"example").unwrap();
    chat.window.state_mut().ui_for(&project).draft = "Bygg".into();
    chat.pause();
    assert_eq!(reopen(&dir).ui_for(&project).draft, "Bygg");

    // Sent before the last words were saved, and closed before the window heard of it.
    chat.window.state_mut().ui_for(&project).draft = "Bygg kartan".into();
    chat.window.state_mut().attachments.insert(key.clone(), vec![file]);
    chat.send_unseen(&project, 1);
    let mut second = reopen(&dir);
    assert_eq!(second.ui_for(&project).draft, "", "a sent message came back");
    assert!(!second.attachments.contains_key(&key), "a sent file came back");
    assert_eq!(saved_rows(&dir, &project), 0);

    // The first window goes on, and what is written now is a new draft.
    chat.window.state_mut().ui_for(&project).draft = "Och sedan".into();
    chat.pause();
    assert!(!chat.window.state().sending(&key));
    assert_eq!(chat.window.state_mut().ui_for(&project).draft, "Och sedan");
    assert_eq!(reopen(&dir).ui_for(&project).draft, "Och sedan");
}

#[test]
fn a_local_answer_also_takes_the_draft_and_later_typing_stays() {
    let mut chat = Conversation::new(false);
    let dir = chat.directory.path().to_owned();
    chat.window.state_mut().idea = "Vad är klockan?".into();
    chat.pause();
    assert_eq!(reopen(&dir).idea, "Vad är klockan?");
    chat.send_unseen(assistant::ID, 2);
    assert_eq!(reopen(&dir).idea, "");
    chat.pause();
    assert_eq!(chat.window.state().idea, "");
    assert_eq!(reopen(&dir).idea, "");
}

#[test]
fn a_failed_delivery_keeps_the_draft_after_a_restart() {
    let mut chat = Conversation::new(false);
    let dir = chat.directory.path().to_owned();
    let gone = dir.join("borta.txt");
    chat.window.state_mut().idea = "Läs den här".into();
    chat.window.state_mut().attachments.insert("home".into(), vec![gone.clone()]);
    chat.window.run_steps(3);
    chat.window.get_by_label("Send \u{E396}").click();
    chat.window.step();
    chat.pause();
    assert!(!chat.window.state().sending("home"));
    let second = reopen(&dir);
    assert_eq!(second.idea, "Läs den här");
    assert_eq!(second.attachments["home"], [gone]);
}

#[test]
fn editing_an_old_message_saves_the_draft_behind_it() {
    let mut chat = Conversation::new(false);
    let project = chat.open_project();
    chat.start_edit(&project);
    chat.pause();
    // The edited text is a message that was sent long ago. As a draft it would be sent twice.
    assert_eq!(reopen(chat.directory.path()).ui_for(&project).draft, "Unsent draft");
}

#[test]
fn a_deleted_chat_and_an_unreadable_draft_leave_the_others_alone() {
    let mut chat = Conversation::new(false);
    let project = chat.open_project();
    let thread = chat.open_thread();
    let dir = chat.directory.path().to_owned();
    chat.window.state_mut().idea = "Hej".into();
    chat.window.state_mut().ui_for(&project).draft = "Bygg".into();
    chat.window.state_mut().ui_for(&thread).draft = "Boka resan".into();
    chat.pause();
    assert_eq!(saved_rows(&dir, &project), 1);
    chat.window.state_mut().confirm(ConfirmAction::DeleteTeam(project.clone()));
    chat.pause();
    assert_eq!(saved_rows(&dir, &project), 0, "the deleted chat left its draft behind");
    rusqlite::Connection::open(dir.join("jarvis.db")).unwrap()
        .execute("UPDATE meta SET value=x'ff' WHERE key='draft:'||?1", [assistant::ID]).unwrap();
    let mut second = reopen(&dir);
    assert_eq!(second.idea, "");
    assert_eq!(second.ui_for(&thread).draft, "Boka resan");
}

#[test]
fn steady_typing_is_saved_now_and_then_and_never_waits() {
    let mut chat = Conversation::new(false);
    chat.pause();
    let db = rusqlite::Connection::open(chat.directory.path().join("jarvis.db")).unwrap();
    let value = || db.query_row("SELECT value FROM meta WHERE key='draft:'||?1", [assistant::ID], |r| r.get::<_, String>(0)).ok();
    let (mut writes, mut last) = (0, value());
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(4600) {
        chat.window.state_mut().idea.push('a');
        chat.window.step();
        let saved = value();
        writes += usize::from(saved != last);
        last = saved;
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!((1..=3).contains(&writes), "{writes} saves while typing for 4.6 s");

    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    let mut slowest = Duration::ZERO;
    for _ in 0..60 {
        chat.window.state_mut().idea.push('b');
        let frame = Instant::now();
        chat.window.step();
        slowest = slowest.max(frame.elapsed());
        std::thread::sleep(Duration::from_millis(20));
    }
    db.execute_batch("ROLLBACK").unwrap();
    println!("slowest frame behind another writer: {slowest:?}");
    assert!(slowest < Duration::from_millis(200), "typing waited for another writer: {slowest:?}");
    chat.pause();
    assert_eq!(reopen(chat.directory.path()).idea, chat.window.state().idea);
}

#[test]
fn a_crash_while_a_message_is_sent_keeps_it_when_another_program_was_writing() {
    let mut chat = Conversation::new(false);
    let dir = chat.directory.path().to_owned();
    chat.window.run_steps(4);
    let writer = rusqlite::Connection::open(dir.join("jarvis.db")).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    // The missing file stops the delivery, and this window never hears why.
    let gone = dir.join("borta.txt");
    chat.window.state_mut().idea = "Läs den här".into();
    chat.window.state_mut().attachments.insert("home".into(), vec![gone.clone()]);
    chat.window.run_steps(3);
    chat.window.get_by_label("Send \u{E396}").click();
    // Not one frame more, or the window hears of the failure and saves the draft itself.
    for _ in 0..4 {
        if !chat.window.state().sending("home") { chat.window.step(); }
    }
    assert!(chat.window.state().sending("home"), "Send was not pressed");
    writer.execute_batch("ROLLBACK").unwrap();
    let until = Instant::now() + Duration::from_secs(3);
    while saved_rows(&dir, assistant::ID) == 0 {
        assert!(Instant::now() < until, "what was being sent is nowhere on the disk");
        std::thread::sleep(Duration::from_millis(5));
    }
    let second = reopen(&dir);
    assert_eq!(second.idea, "Läs den här");
    assert_eq!(second.attachments["home"], [gone]);
}

#[test]
fn closing_while_a_message_waits_for_another_program_keeps_it() {
    let mut chat = Conversation::new(false);
    let dir = chat.directory.path().to_owned();
    chat.window.run_steps(4);
    let writer = rusqlite::Connection::open(dir.join("jarvis.db")).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    chat.window.state_mut().idea = "Vad är klockan?".into();
    chat.window.run_steps(3);
    chat.window.get_by_label("Send \u{E396}").click();
    chat.window.run_steps(4);
    assert!(chat.window.state().sending("home"), "Send was not pressed");
    let blocker = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(800));
        writer.execute_batch("ROLLBACK").unwrap();
    });
    eframe::App::on_exit(chat.window.state_mut(), None);
    blocker.join().unwrap();
    // Either the message or its draft, never none and never both.
    let second = reopen(&dir);
    let sent = second.store.messages(assistant::ID, 10).unwrap().iter().filter(|m| m.from == USER).count();
    assert_eq!((sent, second.idea.as_str()), (0, "Vad är klockan?"));
}

/// On a busy computer the worker can say how it went long after the other workers are done, or never.
#[test]
fn closing_without_a_word_from_the_delivery_keeps_the_message() {
    for late in [true, false] {
        let mut chat = Conversation::new(false);
        let dir = chat.directory.path().to_owned();
        chat.window.run_steps(4);
        let writer = rusqlite::Connection::open(dir.join("jarvis.db")).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        chat.window.state_mut().idea = "Vad är klockan?".into();
        chat.window.run_steps(3);
        chat.window.get_by_label("Send \u{E396}").click();
        for _ in 0..4 {
            if !chat.window.state().sending("home") { chat.window.step(); }
        }
        assert!(chat.window.state().sending("home"), "Send was not pressed");
        let answer = chat.window.state_mut().outbox.answer_from("home");
        let data = dir.clone();
        let worker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            writer.execute_batch("ROLLBACK").unwrap();
            std::thread::sleep(crate::app::stops::MOMENT);
            let until = Instant::now() + Duration::from_secs(2);
            while saved_rows(&data, assistant::ID) == 0 {
                assert!(Instant::now() < until, "the message is nowhere on the disk while Anton waits");
                std::thread::sleep(Duration::from_millis(5));
            }
            if late { answer.send(Ok(())).unwrap(); }
            answer
        });
        eframe::App::on_exit(chat.window.state_mut(), None);
        let _still_open = worker.join().unwrap();
        // It said that the message was sent, so there is nothing to keep.
        assert_eq!(reopen(&dir).idea, if late { "" } else { "Vad är klockan?" }, "late {late}");
    }
}

#[test]
fn closing_while_spoken_messages_wait_keeps_them() {
    let mut chat = Conversation::new(false);
    let project = chat.open_project();
    let dir = chat.directory.path().to_owned();
    let writer = rusqlite::Connection::open(dir.join("jarvis.db")).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    let app = chat.window.state_mut();
    crate::services::deliver_voice(app, Some(&project), "Order more paint");
    crate::services::deliver_voice(app, Some(&project), "And two brushes");
    let blocker = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        writer.execute_batch("ROLLBACK").unwrap();
    });
    eframe::App::on_exit(app, None);
    blocker.join().unwrap();
    // The first one may have been sent. Each of them is in one place.
    let mut second = reopen(&dir);
    let mut found: Vec<_> = second.store.messages(&project, 10).unwrap().into_iter().filter(|m| m.from == USER).map(|m| m.text).collect();
    found.extend(second.ui_for(&project).draft.lines().map(str::to_owned));
    assert_eq!(found, ["Order more paint", "And two brushes"]);
}

/// The database refuses drafts as if the disk was full, until this is called with false.
fn disk_full(dir: &std::path::Path, full: bool) {
    let db = rusqlite::Connection::open(dir.join("jarvis.db")).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    db.execute_batch(if full {
        "CREATE TRIGGER full BEFORE INSERT ON meta WHEN NEW.key LIKE 'draft:%' BEGIN SELECT RAISE(ABORT,'disk full'); END"
    } else { "DROP TRIGGER full" }).unwrap();
}

#[test]
fn a_draft_that_cannot_be_saved_is_told_once_and_tried_again() {
    let mut chat = Conversation::new(false);
    let dir = chat.directory.path().to_owned();
    disk_full(&dir, true);
    chat.window.state_mut().idea = "Hej".into();
    // On a busy computer the note can be gone again before the last pause.
    let mut told = std::collections::HashSet::new();
    for _ in 0..4 {
        chat.pause();
        told.extend(chat.window.state().toasts.iter().filter(|t| t.text.contains("could not be saved")).map(|t| t.born));
    }
    assert_eq!(told.len(), 1, "the owner is told once");
    disk_full(&dir, false);
    for _ in 0..4 { chat.pause(); }
    assert_eq!(reopen(&dir).idea, "Hej", "it was never tried again");
}

#[test]
fn closing_saves_a_draft_that_could_not_be_saved_before() {
    let mut chat = Conversation::new(false);
    let dir = chat.directory.path().to_owned();
    disk_full(&dir, true);
    chat.window.state_mut().idea = "Hej igen".into();
    chat.pause();
    disk_full(&dir, false);
    eframe::App::on_exit(chat.window.state_mut(), None);
    assert_eq!(reopen(&dir).idea, "Hej igen", "closing did not try again");
}

#[test]
fn the_same_message_twice_in_a_row_is_kept_until_it_is_sent() {
    let mut chat = Conversation::new(false);
    let dir = chat.directory.path().to_owned();
    chat.window.state_mut().idea = "Vad är klockan?".into();
    chat.pause();
    chat.window.get_by_label("Send \u{E396}").click();
    let until = Instant::now() + Duration::from_secs(5);
    while chat.window.state().sending("home") || !chat.window.state().idea.is_empty() {
        assert!(Instant::now() < until, "the first one was never sent");
        chat.window.step();
        std::thread::sleep(Duration::from_millis(2));
    }
    // The second one is on its way before the empty field was saved, and does not get there.
    let writer = rusqlite::Connection::open(dir.join("jarvis.db")).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    chat.window.state_mut().idea = "Vad är klockan?".into();
    chat.window.run_steps(2);
    chat.window.get_by_label("Send \u{E396}").click();
    chat.window.run_steps(3);
    assert!(chat.window.state().sending("home"), "Send was not pressed");
    let blocker = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(800));
        writer.execute_batch("ROLLBACK").unwrap();
    });
    eframe::App::on_exit(chat.window.state_mut(), None);
    blocker.join().unwrap();
    let second = reopen(&dir);
    let sent = second.store.messages(assistant::ID, 10).unwrap().iter().filter(|m| m.from == USER).count();
    assert_eq!((sent, second.idea.as_str()), (1, "Vad är klockan?"));
}

#[test]
fn an_open_edit_holds_the_update_until_it_is_closed() {
    let mut chat = Conversation::new(false);
    let project = chat.open_project();
    chat.start_edit(&project);
    let update_begins = |chat: &mut Conversation| {
        let app = chat.window.state_mut();
        app.prefs.self_install = true;
        app.release.ready = true;
        app.snap.teams[0].quick_answering = true;
        // Nobody has typed for a while.
        app.set_typed(Instant::now() - Duration::from_secs(121));
        chat.window.step();
        chat.window.state().sup.is_draining()
    };
    assert!(!update_begins(&mut chat), "the update would restart in the middle of an edit");
    chat.window.get_by_label("Cancel").click();
    chat.window.run_steps(3);
    assert!(update_begins(&mut chat), "a closed edit still holds the update");
}

#[test]
fn a_brief_that_comes_back_waits_behind_the_message_being_edited() {
    let mut chat = Conversation::new(false);
    let project = chat.open_project();
    chat.start_edit(&project);
    let app = chat.window.state_mut();
    let opts = jarvis_core::supervisor::LaunchOptions { brief: Some("A long brief".into()), ..Default::default() };
    assert_eq!(app.launch(&project, opts), None);
    let until = Instant::now() + Duration::from_secs(60);
    while chat.window.state().starting(&project) {
        assert!(Instant::now() < until, "the start never failed");
        chat.window.step();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(chat.window.state_mut().ui_for(&project).draft, "Saved version");
    chat.window.get_by_label("Cancel").click();
    chat.window.run_steps(3);
    assert_eq!(chat.window.state_mut().ui_for(&project).draft, "Unsent draft\n\nA long brief");
}

#[test]
fn an_edit_in_a_deleted_chat_does_not_hold_the_update() {
    let mut chat = Conversation::new(false);
    let gone = chat.open_project();
    chat.start_edit(&gone);
    let ctx = chat.window.ctx.clone();
    assert!(chat.window.state().editing(&ctx));
    let app = chat.window.state_mut();
    app.store.delete_team(&gone).unwrap();
    app.go(Route::Home);
    app.refresh();
    chat.window.run_steps(4);
    assert!(!chat.window.state().editing(&ctx), "an edit that nobody can close holds the update");
}

#[test]
fn a_reply_keeps_what_it_answers() {
    let mut chat = Conversation::new(false);
    let project = chat.open_project();
    let dir = chat.directory.path().to_owned();
    chat.window.state().store.post_display_message(&project, "Riley", USER, "Kartan är\nklar").unwrap();
    chat.window.state_mut().refresh();
    chat.window.run_steps(10);
    chat.window.get_by_label("Reply").click();
    chat.window.run_steps(4);
    chat.window.state_mut().ui_for(&project).draft = "Bra, fortsätt".into();
    chat.pause();
    // The message it answers can be gone when Anton starts again.
    rusqlite::Connection::open(dir.join("jarvis.db")).unwrap().execute("DELETE FROM messages", []).unwrap();

    // The app gets the context of its own window, as in the real program.
    let (folder, team) = (dir.clone(), project.clone());
    let mut second = Harness::builder().with_size(egui::vec2(1500.0, 920.0)).with_context_setup(crate::theme::install)
        .build_ui_state(move |ui, app: &mut Option<JarvisApp>| {
            app.get_or_insert_with(|| {
                let sup = Supervisor::new(folder.join("jarvis.db"), folder.clone(), "fixture".into(), Arc::new(|_| None));
                let mut app = JarvisApp::headless(ui.ctx(), folder.clone(), sup).unwrap();
                app.prefs.ui_language = "en".into();
                app.start_snapshot_reader(ui.ctx()).unwrap();
                app.go(Route::Team(team.clone()));
                app
            }).frame(ui)
        }, None);
    second.run_steps(10);
    assert!(second.query_by_label("Reply · Riley: Kartan är klar").is_some(), "the reply lost what it answers");
    second.get_by_label("Send \u{E396}").click();
    let until = Instant::now() + Duration::from_secs(5);
    let app = |h: &Harness<'static, Option<JarvisApp>>| h.state().as_ref().unwrap().store.messages(&project, 10).unwrap();
    while app(&second).is_empty() || saved_rows(&dir, &project) > 0 {
        assert!(Instant::now() < until, "the reply was never sent, or its draft is still there");
        second.run_steps(2);
        std::thread::sleep(Duration::from_millis(5));
    }
    // Exactly what a reply without a restart sends.
    assert_eq!(app(&second)[0].text, "> Riley: Kartan är klar\n\nBra, fortsätt");
    second.run_steps(4);
    assert!(second.query_by_label_contains("Reply · ").is_none());
}

/// Anton with a phone but without a window, because each frame would ask the real service.
fn listening(dir: &std::path::Path) -> JarvisApp {
    let mut app = reopen(dir);
    app.prefs.phone_push = true;
    app.prefs.phone_topic = "fixture".into();
    assistant::ensure(&mut app.store, dir).unwrap();
    app.start_snapshot_reader(&egui::Context::default()).unwrap();
    app.store.wait_at_most(Some(jarvis_core::store::CLICK_WAIT));
    crate::services::from_phone(&mut app, &[]);
    app
}

/// What the owner has sent to Anton, when nothing is on its way.
fn sent(app: &mut JarvisApp) -> Vec<String> {
    let until = Instant::now() + Duration::from_secs(60);
    while app.working_on("spoken") {
        assert!(Instant::now() < until, "the delivery never ended");
        app.poll_resumes();
        std::thread::sleep(Duration::from_millis(5));
    }
    app.store.messages(assistant::ID, 20).unwrap().into_iter().filter(|m| m.from == USER).map(|m| m.text).collect()
}

#[test]
fn a_message_from_the_phone_waits_for_the_database_and_is_taken_once() {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = listening(tmp.path());
    let soon = chrono::Utc::now().timestamp() + 60;
    let writer = rusqlite::Connection::open(tmp.path().join("jarvis.db")).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    crate::services::from_phone(&mut app, &[("a", soon, "Vad är klockan?")]);
    assert!(app.working_on("spoken"), "the window waited, or the message is lost");
    writer.execute_batch("ROLLBACK").unwrap();
    assert_eq!(sent(&mut app), ["Vad är klockan?"]);
    assert!(app.idea.is_empty());
    drop(app);
    // The second one came while Anton was closed.
    let mut app = listening(tmp.path());
    crate::services::from_phone(&mut app, &[("a", soon, "Vad är klockan?"), ("b", soon, "Hur mycket är klockan?")]);
    assert_eq!(sent(&mut app), ["Vad är klockan?", "Hur mycket är klockan?"]);
}

#[test]
fn a_message_from_the_phone_that_cannot_be_sent_is_kept_in_the_field_once() {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = listening(tmp.path());
    let row = ("a", chrono::Utc::now().timestamp() + 60, "Vad är klockan?");
    let writer = rusqlite::Connection::open(tmp.path().join("jarvis.db")).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    crate::services::from_phone(&mut app, &[row]);
    assert!(sent(&mut app).is_empty());
    assert_eq!(app.idea, "Vad är klockan?");
    writer.execute_batch("ROLLBACK").unwrap();
    // The first frame saves it. Until then a crash would lose it, because it is nowhere else.
    app.save_drafts(None);
    assert!(!app.phone_text_waits());
    drop(app);
    let mut app = listening(tmp.path());
    crate::services::from_phone(&mut app, &[row]);
    assert!(sent(&mut app).is_empty(), "it was sent although the field holds it");
    assert_eq!(app.idea, "Vad är klockan?");
}
