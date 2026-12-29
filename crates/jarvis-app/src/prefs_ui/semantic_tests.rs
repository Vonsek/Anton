//! Drive the real settings page without a native picker, a model or a running agent.
use crate::app::{JarvisApp, Route, SettingsTab};
use egui::accesskit::{Role, Toggled};
use egui_kittest::{kittest::{NodeT, Queryable}, Harness};
use jarvis_core::{store::Store, supervisor::Supervisor};
use std::{cell::{Cell, RefCell}, path::{Path, PathBuf}, sync::{mpsc, Arc}};

const KEY: &str = "local_semantic_memory_v1";
const LABEL: &str = "Find earlier answers by meaning";
const CHECKING: &str = "Checking model files…";
const INVALID: &str = "The model could not be verified. Choose another folder or try again.";
const PAUSED: &str = "Paused while project advice is off.";
type Window = Harness<'static, JarvisApp>;
type Commit = Box<dyn FnOnce(&Store) -> anyhow::Result<()> + Send>;

// Hold the worker's reply until the test decides to deliver it. A disconnected
// channel proves a cancelled request cannot commit, even if it later succeeds.
thread_local! {
    pub(super) static LAST_PRESENCE: Cell<Option<bool>> = const { Cell::new(None) };
    pub(super) static HINT_CHECKED: Cell<Option<mpsc::Sender<()>>> = const { Cell::new(None) };
    static CHOICE: Cell<Option<PathBuf>> = const { Cell::new(None) };
    static INSTALL: Cell<Option<PathBuf>> = const { Cell::new(None) };
    static STARTED_IN: Cell<Option<Option<PathBuf>>> = const { Cell::new(None) };
    static REPLY: Cell<Option<Box<dyn FnOnce(bool) -> bool>>> = const { Cell::new(None) };
    static COMMITS: RefCell<Vec<(PathBuf, PathBuf)>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn pick_folder() -> Option<PathBuf> { CHOICE.take() }

pub(super) fn install_dir() -> Option<PathBuf> { INSTALL.take() }

pub(super) fn pick_folder_at(initial: Option<&Path>) -> Option<PathBuf> {
    STARTED_IN.set(Some(initial.map(Path::to_owned)));
    pick_folder()
}

// Record the foreground save call without constructing a verified token or enabling a real model.
pub(super) fn defer(folder: PathBuf, send: mpsc::Sender<anyhow::Result<Commit>>) {
    REPLY.set(Some(Box::new(move |valid| {
        let result: anyhow::Result<Commit> = if valid {
            Ok(Box::new(move |store| {
                COMMITS.with_borrow_mut(|calls| calls.push((store.path().to_owned(), folder)));
                Ok(())
            }))
        } else {
            Err(anyhow::anyhow!("invalid fixture"))
        };
        send.send(result).is_ok()
    })));
}

fn fail_check() -> bool { REPLY.take().expect("model check did not start")(false) }
fn pass_check() -> bool { REPLY.take().expect("model check did not start")(true) }

fn open(dir: &Path, language: &str, advice: bool, setting: &str) -> Window {
    COMMITS.with_borrow_mut(Vec::clear);
    let sup = Supervisor::new(dir.join("jarvis.db"), dir.to_owned(), "fixture".into(), Arc::new(|_| None));
    let mut app = JarvisApp::headless(&egui::Context::default(), dir.to_owned(), sup).unwrap();
    app.prefs.ui_language = language.into();
    app.prefs.project_advice = advice;
    assert!(app.save_prefs());
    app.store.set_meta(KEY, setting).unwrap();
    app.route = Route::Settings(SettingsTab::Memory);
    let mut h = Harness::builder().with_size(egui::vec2(830., 850.))
        .with_context_setup(crate::theme::install)
        .build_ui_state(|ui, app: &mut JarvisApp| {
            crate::language::set_current(crate::language::Words::new(&app.prefs.ui_language));
            if app.route == Route::Settings(SettingsTab::Memory) { super::memory(app, ui); }
        }, app);
    h.run_steps(4);
    h
}

fn button(h: &mut Window, name: &str) {
    h.get_by_role_and_label(Role::Button, name).click();
    h.run_steps(3);
}

fn start(h: &mut Window, dir: &Path) {
    CHOICE.set(Some(dir.join("synthetic model")));
    h.get_by_role_and_label(Role::CheckBox, LABEL).focus();
    h.run_steps(2);
    h.key_press(egui::Key::Space);
    h.run_steps(3);
    assert!(pick_folder().is_none(), "activation did not offer a folder");
    assert!(h.query_by_label(CHECKING).is_some());
    assert_eq!(h.state().store.read_meta(KEY).unwrap().as_deref(), Some("off"));
}

#[test]
fn memory_setting_is_named_in_both_languages_and_on_both_tabs() {
    for (language, name, private) in [
        ("en", LABEL, "Private notes"),
        ("sv", "Hitta svar på liknande frågor", "Privata anteckningar"),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let mut h = open(tmp.path(), language, true, "off");
        h.set_size(egui::vec2(410., 760.));
        h.run_steps(4);
        let switch = h.get_by_role_and_label(Role::CheckBox, name);
        assert_eq!(switch.accesskit_node().toggled(), Some(Toggled::False));
        assert!(h.ctx.content_rect().contains_rect(switch.rect()));
        if language == "en" {
            assert!(h.query_by_label_contains("Compare short questions in the main chat on this computer.").is_some());
            assert!(h.query_by_label_contains("Selected excerpts can be sent to your chat service.").is_some());
        }
        h.get_by_role_and_label(Role::RadioButton, private).click();
        h.run_steps(3);
        assert!(h.query_by_role_and_label(Role::CheckBox, name).is_some());
    }
}

#[test]
fn current_success_commits_once_to_the_selected_profile() {
    let tmp = tempfile::tempdir().unwrap();
    let mut h = open(tmp.path(), "en", true, "off");
    start(&mut h, tmp.path());
    assert!(pass_check());
    assert!(COMMITS.with_borrow(Vec::is_empty), "the worker committed without a UI decision");
    h.run_steps(8);
    let expected = (h.state().store.path().to_owned(), tmp.path().join("synthetic model"));
    COMMITS.with_borrow(|calls| assert_eq!(calls.as_slice(), &[expected]));
    assert!(h.query_by_label(CHECKING).is_none());
    assert!(h.query_by_label(INVALID).is_none());
}

#[test]
fn success_waiting_for_the_ui_cannot_override_an_external_off() {
    let tmp = tempfile::tempdir().unwrap();
    let old = tmp.path().join("unplugged");
    let mut h = open(tmp.path(), "en", true, old.to_str().unwrap());
    wait_for_missing_folder(&mut h);
    CHOICE.set(Some(tmp.path().join("new model")));
    button(&mut h, "Choose model folder");
    assert!(h.query_by_label(CHECKING).is_some());
    assert!(pass_check());
    let other = Store::open(h.state().store.path()).unwrap();
    other.set_meta(KEY, "off").unwrap();
    h.run_steps(8);
    assert!(COMMITS.with_borrow(Vec::is_empty), "a newer opt-out lost to an old verification");
    assert_eq!(other.read_meta(KEY).unwrap().as_deref(), Some("off"));
    assert!(h.query_by_label(CHECKING).is_none());
    assert_eq!(h.get_by_role_and_label(Role::CheckBox, LABEL).accesskit_node().toggled(), Some(Toggled::False));
}

#[test]
fn pressing_cancel_with_success_already_queued_prevents_the_save() {
    let tmp = tempfile::tempdir().unwrap();
    let mut h = open(tmp.path(), "en", true, "off");
    start(&mut h, tmp.path());
    let pos = h.get_by_role_and_label(Role::Button, "Cancel").rect().center();
    assert!(pass_check());
    for pressed in [true, false] {
        h.input_mut().events.push(egui::Event::PointerMoved(pos));
        h.input_mut().events.push(egui::Event::PointerButton {
            pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE,
        });
        h.step();
        assert!(COMMITS.with_borrow(Vec::is_empty), "the queued result beat Cancel");
    }
    h.run_steps(3);
    assert!(COMMITS.with_borrow(Vec::is_empty));
    assert!(h.query_by_label(CHECKING).is_none());
    assert_eq!(h.state().store.read_meta(KEY).unwrap().as_deref(), Some("off"));
}

#[test]
fn cancelling_verification_drops_late_replies_and_retry_requires_a_new_check() {
    let tmp = tempfile::tempdir().unwrap();
    let mut h = open(tmp.path(), "en", true, "off");
    start(&mut h, tmp.path());
    button(&mut h, "Cancel");
    assert!(!fail_check(), "cancel left a live verification request");
    assert!(h.query_by_label(CHECKING).is_none());
    start(&mut h, tmp.path());
    assert!(fail_check());
    h.run_steps(3);
    assert!(h.query_by_label(INVALID).is_some());
    assert!(h.query_by_role_and_label(Role::Button, "Choose model folder").is_some());
    button(&mut h, "Try again");
    assert!(h.query_by_label(CHECKING).is_some());
    h.state_mut().prefs.project_advice = false;
    h.run_steps(3);
    assert!(!fail_check(), "disabling advice left a live verification request");
    assert!(h.query_by_label(PAUSED).is_some());
    assert_eq!(h.state().store.read_meta(KEY).unwrap().as_deref(), Some("off"));
}

#[test]
fn returning_to_external_advice_pause_cancels_verification_and_preserves_unsaved_text() {
    use jarvis_core::prefs::Prefs;
    let tmp = tempfile::tempdir().unwrap();
    let mut h = open(tmp.path(), "en", true, "off");
    start(&mut h, tmp.path());
    h.state_mut().prefs.house_rules = "unsaved draft".into();
    h.state_mut().save_prefs_soon();
    h.input_mut().focused = false;
    h.step();
    let other = Store::open(h.state().store.path()).unwrap();
    Prefs::change(&other, |prefs| prefs.project_advice = false).unwrap();
    h.input_mut().focused = true;
    h.run_steps(3);
    assert!(h.query_by_label(PAUSED).is_some(), "external pause was not shown on return");
    assert!(h.get_by_role_and_label(Role::CheckBox, LABEL).accesskit_node().is_disabled());
    assert!(!pass_check(), "external pause left verification connected");
    assert!(!h.state().prefs.project_advice);
    assert_eq!(h.state().prefs.house_rules, "unsaved draft");
    assert_ne!(Prefs::read(&other).unwrap().house_rules, "unsaved draft");
    assert_eq!(other.read_meta(KEY).unwrap().as_deref(), Some("off"));
    h.input_mut().focused = false;
    h.step();
    Prefs::change(&other, |prefs| prefs.project_advice = true).unwrap();
    h.input_mut().focused = true;
    h.run_steps(3);
    assert!(h.query_by_label(PAUSED).is_none());
    assert!(!h.get_by_role_and_label(Role::CheckBox, LABEL).accesskit_node().is_disabled());
    assert!(h.state_mut().save_prefs());
    let saved = Prefs::read(&other).unwrap();
    assert!(saved.project_advice);
    assert_eq!(saved.house_rules, "unsaved draft");
}

#[test]
fn unreadable_advice_on_focus_return_cannot_offer_activation() {
    let tmp = tempfile::tempdir().unwrap();
    let mut h = open(tmp.path(), "en", true, "off");
    h.input_mut().focused = false;
    h.step();
    let other = Store::open(h.state().store.path()).unwrap();
    let invalid = r#"{"project_advice":"unknown","ui_language":"en"}"#;
    other.set_meta("prefs", invalid).unwrap();
    h.input_mut().focused = true;
    h.run_steps(3);
    assert!(h.get_by_role_and_label(Role::CheckBox, LABEL).accesskit_node().is_disabled());
    assert_eq!(other.read_meta("prefs").unwrap().as_deref(), Some(invalid));
}

#[test]
fn returning_to_memory_does_not_wait_for_an_exclusive_profile_writer() {
    use std::time::{Duration, Instant};
    let tmp = tempfile::tempdir().unwrap();
    let mut h = open(tmp.path(), "en", true, "off");
    // A rollback journal makes an exclusive writer block both permission and model reads.
    let profile = tmp.path().join("locked.db");
    let seed = Store::open(&profile).unwrap();
    seed.set_meta(KEY, "off").unwrap();
    drop(seed);
    let db = rusqlite::Connection::open(&profile).unwrap();
    let journal: String = db.query_row("PRAGMA journal_mode=DELETE", [], |row| row.get(0)).unwrap();
    assert_eq!(journal, "delete");
    let timeout = Duration::from_secs(10);
    h.state_mut().store = Store::open_reader(&profile, timeout).unwrap();
    h.state_mut().store.wait_at_most(Some(timeout));
    h.run_steps(3);
    start(&mut h, tmp.path());
    h.input_mut().focused = false;
    h.step();
    db.execute_batch("BEGIN EXCLUSIVE").unwrap();
    db.execute("INSERT OR REPLACE INTO meta(key,value) VALUES ('prefs', ?1)",
        [r#"{"project_advice":false,"ui_language":"en"}"#]).unwrap();
    let (release, held) = mpsc::channel();
    let writer = std::thread::spawn(move || {
        let frame_finished = held.recv_timeout(Duration::from_secs(2)).is_ok();
        db.execute_batch("COMMIT").unwrap();
        frame_finished
    });
    h.input_mut().focused = true;
    let start = Instant::now();
    h.run_steps(2);
    let elapsed = start.elapsed();
    let released = release.send(()).is_ok();
    let before_commit = writer.join().unwrap();
    eprintln!("Two Memory frames on focus return during exclusive write: {elapsed:?}");
    assert!(released && before_commit, "focus refresh waited for the exclusive writer");
    assert_eq!(h.state_mut().store.wait_at_most(Some(timeout)), Some(timeout));
    assert!(h.query_by_label("Could not read status from the database right now.").is_some());
    assert!(h.query_by_role_and_label(Role::Button, "Off").is_some());
    assert!(!pass_check(), "a locked profile kept an old verification alive");
    button(&mut h, "Refresh");
    assert!(h.query_by_label(PAUSED).is_some());
    assert_eq!(h.state().store.read_meta(KEY).unwrap().as_deref(), Some("off"));
}

#[test]
fn leaving_memory_settings_discards_the_in_flight_choice() {
    let tmp = tempfile::tempdir().unwrap();
    let mut h = open(tmp.path(), "en", true, "off");
    start(&mut h, tmp.path());
    h.state_mut().route = Route::Home;
    h.run_steps(3);
    h.state_mut().route = Route::Settings(SettingsTab::Memory);
    h.run_steps(3);
    assert!(!fail_check(), "a previous visit still had a live verification request");
    assert!(h.query_by_label(CHECKING).is_none());
    assert_eq!(h.state().store.read_meta(KEY).unwrap().as_deref(), Some("off"));
}

fn wait_for_missing_folder(h: &mut Window) {
    let guidance = "Model files are missing. Reconnect the drive or choose another folder.";
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while h.query_by_label(guidance).is_none() {
        assert!(std::time::Instant::now() < deadline, "missing folder recovery guidance");
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

// Matching lengths but invalid contents. These placeholders can pass only the metadata check.
fn model_placeholders(folder: &Path) {
    std::fs::create_dir_all(folder).unwrap();
    for (name, size) in [
        ("onnxruntime.dll", 20_602_168),
        ("sentencepiece.bpe.model", 5_069_051),
        ("minilm.onnx", 118_412_398),
    ] {
        std::fs::File::create(folder.join(name)).unwrap().set_len(size).unwrap();
    }
}

#[test]
fn adjacent_installation_only_suggests_a_folder_and_never_activates_it() {
    use std::os::windows::fs::OpenOptionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let install = tmp.path().join("Anton");
    let folder = tmp.path().join("Anton-models").join("MiniLM");
    model_placeholders(&folder);
    // Keep file contents inaccessible for the whole visit. Names and lengths remain available.
    let _locked = ["onnxruntime.dll", "sentencepiece.bpe.model", "minilm.onnx"].map(|name| {
        std::fs::File::options().read(true).share_mode(0).open(folder.join(name)).unwrap()
    });
    INSTALL.set(Some(install));
    let mut h = open(tmp.path(), "en", true, "off");
    assert!(install_dir().is_none(), "visiting Memory did not request a folder hint");
    // The first click may outrun the background metadata check. Dismiss and try again.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        STARTED_IN.set(None);
        h.get_by_role_and_label(Role::CheckBox, LABEL).click();
        h.run_steps(3);
        assert!(h.query_by_label(CHECKING).is_none());
        assert!(REPLY.take().is_none(), "the suggestion triggered verification");
        assert!(COMMITS.with_borrow(Vec::is_empty));
        assert_eq!(h.state().store.read_meta(KEY).unwrap().as_deref(), Some("off"));
        let initial = STARTED_IN.take().expect("the folder chooser did not open");
        if initial.as_ref() == Some(&folder) { break; }
        assert_eq!(initial, None, "unexpected initial directory");
        assert!(std::time::Instant::now() < deadline, "adjacent folder never offered");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

#[test]
fn picker_hint_tracks_installation_and_removal_on_focus_return() {
    let tmp = tempfile::tempdir().unwrap();
    let install = tmp.path().join("Anton");
    let folder = tmp.path().join("Anton-models").join("MiniLM");
    let watch = || {
        INSTALL.set(Some(install.clone()));
        let (send, receive) = mpsc::channel();
        HINT_CHECKED.set(Some(send));
        receive
    };
    let timeout = std::time::Duration::from_secs(5);
    let first = watch();
    let mut h = open(tmp.path(), "en", true, "off");
    // Let the first lookup observe the missing folder before installing the files.
    first.recv_timeout(timeout).expect("initial folder suggestion");
    for installed in [true, false] {
        INSTALL.set(Some(install.clone()));
        h.run_steps(4);
        h.input_mut().focused = false;
        h.step();
        assert_eq!(install_dir(), Some(install.clone()), "unnecessary lookup before focus returned");
        if installed {
            model_placeholders(&folder);
        } else {
            std::fs::rename(&folder, tmp.path().join("moved")).unwrap();
        }
        let next = watch();
        h.input_mut().focused = true;
        h.step();
        // Wait for a scheduled lookup, or exercise the stale picker immediately if none ran.
        if HINT_CHECKED.take().is_none() {
            next.recv_timeout(timeout).expect("refreshed folder suggestion");
        }
        STARTED_IN.set(None);
        h.get_by_role_and_label(Role::CheckBox, LABEL).click();
        h.run_steps(3);
        assert_eq!(STARTED_IN.take(), Some(installed.then(|| folder.clone())));
        assert!(REPLY.take().is_none(), "a suggestion initiated verification");
        assert_eq!(h.state().store.read_meta(KEY).unwrap().as_deref(), Some("off"));
    }
}

#[test]
fn absent_adjacent_folder_keeps_the_normal_picker_and_no_hint_overrides_an_active_choice() {
    for (advice, configured) in [(true, false), (true, true), (false, false)] {
        let tmp = tempfile::tempdir().unwrap();
        let install = tmp.path().join("Anton");
        let custom = tmp.path().join("custom");
        if configured { model_placeholders(&custom); }
        let saved = if configured { custom.to_str().unwrap() } else { "off" };
        INSTALL.set(Some(install.clone()));
        STARTED_IN.set(None);
        let mut h = open(tmp.path(), "en", advice, saved);
        if configured || !advice {
            assert_eq!(install_dir(), Some(install), "unnecessary installation lookup");
        }
        if configured {
            button(&mut h, "Choose model folder");
        } else if advice {
            h.get_by_role_and_label(Role::CheckBox, LABEL).click();
            h.run_steps(3);
        }
        assert_eq!(STARTED_IN.take(), advice.then_some(None));
        assert!(REPLY.take().is_none());
        assert_eq!(h.state().store.read_meta(KEY).unwrap().as_deref(), Some(saved));
    }
}

#[test]
fn returning_to_open_settings_after_moving_the_model_offers_recovery() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("chosen");
    model_placeholders(&folder);
    LAST_PRESENCE.set(None);
    let mut h = open(tmp.path(), "en", true, folder.to_str().unwrap());
    // Wait until this panel has consumed the first probe. Otherwise the move
    // could race that probe and pass without any later check.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while LAST_PRESENCE.get().is_none() {
        assert!(std::time::Instant::now() < deadline, "initial model presence check");
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(LAST_PRESENCE.take(), Some(true));
    assert!(h.query_by_role_and_label(Role::Button, "Try again").is_none());
    h.input_mut().focused = false;
    h.step();
    std::fs::rename(&folder, tmp.path().join("moved")).unwrap();
    h.input_mut().focused = true;
    h.step();
    wait_for_missing_folder(&mut h);
    assert!(h.query_by_role_and_label(Role::Button, "Try again").is_some());
    assert!(h.query_by_role_and_label(Role::Button, "Choose model folder").is_some());
    assert_eq!(h.state().store.read_meta(KEY).unwrap().as_deref(), folder.to_str());
    assert!(REPLY.take().is_none(), "a presence check must not start verification");
    COMMITS.with_borrow(|calls| assert!(calls.is_empty()));
}

#[test]
fn retrying_after_reconnecting_the_same_folder_clears_the_missing_warning() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("unplugged");
    let mut h = open(tmp.path(), "en", true, folder.to_str().unwrap());
    wait_for_missing_folder(&mut h);
    model_placeholders(&folder);
    button(&mut h, "Try again");
    assert!(h.query_by_label(CHECKING).is_some());
    assert!(pass_check());
    h.run_steps(8);
    let expected = (h.state().store.path().to_owned(), folder.clone());
    COMMITS.with_borrow(|calls| assert_eq!(calls.as_slice(), &[expected]));
    assert!(h.query_by_label(CHECKING).is_none());
    assert!(h.query_by_label("Model files are missing. Reconnect the drive or choose another folder.").is_none());
    assert!(h.query_by_role_and_label(Role::Button, "Try again").is_none());
    assert_eq!(h.state().store.read_meta(KEY).unwrap().as_deref(), folder.to_str());
}

#[test]
fn missing_folder_offers_recovery_and_dismissing_picker_keeps_the_old_choice() {
    let tmp = tempfile::tempdir().unwrap();
    let missing = tmp.path().join("unplugged");
    let mut h = open(tmp.path(), "en", true, missing.to_str().unwrap());
    wait_for_missing_folder(&mut h);
    CHOICE.set(None);
    button(&mut h, "Choose model folder");
    assert!(h.query_by_label(CHECKING).is_none());
    assert_eq!(h.state().store.read_meta(KEY).unwrap().as_deref(), missing.to_str());
}

#[test]
fn paused_advice_blocks_activation_but_still_allows_turning_off_a_missing_model() {
    let tmp = tempfile::tempdir().unwrap();
    let missing = tmp.path().join("unplugged");
    let mut h = open(tmp.path(), "en", false, missing.to_str().unwrap());
    assert!(h.query_by_label(PAUSED).is_some());
    let switch = h.get_by_role_and_label(Role::CheckBox, LABEL);
    assert_eq!(switch.accesskit_node().toggled(), Some(Toggled::True));
    assert!(!switch.accesskit_node().is_disabled());
    switch.click();
    h.run_steps(3);
    assert_eq!(h.state().store.read_meta(KEY).unwrap().as_deref(), Some("off"));
    let switch = h.get_by_role_and_label(Role::CheckBox, LABEL);
    assert_eq!(switch.accesskit_node().toggled(), Some(Toggled::False));
    assert!(switch.accesskit_node().is_disabled());
    assert!(!h.state().prefs.project_advice);
}
