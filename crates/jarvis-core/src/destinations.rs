//! Open only owner-enabled fixed destinations. No arbitrary path or arguments.
use crate::{prefs::Prefs, store::Store};
use anyhow::{ensure, Result};

pub const TARGETS: &[(&str, &str, &str)] = &[
    ("gmail", "Gmail", "https://mail.google.com/"),
    ("outlook", "Outlook", "https://outlook.live.com/mail/"),
    (
        "calendar",
        "Google Kalender",
        "https://calendar.google.com/",
    ),
    ("github", "GitHub", "https://github.com/notifications"),
    ("discord", "Discord", "https://discord.com/app"),
    ("spotify", "Spotify", "https://open.spotify.com/"),
    ("calculator", "Kalkylatorn", "calculator:"),
    ("settings", "Windows-inställningar", "ms-settings:"),
];

pub fn open(store: &Store, id: &str) -> Result<String> {
    ensure!(
        Prefs::load(store).desktop_targets.contains(id),
        "Genvägen är avstängd under Kopplingar"
    );
    let (_, label, destination) = TARGETS
        .iter()
        .find(|(code, _, _)| *code == id)
        .ok_or_else(|| anyhow::anyhow!("Okänt mål"))?;
    launch(destination)?;
    Ok(format!("Windows tog emot begäran att öppna {label}."))
}

/// Opens a web page or a new mail that the owner clicked on.
pub fn open_link(address: &str) -> Result<()> {
    ensure!(
        ["https://", "http://", "mailto:"].iter().any(|scheme| address.starts_with(scheme)),
        "Windows kunde inte öppna målet"
    );
    launch(address)
}

/// The page in Windows where notifications are turned on.
pub fn open_notification_settings() -> Result<()> {
    launch("ms-settings:notifications")
}

#[cfg(windows)]
fn launch(target: &str) -> Result<()> {
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let address: Vec<_> = target.encode_utf16().chain([0]).collect();
    // SAFETY: NUL terminated fixed destination or checked web or mail address, no arguments or working directory.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            std::ptr::null(),
            address.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    ensure!((result as isize) > 32, "Windows kunde inte öppna målet");
    Ok(())
}

#[cfg(not(windows))]
fn launch(_: &str) -> Result<()> {
    anyhow::bail!("Kräver Windows")
}
