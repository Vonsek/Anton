//! Install and uninstall Anton for the current user. No admin rights needed.

use anyhow::{anyhow, Context, Result};
use std::path::{Path, PathBuf};

pub const APP: &str = "Anton";
pub const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Jarvis";

pub struct Payload {
    pub files: Vec<(&'static str, &'static [u8])>,
}

impl Payload {
    pub fn embedded() -> Payload {
        Payload {
            files: vec![
                ("jarvis.exe", include_bytes!(concat!(env!("OUT_DIR"), "/jarvis.exe"))),
                ("jarvis-mcp.exe", include_bytes!(concat!(env!("OUT_DIR"), "/jarvis-mcp.exe"))),
            ],
        }
    }

    pub fn is_complete(&self) -> bool {
        self.files.iter().all(|(_, b)| !b.is_empty())
    }

    pub fn size(&self) -> u64 {
        self.files.iter().map(|(_, b)| b.len() as u64).sum()
    }
}

#[derive(Clone, Debug)]
pub struct Options {
    pub dir: PathBuf,
    pub desktop: bool,
    pub start_menu: bool,
    pub register: bool,
    /// Copy teams and settings from an earlier, portable copy of Jarvis.
    pub bring_data: Option<PathBuf>,
}

/// Offer the per-user Programs folder on a fresh machine.
pub fn default_dir() -> PathBuf {
    if let Some(existing) = installed_dir() {
        return existing;
    }
    selected_dir(dirs::data_local_dir().unwrap_or_else(|| PathBuf::from(r"C:\")).join("Programs"))
}

pub fn selected_dir(p: PathBuf) -> PathBuf {
    if p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("Jarvis")) { p } else { p.join("Jarvis") }
}

/// An earlier portable copy whose data can come along.
pub fn old_data_dir(target: &Path) -> Option<PathBuf> {
    let candidates = std::env::var_os("JARVIS_IMPORT_FROM").map(PathBuf::from);
    candidates.into_iter().find(|d| d.join("jarvis.db").exists() && !d.starts_with(target))
}

pub fn desktop_link() -> Option<PathBuf> {
    dirs::desktop_dir().map(|d| d.join("Anton.lnk"))
}

pub fn start_menu_link() -> Option<PathBuf> {
    dirs::data_dir().map(|d| d.join(r"Microsoft\Windows\Start Menu\Programs\Anton.lnk"))
}

pub fn install(opts: &Options, payload: &Payload, mut progress: impl FnMut(f32, &str)) -> Result<()> {
    if !payload.is_complete() {
        return Err(anyhow!("Installationsprogrammet saknar Anton. Bygg om det med scripts\\build-installer.ps1."));
    }
    progress(0.05, "Skapar mappen");
    std::fs::create_dir_all(&opts.dir).with_context(|| format!("Kunde inte skapa {}", opts.dir.display()))?;

    let n = payload.files.len() as f32;
    for (i, (name, bytes)) in payload.files.iter().enumerate() {
        progress(0.1 + 0.5 * i as f32 / n, &format!("Kopierar {name}"));
        let dst = opts.dir.join(name);
        write_file(&dst, bytes)?;
    }

    progress(0.65, "Lägger till avinstallation");
    if let Ok(me) = std::env::current_exe() {
        let dst = opts.dir.join("uninstall.exe");
        if me != dst {
            let _ = std::fs::copy(&me, &dst);
        }
    }

    if let Some(src) = &opts.bring_data {
        let dst = opts.dir.join("data");
        if !dst.join("jarvis.db").exists() {
            progress(0.72, "Flyttar med dina team och inställningar");
            copy_dir(src, &dst).context("Kunde inte kopiera dina data")?;
        }
    }

    let exe = opts.dir.join("jarvis.exe");
    if opts.desktop {
        progress(0.8, "Skapar genväg på skrivbordet");
        if let Some(l) = desktop_link() {
            shortcut(&exe, &opts.dir, &l)?;
        }
    }
    if opts.start_menu {
        progress(0.86, "Lägger till i Start-menyn");
        if let Some(l) = start_menu_link() {
            shortcut(&exe, &opts.dir, &l)?;
        }
    }
    if opts.register {
        progress(0.93, "Registrerar i Windows");
        register(&opts.dir, payload.size())?;
    }
    progress(1.0, "Klart");
    Ok(())
}

fn write_file(dst: &Path, bytes: &[u8]) -> Result<()> {
    match std::fs::write(dst, bytes) {
        Ok(()) => Ok(()),
        // 32 = ERROR_SHARING_VIOLATION, 5 = access denied: the exe is running.
        Err(e) if matches!(e.raw_os_error(), Some(32) | Some(5)) => Err(anyhow!("Anton är igång. Stäng programmet och försök igen.")),
        Err(e) => Err(anyhow!("Kunde inte skriva {}: {e}", dst.display())),
    }
}

fn copy_dir(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let to = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &to)?;
        } else {
            std::fs::copy(entry.path(), to)?;
        }
    }
    Ok(())
}

#[cfg(windows)]
fn shortcut(target: &Path, workdir: &Path, link: &Path) -> Result<()> {
    if let Some(p) = link.parent() {
        std::fs::create_dir_all(p)?;
    }
    let mut sl = mslnk::ShellLink::new(target).map_err(|e| anyhow!("Genväg: {e}"))?;
    sl.set_working_dir(Some(workdir.display().to_string()));
    sl.set_icon_location(Some(target.display().to_string()));
    sl.set_name(Some("Anton".into()));
    sl.create_lnk(link).map_err(|e| anyhow!("Kunde inte skapa {}: {e}", link.display()))?;
    Ok(())
}

#[cfg(not(windows))]
fn shortcut(_: &Path, _: &Path, _: &Path) -> Result<()> {
    Ok(())
}

#[cfg(windows)]
fn register(dir: &Path, size: u64) -> Result<()> {
    use winreg::enums::HKEY_CURRENT_USER;
    let (key, _) = winreg::RegKey::predef(HKEY_CURRENT_USER).create_subkey(UNINSTALL_KEY)?;
    let exe = dir.join("jarvis.exe").display().to_string();
    let un = dir.join("uninstall.exe").display().to_string();
    key.set_value("DisplayName", &APP)?;
    key.set_value("DisplayVersion", &env!("CARGO_PKG_VERSION"))?;
    key.set_value("Publisher", &APP)?;
    key.set_value("DisplayIcon", &exe)?;
    key.set_value("InstallLocation", &dir.display().to_string())?;
    key.set_value("UninstallString", &format!("\"{un}\" --uninstall"))?;
    key.set_value("QuietUninstallString", &format!("\"{un}\" --uninstall --silent"))?;
    key.set_value("NoModify", &1u32)?;
    key.set_value("NoRepair", &1u32)?;
    key.set_value("EstimatedSize", &((size / 1024) as u32))?;
    Ok(())
}

#[cfg(not(windows))]
fn register(_: &Path, _: u64) -> Result<()> {
    Ok(())
}

/// Where an earlier install put Jarvis, if any.
pub fn installed_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        use winreg::enums::HKEY_CURRENT_USER;
        let key = winreg::RegKey::predef(HKEY_CURRENT_USER).open_subkey(UNINSTALL_KEY).ok()?;
        let dir: String = key.get_value("InstallLocation").ok()?;
        return Some(PathBuf::from(dir));
    }
    #[allow(unreachable_code)]
    None
}

/// Removes shortcuts, the uninstall entry and the program files. Data is kept unless asked.
pub fn uninstall(dir: &Path, keep_data: bool) -> Result<()> {
    let old_links = [
        dirs::desktop_dir().map(|d| d.join("Jarvis.lnk")),
        dirs::data_dir().map(|d| d.join(r"Microsoft\Windows\Start Menu\Programs\Jarvis.lnk")),
    ];
    for l in [desktop_link(), start_menu_link()].into_iter().flatten().chain(old_links.into_iter().flatten()) {
        let _ = std::fs::remove_file(l);
    }
    #[cfg(windows)]
    {
        use winreg::enums::HKEY_CURRENT_USER;
        let _ = winreg::RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(UNINSTALL_KEY);
    }
    for name in ["jarvis.exe", "jarvis-mcp.exe"] {
        write_or_gone(&dir.join(name))?;
    }
    if !keep_data {
        let _ = std::fs::remove_dir_all(dir.join("data"));
    }
    // The running uninstall.exe cannot delete itself: let cmd do it a moment after we exit.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let me = dir.join("uninstall.exe");
        let script = if keep_data {
            format!("ping -n 3 127.0.0.1 >nul & del /f /q \"{}\"", me.display())
        } else {
            format!("ping -n 3 127.0.0.1 >nul & rmdir /s /q \"{}\"", dir.display())
        };
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = std::process::Command::new("cmd").args(["/c", &script]).creation_flags(CREATE_NO_WINDOW).spawn();
    }
    Ok(())
}

fn write_or_gone(p: &Path) -> Result<()> {
    match std::fs::remove_file(p) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) if matches!(e.raw_os_error(), Some(32) | Some(5)) => Err(anyhow!("Anton är igång. Stäng programmet och försök igen.")),
        Err(e) => Err(anyhow!("Kunde inte ta bort {}: {e}", p.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_keeps_existing_install_paths() {
        let base = PathBuf::from("Programs");
        let existing = base.join("Jarvis");
        assert_eq!(selected_dir(base), existing);
        assert_eq!(selected_dir(existing.clone()), existing);
    }

    #[test]
    fn installs_files_and_brings_data_without_touching_windows() {
        let tmp = tempfile::tempdir().unwrap();
        let old = tmp.path().join("old");
        std::fs::create_dir_all(old.join("accounts/a")).unwrap();
        std::fs::write(old.join("jarvis.db"), b"db").unwrap();
        std::fs::write(old.join("accounts/a/x.json"), b"{}").unwrap();
        let dir = tmp.path().join("Program/Jarvis");
        let payload = Payload { files: vec![("jarvis.exe", b"exe"), ("jarvis-mcp.exe", b"mcp")] };
        let opts = Options { dir: dir.clone(), desktop: false, start_menu: false, register: false, bring_data: Some(old) };
        let mut steps = vec![];
        install(&opts, &payload, |p, s| steps.push((p, s.to_string()))).unwrap();
        assert_eq!(std::fs::read(dir.join("jarvis.exe")).unwrap(), b"exe");
        assert_eq!(std::fs::read(dir.join("jarvis-mcp.exe")).unwrap(), b"mcp");
        assert_eq!(std::fs::read(dir.join("data/jarvis.db")).unwrap(), b"db");
        assert!(dir.join("data/accounts/a/x.json").exists());
        assert!(dir.join("uninstall.exe").exists());
        assert_eq!(steps.last().unwrap().0, 1.0);

        // A reinstall never overwrites existing data.
        std::fs::write(dir.join("data/jarvis.db"), b"newer").unwrap();
        install(&opts, &payload, |_, _| {}).unwrap();
        assert_eq!(std::fs::read(dir.join("data/jarvis.db")).unwrap(), b"newer");
    }

    #[test]
    fn refuses_an_empty_payload() {
        let tmp = tempfile::tempdir().unwrap();
        let payload = Payload { files: vec![("jarvis.exe", b"")] };
        let opts = Options { dir: tmp.path().join("x"), desktop: false, start_menu: false, register: false, bring_data: None };
        assert!(install(&opts, &payload, |_, _| {}).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn shortcut_is_written() {
        let tmp = tempfile::tempdir().unwrap();
        let exe = tmp.path().join("jarvis.exe");
        std::fs::write(&exe, b"x").unwrap();
        let link = tmp.path().join("links/Anton.lnk");
        shortcut(&exe, tmp.path(), &link).unwrap();
        assert!(std::fs::metadata(&link).unwrap().len() > 50);
    }
}
