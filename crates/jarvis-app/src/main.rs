#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

include!("desktop_modules.rs");

use jarvis_core::paths;
use jarvis_core::supervisor::{default_resolver, Supervisor};

fn main() -> eframe::Result<()> {
    // An update checks a copy of the profile with the new program. No window, no agents.
    if let Some(code) = jarvis_core::selfbuild::release::check_argument(std::env::args_os()) {
        std::process::exit(code);
    }
    motion::init();
    let data_dir = paths::data_dir();
    // Before the lock, or the Anton that the script starts would meet this one and leave.
    if being_replaced(&paths::db_path()) { return Ok(()); }
    let _owner = match acquire_desktop(&data_dir, std::time::Duration::from_secs(20)) {
        Ok(Some(file)) => file,
        Ok(None) => return Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::TimedOut => {
            engine::cannot_start(&data_dir, "Anton är redan igång men svarar inte. Han kan hålla på att stängas. Vänta en stund och försök igen. Starta om datorn om det inte hjälper.");
            std::process::exit(1);
        }
        Err(error) => {
            engine::cannot_start(&data_dir, &format!("Kan inte låsa Antons datamapp: {error}"));
            std::process::exit(1);
        }
    };
    engine::start_log(&data_dir);
    let window = std::sync::Arc::new(std::sync::OnceLock::new());
    answer_starts(data_dir.join("anton.activate"), window.clone());
    std::thread::spawn(horizon::warm);
    // First, because the check below can need the room for a copy of the database.
    jarvis_core::profile_backup::daily::remove_unfinished(&data_dir);
    if !data_is_whole(&paths::db_path()) { return Ok(()); }
    let home = data_dir.clone();
    // Before all that writes, so that the owner is asked once and does not wait for each of them.
    match app::open_database(&data_dir) {
        Ok(store) => if let Ok(accounts) = store.accounts() { jarvis_core::providers::forget_inherited_account(&accounts); },
        Err(error) => {
            could_not_start(&home, &format!("{error:#}"));
            std::process::exit(1);
        }
    }
    let waiting = waiting::Waiting::begin(&paths::db_path());
    let sup = Supervisor::new(paths::db_path(), data_dir.clone(), paths::mcp_exe(), default_resolver());
    sup.use_single_voice();
    let _ = jarvis_core::supervisor::recover::TRANSLATE.set(|lang, text| language::Words::new(lang).message(text));
    // If this fails, the engine tries again before anything starts.
    if let Err(e) = sup.recover_before_starts() {
        eprintln!("recover: {e:#}");
    }
    drop(waiting);

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Anton")
            .with_inner_size(window_place::SIZE)
            .with_min_inner_size([980.0, 620.0])
            .with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/jarvis-256.png")).unwrap_or_default()),
        persistence_path: Some(data_dir.join("ui.ron")),
        // Noise dither in the shader: smooth glows without visible steps on big screens.
        dithering: true,
        // The window tests turn on another renderer. Without this, a test build draws in a way that the finished Anton never does.
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    let (opened, before) = (window.clone(), lost_window::lost_at(std::env::args_os()));
    let error = lost_window::error_of(|| eframe::run_native(
        "Anton",
        options,
        Box::new(move |cc| {
            let ctx = cc.egui_ctx.clone();
            let ticker = sup.clone();
            let work = ticker.subscribe_work();
            // The constructor records or clears the host build before any tick.
            let mut app = app::JarvisApp::new(cc, data_dir, sup).map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { format!("{e:#}").into() })?;
            let held = app.held.clone();
            let _ = window.set(Window {
                ctx: cc.egui_ctx.clone(), closing: app.closing.clone(), alive: app.alive.clone(),
                handle: desktop::handle(cc),
            });
            let pulse = std::sync::Arc::new(engine::Pulse::default());
            app.engine = Some(pulse.clone());
            if before.is_some() { app.toast_info(lost_window::STARTED_AGAIN); }
            let mut limits = jarvis_core::resets::Watcher::new(paths::db_path());
            std::thread::spawn(move || loop {
                // A crash or an error ends one step, never the loop.
                let wait = pulse.step(|| {
                    if held.load(std::sync::atomic::Ordering::Acquire) { return Ok(()); }
                    ticker.finish_recovery()?;
                    let ticked = ticker.tick();
                    // Can use up a saved reset, so it also waits until a new version is confirmed.
                    if let Err(e) = limits.poll(&ticker.launched_teams()) {
                        eprintln!("Limits: {e:#}");
                    }
                    ticked
                });
                ctx.request_repaint();
                std::thread::sleep(wait);
                if let Err(std::sync::mpsc::RecvTimeoutError::Disconnected) =
                    work.recv_timeout(std::time::Duration::from_millis(300))
                {
                    break;
                }
            });
            Ok(Box::new(app))
        }),
    ));
    let Some(error) = error else { return Ok(()) };
    eprintln!("The window ended: {error}");
    let opened = opened.get();
    // The next Anton waits for this one, and does not leave because it answers.
    if let Some(window) = opened { window.closing.store(true, std::sync::atomic::Ordering::Release); }
    // The script of an update goes back to the old version by itself.
    let now = jarvis_core::model::now_ms();
    let mut told = lost_window::told(error, opened.is_some() && !on_trial(), before, now);
    if told.is_none() {
        told = lost_window::start_again(now).err().map(|e| e.to_string());
    }
    let Some(told) = told else { return Ok(()) };
    could_not_start(&home, &told);
    std::process::exit(1);
}

/// An update has started this version to see that it works.
fn on_trial() -> bool {
    app::install_dir().is_some_and(|dir| dir.join("jarvis.exe.verifying").is_file())
}

fn could_not_start(home: &std::path::Path, error: &str) {
    // A window here would keep a failed update open, and the way back waits for it to close.
    if on_trial() {
        eprintln!("Could not start: {error}");
    } else {
        engine::cannot_start(home, error);
    }
}

/// The script of an update is still changing files. It starts Anton by itself in a moment.
fn being_replaced(db: &std::path::Path) -> bool {
    use jarvis_core::selfbuild::release::{started, Start};
    app::install_dir().is_some_and(|dir| started(db, &dir) == Start::Watched && !dir.join("jarvis.exe.verifying").is_file())
}

/// An update that was cut off is finished or reversed before anything reads the profile, and a
/// missing profile is never replaced by an empty one. False means that Anton must close.
fn data_is_whole(db: &std::path::Path) -> bool {
    use jarvis_core::selfbuild::release::{adopt, go_on, lost, recover, started, Start};
    let dialog = |text: &'static str, path: &std::path::Path| {
        let language = jarvis_core::store::Store::open_reader(db, std::time::Duration::from_secs(1))
            .map(|s| jarvis_core::prefs::Prefs::load(&s)).unwrap_or_default().ui_language;
        rfd::MessageDialog::new().set_level(rfd::MessageLevel::Warning).set_title("Anton")
            .set_description(language::Words::new(&language).text(text).replace("{path}", &path.display().to_string()))
    };
    if let Some(install) = app::install_dir().filter(|dir| started(db, dir) == Start::Interrupted) {
        match recover(db, &install) {
            // The script starts Anton again when it is done.
            Ok(true) => return false,
            Ok(false) => {}
            Err(e) => {
                eprintln!("Återställning: {e:#}");
                dialog(app::NO_WAY_BACK, db).show();
                return false;
            }
        }
    }
    if being_replaced(db) { return false; }
    match lost(db) {
        Some(kept) => {
            let answer = dialog("Anton's data file is missing, so he stopped instead of starting empty. A copy is here: {path}\n\nDo you want to use the copy? If you choose No, Anton closes and changes nothing. To start empty, move the copy to another folder first.", &kept)
                .set_buttons(rfd::MessageButtons::YesNo).show();
            if answer != rfd::MessageDialogResult::Yes { return false; }
            let back = adopt(db, &kept, app::install_dir().as_deref());
            if let Err(e) = &back {
                eprintln!("Återställning: {e:#}");
                dialog(app::NO_WAY_BACK, &kept).show();
            }
            back.is_ok()
        }
        None => {
            if !database_is_sound(db) { return false; }
            if let Some(Err(e)) = app::install_dir().map(|dir| go_on(db, &dir)) {
                eprintln!("Återställning: {e:#}");
            }
            true
        }
    }
}

/// A damaged database is offered its newest good copy. False means that Anton must close.
fn database_is_sound(db: &std::path::Path) -> bool {
    use jarvis_core::profile_backup::rescue::{is_disk_full, settle, Say};
    // An update on trial goes back by itself, and nobody may wait for an answer.
    if on_trial() { return true; }
    let folder = db.parent().unwrap_or(db).display().to_string();
    let mut language = jarvis_core::prefs::Prefs::default().ui_language;
    let mut waiting = waiting::Waiting::begin(db);
    settle(db, app::build_commit(), |say| {
        waiting.hide();
        // The damaged database cannot always tell which language the owner reads.
        if let Say::Offer { copy, .. } = &say {
            if let Ok(s) = jarvis_core::store::Store::open_reader(&copy.file(), std::time::Duration::from_secs(1)) {
                language = jarvis_core::prefs::Prefs::load(&s).ui_language;
            }
        }
        let words = language::Words::new(&language);
        let (text, buttons) = match say {
            Say::Offer { copy, usable } => (words.text(if usable {
                "Some of Anton's database is damaged, and his last start failed because of it. The newest good copy is from {day}.\n\nDo you want to use it? What was added after that is not in the copy. The old files are kept. If you choose No, Anton goes on with the database as it is."
            } else {
                "Anton's database is damaged, empty or missing. The newest good copy is from {day}.\n\nDo you want to use it? What was added after that is not in the copy. The old files are kept. If you choose No, Anton closes and changes nothing. To start empty, first move the copies to another folder. They are here: {path}"
            })
                .replace("{day}", &chrono::DateTime::<chrono::Local>::from(copy.made).format("%Y-%m-%d %H:%M").to_string())
                + &copy.unread.as_ref().map(|name| format!("\n\n{}", words.text("A newer copy could not be read: {name}").replace("{name}", name))).unwrap_or_default(),
                rfd::MessageButtons::YesNo),
            Say::NoCopy => (words.text("Anton's database is damaged, empty or missing, and there is no good copy of it. Nothing has been deleted. The files are here: {path}\n\nTo start empty, first move the files whose names begin with jarvis.db to another folder.").to_owned(), rfd::MessageButtons::Ok),
            Say::Failed(e) if is_disk_full(&e) => (format!("{}\n\n{}", words.text("Anton cannot open its database. Nothing is deleted."),
                words.text("The disk is full. Free up space.")), rfd::MessageButtons::Ok),
            Say::Failed(e) => (words.text("The copy could not be put in place. Nothing has been deleted. Restart the computer and open Anton again.\n\n{reason}")
                .replace("{reason}", &format!("{e:#}")), rfd::MessageButtons::Ok),
        };
        eprintln!("Databas: {text}");
        rfd::MessageDialog::new().set_level(rfd::MessageLevel::Warning).set_title("Anton")
            .set_description(text.replace("{path}", &folder)).set_buttons(buttons).show() == rfd::MessageDialogResult::Yes
    })
}

#[test]
fn unfinished_copies_are_removed_before_a_new_one_is_made() {
    let startup = include_str!("main.rs").split_once("eframe::run_native(").unwrap().0;
    let before_check = startup.split_once("if !data_is_whole(").unwrap().0;
    assert!(before_check.contains("daily::remove_unfinished("), "a full disk would never get its room back");
}

#[test]
fn a_start_in_the_middle_of_an_update_never_takes_the_lock() {
    let startup = include_str!("main.rs").split_once("engine::start_log(").unwrap().0;
    assert!(startup.split_once("acquire_desktop(").unwrap().0.contains("if being_replaced("));
}

#[test]
fn the_owner_is_asked_about_a_held_database_before_anything_waits_for_it() {
    let startup = include_str!("main.rs").split_once("eframe::run_native(").unwrap().0;
    let before_work = startup.split_once("Supervisor::new(").unwrap().0;
    assert!(before_work.contains("app::open_database("));
    assert!(startup.contains("sup.recover_before_starts()"), "agents could start beside their old processes");
}

#[test]
fn desktop_registers_its_release_before_starting_the_ticker() {
    // The worker can tick immediately on spawn. Check the real desktop
    // entry point without opening a window, restoring teams or using accounts.
    let startup = include_str!("main.rs").split_once("eframe::run_native(").unwrap().1;
    let before_spawn = startup.split_once("std::thread::spawn(").unwrap().0;
    assert!(
        before_spawn.contains("app::JarvisApp::new("),
        "The first tick could inherit the previous desktop's running build"
    );
}

/// What a second start brings forward.
struct Window {
    ctx: egui::Context,
    closing: std::sync::Arc<std::sync::atomic::AtomicBool>,
    alive: std::sync::Arc<std::sync::Mutex<std::time::Instant>>,
    handle: Option<isize>,
}

impl Window {
    /// Once Anton closes, the one that waits is to start and not to leave. And a window that hangs
    /// cannot come forward, so the owner has to be told.
    fn answers(&self) -> bool {
        if self.closing.load(std::sync::atomic::Ordering::Acquire) { return false; }
        self.alive.lock().unwrap().elapsed() < std::time::Duration::from_secs(30)
            || self.handle.is_some_and(desktop::takes_messages)
    }
}

/// Tells a second start that this Anton lives, also before the window is open and while the
/// engine works on something long.
fn answer_starts(request: std::path::PathBuf, window: std::sync::Arc<std::sync::OnceLock<Window>>) {
    std::thread::spawn(move || loop {
        let window = window.get();
        if request.exists() && window.is_none_or(Window::answers) {
            match (std::fs::remove_file(&request), window) {
                (Ok(()), Some(Window { ctx, .. })) => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    ctx.request_repaint();
                }
                (Ok(()), None) => {}
                (Err(e), _) => eprintln!("Aktivering: {e}"),
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
    });
}

/// Hold an OS lock through shutdown. A crash releases it without stale PID checks. None means
/// that a living Anton has seen the request and brings its window forward. One that closes does
/// not answer, and then this one waits for the lock and starts.
fn acquire_desktop(dir: &std::path::Path, patience: std::time::Duration) -> std::io::Result<Option<std::fs::File>> {
    use std::fs::{File, TryLockError};
    use std::io::ErrorKind;
    std::fs::create_dir_all(dir)?;
    let owner = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("anton.lock"))?;
    match owner.try_lock() {
        Ok(()) => return Ok(Some(owner)),
        Err(TryLockError::WouldBlock) => {}
        Err(TryLockError::Error(e)) => return Err(e),
    }
    let request = dir.join("anton.activate");
    if let Err(e) = File::create_new(&request) {
        if e.kind() != ErrorKind::AlreadyExists { return Err(e); }
    }
    let start = std::time::Instant::now();
    loop {
        match owner.try_lock() {
            Ok(()) => {
                let _ = std::fs::remove_file(&request);
                return Ok(Some(owner));
            }
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(e)) => return Err(e),
        }
        if matches!(request.try_exists(), Ok(false)) { return Ok(None); }
        if start.elapsed() >= patience { return Err(ErrorKind::TimedOut.into()); }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[cfg(test)]
mod second_start_tests {
    use super::acquire_desktop;
    use std::io::ErrorKind;
    use std::time::Duration;

    /// Waits until the second start has asked for the window.
    fn asked(dir: &std::path::Path) -> std::path::PathBuf {
        let request = dir.join("anton.activate");
        let until = std::time::Instant::now() + Duration::from_secs(20);
        while !request.exists() {
            assert!(std::time::Instant::now() < until, "the second start never asked");
            std::thread::sleep(Duration::from_millis(5));
        }
        request
    }

    #[test]
    fn a_start_while_the_old_anton_closes_waits_and_then_starts() {
        let dir = tempfile::tempdir().unwrap();
        let old = acquire_desktop(dir.path(), Duration::ZERO).unwrap().unwrap();
        let home = dir.path().to_owned();
        let second = std::thread::spawn(move || acquire_desktop(&home, Duration::from_secs(60)));
        asked(dir.path());
        drop(old);
        assert!(second.join().unwrap().unwrap().is_some(), "Anton did not come back");
        assert!(!dir.path().join("anton.activate").exists());
    }

    #[test]
    fn a_start_beside_a_living_anton_leaves_when_he_has_answered() {
        let dir = tempfile::tempdir().unwrap();
        let _old = acquire_desktop(dir.path(), Duration::ZERO).unwrap().unwrap();
        let home = dir.path().to_owned();
        let second = std::thread::spawn(move || acquire_desktop(&home, Duration::from_secs(60)));
        std::fs::remove_file(asked(dir.path())).unwrap();
        assert!(second.join().unwrap().unwrap().is_none(), "two at the same time");
    }

    #[test]
    fn anton_answers_before_his_window_is_open_and_never_while_he_closes() {
        use std::sync::{Arc, OnceLock};
        let dir = tempfile::tempdir().unwrap();
        let _old = acquire_desktop(dir.path(), Duration::ZERO).unwrap().unwrap();
        super::answer_starts(dir.path().join("anton.activate"), Arc::new(OnceLock::new()));
        assert!(acquire_desktop(dir.path(), Duration::from_secs(60)).unwrap().is_none(), "he did not answer");

        let dir = tempfile::tempdir().unwrap();
        let _old = acquire_desktop(dir.path(), Duration::ZERO).unwrap().unwrap();
        super::answer_starts(dir.path().join("anton.activate"), window(true, Duration::ZERO));
        let second = acquire_desktop(dir.path(), Duration::from_secs(1));
        assert_eq!(second.unwrap_err().kind(), ErrorKind::TimedOut, "the second start left although nobody stays");
    }

    /// A window that has been still for that long.
    fn window(closing: bool, still: Duration) -> std::sync::Arc<std::sync::OnceLock<super::Window>> {
        std::sync::Arc::new(std::sync::OnceLock::from(super::Window {
            ctx: egui::Context::default(),
            closing: std::sync::Arc::new(closing.into()),
            alive: std::sync::Arc::new(std::sync::Mutex::new(std::time::Instant::now() - still)),
            handle: None,
        }))
    }

    #[test]
    fn a_window_that_hangs_does_not_answer_until_it_draws_again() {
        let dir = tempfile::tempdir().unwrap();
        let _old = acquire_desktop(dir.path(), Duration::ZERO).unwrap().unwrap();
        let window = window(false, Duration::from_secs(31));
        super::answer_starts(dir.path().join("anton.activate"), window.clone());
        let second = acquire_desktop(dir.path(), Duration::from_secs(1));
        assert_eq!(second.unwrap_err().kind(), ErrorKind::TimedOut, "the owner sees nothing happen and no reason");
        *window.get().unwrap().alive.lock().unwrap() = std::time::Instant::now();
        assert!(acquire_desktop(dir.path(), Duration::from_secs(20)).unwrap().is_none());
    }

    #[test]
    fn a_start_beside_an_anton_that_never_answers_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let _old = acquire_desktop(dir.path(), Duration::ZERO).unwrap().unwrap();
        assert_eq!(acquire_desktop(dir.path(), Duration::ZERO).unwrap_err().kind(), ErrorKind::TimedOut);
    }
}
