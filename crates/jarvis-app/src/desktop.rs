//! Native notifications. Only the worker calls Explorer, so a busy shell cannot stall painting.
#[derive(Default)]
pub struct Notifications {
    #[cfg(windows)]
    hwnd: Option<isize>,
    #[cfg(windows)]
    worker: Option<Worker>,
    /// Windows took a notification and showed nothing.
    missed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    told: bool,
}

pub const TURNED_OFF: &str = "Notifications are turned off in Windows, so those from Anton are not shown.";

/// The owner has turned off notifications for all programs. Windows still accepts them without an
/// error, so nothing else tells that they are never seen.
#[cfg(windows)]
pub fn turned_off() -> bool {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    let text = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (key, name) = (text(r"Software\Microsoft\Windows\CurrentVersion\PushNotifications"), text("ToastEnabled"));
    let (mut value, mut size) = (1u32, 4u32);
    // SAFETY: both names end with NUL and the buffer has the four bytes that `size` says.
    let found = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), RRF_RT_REG_DWORD, std::ptr::null_mut(), (&raw mut value).cast(), &mut size)
    } == 0;
    found && value == 0
}

#[cfg(not(windows))]
pub fn turned_off() -> bool {
    false
}

#[cfg(windows)]
struct Worker {
    tx: std::sync::mpsc::SyncSender<(String, String)>,
    errors: std::sync::mpsc::Receiver<String>,
}

/// The window as Windows knows it.
#[cfg(windows)]
pub fn handle(window: &impl raw_window_handle::HasWindowHandle) -> Option<isize> {
    match window.window_handle().ok()?.as_raw() {
        raw_window_handle::RawWindowHandle::Win32(win) => Some(win.hwnd.get()),
        _ => None,
    }
}

/// Whether the window still takes messages. A file dialog that is open does that for it, although
/// nothing is drawn in the meantime.
#[cfg(windows)]
pub fn takes_messages(hwnd: isize) -> bool {
    // SAFETY: Windows checks the handle.
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsHungAppWindow(hwnd as _) == 0 }
}

#[cfg(not(windows))]
pub fn handle<W>(_: &W) -> Option<isize> {
    None
}

#[cfg(not(windows))]
pub fn takes_messages(_: isize) -> bool {
    false
}

impl Notifications {
    pub fn attach(&mut self, _frame: &eframe::Frame) {
        #[cfg(windows)]
        if self.hwnd.is_none() {
            self.hwnd = handle(_frame);
        }
    }

    /// True once, when the owner can see it.
    pub fn missed(&mut self, foreground: bool) -> bool {
        foreground && !self.told && self.missed.load(std::sync::atomic::Ordering::Relaxed) && {
            self.told = true;
            true
        }
    }

    pub fn error(&self) -> Option<String> {
        #[cfg(windows)]
        if let Some(worker) = &self.worker {
            return worker.errors.try_recv().ok();
        }
        None
    }

    #[cfg(not(windows))]
    pub fn send(&mut self, _: &str, _: &str) -> Result<(), String> {
        Ok(())
    }

    #[cfg(windows)]
    pub fn send(&mut self, title: &str, text: &str) -> Result<(), String> {
        if self.worker.is_none() {
            let hwnd = self.hwnd.ok_or("Windows-fönstret saknas för notiser.")?;
            let (tx, rx) = std::sync::mpsc::sync_channel(8);
            let (errors_tx, errors) = std::sync::mpsc::channel();
            let missed = self.missed.clone();
            std::thread::Builder::new()
                .name("anton-notiser".into())
                .spawn(move || deliver(hwnd, rx, errors_tx, missed))
                .map_err(|e| format!("Kunde inte starta Windows-notiser. {e}"))?;
            self.worker = Some(Worker { tx, errors });
        }
        self.worker
            .as_ref()
            .unwrap()
            .tx
            .try_send((format!("Anton · {title}"), text.to_owned()))
            .map_err(|e| format!("Kunde inte köa notisen. {e}"))
    }
}

#[cfg(any(windows, test))]
fn wide<const N: usize>(text: &str) -> [u16; N] {
    let mut buffer = [0; N];
    let mut used = 0;
    for ch in text.chars() {
        if used + ch.len_utf16() >= N {
            break;
        }
        let ch = if ch == '\0' { ' ' } else { ch };
        used += ch.encode_utf16(&mut buffer[used..]).len();
    }
    buffer
}

#[cfg(windows)]
fn deliver(
    hwnd: isize,
    rx: std::sync::mpsc::Receiver<(String, String)>,
    errors: std::sync::mpsc::Sender<String>,
    missed: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    use windows_sys::Win32::UI::{
        Shell::*,
        WindowsAndMessaging::{LoadIconW, IDI_INFORMATION},
    };
    // The window belongs to eframe. The shared system icon requires no DestroyIcon.
    let mut icon = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd as _,
        uID: 0x414e,
        hIcon: unsafe { LoadIconW(std::ptr::null_mut(), IDI_INFORMATION) },
        szTip: wide("Anton"),
        dwInfoFlags: NIIF_INFO | NIIF_RESPECT_QUIET_TIME,
        ..Default::default()
    };
    // SAFETY: all buffers are inline, terminated UTF-16. Shell validates the HWND.
    let call = |op, data: &NOTIFYICONDATAW| unsafe { Shell_NotifyIconW(op, data) != 0 };
    while let Ok(mut item) = rx.recv() {
        icon.uFlags = NIF_ICON | NIF_TIP;
        if !call(NIM_ADD, &icon) {
            if errors
                .send("Windows kunde inte lägga till Antons notisikon.".into())
                .is_err()
            {
                return;
            }
            continue;
        }
        loop {
            if turned_off() { missed.store(true, std::sync::atomic::Ordering::Relaxed); }
            icon.uFlags = NIF_INFO;
            icon.szInfoTitle = wide(&item.0);
            icon.szInfo = wide(&item.1);
            if !call(NIM_MODIFY, &icon) {
                if errors
                    .send("Windows kunde inte ta emot notisen.".into())
                    .is_err()
                {
                    break;
                }
            }
            match rx.recv_timeout(std::time::Duration::from_secs(30)) {
                Ok(next) => item = next,
                Err(_) => break,
            }
        }
        if !call(NIM_DELETE, &icon) {
            eprintln!("Windows kunde inte ta bort Antons tillfälliga notisikon.");
        }
    }
}

#[cfg(windows)]
pub struct Shortcut {
    _lifetime: std::sync::mpsc::Sender<()>,
    keys: std::sync::mpsc::Receiver<Result<(), String>>,
}

#[cfg(windows)]
fn register(ctx: egui::Context) -> std::io::Result<Shortcut> {
    use std::sync::mpsc::{channel, RecvTimeoutError};
    use windows_sys::Win32::UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*};
    let (tx, keys) = channel();
    let (lifetime, stop) = channel();
    std::thread::Builder::new()
        .name("anton-genvag".into())
        .spawn(move || {
            let window = std::ptr::null_mut();
            // SAFETY: null HWND registers for this worker's own message queue.
            if unsafe {
                RegisterHotKey(
                    window,
                    1,
                    MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                    u32::from(VK_SPACE),
                )
            } == 0
            {
                let error = std::io::Error::last_os_error();
                if tx
                    .send(Err(format!("Kunde inte aktivera kortkommandot. {error}")))
                    .is_ok()
                {
                    ctx.request_repaint();
                }
                return;
            }
            let mut msg = MSG::default();
            while let Err(RecvTimeoutError::Timeout) =
                stop.recv_timeout(std::time::Duration::from_millis(60))
            {
                // SAFETY: msg is a valid writable MSG, filtered to hotkey events only.
                if unsafe { PeekMessageW(&mut msg, window, WM_HOTKEY, WM_HOTKEY, PM_REMOVE) } != 0
                    && msg.message == WM_HOTKEY
                {
                    if tx.send(Ok(())).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            }
            // SAFETY: unregister on the same thread that registered the shortcut.
            if unsafe { UnregisterHotKey(window, 1) } == 0 {
                eprintln!(
                    "Kunde inte frigöra kortkommandot. {}",
                    std::io::Error::last_os_error()
                );
            }
        })?;
    Ok(Shortcut {
        _lifetime: lifetime,
        keys,
    })
}

#[cfg(windows)]
pub fn shortcut(app: &mut crate::app::JarvisApp, ctx: &egui::Context) {
    if !app.prefs.global_anton {
        app.services.shortcut = None;
        app.services.shortcut_failed = false;
        return;
    }
    if app.services.shortcut_failed {
        return;
    }
    let event = if let Some(active) = &app.services.shortcut {
        match active.keys.try_recv() {
            Ok(event) => event,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(_) => Err("Kortkommandot slutade svara.".into()),
        }
    } else {
        match register(ctx.clone()) {
            Ok(active) => {
                app.services.shortcut = Some(active);
                return;
            }
            Err(error) => Err(error.to_string()),
        }
    };
    if let Err(message) = event {
        // The setting stays on: another program may hold the keys only for now.
        app.services.shortcut = None;
        app.services.shortcut_failed = true;
        app.toast_err(format!("{message} Anton försöker igen nästa gång du startar."));
        return;
    }
    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    if app.dialog.is_none() {
        app.welcome = None;
        crate::shell::focus_anton(app, ctx);
    }
}

#[test]
fn hidden_notifications_are_told_once_when_the_owner_is_back() {
    let mut desktop = Notifications::default();
    assert!(!desktop.missed(true));
    desktop.missed.store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(!desktop.missed(false), "nobody sees it behind another window");
    assert!(desktop.missed(true));
    assert!(!desktop.missed(true), "told again");
}

#[test]
fn desktop_text_preserves_unicode_and_terminator() {
    assert_eq!(wide::<4>("å🚀x"), [229, 0xd83d, 0xde80, 0]);
    assert_eq!(wide::<3>("å🚀"), [229, 0, 0]);
    assert_eq!(wide::<4>("a\0b"), [97, 32, 98, 0]);
}
