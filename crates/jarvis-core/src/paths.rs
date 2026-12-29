//! Where Jarvis keeps its data and its storage folders.
//!
//! The live data folder is portable: a `data` folder next to the program, unless
//! `JARVIS_HOME` points somewhere else. It always stays on the local disk.
//! Bulk storage (archives, cold builds, models, temp and so on) lives under the
//! local data folder by default. Override with `JARVIS_STORAGE_ROOT`. Storage is only
//! reachable through [`Paths`], which checks every path stays in its category.

use anyhow::{bail, Result};
use std::path::{Component, Path, PathBuf};

/// Environment variable that overrides the storage root (tests and fallback).
pub const STORAGE_ROOT_ENV: &str = "JARVIS_STORAGE_ROOT";
/// Keep bulk files beside the local data, unless explicitly redirected.
fn default_storage_root() -> PathBuf {
    data_dir().join("storage")
}

/// Free space on the work drive below this warns the owner.
pub const K_WARN_FREE_GB: f64 = 80.0;
/// Free space on the work drive below this blocks new heavy jobs.
pub const K_BLOCK_HEAVY_FREE_GB: f64 = 40.0;
/// Jarvis work never takes the work drive below this free reserve.
pub const K_CLEANUP_FLOOR_FREE_GB: f64 = 60.0;

pub fn data_dir() -> PathBuf {
    if let Some(h) = std::env::var_os("JARVIS_HOME") {
        return PathBuf::from(h);
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("data")))
        .unwrap_or_else(|| PathBuf::from("data"))
}

pub fn db_path() -> PathBuf {
    data_dir().join("jarvis.db")
}

pub fn accounts_dir() -> PathBuf {
    data_dir().join("accounts")
}

/// The MCP bridge binary shipped next to the GUI.
pub fn mcp_exe() -> PathBuf {
    let name = if cfg!(windows) { "jarvis-mcp.exe" } else { "jarvis-mcp" };
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join(name)))
        .unwrap_or_else(|| PathBuf::from(name))
}

/// The eight storage categories under the storage root. The folder names match
/// `scripts/env.ps1` (`JARVIS_STORAGE_FOLDERS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Category {
    Archives,
    Builds,
    Cache,
    Models,
    Artifacts,
    Temp,
    Logs,
    Backups,
}

impl Category {
    pub const ALL: [Category; 8] = [
        Category::Archives,
        Category::Builds,
        Category::Cache,
        Category::Models,
        Category::Artifacts,
        Category::Temp,
        Category::Logs,
        Category::Backups,
    ];

    pub fn folder(self) -> &'static str {
        match self {
            Category::Archives => "Archives",
            Category::Builds => "Builds",
            Category::Cache => "Cache",
            Category::Models => "Models",
            Category::Artifacts => "Artifacts",
            Category::Temp => "Temp",
            Category::Logs => "Logs",
            Category::Backups => "Backups",
        }
    }

    pub fn parse_folder(name: &str) -> Option<Category> {
        Category::ALL.into_iter().find(|c| c.folder() == name)
    }

    /// Soft quota in GB on the storage root.
    pub fn quota_gb(self) -> u64 {
        match self {
            Category::Archives => 600,
            Category::Builds => 200,
            Category::Models => 20,
            Category::Cache => 30,
            Category::Artifacts => 100,
            Category::Temp => 10,
            Category::Logs => 5,
            Category::Backups => 50,
        }
    }

    pub fn quota_bytes(self) -> u64 {
        self.quota_gb().saturating_mul(1024 * 1024 * 1024)
    }
}

/// The storage root and the only safe way to build paths under it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    root: PathBuf,
}

impl Paths {
    /// The process storage root from `JARVIS_STORAGE_ROOT`, else the local storage folder.
    pub fn from_env() -> Paths {
        Self::from_root_value(std::env::var_os(STORAGE_ROOT_ENV).map(PathBuf::from))
    }

    /// Only an absolute root is accepted; an empty or relative override falls back to local storage.
    pub fn from_root_value(value: Option<PathBuf>) -> Paths {
        match value {
            Some(v) if v.is_absolute() => Paths::with_root(v),
            _ => Paths::with_root(default_storage_root()),
        }
    }

    fn require_usable_root(&self) -> Result<()> {
        if norm_parts(&self.root).is_some() {
            return Ok(());
        }
        bail!("Lagringsroten måste vara en absolut sökväg utan . eller ..: {}", self.root.display());
    }

    pub fn with_root(root: impl Into<PathBuf>) -> Paths {
        // PathBuf::join handles trailing separators. Adding one to a drive-relative
        // prefix such as K: would incorrectly turn it into an absolute root.
        Paths { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn exists(&self) -> bool {
        self.require_usable_root().is_ok() && self.root.is_dir()
    }

    pub fn ensure_root(&self) -> Result<()> {
        self.require_usable_root()?;
        std::fs::create_dir_all(&self.root)?;
        Ok(())
    }

    pub fn category_dir(&self, category: Category) -> PathBuf {
        self.root.join(category.folder())
    }

    /// Creates the category folder when missing. Never creates anything outside the root.
    pub fn ensure_dir(&self, category: Category) -> Result<PathBuf> {
        self.require_usable_root()?;
        let dir = self.category_dir(category);
        std::fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    /// Which category a path belongs to, if any (case-insensitive on Windows).
    pub fn category_of(&self, path: &Path) -> Option<Category> {
        if !self.root.is_absolute() {
            return None;
        }
        Category::ALL.into_iter().find(|c| path_within(&self.category_dir(*c), path))
    }

    /// Fails unless `path` is inside (or equal to) the category folder. Paths
    /// with `.` or `..` anywhere are refused instead of folded.
    pub fn ensure_within(&self, category: Category, path: &Path) -> Result<()> {
        self.require_usable_root()?;
        if path_within(&self.category_dir(category), path) {
            return Ok(());
        }
        bail!(
            "{} ligger inte i {}",
            path.display(),
            self.category_dir(category).display()
        );
    }

    /// Temp folder owned by one run: `<root>\Temp\runs\<run_id>`.
    pub fn run_temp_dir(&self, run_id: &str) -> Result<PathBuf> {
        self.require_usable_root()?;
        if !safe_segment(run_id, 64) {
            bail!("Ogiltigt körid: {run_id:?}");
        }
        Ok(self.category_dir(Category::Temp).join("runs").join(run_id))
    }

    /// True for `<root>\Temp\runs\<one safe segment>` and nothing above it.
    /// Any `.`/`..` component makes it false; nothing is folded into another name.
    pub fn is_run_temp_dir(&self, path: &Path) -> bool {
        if !self.root.is_absolute() {
            return false;
        }
        let base = self.category_dir(Category::Temp).join("runs");
        let (Some(base), Some(p)) = (norm_parts(&base), norm_parts(path)) else {
            return false;
        };
        p.len() == base.len() + 1
            && p[..base.len()] == base[..]
            && safe_segment(&p[base.len()], 64)
            && path
                .file_name()
                .is_some_and(|n| n.to_string_lossy().to_lowercase() == p[base.len()])
    }

    /// Content-addressed model folder: `<root>\Models\<name>\<sha256>`.
    pub fn model_dir(&self, name: &str, sha256: &str) -> Result<PathBuf> {
        self.require_usable_root()?;
        if !safe_segment(name, 40) {
            bail!("Ogiltigt modellnamn: {name:?}");
        }
        let sha = sha256.to_ascii_lowercase();
        if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            bail!("Ogiltig SHA-256 för modellen {name}");
        }
        Ok(self.category_dir(Category::Models).join(name).join(sha))
    }

    /// One file in the content-addressed model folder.
    pub fn model_file(&self, name: &str, sha256: &str, file: &str) -> Result<PathBuf> {
        if !safe_file_name(file) {
            bail!("Ogiltigt filnamn: {file:?}");
        }
        Ok(self.model_dir(name, sha256)?.join(file))
    }

    /// Bytes currently stored in a category folder (missing folder = 0).
    /// The category folder itself must be a real folder: a junction/symlink there is
    /// an error, and linked folders/files inside are skipped. Read errors are returned,
    /// never counted as zero.
    pub fn used_bytes(&self, category: Category) -> Result<u64> {
        self.require_usable_root()?;
        let dir = self.category_dir(category);
        let meta = match std::fs::symlink_metadata(&dir) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(e.into()),
        };
        if is_link_like(&meta) {
            bail!("{} är en länk, inte en vanlig mapp", dir.display());
        }
        if !meta.is_dir() {
            bail!("{} är inte en mapp", dir.display());
        }
        fn sum(dir: &Path) -> Result<u64> {
            let mut total = 0u64;
            for entry in std::fs::read_dir(dir)? {
                let entry = entry?;
                let meta = std::fs::symlink_metadata(entry.path())?;
                if is_link_like(&meta) {
                    continue;
                }
                if meta.is_dir() {
                    total = total.saturating_add(sum(&entry.path())?);
                } else if meta.is_file() {
                    total = total.saturating_add(meta.len());
                }
            }
            Ok(total)
        }
        sum(&dir)
    }
}

/// True when `used + add` still fits the category quota.
pub fn fits_quota(category: Category, used_bytes: u64, add_bytes: u64) -> bool {
    used_bytes
        .checked_add(add_bytes)
        .is_some_and(|total| total <= category.quota_bytes())
}

/// Fails with a Swedish message when a write would pass the category quota.
pub fn check_quota(category: Category, used_bytes: u64, add_bytes: u64) -> Result<()> {
    if fits_quota(category, used_bytes, add_bytes) {
        return Ok(());
    }
    bail!(
        "{} är full ({} GB kvot)",
        category.folder(),
        category.quota_gb()
    );
}

/// Pressure level of the work drive from its free space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskState {
    Ok,
    Warn,
    BlockHeavy,
}

/// Warn below 80 GB free, block heavy jobs below 40 GB; a missing reading is conservative.
pub fn disk_state(free_gb: f64) -> DiskState {
    if !free_gb.is_finite() {
        return DiskState::BlockHeavy;
    }
    if free_gb < K_BLOCK_HEAVY_FREE_GB {
        DiskState::BlockHeavy
    } else if free_gb < K_WARN_FREE_GB {
        DiskState::Warn
    } else {
        DiskState::Ok
    }
}

/// True when the work drive still has its 60 GB reserve after reserving `needed_gb` for the job.
pub fn reserve_allows(free_gb: f64, needed_gb: f64) -> bool {
    if !free_gb.is_finite() || !needed_gb.is_finite() {
        return false;
    }
    free_gb - needed_gb.max(0.0) >= K_CLEANUP_FLOOR_FREE_GB
}

/// Letters, digits, `-` and `_`, 1..=max chars, never a Windows device name.
fn safe_segment(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && !is_reserved_device(s)
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn safe_file_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s != "."
        && s != ".."
        && !s.ends_with('.')
        && !is_reserved_device(s)
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Windows device names cannot be used for folders or files, with or without an extension.
fn is_reserved_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim().to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && matches!(stem.as_bytes()[3], b'1'..=b'9'))
}

fn is_link_like(meta: &std::fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}

/// Lower-case path components; `None` when the path is relative or contains
/// `.`/`..` or a `..` that climbs above the drive root. Nothing is folded.
fn norm_parts(path: &Path) -> Option<Vec<String>> {
    if !path.is_absolute() {
        return None;
    }
    // `components()` silently drops interior `.`; check the raw text so explicit
    // `.`/`..` segments are refused instead of accepted as an alias.
    let raw = path.to_string_lossy();
    if raw.split(['\\', '/']).any(|s| s == "." || s == "..") {
        return None;
    }
    let mut out: Vec<String> = Vec::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(pre) => out.push(pre.as_os_str().to_string_lossy().to_lowercase()),
            Component::RootDir => out.push("/".into()),
            Component::CurDir | Component::ParentDir => return None,
            Component::Normal(part) => out.push(part.to_string_lossy().to_lowercase()),
        }
    }
    Some(out)
}

pub(crate) fn path_within(root: &Path, path: &Path) -> bool {
    let (Some(root), Some(p)) = (norm_parts(root), norm_parts(path)) else {
        return false;
    };
    p.len() >= root.len() && p[..root.len()] == root[..]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories_cover_the_eight_h_folders_with_quotas() {
        assert_eq!(Category::ALL.len(), 8);
        let folders: Vec<&str> = Category::ALL.iter().map(|c| c.folder()).collect();
        assert_eq!(
            folders,
            ["Archives", "Builds", "Cache", "Models", "Artifacts", "Temp", "Logs", "Backups"]
        );
        assert_eq!(Category::Archives.quota_gb(), 600);
        assert_eq!(Category::Builds.quota_gb(), 200);
        assert_eq!(Category::Models.quota_gb(), 20);
        assert_eq!(Category::Cache.quota_gb(), 30);
        assert_eq!(Category::Artifacts.quota_gb(), 100);
        assert_eq!(Category::Temp.quota_gb(), 10);
        assert_eq!(Category::Logs.quota_gb(), 5);
        assert_eq!(Category::Backups.quota_gb(), 50);
        assert_eq!(Category::parse_folder("Models"), Some(Category::Models));
        assert_eq!(Category::parse_folder("models"), None);
        assert_eq!(Category::parse_folder("System"), None);
    }

    #[test]
    fn storage_root_is_portable_and_honours_override() {
        assert_eq!(default_storage_root(), data_dir().join("storage"));
        let p = Paths::with_root(r"R:\Storage");
        assert_eq!(p.root(), Path::new(r"R:\Storage"));
        assert_eq!(p.category_dir(Category::Archives), PathBuf::from(r"R:\Storage\Archives"));
        assert_eq!(p.category_dir(Category::Temp), PathBuf::from(r"R:\Storage\Temp"));
        assert!(Paths::from_root_value(Some(r"D:\Store".into())).root().ends_with("Store"));
        assert_eq!(Paths::from_root_value(None).root(), default_storage_root());
        assert_eq!(
            Paths::from_root_value(Some(r"relative\store".into())).root(),
            default_storage_root(),
            "a relative override falls back to local storage"
        );
        // The live data folder never moves with the storage root.
        let expected = match std::env::var_os("JARVIS_HOME") {
            Some(home) => PathBuf::from(home),
            None => std::env::current_exe().unwrap().parent().unwrap().join("data"),
        };
        assert_eq!(data_dir(), expected);
        assert_eq!(db_path(), expected.join("jarvis.db"));
    }

    #[test]
    fn ensures_only_category_folders_under_the_root() {
        let tmp = tempfile::tempdir().unwrap();
        let p = Paths::with_root(tmp.path());
        let d = p.ensure_dir(Category::Builds).unwrap();
        assert!(d.is_dir());
        assert_eq!(d, tmp.path().join("Builds"));
        assert!(!tmp.path().join("Models").exists());
        let fresh = Paths::with_root(tmp.path().join("sub"));
        assert!(!fresh.exists());
        fresh.ensure_root().unwrap();
        assert!(fresh.exists());
    }

    #[test]
    fn rejects_paths_outside_their_category() {
        let p = Paths::with_root(r"R:\Storage");
        assert!(p.ensure_within(Category::Temp, Path::new(r"R:\Storage\Temp\runs\a")).is_ok());
        assert!(p.ensure_within(Category::Temp, Path::new(r"R:\Storage\Temp")).is_ok());
        assert!(p.ensure_within(Category::Temp, Path::new(r"R:\Storage\Temp\..\Models\a")).is_err());
        assert!(p.ensure_within(Category::Temp, Path::new(r"R:\Storage\Models\a")).is_err());
        assert!(p.ensure_within(Category::Temp, Path::new(r"R:\Apps\Anton")).is_err());
        assert!(p.ensure_within(Category::Temp, Path::new(r"T:\Storage\Temp\x")).is_err());
        assert!(p.ensure_within(Category::Models, Path::new(r"R:\Storage\Temp\a")).is_err());
        assert!(p.ensure_within(Category::Temp, Path::new(r"R:\Storage\Temporary\a")).is_err());
        assert!(p.ensure_within(Category::Temp, Path::new(r"relative\path")).is_err());
        assert!(p.ensure_within(Category::Temp, Path::new(r"R:\Storage\Temp\..\..\Windows")).is_err());
        // Dot segments are refused even when they would stay inside the category.
        assert!(p.ensure_within(Category::Temp, Path::new(r"R:\Storage\Temp\runs\..\x")).is_err());
        assert!(p.ensure_within(Category::Temp, Path::new(r"R:\Storage\Temp\.\x")).is_err());
        // Case-insensitive on Windows drives/folders.
        #[cfg(windows)]
        assert!(p.ensure_within(Category::Temp, Path::new(r"r:\storage\temp\x")).is_ok());
        assert_eq!(p.category_of(Path::new(r"R:\Storage\Artefacts\x")), None);
        assert_eq!(p.category_of(Path::new(r"R:\Storage\Artifacts\x")), Some(Category::Artifacts));
    }

    #[test]
    fn relative_storage_root_is_refused_everywhere() {
        let rel = Paths::with_root(r"relative\store");
        assert!(rel.ensure_dir(Category::Temp).is_err());
        assert!(rel.ensure_root().is_err());
        assert!(rel.run_temp_dir("run-1").is_err());
        assert!(rel.model_dir("whisper-small", &"a".repeat(64)).is_err());
        assert!(rel.ensure_within(Category::Temp, Path::new(r"relative\store\Temp\x")).is_err());
        assert_eq!(rel.category_of(Path::new(r"relative\store\Temp\x")), None);
        assert!(!rel.is_run_temp_dir(Path::new(r"relative\store\Temp\runs\run-1")));
        assert!(rel.used_bytes(Category::Temp).is_err());
    }

    #[test]
    fn run_temp_dirs_live_under_temp_runs_with_safe_ids() {
        let p = Paths::with_root(r"R:\Storage");
        let d = p.run_temp_dir("run-20261216-abc_1").unwrap();
        assert_eq!(d, PathBuf::from(r"R:\Storage\Temp\runs\run-20261216-abc_1"));
        assert!(p.is_run_temp_dir(&d));
        assert!(!p.is_run_temp_dir(Path::new(r"R:\Storage\Temp\runs")));
        assert!(!p.is_run_temp_dir(Path::new(r"R:\Storage\Temp\other")));
        // Dot segments are never folded into a valid run dir name.
        assert!(!p.is_run_temp_dir(Path::new(r"R:\Storage\Temp\runs\other\..\victim")));
        assert!(!p.is_run_temp_dir(Path::new(r"R:\Storage\Temp\runs\..\victim")));
        assert!(!p.is_run_temp_dir(Path::new(r"R:\Storage\Temp\runs\.\victim")));
        assert!(!p.is_run_temp_dir(Path::new(r"R:\Storage\Temp\runs\..")));
        assert!(p.is_run_temp_dir(Path::new(r"R:\Storage\Temp\runs\Run-1")));
        for bad in ["", "../x", "a/b", r"a\b", "a b", "..", "åäö", "NUL", "COM1", &"x".repeat(65)] {
            assert!(p.run_temp_dir(bad).is_err(), "{bad:?} must be rejected");
        }
    }

    #[test]
    fn model_paths_are_content_addressed_and_validated() {
        let p = Paths::with_root(r"R:\Storage");
        let hash = "a".repeat(64);
        let m = p.model_dir("whisper-small", &hash).unwrap();
        assert_eq!(m, PathBuf::from(format!(r"R:\Storage\Models\whisper-small\{hash}")));
        let f = p.model_file("whisper-small", &hash, "ggml-small-q5_1.bin").unwrap();
        assert_eq!(f, m.join("ggml-small-q5_1.bin"));
        assert!(p.model_dir("whisper-small", &"A".repeat(64)).is_ok());
        assert!(p.model_dir("whisper-small", "abc").is_err());
        assert!(p.model_dir("whisper-small", &"g".repeat(64)).is_err());
        for bad in ["", "../x", "a/b", r"a\b", "a b", &"x".repeat(41), "NUL", "AUX", "COM1", "lpt9"] {
            assert!(p.model_dir(bad, &hash).is_err(), "name {bad:?} must be rejected");
        }
        for bad in [
            "", "..", "../x", r"a\b", "a/b", "NUL.bin", "nul", "CON.txt", "PRN", "AUX.log",
            "COM1.bin", "LPT9", "trailing.",
        ] {
            assert!(p.model_file("whisper-small", &hash, bad).is_err(), "file {bad:?} must be rejected");
        }
        assert!(p.model_file("whisper-small", &hash, "ggml-small-q5_1.bin").is_ok());
        assert!(p.model_file("whisper-small", &hash, "console.bin").is_ok());
    }

    #[test]
    fn quota_refuses_writes_past_the_category_limit() {
        assert_eq!(Category::Temp.quota_bytes(), 10 * 1024 * 1024 * 1024);
        assert!(check_quota(Category::Temp, 0, Category::Temp.quota_bytes()).is_ok());
        assert!(check_quota(Category::Temp, Category::Temp.quota_bytes(), 1).is_err());
        assert!(check_quota(Category::Temp, u64::MAX, 1).is_err());
        assert!(check_quota(Category::Models, 5, 10).is_ok());
    }

    #[test]
    fn used_bytes_sums_files_in_a_category() {
        let tmp = tempfile::tempdir().unwrap();
        let p = Paths::with_root(tmp.path());
        let d = p.ensure_dir(Category::Logs).unwrap();
        std::fs::create_dir_all(d.join("a")).unwrap();
        std::fs::write(d.join("a/one.log"), b"12345").unwrap();
        std::fs::write(d.join("two.log"), b"123").unwrap();
        assert_eq!(p.used_bytes(Category::Logs).unwrap(), 8);
        assert_eq!(p.used_bytes(Category::Models).unwrap(), 0);
    }

    #[cfg(windows)]
    #[test]
    fn used_bytes_skips_junction_entries_and_refuses_a_linked_category_root() {
        let tmp = tempfile::tempdir().unwrap();
        let p = Paths::with_root(tmp.path());
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("big.bin"), vec![7u8; 1024]).unwrap();

        let logs = p.ensure_dir(Category::Logs).unwrap();
        std::fs::write(logs.join("own.log"), b"1234").unwrap();
        let link = logs.join("linked");
        let ok = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&outside)
            .output()
            .unwrap();
        assert!(ok.status.success(), "mklink /J failed: {}", String::from_utf8_lossy(&ok.stderr));
        assert_eq!(p.used_bytes(Category::Logs).unwrap(), 4, "junction target must not be counted");

        let models = p.category_dir(Category::Models);
        let ok = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&models)
            .arg(&outside)
            .output()
            .unwrap();
        assert!(ok.status.success(), "mklink /J failed: {}", String::from_utf8_lossy(&ok.stderr));
        assert!(p.used_bytes(Category::Models).is_err(), "a linked category root must be an error");
        // Remove links first so tempdir cleanup never walks the target.
        let _ = std::fs::remove_dir(&link);
        let _ = std::fs::remove_dir(&models);
    }

    #[test]
    fn disk_reserves_warn_block_and_keep_the_cleanup_floor() {
        assert_eq!(disk_state(120.0), DiskState::Ok);
        assert_eq!(disk_state(80.0), DiskState::Ok);
        assert_eq!(disk_state(79.9), DiskState::Warn);
        assert_eq!(disk_state(40.0), DiskState::Warn);
        assert_eq!(disk_state(39.9), DiskState::BlockHeavy);
        assert_eq!(disk_state(f64::NAN), DiskState::BlockHeavy);
        assert!(reserve_allows(100.0, 40.0));
        assert!(!reserve_allows(100.0, 40.1));
        assert!(reserve_allows(70.0, 10.0));
        assert!(!reserve_allows(70.0, 11.0));
        assert!(!reserve_allows(55.0, 0.0));
        assert!(reserve_allows(65.0, -5.0));
        assert!(!reserve_allows(f64::NAN, 1.0));
    }

    #[test]
    fn env_script_mirrors_the_storage_root_and_folders() {
        let text = include_str!("../../../scripts/env.ps1");
        assert!(!text.contains("JARVIS_STORAGE_ROOT ="), "leave the portable default and user override intact");
        let csv = Category::ALL.iter().map(|c| c.folder()).collect::<Vec<_>>().join(",");
        assert!(text.contains(&format!("JARVIS_STORAGE_FOLDERS = '{csv}'")), "env.ps1 folders must match paths.rs");
    }
    #[test]
    fn qa_strict_run_path() {
        let p = Paths::with_root(r"R:\fixture");
        assert!(!p.is_run_temp_dir(Path::new(r"R:\fixture\Temp\runs\other\..\victim")));
    }
    #[test]
    fn qa_reject_device_names() {
        let p = Paths::with_root(r"R:\fixture");
        assert!(p.model_file("model", &"f".repeat(64), "NUL.bin").is_err());
    }
    #[test]
    fn qa_relative_root_does_not_authorize_relative_path() {
        let p = Paths::with_root("relative");
        assert!(p.ensure_within(Category::Temp, Path::new(r"relative\Temp\x")).is_err());
    }
    #[cfg(windows)]
    #[test]
    fn ambiguous_storage_roots_cannot_redirect_run_folders() {
        for root in [r"R:", r"R:\fixture\..", r"R:\fixture\.\store"] {
            let paths = Paths::with_root(root);
            assert!(paths.run_temp_dir("run1").is_err(), "accepted root {root}");
        }
        let drive = Paths::with_root(r"R:\");
        assert_eq!(drive.run_temp_dir("run1").unwrap(), Path::new(r"R:\Temp\runs\run1"));
    }
}
