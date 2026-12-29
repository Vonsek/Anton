//! Install and uninstall Anton for the current user. No admin rights needed.

use anyhow::{anyhow, bail, ensure, Context, Result};
use std::path::{Path, PathBuf};

pub const APP: &str = "Anton";
/// The record of an update that is not finished (selfbuild::journal in jarvis-core).
const JOURNAL: &str = "data/jarvis.db.update-journal";
pub const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Jarvis";

/// Every program file the installer or an update puts in the folder starts with one of these names.
const PROGRAMS: [&str; 2] = ["jarvis.exe", "jarvis-mcp.exe"];
const UNINSTALLER: &str = "uninstall.exe";

/// Swedish on a Swedish computer, English everywhere else.
pub fn say<'a>(swedish: &'a str, english: &'a str) -> &'a str {
    static SWEDISH: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *SWEDISH.get_or_init(swedish_computer) { swedish } else { english }
}

#[cfg(windows)]
fn swedish_computer() -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
        fn GetUserDefaultLangID() -> u16;
    }
    // SAFETY: both only return a number. The low ten bits are the language, 0x1d is Swedish.
    unsafe { [GetUserDefaultUILanguage(), GetUserDefaultLangID()] }.iter().any(|id| id & 0x3ff == 0x1d)
}

#[cfg(not(windows))]
fn swedish_computer() -> bool {
    false
}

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
    dirs::data_local_dir().map(|dir| selected_dir(dir.join("Programs"))).unwrap_or_default()
}

pub fn selected_dir(p: PathBuf) -> PathBuf {
    if p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("Jarvis")) { p } else { p.join("Jarvis") }
}

/// The folder to use for a path the owner typed: a folder of its own, unless Anton already lives there.
pub fn typed_dir(p: PathBuf) -> PathBuf {
    if p.join(PROGRAMS[0]).exists() || installed_dir().as_deref() == Some(p.as_path()) { p } else { selected_dir(p) }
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
        bail!("{}", say(
            "Installationsprogrammet saknar Anton. Bygg om det med scripts\\build-installer.ps1.",
            "The installer does not contain Anton. Rebuild it with scripts\\build-installer.ps1.",
        ));
    }
    ensure!(opts.dir.is_absolute(), "{}", say("Skriv hela sökvägen till mappen.", "Enter the full path of the folder."));
    let data = opts.dir.join("data");
    let has_data = is_ours(&data);
    // Uninstalling can remove this folder, so it must never hold anybody else's files.
    if !has_data && std::fs::read_dir(&data).is_ok_and(|mut files| files.next().is_some()) {
        bail!("{} {}", data.display(), say(
            "används redan av något annat. Välj en annan mapp.",
            "is already used by something else. Choose another folder.",
        ));
    }
    progress(0.05, say("Skapar mappen", "Creating the folder"));
    std::fs::create_dir_all(&opts.dir)
        .with_context(|| format!("{} {}", say("Kunde inte skapa", "Could not create"), opts.dir.display()))?;

    let unfinished = unfinished_update(&opts.dir)?;
    let n = payload.files.len() as f32;
    publish(&opts.dir, &payload.files, |i, name| {
        progress(0.1 + 0.5 * i as f32 / n, &format!("{} {name}", say("Kopierar", "Copying")));
    })?;

    // The programs are now the owner's choice, so nothing may go back to an earlier version. If
    // the data is not in place, Anton needs the record to put it back.
    if unfinished && opts.dir.join("data/jarvis.db").exists() { end_update(&opts.dir)?; }

    progress(0.65, say("Lägger till avinstallation", "Adding the uninstaller"));
    if let Ok(me) = std::env::current_exe() {
        let dst = opts.dir.join(UNINSTALLER);
        if me != dst {
            let _ = std::fs::copy(&me, &dst);
        }
    }

    if let Some(src) = &opts.bring_data {
        // After an update that was cut off, Anton has newer data of his own to put back. Its record counts as data.
        if !has_data {
            progress(0.72, say("Flyttar med dina team och inställningar", "Bringing your teams and settings"));
            bring_data(src, &data).context(say("Kunde inte kopiera dina data", "Could not copy your data"))?;
        }
    }

    let exe = opts.dir.join("jarvis.exe");
    if opts.desktop {
        progress(0.8, say("Skapar genväg på skrivbordet", "Adding a desktop shortcut"));
        if let Some(l) = desktop_link() {
            shortcut(&exe, &opts.dir, &l)?;
        }
    }
    if opts.start_menu {
        progress(0.86, say("Lägger till i Start-menyn", "Adding to the Start menu"));
        if let Some(l) = start_menu_link() {
            shortcut(&exe, &opts.dir, &l)?;
        }
    }
    if opts.register {
        progress(0.93, say("Registrerar i Windows", "Registering with Windows"));
        register(&opts.dir, payload.size())?;
    }
    progress(1.0, say("Klart", "Done"));
    Ok(())
}

/// Whether an update of Anton was cut off here. An error if it is still going on.
fn unfinished_update(dir: &Path) -> Result<bool> {
    // The update keeps its record open while it works.
    match std::fs::File::options().read(true).write(true).open(dir.join(JOURNAL)) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(anyhow!("{}", say(
            "Anton uppdateras just nu. Vänta tills han har startat, stäng honom och försök igen.",
            "Anton is being updated. Wait until he has started, close him and try again.",
        ))),
    }
}

fn end_update(dir: &Path) -> Result<()> {
    remove_file(&dir.join(JOURNAL))?;
    for end in ["verifying", "healthy", "expired"] { let _ = std::fs::remove_file(dir.join(format!("jarvis.exe.{end}"))); }
    Ok(())
}

fn remove_file(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(file_error(path, e)),
        _ => Ok(()),
    }
}

/// A data folder with Anton's database, or with the backups and records he keeps beside it.
fn is_ours(data: &Path) -> bool {
    std::fs::read_dir(data).into_iter().flatten().flatten()
        .any(|file| file.file_name().to_string_lossy().starts_with("jarvis.db"))
}

fn beside(dir: &Path, name: &str, suffix: &str) -> PathBuf {
    dir.join(format!("{name}.{suffix}"))
}

fn file_error(path: &Path, e: std::io::Error) -> anyhow::Error {
    match e.raw_os_error() {
        // 32 = ERROR_SHARING_VIOLATION, 5 = access denied: the exe is running.
        Some(32) | Some(5) => anyhow!("{}", say("Anton är igång. Stäng programmet och försök igen.", "Anton is running. Close it and try again.")),
        _ => anyhow!("{} {}: {e}", say("Kunde inte ändra", "Could not change"), path.display()),
    }
}

/// Fails while any of the programs runs. Windows lets a running program be renamed but not written to.
fn ensure_closed<'a>(dir: &Path, names: impl IntoIterator<Item = &'a str>) -> Result<()> {
    for name in names {
        let path = dir.join(name);
        match std::fs::OpenOptions::new().write(true).open(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(file_error(&path, e)),
            _ => {}
        }
    }
    Ok(())
}

/// Puts all program files in place together. Any failure leaves the earlier versions as they were.
fn publish(dir: &Path, files: &[(&str, &[u8])], mut copying: impl FnMut(usize, &str)) -> Result<()> {
    ensure_closed(dir, files.iter().map(|(name, _)| *name))?;
    let result = (|| {
        for (i, (name, bytes)) in files.iter().enumerate() {
            copying(i, name);
            let new = beside(dir, name, "new");
            std::fs::write(&new, bytes).map_err(|e| file_error(&new, e))?;
        }
        let mut done: Vec<(&str, bool)> = Vec::new();
        for (name, _) in files {
            let (current, old) = (dir.join(name), beside(dir, name, "old"));
            let replaces = current.exists();
            let swap = if replaces { std::fs::rename(&current, &old) } else { Ok(()) }
                .and_then(|()| std::fs::rename(beside(dir, name, "new"), &current));
            let Err(e) = swap else {
                done.push((name, replaces));
                continue;
            };
            let mut lost = Vec::new();
            if replaces && !current.exists() {
                done.push((name, true));
            }
            for (name, replaced) in done {
                let current = dir.join(name);
                let back = if replaced { std::fs::rename(beside(dir, name, "old"), &current) } else { std::fs::remove_file(&current) };
                if back.is_err() {
                    lost.push(name);
                }
            }
            let e = file_error(&current, e);
            return Err(if lost.is_empty() { e } else {
                e.context(format!("{}: {}", say("Kunde inte lägga tillbaka", "Could not restore"), lost.join(", ")))
            });
        }
        Ok(())
    })();
    for (name, _) in files {
        let _ = std::fs::remove_file(beside(dir, name, "new"));
        if result.is_ok() {
            let _ = std::fs::remove_file(beside(dir, name, "old"));
        }
    }
    result
}

/// Copies everything before it becomes the data folder, so half a copy is never used.
fn bring_data(src: &Path, data: &Path) -> std::io::Result<()> {
    let part = data.with_file_name("jarvis-data.new");
    if part.exists() {
        std::fs::remove_dir_all(&part)?;
    }
    copy_dir(src, &part)?;
    if data.exists() {
        std::fs::remove_dir(data)?;
    }
    std::fs::rename(&part, data)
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
    let mut sl = mslnk::ShellLink::new(target).map_err(|e| anyhow!("{}: {e}", say("Genväg", "Shortcut")))?;
    sl.set_working_dir(Some(workdir.display().to_string()));
    sl.set_icon_location(Some(target.display().to_string()));
    sl.set_name(Some("Anton".into()));
    sl.create_lnk(link).map_err(|e| anyhow!("{} {}: {e}", say("Kunde inte skapa", "Could not create"), link.display()))?;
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

/// Removes the program files, then the shortcuts and the uninstall entry. Data is kept unless asked.
/// Call [`remove_uninstaller`] when the uninstaller is about to close.
pub fn uninstall(dir: &Path, keep_data: bool) -> Result<()> {
    ensure!(dir.is_absolute(), "{}", say("Hittar inte mappen där Anton ligger.", "Cannot find the folder Anton is in."));
    unfinished_update(dir)?;
    ensure_closed(dir, PROGRAMS)?;
    // Or the next sign-in would bring an update that was cut off, and Anton with it, back.
    remove_file(&dir.join("jarvis-update.ps1"))?;
    remove_files(dir, keep_data)?;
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
    Ok(())
}

/// Removes only what Anton put in the folder. The folder can be one the owner typed, with other programs in it.
fn remove_files(dir: &Path, keep_data: bool) -> Result<()> {
    ensure!(dir.is_absolute(), "{}", say("Hittar inte mappen där Anton ligger.", "Cannot find the folder Anton is in."));
    ensure_closed(dir, PROGRAMS)?;
    for name in PROGRAMS {
        remove_file(&dir.join(name))?;
    }
    // Copies an install or update keeps beside the programs, such as jarvis.exe.rollback.
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        let ours = PROGRAMS.iter().any(|p| name.strip_prefix(p).is_some_and(|rest| rest.starts_with('.')));
        if ours && entry.file_type().is_ok_and(|t| t.is_file()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    let data = dir.join("data");
    if !keep_data && is_ours(&data) {
        remove_data(&data)
            .with_context(|| format!("{} {}", say("Kunde inte ta bort", "Could not remove"), data.display()))?;
    }
    Ok(())
}

fn is_link(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink())
}

/// The database goes last: it is what shows that the folder is Anton's, so a removal that an open
/// file stopped can be tried again.
fn remove_data(data: &Path) -> std::io::Result<()> {
    if !is_link(data) {
        let mut paths: Vec<_> = std::fs::read_dir(data)?.map(|e| e.map(|e| e.path())).collect::<std::io::Result<_>>()?;
        paths.sort_by_key(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("jarvis.db")));
        for path in paths {
            if is_link(&path) {
                std::fs::remove_dir(&path).or_else(|_| std::fs::remove_file(&path))?;
            } else if path.is_dir() {
                std::fs::remove_dir_all(&path)?;
            } else {
                std::fs::remove_file(&path)?;
            }
        }
    }
    // Of a link only the link itself goes, never what it points to.
    std::fs::remove_dir(data)
}

/// The running uninstall.exe cannot delete itself: cmd does it once we have closed, and removes the
/// folder only if nothing is left in it.
#[cfg(windows)]
pub fn remove_uninstaller(dir: &Path) -> std::io::Result<std::process::Child> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    // The paths go through the environment and are read with !NAME!, after cmd has read the line,
    // so no character in them can become part of the command.
    const SCRIPT: &str = r#"/d /v:on /s /c "for /l %i in (1,1,60) do @(del /f /q "!ANTON_UNINSTALLER!" >nul 2>nul & if not exist "!ANTON_UNINSTALLER!" (rmdir "!ANTON_DIR!" >nul 2>nul & exit) else (ping -n 2 127.0.0.1 >nul))""#;
    std::process::Command::new("cmd")
        .raw_arg(SCRIPT)
        .env("ANTON_UNINSTALLER", dir.join(UNINSTALLER))
        // rmdir removes a link even when the folder it points to has files left.
        .env("ANTON_DIR", if is_link(dir) { Path::new("") } else { dir })
        // A folder that is somebody's working folder cannot be removed.
        .current_dir(std::env::temp_dir())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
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

    fn options(dir: &Path) -> Options {
        Options { dir: dir.into(), desktop: false, start_menu: false, register: false, bring_data: None }
    }

    #[test]
    fn a_typed_folder_gets_its_own_subfolder_unless_anton_is_there() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(typed_dir(tmp.path().into()), tmp.path().join("Jarvis"));
        std::fs::write(tmp.path().join("jarvis.exe"), "x").unwrap();
        assert_eq!(typed_dir(tmp.path().into()), tmp.path());
    }

    #[test]
    fn refuses_a_folder_whose_data_belongs_to_something_else() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir(tmp.path().join("data")).unwrap();
        std::fs::write(tmp.path().join("data/photo.jpg"), "mine").unwrap();
        let payload = Payload { files: vec![("jarvis.exe", b"new")] };
        assert!(install(&options(tmp.path()), &payload, |_, _| {}).is_err());
        assert!(!tmp.path().join("jarvis.exe").exists());
    }

    /// Holds a file the way Windows holds a running program: nobody else may write to it.
    #[cfg(windows)]
    fn hold(path: &Path) -> std::fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().read(true).share_mode(1).open(path).unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn a_running_program_stops_the_install_before_any_file_changes() {
        let tmp = tempfile::tempdir().unwrap();
        for name in PROGRAMS {
            std::fs::write(tmp.path().join(name), "old").unwrap();
        }
        let payload = Payload { files: vec![("jarvis.exe", b"new"), ("jarvis-mcp.exe", b"new")] };
        let held = hold(&tmp.path().join("jarvis-mcp.exe"));
        assert!(install(&options(tmp.path()), &payload, |_, _| {}).is_err());
        assert_eq!(std::fs::read(tmp.path().join("jarvis.exe")).unwrap(), b"old");
        drop(held);
        install(&options(tmp.path()), &payload, |_, _| {}).unwrap();
        for name in PROGRAMS {
            assert_eq!(std::fs::read(tmp.path().join(name)).unwrap(), b"new");
        }
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 3, "two programs and the uninstaller");
    }

    #[test]
    fn a_failed_swap_puts_the_earlier_programs_back() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("jarvis.exe"), "old").unwrap();
        // A non-empty folder in the way of the second file cannot be replaced.
        std::fs::write(tmp.path().join("jarvis-mcp.exe"), "old mcp").unwrap();
        std::fs::create_dir_all(tmp.path().join("jarvis-mcp.exe.old/x")).unwrap();
        let files: [(&str, &[u8]); 2] = [("jarvis.exe", b"new"), ("jarvis-mcp.exe", b"new")];
        assert!(publish(tmp.path(), &files, |_, _| {}).is_err());
        assert_eq!(std::fs::read(tmp.path().join("jarvis.exe")).unwrap(), b"old");
        assert_eq!(std::fs::read(tmp.path().join("jarvis-mcp.exe")).unwrap(), b"old mcp");
        assert!(!tmp.path().join("jarvis.exe.new").exists());
    }

    fn installed_beside_other_things(root: &Path) {
        std::fs::create_dir_all(root.join("data/accounts")).unwrap();
        std::fs::create_dir_all(root.join("Other program")).unwrap();
        for name in ["jarvis.exe", "jarvis-mcp.exe", "jarvis.exe.rollback", "jarvis-mcp.exe.0a.prior", "uninstall.exe",
            "data/jarvis.db", "Other program/save.dat", "jarvis-notes.txt"] {
            std::fs::write(root.join(name), name).unwrap();
        }
    }

    fn left(root: &Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(root).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    #[test]
    fn removing_the_files_leaves_everything_anton_did_not_put_there() {
        let tmp = tempfile::tempdir().unwrap();
        installed_beside_other_things(tmp.path());
        remove_files(tmp.path(), true).unwrap();
        assert_eq!(left(tmp.path()), ["Other program", "data", "jarvis-notes.txt", "uninstall.exe"]);
        remove_files(tmp.path(), false).unwrap();
        assert_eq!(left(tmp.path()), ["Other program", "jarvis-notes.txt", "uninstall.exe"]);
        // A data folder without Anton's database belongs to something else.
        std::fs::create_dir(tmp.path().join("data")).unwrap();
        std::fs::write(tmp.path().join("data/photo.jpg"), "mine").unwrap();
        remove_files(tmp.path(), false).unwrap();
        assert!(tmp.path().join("data/photo.jpg").exists());
        assert!(remove_files(Path::new(""), false).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn a_running_program_stops_the_uninstall_before_any_file_goes() {
        let tmp = tempfile::tempdir().unwrap();
        installed_beside_other_things(tmp.path());
        let before = left(tmp.path());
        let held = hold(&tmp.path().join("jarvis-mcp.exe"));
        assert!(remove_files(tmp.path(), false).is_err());
        assert_eq!(left(tmp.path()), before);
        drop(held);
    }

    #[cfg(windows)]
    #[test]
    fn the_uninstaller_goes_last_and_the_folder_only_when_it_is_empty() {
        let tmp = tempfile::tempdir().unwrap();
        for name in ["Program (1) & 100%inst !x! %TEMP%", "shared"] {
            let dir = tmp.path().join(name);
            std::fs::create_dir(&dir).unwrap();
            std::fs::write(dir.join(UNINSTALLER), "x").unwrap();
        }
        std::fs::write(tmp.path().join("shared/other.txt"), "mine").unwrap();
        let first = tmp.path().join("Program (1) & 100%inst !x! %TEMP%");
        let held = hold(&first.join(UNINSTALLER));
        let mut child = remove_uninstaller(&first).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1500));
        assert!(first.join(UNINSTALLER).exists(), "still open, like a window the owner has not closed");
        drop(held);
        child.wait().unwrap();
        assert!(!first.exists());
        remove_uninstaller(&tmp.path().join("shared")).unwrap().wait().unwrap();
        assert_eq!(left(&tmp.path().join("shared")), ["other.txt"]);

        // A link to a folder with data in it stays, so a new install finds the data.
        std::fs::write(tmp.path().join("shared").join(UNINSTALLER), "x").unwrap();
        let link = tmp.path().join("link");
        let made = std::process::Command::new("cmd").args(["/d", "/c", "mklink", "/J"])
            .arg(&link).arg(tmp.path().join("shared")).output().unwrap();
        assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
        remove_uninstaller(&link).unwrap().wait().unwrap();
        assert_eq!(left(&link), ["other.txt"]);
    }

    #[cfg(windows)]
    #[test]
    fn a_data_removal_that_an_open_file_stopped_can_be_tried_again() {
        let tmp = tempfile::tempdir().unwrap();
        installed_beside_other_things(tmp.path());
        let open = tmp.path().join("data/projects/a/notes.txt");
        std::fs::create_dir_all(open.parent().unwrap()).unwrap();
        std::fs::write(&open, "x").unwrap();
        let held = hold(&open);
        assert!(remove_files(tmp.path(), false).is_err());
        assert!(tmp.path().join("data/jarvis.db").exists());
        drop(held);
        remove_files(tmp.path(), false).unwrap();
        assert!(!tmp.path().join("data").exists());
    }

    #[test]
    fn refuses_an_empty_payload() {
        let tmp = tempfile::tempdir().unwrap();
        let payload = Payload { files: vec![("jarvis.exe", b"")] };
        let opts = Options { dir: tmp.path().join("x"), desktop: false, start_menu: false, register: false, bring_data: None };
        assert!(install(&opts, &payload, |_, _| {}).is_err());
    }

    #[test]
    fn a_manual_install_ends_an_update_that_was_cut_off() {
        let tmp = tempfile::tempdir().unwrap();
        let (dir, data) = (tmp.path().to_path_buf(), tmp.path().join("data"));
        std::fs::create_dir(&data).unwrap();
        let (db, journal) = (data.join("jarvis.db"), data.join("jarvis.db.update-journal"));
        let payload = Payload { files: vec![("jarvis.exe", b"exe"), ("jarvis-mcp.exe", b"mcp")] };
        let opts = Options { dir: dir.clone(), desktop: false, start_menu: false, register: false, bring_data: None };
        // The profile is not in place. Anton puts it back at his next start, and needs the record.
        std::fs::write(&journal, "start\n").unwrap();
        install(&opts, &payload, |_, _| {}).unwrap();
        assert!(journal.exists() && !db.exists());
        std::fs::write(&db, b"newest").unwrap();
        std::fs::write(dir.join("jarvis.exe.verifying"), "").unwrap();
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            std::fs::write(dir.join("jarvis.exe"), "during the update").unwrap();
            let _script = std::fs::File::options().read(true).write(true).share_mode(1).open(&journal).unwrap();
            assert!(install(&opts, &payload, |_, _| {}).is_err(), "changed programs that an update is changing");
            assert_eq!(std::fs::read(dir.join("jarvis.exe")).unwrap(), b"during the update");
        }
        install(&opts, &payload, |_, _| {}).unwrap();
        assert!(!journal.exists() && !dir.join("jarvis.exe.verifying").exists());
        assert_eq!(std::fs::read(&db).unwrap(), b"newest");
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
