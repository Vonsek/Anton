#[cfg(test)]
mod tests {
    use crate::app::{JarvisApp, ToastKind};
    use egui::accesskit::Role;
    use egui_kittest::{kittest::Queryable, Harness};
    use jarvis_core::{memory, supervisor::Supervisor};
    use rusqlite::Connection;
    use std::{
        path::Path,
        sync::{mpsc, Arc},
        thread,
        time::{Duration, Instant},
    };

    type Page = Harness<'static, JarvisApp>;

    fn open(dir: &Path, notes: &[&str]) -> Page {
        let sup = Supervisor::new(
            dir.join("jarvis.db"),
            dir.to_owned(),
            "fixture".into(),
            Arc::new(|_| None),
        );
        let mut app = JarvisApp::headless(&egui::Context::default(), dir.to_owned(), sup).unwrap();
        app.prefs.ui_language = "en".into();
        for note in notes {
            assert!(memory::remember(&app.store, note, "lead").unwrap());
        }
        let mut page = Harness::builder()
            .with_size(egui::vec2(830., 850.))
            .with_context_setup(crate::theme::install)
            .build_ui_state(|ui, app| super::super::memory(app, ui), app);
        page.run_steps(3);
        page
    }

    fn click(page: &mut Page, label: &str) {
        page.get_by_label(label).click();
        page.run_steps(3);
    }

    fn feedback(page: &mut Page, expected: ToastKind) {
        let deadline = Instant::now() + Duration::from_secs(8);
        while page.state().toasts.is_empty() {
            assert!(Instant::now() < deadline, "Missing shared memory feedback");
            page.step();
            thread::sleep(Duration::from_millis(2));
        }
        let feedback = std::mem::take(&mut page.state_mut().toasts);
        assert_eq!(feedback.len(), 1);
        assert!(
            feedback[0].kind == expected,
            "Unexpected shared memory feedback: {}",
            feedback[0].text
        );
        page.run_steps(3);
    }

    fn edit_first(page: &mut Page, original: &str) -> String {
        page.get_all_by_label("Rätta").next().unwrap().click();
        page.run_steps(3);
        page.get_all_by_role(Role::TextInput)
            .find(|node| node.value().as_deref() == Some(original))
            .unwrap()
            .focus();
        page.run_steps(2);
        page.input_mut().events.push(egui::Event::Text("!".into()));
        page.run_steps(3);
        page.get_all_by_role(Role::TextInput)
            .filter_map(|node| node.value())
            .find(|value| value.contains(original) && value.contains('!'))
            .unwrap()
    }

    fn click_with_writer(page: &mut Page, label: &str) {
        let db = Connection::open(page.state().store.path()).unwrap();
        db.execute_batch("BEGIN IMMEDIATE").unwrap();
        let (release, held) = mpsc::channel();
        let writer = thread::spawn(move || {
            // Release early only after the UI has handled the click. The timeout
            // lets a blocking implementation return so the test can explain why.
            let responsive = held.recv_timeout(Duration::from_secs(2)).is_ok();
            db.execute_batch("COMMIT").unwrap();
            responsive
        });
        let start = Instant::now();
        click(page, label);
        let elapsed = start.elapsed();
        let sent = release.send(()).is_ok();
        let responsive = writer.join().unwrap();
        eprintln!("Shared memory, {label} and three UI steps with a writer: {elapsed:?}");
        assert!(
            sent && responsive,
            "{label} blocked on the profile writer for {elapsed:?}"
        );
        assert!(
            page.state().toasts.is_empty(),
            "Reported success before the transaction could commit"
        );
        feedback(page, ToastKind::Ok);
    }

    #[test]
    fn shared_owner_writes_do_not_wait_for_profile_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let mut page = open(tmp.path(), &["Original rule"]);
        click_with_writer(&mut page, "Fäst");
        assert!(memory::all(&page.state().store).unwrap()[0].pinned);
        click_with_writer(&mut page, "Lös upp");
        assert!(!memory::all(&page.state().store).unwrap()[0].pinned);
        let draft = edit_first(&mut page, "Original rule");
        click_with_writer(&mut page, "Spara");
        assert_eq!(memory::all(&page.state().store).unwrap()[0].text, draft);
        click_with_writer(&mut page, "Glöm");
        assert!(memory::all(&page.state().store).unwrap().is_empty());
    }

    #[test]
    fn shared_stale_correction_keeps_newer_text_and_owner_draft() {
        let tmp = tempfile::tempdir().unwrap();
        let mut page = open(tmp.path(), &["Earlier guidance"]);
        let original = memory::all(&page.state().store).unwrap().remove(0);
        let draft = edit_first(&mut page, &original.text);
        assert!(memory::correct(
            &page.state().store,
            &original.id,
            "Current guidance",
            "user"
        )
        .unwrap());
        page.run_steps(3);
        click(&mut page, "Spara");
        feedback(&mut page, ToastKind::Error);
        assert_eq!(
            memory::all(&page.state().store).unwrap()[0].text,
            "Current guidance"
        );
        assert!(page
            .get_all_by_role(Role::TextInput)
            .any(|node| node.value().as_deref() == Some(draft.as_str())));
    }

    #[test]
    fn shared_ignored_pin_and_forget_are_not_reported_as_success() {
        let tmp = tempfile::tempdir().unwrap();
        let mut page = open(tmp.path(), &["This row stays"]);
        let db = Connection::open(page.state().store.path()).unwrap();
        db.execute_batch("CREATE TRIGGER ignore_change BEFORE UPDATE ON memories BEGIN SELECT RAISE(IGNORE); END;").unwrap();
        for label in ["Fäst", "Glöm"] {
            click(&mut page, label);
            feedback(&mut page, ToastKind::Error);
            assert!(!memory::all(&page.state().store).unwrap()[0].pinned);
        }
    }

    #[test]
    fn shared_forget_preserves_another_open_draft() {
        let tmp = tempfile::tempdir().unwrap();
        let mut page = open(tmp.path(), &["Remove this fact", "Keep this rule"]);
        let draft = edit_first(&mut page, "Keep this rule");
        page.get_all_by_label("Glöm").nth(1).unwrap().click();
        page.run_steps(3);
        feedback(&mut page, ToastKind::Ok);
        let rows = memory::all(&page.state().store).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].text, "Keep this rule");
        assert!(page
            .get_all_by_role(Role::TextInput)
            .any(|node| node.value().as_deref() == Some(draft.as_str())));
    }
}
