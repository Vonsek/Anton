//! Something to see when the start waits for the database, because there is no window yet.
use std::path::Path;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

/// An ordinary start shows its window before this.
const PATIENCE: Duration = Duration::from_secs(2);

/// Tells the owner that Anton waits if this lives for longer than a moment. The message goes away
/// with it, or when he closes it.
pub(crate) struct Waiting {
    over: Option<Sender<()>>,
    shown: Option<JoinHandle<()>>,
}

impl Waiting {
    pub(crate) fn begin(db: &Path) -> Self {
        let db = db.to_owned();
        Self::after(PATIENCE, move |over| notice(&db, over))
    }

    fn after(patience: Duration, show: impl FnOnce(Receiver<()>) + Send + 'static) -> Self {
        let (over, wait) = channel();
        let shown = std::thread::Builder::new().name("anton-waiting".into()).spawn(move || {
            if wait.recv_timeout(patience) == Err(RecvTimeoutError::Timeout) { show(wait); }
        }).ok();
        Self { over: Some(over), shown }
    }

    /// Before a question to the owner, so that he does not get both at once.
    pub(crate) fn hide(&mut self) {
        self.over = None;
        if let Some(shown) = self.shown.take() { let _ = shown.join(); }
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.hide();
    }
}

fn text(db: &Path) -> &'static str {
    eprintln!("The start waits for the database");
    let prefs = jarvis_core::store::Store::open_reader(db, Duration::from_secs(1))
        .map(|s| jarvis_core::prefs::Prefs::load(&s)).unwrap_or_default();
    crate::language::Words::new(&prefs.ui_language).text("The database is temporarily busy.")
}

/// A message box is the only window that needs neither a font nor a loop of our own.
#[cfg(windows)]
fn notice(db: &Path, over: Receiver<()>) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::core::BOOL;
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::System::Threading::GetThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    unsafe extern "system" fn close(window: HWND, _: LPARAM) -> BOOL {
        // SAFETY: Windows has just given this window, and a message to one that is gone does nothing.
        unsafe { if IsWindowVisible(window) != 0 { PostMessageW(window, WM_CLOSE, 0, 0); } }
        1
    }
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (text, title) = (wide(text(db)), wide("Anton"));
    let shown = std::thread::spawn(move || {
        // SAFETY: both texts end with a zero and live until the box is closed.
        unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND); }
    });
    // Ends when the sender is dropped.
    let _ = over.recv();
    // The box may not have been drawn yet, so ask until it is gone.
    while !shown.is_finished() {
        // SAFETY: `shown` keeps the handle open, and `close` takes what Windows gives it.
        unsafe { EnumThreadWindows(GetThreadId(shown.as_raw_handle()), Some(close), 0); }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(not(windows))]
fn notice(db: &Path, _over: Receiver<()>) {
    eprintln!("{}", text(db));
}

#[test]
fn a_start_that_waits_says_so_and_takes_it_away_before_a_question() {
    use std::sync::{Arc, Mutex};
    let seen = Arc::new(Mutex::new(Vec::new()));
    let show = |seen: &Arc<Mutex<Vec<&'static str>>>, shown: Sender<()>| {
        let seen = seen.clone();
        move |over: Receiver<()>| {
            seen.lock().unwrap().push("shown");
            let _ = shown.send(());
            let _ = over.recv();
            seen.lock().unwrap().push("gone");
        }
    };
    let (shown, seen_it) = channel();
    drop(Waiting::after(Duration::from_secs(3600), show(&seen, shown.clone())));
    assert!(seen.lock().unwrap().is_empty(), "an ordinary start blinks");
    let mut waiting = Waiting::after(Duration::ZERO, show(&seen, shown));
    seen_it.recv_timeout(Duration::from_secs(20)).expect("nothing on the screen");
    waiting.hide();
    assert_eq!(*seen.lock().unwrap(), ["shown", "gone"]);
}
