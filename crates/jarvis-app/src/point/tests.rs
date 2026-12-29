//! No desktop, provider or delivery is involved in choosing a picture's destination.
use super::*;
use jarvis_core::supervisor::Supervisor;

fn thread(dir: &std::path::Path, ctx: &egui::Context) -> (JarvisApp, String) {
    let sup = Supervisor::new(dir.join("jarvis.db"), dir.into(), "fixture".into(), Arc::new(|_| None));
    let mut app = JarvisApp::headless(ctx, dir.into(), sup).unwrap();
    app.new_thread(ctx, None);
    let Route::Team(chat) = app.route.clone() else { panic!("missing fixture thread") };
    (app, chat)
}

#[test]
fn a_failed_new_thread_never_takes_the_open_chat_for_a_picture() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let (mut app, chat) = thread(dir.path(), &ctx);
    app.ui_for(&chat).draft = "Halvskrivet".into();
    open(&mut app, &ctx, RgbImage::new(8, 8));
    let Some(Dialog::Point(view)) = app.dialog.take() else { panic!("missing preview") };
    assert!(view.chat.is_none(), "the old draft rules out using this chat");

    // Keep a stop pending until the next UI poll. Even the broken route cannot dispatch a delivery.
    app.start_snapshot_reader(&ctx).unwrap();
    app.stop(&chat);
    assert!(app.check_stopping(&chat));
    // A regular file cannot hold a new thread's folder. Keep the fixture database open as normal.
    app.data_dir = dir.path().join("not-a-folder");
    std::fs::write(&app.data_dir, b"fixture").unwrap();
    ask(&mut app, &ctx, &view, "Vad är fel här?");
    app.sup.stop_all_and_wait(std::time::Duration::from_secs(5));
    assert!(app.toasts.iter().any(|t| t.kind == crate::app::ToastKind::Error), "missing creation error");
    assert_eq!(app.route, Route::Team(chat.clone()));
    assert!(!app.sending(&chat));
    assert_eq!(app.ui_for(&chat).draft, "Halvskrivet", "the old chat received the new question");
    assert!(!crate::conv::has_crop(&ctx, &chat), "the old chat received the marked picture");
}

#[cfg(windows)]
#[test]
fn escape_does_not_route_the_next_hotkey_picture_to_the_previous_chat() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let (mut app, first) = thread(dir.path(), &ctx);
    let (shortcut, finish_button, hotkey) = screen::Shortcut::fixture();
    app.prefs.point_and_ask = true;
    app.point.shortcut = Some(shortcut);
    start(&mut app, &ctx, &first);
    finish_button(None);
    tick(&mut app, &ctx);
    assert!(app.dialog.is_none());

    app.new_thread(&ctx, None);
    let Route::Team(second) = app.route.clone() else { panic!("missing second thread") };
    assert_ne!(first, second);
    hotkey(RgbImage::new(8, 8));
    tick(&mut app, &ctx);
    let Some(Dialog::Point(view)) = app.dialog.take() else { panic!("missing hotkey preview") };
    assert!(!view.here, "a cancelled button still controls the hotkey destination");
    assert_eq!(view.chat.map(|(chat, _)| chat), Some(second));
}

#[cfg(windows)]
#[test]
fn a_new_button_after_escape_keeps_its_chat_until_the_preview_opens() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let (mut app, first) = thread(dir.path(), &ctx);
    let (shortcut, finish_button, _) = screen::Shortcut::fixture();
    app.prefs.point_and_ask = true;
    app.point.shortcut = Some(shortcut);
    start(&mut app, &ctx, &first);
    finish_button(None);
    tick(&mut app, &ctx);
    assert!(app.dialog.is_none());

    assert!(app.new_thread(&ctx, None));
    let Route::Team(second) = app.route.clone() else { panic!("missing second thread") };
    assert_ne!(first, second);
    start(&mut app, &ctx, &second);
    app.go(Route::Team(first));
    app.dialog = Some(Dialog::Shortcuts);
    finish_button(Some(RgbImage::new(8, 8)));
    tick(&mut app, &ctx);
    assert!(matches!(app.dialog.take(), Some(Dialog::Shortcuts)));
    tick(&mut app, &ctx);
    let Some(Dialog::Point(view)) = app.dialog.take() else { panic!("missing button preview") };
    assert!(view.here, "the owner asked from the second conversation");
    assert_eq!(view.chat.map(|(chat, _)| chat), Some(second));
}
