#[cfg(test)]
mod tests {
    use crate::app::{JarvisApp, Route, SettingsTab};
    use egui::accesskit::Role;
    use egui_kittest::{kittest::Queryable, Harness};
    use jarvis_core::{memory, supervisor::Supervisor};
    use std::{sync::Arc, time::{Duration, Instant}};

    type Panel = Harness<'static, JarvisApp>;

    fn open(dir: &std::path::Path) -> Panel {
        let sup = Supervisor::new(
            dir.join("jarvis.db"), dir.to_owned(), "fixture".into(), Arc::new(|_| None),
        );
        let mut app = JarvisApp::headless(&egui::Context::default(), dir.to_owned(), sup).unwrap();
        app.prefs.ui_language = "en".into();
        app.route = Route::Settings(SettingsTab::Memory);
        let mut h = Harness::builder()
            .with_size(egui::vec2(830., 850.))
            .with_context_setup(crate::theme::install)
            .build_ui_state(|ui, app: &mut JarvisApp| {
                if app.route == Route::Settings(SettingsTab::Memory) {
                    super::super::memory(app, ui);
                }
            }, app);
        h.run_steps(3);
        h
    }

    fn click(h: &mut Panel, button: &str) {
        h.get_by_label(button).click();
        h.run_steps(3);
    }

    fn wait_for(h: &mut Panel, label: &str) {
        let deadline = Instant::now() + Duration::from_secs(8);
        while h.query_by_label(label).is_none() {
            assert!(Instant::now() < deadline, "Missing private note control or text: {label}");
            h.step();
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn enter(h: &mut Panel, text: &str) -> String {
        h.get_by_role(Role::MultilineTextInput).focus();
        h.run_steps(2);
        h.input_mut().events.push(egui::Event::Text(text.to_owned()));
        h.run_steps(3);
        h.get_by_role(Role::MultilineTextInput).value().unwrap()
    }

    #[test]
    fn private_notes_owner_actions_do_not_edit_the_shared_list() {
        let tmp = tempfile::tempdir().unwrap();
        let mut h = open(tmp.path());
        memory::remember(&h.state().store, "A shared fact", "user").unwrap();
        h.run_steps(3);
        assert!(h.query_by_label("A shared fact").is_some());
        click(&mut h, "Private notes");
        wait_for(&mut h, "No private notes yet");
        assert!(h.query_by_label("A shared fact").is_none());
        assert_eq!(enter(&mut h, "One owner note"), "One owner note");
        click(&mut h, "Save");
        wait_for(&mut h, "One owner note");
        click(&mut h, "Pin");
        wait_for(&mut h, "Unpin");
        click(&mut h, "Edit");
        let edited = enter(&mut h, "!");
        assert!(edited.contains("One owner note") && edited.contains('!'));
        click(&mut h, "Save changes");
        wait_for(&mut h, &edited);
        click(&mut h, "Shared memory");
        assert!(h.query_by_label(&edited).is_none());
        assert!(h.query_by_label("A shared fact").is_some());
        assert!(memory::search(&h.state().store, "owner note").unwrap().is_empty());
        drop(h);
        let mut h = open(tmp.path());
        assert!(h.query_by_label(&edited).is_none(), "private text leaked on reopen");
        click(&mut h, "Private notes");
        wait_for(&mut h, &edited);
        click(&mut h, "Unpin");
        wait_for(&mut h, "Pin");
        click(&mut h, "Forget");
        wait_for(&mut h, "No private notes yet");
        click(&mut h, "Shared memory");
        assert!(h.query_by_label("A shared fact").is_some());
    }

    #[test]
    fn private_notes_load_error_is_retryable_and_returning_starts_in_shared_memory() {
        let tmp = tempfile::tempdir().unwrap();
        let mut h = open(tmp.path());
        memory::private::add(&h.state().store, "Personal preference").unwrap();
        let db = rusqlite::Connection::open(h.state().store.path()).unwrap();
        db.execute_batch("ALTER TABLE anton_notes RENAME TO fixture_unavailable").unwrap();
        click(&mut h, "Private notes");
        wait_for(&mut h, "Could not load private notes. Try refreshing.");
        assert!(h.query_by_label("No private notes yet").is_none());
        db.execute_batch("ALTER TABLE fixture_unavailable RENAME TO anton_notes").unwrap();
        click(&mut h, "Refresh");
        wait_for(&mut h, "Personal preference");
        h.state_mut().route = Route::Home;
        h.run_steps(3);
        h.state_mut().route = Route::Settings(SettingsTab::Memory);
        h.run_steps(3);
        assert!(h.query_by_label("Personal preference").is_none());
        assert!(h.query_by_label("Private notes").is_some());
        assert!(h.query_by_role(Role::MultilineTextInput).is_none());
    }

    #[test]
    fn private_notes_stale_editor_cannot_replace_a_newer_correction() {
        let tmp = tempfile::tempdir().unwrap();
        let mut h = open(tmp.path());
        let original = memory::private::add(&h.state().store, "Earlier text").unwrap();
        click(&mut h, "Private notes");
        wait_for(&mut h, "Earlier text");
        click(&mut h, "Edit");
        let draft = enter(&mut h, "!");
        let corrected = memory::private::correct(
            &h.state().store, &original, "Current note",
        ).unwrap();
        click(&mut h, "Save changes");
        wait_for(&mut h, "Could not save this change. Check the latest note and try again.");
        assert_eq!(h.get_by_role(Role::MultilineTextInput).value().as_deref(), Some(draft.as_str()));
        assert!(h.query_by_label("Current note").is_some());
        assert_eq!(memory::private::all(&h.state().store).unwrap(), [corrected]);
        click(&mut h, "Cancel");
        assert!(h.query_by_label("Save changes").is_none());
    }

    #[test]
    fn private_notes_rejected_writes_keep_the_draft_and_a_retry_uses_the_worker() {
        let tmp = tempfile::tempdir().unwrap();
        let mut h = open(tmp.path());
        click(&mut h, "Private notes");
        wait_for(&mut h, "No private notes yet");
        let db = rusqlite::Connection::open(h.state().store.path()).unwrap();
        db.execute_batch(
            "CREATE TRIGGER reject_note BEFORE INSERT ON anton_notes
             BEGIN SELECT RAISE(ABORT, 'fixture rejected write'); END;"
        ).unwrap();
        let draft = enter(&mut h, "Keep this draft");
        click(&mut h, "Save");
        wait_for(&mut h, "Could not save this change. Check the latest note and try again.");
        assert_eq!(h.get_by_role(Role::MultilineTextInput).value().as_deref(), Some(draft.as_str()));
        db.execute_batch("DROP TRIGGER reject_note; BEGIN IMMEDIATE;").unwrap();
        let start = Instant::now();
        click(&mut h, "Save");
        click(&mut h, "Save");
        let elapsed = start.elapsed();
        db.execute_batch("COMMIT").unwrap();
        eprintln!("Private note with an active writer, two clicks and six frames: {elapsed:?}");
        assert!(elapsed < Duration::from_millis(450), "UI waited for its own writer");
        wait_for(&mut h, &draft);
        assert_eq!(db.query_row("SELECT COUNT(*) FROM anton_notes", [], |row| row.get::<_, i64>(0)).unwrap(), 1);
    }
}
