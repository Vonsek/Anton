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
