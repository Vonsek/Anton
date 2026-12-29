//! Run-owned temp folders and the allow-list clean-up of Jarvis build and temp folders.
//!
//! Clean-up only ever considers two kinds of paths:
//! - `target-<leaf>` folders in the build root whose git worktree `<worktrees>/<leaf>` is on a
//!   branch merged into `main` and has no uncommitted changes;
//! - run temp folders `<storage>/Temp/runs/<run-id>` whose owner process is dead and older than
//!   the stale limit.
//!
//! Nothing else is listed or removed. The default mode is dry-run: `run_cleanup` lists what it
//! would remove and deletes nothing; only an explicit `CleanupMode::Execute` removes a candidate,
//! after re-checking it immediately before the removal. There is no recursive delete of a root
//! and no wildcard: one exact validated folder at a time.

use crate::paths::{Category, Paths};
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A run temp folder must be at least this old (and its owner dead) before clean-up lists it.
pub const RUN_TEMP_STALE_MS: i64 = 24 * 60 * 60 * 1000;
const OWNER_FILE: &str = "owner.json";

/// Dry-run lists and removes nothing; Execute removes only re-verified allow-list candidates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CleanupMode {
    #[default]
    DryRun,
    Execute,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CandidateKind {
    BuildTarget,
    RunTemp,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Candidate {
    pub path: PathBuf,
    pub kind: CandidateKind,
    pub bytes: u64,
    pub branch: Option<String>,
    pub worktree: Option<PathBuf>,
    pub run_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Skipped {
    pub path: PathBuf,
    pub reason: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CleanupPlan {
    pub candidates: Vec<Candidate>,
    pub skipped: Vec<Skipped>,
    pub total_bytes: u64,
}

#[derive(Debug, Clone)]
pub struct CleanupReport {
    pub mode: CleanupMode,
    pub planned: CleanupPlan,
    pub removed: Vec<Candidate>,
    pub removed_bytes: u64,
    pub skipped: Vec<Skipped>,
}

impl CleanupReport {
    /// Short Swedish text for the UI or a tool result.
    pub fn to_text(&self) -> String {
        let gb = |bytes: u64| bytes as f64 / 1_073_741_824.0;
        let mut out = String::new();
        if self.mode == CleanupMode::DryRun {
            out.push_str(&format!(
                "Torrkörning: {} mappar ({:.2} GB) kan tas bort. Inget raderades.\n",
                self.planned.candidates.len(),
                gb(self.planned.total_bytes)
            ));
        } else {
            out.push_str(&format!(
                "Städning: {} av {} mappar borttagna ({:.2} GB).\n",
                self.removed.len(),
                self.planned.candidates.len(),
                gb(self.removed_bytes)
            ));
        }
        for c in &self.planned.candidates {
            let tag = match c.kind {
                CandidateKind::BuildTarget => format!("bygge {}", c.branch.as_deref().unwrap_or("")),
                CandidateKind::RunTemp => format!("tempmapp {}", c.run_id.as_deref().unwrap_or("")),
            };
            out.push_str(&format!("  {} {:.2} GB  {}\n", c.path.display(), gb(c.bytes), tag));
        }
        out
    }
}

/// Live check for a running cargo/rustc process, shared with re-checks at Execute.
#[derive(Clone)]
pub struct LiveBuildCheck(Arc<dyn Fn() -> bool + Send + Sync>);

impl std::fmt::Debug for LiveBuildCheck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LiveBuildCheck")
    }
}

impl LiveBuildCheck {
    pub fn new(f: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }

    pub fn active(&self) -> bool {
        (self.0)()
    }
}

/// Where clean-up looks and what counts as stale. Defaults point at the real Jarvis folders;
/// tests and callers can pass their own roots.
#[derive(Debug, Clone)]
pub struct CleanupConfig {
    pub build_root: PathBuf,
    pub worktrees_root: PathBuf,
    pub paths: Paths,
    pub main_ref: String,
    pub now_ms: i64,
    pub stale_run_temp_ms: i64,
    /// True while cargo/rustc is running; no build target is listed then.
    pub active_build: bool,
    /// Extra live process check re-evaluated on every plan and before each Execute removal.
    pub live_build_check: Option<LiveBuildCheck>,
}

impl CleanupConfig {
    pub fn from_env() -> CleanupConfig {
        CleanupConfig {
            build_root: crate::paths::data_dir().join("builds"),
            worktrees_root: crate::paths::data_dir().join("worktrees"),
            paths: Paths::from_env(),
            main_ref: "main".into(),
            now_ms: crate::model::now_ms(),
            stale_run_temp_ms: RUN_TEMP_STALE_MS,
            active_build: false,
            live_build_check: Some(LiveBuildCheck::new(build_tools_running)),
        }
    }
}

fn live_build_active(cfg: &CleanupConfig) -> bool {
    cfg.active_build || cfg.live_build_check.as_ref().is_some_and(|c| c.active())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Owner {
    pid: u32,
    created_ms: i64,
    #[serde(default)]
    nonce: String,
}

/// A temp folder owned by one run: `<storage>/Temp/runs/<run-id>` with an `owner.json`.
/// It is removed when the guard drops unless `keep()` was called.
#[derive(Debug)]
pub struct RunTemp {
    paths: Paths,
    run_id: String,
    dir: PathBuf,
    nonce: String,
    keep: bool,
}

impl RunTemp {
    pub fn create(paths: &Paths) -> Result<RunTemp> {
        let id = format!("run-{}", uuid::Uuid::new_v4().simple());
        Self::create_with_id(paths, &id)
    }

    pub fn create_with_id(paths: &Paths, run_id: &str) -> Result<RunTemp> {
        let dir = paths.run_temp_dir(run_id)?;
        let runs = prepare_run_dir_parent(paths)?;
        if dir.parent() != Some(runs.as_path()) {
            bail!("Körningens tempmapp ligger inte i runs-mappen");
        }
        // Exclusive create: a folder that appeared meanwhile is never reused or adopted.
        std::fs::create_dir(&dir)?;
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let owner = Owner { pid: std::process::id(), created_ms: crate::model::now_ms(), nonce: nonce.clone() };
        if let Err(e) = std::fs::write(dir.join(OWNER_FILE), serde_json::to_vec(&owner)?) {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(e.into());
        }
        Ok(RunTemp { paths: paths.clone(), run_id: run_id.to_string(), dir, nonce, keep: false })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    /// One file or folder directly inside this run folder; names with separators, the
    /// owner marker (any case), Windows device names and trailing dots/spaces are refused.
    pub fn child(&self, name: &str) -> Result<PathBuf> {
        if !safe_child_name(name) {
            bail!("Ogiltigt filnamn i tempmappen: {name:?}");
        }
        Ok(self.dir.join(name))
    }

    /// Keep the folder after the guard drops (e.g. for an external tool still reading it).
    pub fn keep(mut self) -> RunTemp {
        self.keep = true;
        self
    }
}

impl Drop for RunTemp {
    fn drop(&mut self) {
        if self.keep || !self.paths.is_run_temp_dir(&self.dir) {
            return;
        }
        // Only remove the exact folder this guard created: parents must still be plain
        // folders, the leaf must not be a link, and owner.json must carry our nonce.
        if !run_ancestors_are_real(&self.paths) || is_link_path(&self.dir) {
            return;
        }
        let Some(owner) = read_owner(&self.dir) else { return };
        if owner.nonce == self.nonce && !self.nonce.is_empty() {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

fn plain_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path).map(|m| !is_link_like(&m) && m.is_dir()).unwrap_or(false)
}

fn ensure_plain_dir(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(m) => {
            if is_link_like(&m) {
                bail!("{} är en länk, inte en vanlig mapp", path.display());
            }
            if !m.is_dir() {
                bail!("{} är inte en mapp", path.display());
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir(path)?;
            if !plain_dir(path) {
                bail!("{} blev inte en vanlig mapp", path.display());
            }
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}

/// Creates the storage root, Temp and Temp/runs one level at a time, refusing links at every step.
fn prepare_run_dir_parent(paths: &Paths) -> Result<PathBuf> {
    let root = paths.root();
    if !root.is_absolute() {
        bail!("Lagringsroten måste vara absolut");
    }
    let temp = paths.category_dir(Category::Temp);
    let runs = temp.join("runs");
    if !root.exists() {
        if let Some(parent) = root.parent() {
            if parent.exists() {
                std::fs::create_dir(root)?;
            } else {
                std::fs::create_dir_all(root)?;
            }
        }
    }
    for dir in [root, temp.as_path(), runs.as_path()] {
        ensure_plain_dir(dir)?;
    }
    if !plain_dir(root) {
        bail!("Lagringsroten är inte en vanlig mapp");
    }
    Ok(runs)
}

fn run_ancestors_are_real(paths: &Paths) -> bool {
    let root = paths.root();
    if !root.is_absolute() {
        return false;
    }
    let temp = paths.category_dir(Category::Temp);
    let runs = temp.join("runs");
    [root, temp.as_path(), runs.as_path()].iter().all(|p| plain_dir(p))
}

/// True while a cargo or rustc process is running; a failed check counts as running.
pub fn build_tools_running() -> bool {
    #[cfg(windows)]
    {
        for image in ["cargo.exe", "rustc.exe"] {
            let mut c = std::process::Command::new("tasklist");
            c.args(["/NH", "/FO", "CSV", "/FI", &format!("IMAGENAME eq {image}")]);
            crate::providers::hide_window(&mut c);
            match c.output() {
                Ok(o) if o.status.success() => {
                    let text = String::from_utf8_lossy(&o.stdout).to_lowercase();
                    if text.contains(&format!("\"{image}\"")) {
                        return true;
                    }
                    let clean = text.trim().is_empty() || text.contains("info:");
                    if !clean {
                        return true; // unexpected output: fail closed
                    }
                }
                _ => return true, // process check failed: fail closed
            }
        }
        false
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// True when the process may still be alive. Any check error counts as alive (fail closed).
pub fn owner_alive(pid: u32) -> bool {
    #[cfg(windows)]
    {
        let mut c = std::process::Command::new("tasklist");
        c.args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"]);
        crate::providers::hide_window(&mut c);
        match c.output() {
            Ok(o) if o.status.success() => {
                let text = String::from_utf8_lossy(&o.stdout);
                if text.contains(&format!("\"{pid}\"")) {
                    true
                } else if text.trim().is_empty() || text.to_lowercase().contains("info:") {
                    false
                } else {
                    true
                }
            }
            _ => true,
        }
    }
    #[cfg(not(windows))]
    {
        match Path::new(&format!("/proc/{pid}")).try_exists() {
            Ok(exists) => exists,
            Err(_) => true,
        }
    }
}

/// Lists what clean-up would remove, using the real process check for run temp owners.
pub fn plan_cleanup(cfg: &CleanupConfig) -> CleanupPlan {
    plan_cleanup_with(cfg, &owner_alive)
}

/// Same as [`plan_cleanup`] with an injected liveness check (tests).
pub fn plan_cleanup_with(cfg: &CleanupConfig, alive: &dyn Fn(u32) -> bool) -> CleanupPlan {
    let mut plan = CleanupPlan::default();
    plan_build_targets(cfg, &mut plan);
    plan_run_temps(cfg, alive, &mut plan);
    plan.candidates.sort_by(|a, b| a.path.cmp(&b.path));
    plan.skipped.sort_by(|a, b| a.path.cmp(&b.path));
    plan.total_bytes = plan.candidates.iter().map(|c| c.bytes).sum();
    plan
}

/// Default clean-up: dry-run only (lists, removes nothing).
pub fn run_cleanup(cfg: &CleanupConfig) -> Result<CleanupReport> {
    run_cleanup_with(cfg, CleanupMode::default(), &owner_alive)
}

/// Runs clean-up in `mode`. Dry-run removes nothing; Execute re-checks each candidate right
/// before removing that one exact folder.
pub fn run_cleanup_with(
    cfg: &CleanupConfig,
    mode: CleanupMode,
    alive: &dyn Fn(u32) -> bool,
) -> Result<CleanupReport> {
    let planned = plan_cleanup_with(cfg, alive);
    let mut report = CleanupReport {
        mode,
        planned: planned.clone(),
        removed: Vec::new(),
        removed_bytes: 0,
        skipped: planned.skipped.clone(),
    };
    if mode == CleanupMode::DryRun {
        return Ok(report);
    }
    for candidate in planned.candidates {
        if !still_allowed(cfg, &candidate, alive) {
            report.skipped.push(Skipped { path: candidate.path, reason: "förändrades före borttagning".into() });
            continue;
        }
        if let Err(e) = std::fs::remove_dir_all(&candidate.path) {
            report.skipped.push(Skipped { path: candidate.path, reason: format!("kunde inte tas bort: {e}") });
            continue;
        }
        report.removed_bytes = report.removed_bytes.saturating_add(candidate.bytes);
        report.removed.push(candidate);
    }
    Ok(report)
}

fn still_allowed(cfg: &CleanupConfig, candidate: &Candidate, alive: &dyn Fn(u32) -> bool) -> bool {
    match candidate.kind {
        CandidateKind::BuildTarget => {
            if live_build_active(cfg) || !is_direct_child(&cfg.build_root, &candidate.path) {
                return false;
            }
            if is_link_path(&cfg.build_root) || is_link_path(&cfg.worktrees_root) {
                return false;
            }
            let Ok(rel) = candidate.path.strip_prefix(&cfg.build_root) else { return false };
            let rel = rel.to_string_lossy().to_string();
            let Some(leaf) = rel.strip_prefix("target-") else { return false };
            if !safe_leaf(leaf) || rel.eq_ignore_ascii_case("target-qa") {
                return false;
            }
            let worktree = cfg.worktrees_root.join(leaf);
            match check_build_target(cfg, &candidate.path, &worktree) {
                Ok(c) => c.branch == candidate.branch,
                Err(_) => false,
            }
        }
        CandidateKind::RunTemp => {
            if !run_ancestors_are_real(&cfg.paths)
                || !cfg.paths.is_run_temp_dir(&candidate.path)
                || is_link_path(&candidate.path)
                || !plain_dir(&candidate.path)
            {
                return false;
            }
            let Some(owner) = read_owner(&candidate.path) else { return false };
            !alive(owner.pid) && cfg.now_ms.saturating_sub(owner.created_ms) >= cfg.stale_run_temp_ms
        }
    }
}

fn plan_build_targets(cfg: &CleanupConfig, plan: &mut CleanupPlan) {
    if is_link_path(&cfg.build_root) || is_link_path(&cfg.worktrees_root) {
        return;
    }
    let Ok(rd) = std::fs::read_dir(&cfg.build_root) else { return };
    for entry in rd.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(leaf) = name.strip_prefix("target-") else { continue };
        let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
        if !meta.is_dir() && !is_link_like(&meta) {
            continue;
        }
        if !safe_leaf(leaf) {
            continue;
        }
        if name.eq_ignore_ascii_case("target-qa") {
            plan.skipped.push(Skipped { path, reason: "QA-målet är skyddat".into() });
            continue;
        }
        if is_link_like(&meta) {
            plan.skipped.push(Skipped { path, reason: "är en länk, inte en vanlig mapp".into() });
            continue;
        }
        if live_build_active(cfg) {
            plan.skipped.push(Skipped { path, reason: "cargo eller rustc kör just nu".into() });
            continue;
        }
        let worktree = cfg.worktrees_root.join(leaf);
        match check_build_target(cfg, &path, &worktree) {
            Ok(c) => plan.candidates.push(c),
            Err(reason) => plan.skipped.push(Skipped { path, reason }),
        }
    }
}

fn check_build_target(cfg: &CleanupConfig, target: &Path, worktree: &Path) -> std::result::Result<Candidate, String> {
    if live_build_active(cfg) {
        return Err("cargo eller rustc kör just nu".into());
    }
    if target.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("target-qa")) {
        return Err("QA-målet är skyddat".into());
    }
    if !is_direct_child(&cfg.build_root, target) {
        return Err("ligger inte direkt i byggroten".into());
    }
    if is_link_path(&cfg.build_root) || is_link_path(&cfg.worktrees_root) {
        return Err("en förälder är en länk".into());
    }
    if !worktree.is_dir() {
        return Err("ingen worktree för målet".into());
    }
    if is_link_path(worktree) {
        return Err("worktreen är en länk".into());
    }
    let facts = worktree_facts(worktree, &cfg.main_ref).map_err(|e| e.to_string())?;
    if facts.branch == cfg.main_ref {
        return Err("main-grenen".into());
    }
    if !facts.clean {
        return Err("worktreen har oincheckade ändringar".into());
    }
    if !facts.merged {
        return Err(format!("grenen {} är inte mergad i {}", facts.branch, cfg.main_ref));
    }
    let bytes = dir_size(target).map_err(|e| format!("kunde inte mäta mappen: {e}"))?;
    Ok(Candidate {
        path: target.to_path_buf(),
        kind: CandidateKind::BuildTarget,
        bytes,
        branch: Some(facts.branch),
        worktree: Some(worktree.to_path_buf()),
        run_id: None,
    })
}

struct WorktreeFacts {
    branch: String,
    merged: bool,
    clean: bool,
}

fn worktree_facts(worktree: &Path, main_ref: &str) -> Result<WorktreeFacts> {
    if git_text(worktree, &["rev-parse", "--is-inside-work-tree"])? != "true" {
        bail!("inte en git-worktree");
    }
    // A folder nested inside another checkout is not itself a worktree root.
    let top = git_text(worktree, &["rev-parse", "--show-toplevel"])?;
    let (Some(want), Some(got)) = (path_key(worktree), path_key(Path::new(&top))) else {
        bail!("kunde inte jämföra worktree-roten");
    };
    if want != got {
        bail!("är inte en worktree-rot");
    }
    let branch = git_text(worktree, &["rev-parse", "--abbrev-ref", "HEAD"])?;
    if branch.is_empty() || branch == "HEAD" || branch.starts_with('-') {
        bail!("worktreen står inte på en gren");
    }
    let clean = git_text(worktree, &["status", "--porcelain"])?.is_empty();
    let merged = git_ok(worktree, &["merge-base", "--is-ancestor", &branch, main_ref]);
    Ok(WorktreeFacts { branch, merged, clean })
}

#[cfg(test)]
thread_local! {
    /// How many times this thread has started Git.
    pub(crate) static GIT_STARTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The trimmed answer from one Git command.
pub(crate) fn git_text(cwd: &Path, args: &[&str]) -> Result<String> {
    #[cfg(test)]
    GIT_STARTS.with(|n| n.set(n.get() + 1));
    let mut c = std::process::Command::new("git");
    c.arg("--no-optional-locks").args(args).current_dir(cwd);
    // Git translates the note that it leaves in an unfinished checkout, see `finish_files`.
    c.env("LANGUAGE", "en");
    // A new checkout of a large project takes minutes. A question that hangs must still end.
    let limit = std::time::Duration::from_secs(if matches!(args.first(), Some(&("worktree" | "reset"))) { 600 } else { 60 });
    let out = crate::launch::run(&mut c, b"", limit).map_err(|e| anyhow::anyhow!("git saknas: {e}"))?;
    if out.timed_out() {
        bail!("git {} svarade inte i tid", args.join(" "));
    }
    if !out.ok() {
        bail!("git {} misslyckades", args.join(" "));
    }
    Ok(out.text().trim().to_string())
}

fn git_ok(cwd: &Path, args: &[&str]) -> bool {
    let mut c = std::process::Command::new("git");
    c.arg("--no-optional-locks").args(args).current_dir(cwd);
    crate::providers::hide_window(&mut c);
    c.output().map(|o| o.status.success()).unwrap_or(false)
}

fn plan_run_temps(cfg: &CleanupConfig, alive: &dyn Fn(u32) -> bool, plan: &mut CleanupPlan) {
    let runs = cfg.paths.category_dir(Category::Temp).join("runs");
    if !run_ancestors_are_real(&cfg.paths) {
        if std::fs::symlink_metadata(&runs).is_ok() {
            plan.skipped.push(Skipped { path: runs, reason: "en förälder är en länk".into() });
        }
        return;
    }
    let Ok(rd) = std::fs::read_dir(&runs) else { return };
    for entry in rd.flatten() {
        let path = entry.path();
        if !cfg.paths.is_run_temp_dir(&path) {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
        if is_link_like(&meta) {
            plan.skipped.push(Skipped { path, reason: "är en länk, inte en vanlig mapp".into() });
            continue;
        }
        if !meta.is_dir() {
            continue;
        }
        let run_id = entry.file_name().to_string_lossy().to_string();
        let Some(owner) = read_owner(&path) else {
            plan.skipped.push(Skipped { path, reason: "saknar giltig owner.json".into() });
            continue;
        };
        if alive(owner.pid) {
            plan.skipped.push(Skipped { path, reason: format!("körs fortfarande (pid {})", owner.pid) });
            continue;
        }
        if cfg.now_ms.saturating_sub(owner.created_ms) < cfg.stale_run_temp_ms {
            plan.skipped.push(Skipped { path, reason: "för ny för att rensas".into() });
            continue;
        }
        let bytes = match dir_size(&path) {
            Ok(b) => b,
            Err(e) => {
                plan.skipped.push(Skipped { path, reason: format!("kunde inte mäta mappen: {e}") });
                continue;
            }
        };
        plan.candidates.push(Candidate {
            path,
            kind: CandidateKind::RunTemp,
            bytes,
            branch: None,
            worktree: None,
            run_id: Some(run_id),
        });
    }
}

fn read_owner(dir: &Path) -> Option<Owner> {
    let data = std::fs::read(dir.join(OWNER_FILE)).ok()?;
    let owner: Owner = serde_json::from_slice(&data).ok()?;
    (owner.pid > 0 && owner.created_ms > 0).then_some(owner)
}

fn safe_leaf(leaf: &str) -> bool {
    !leaf.is_empty()
        && leaf.len() <= 80
        && leaf != "."
        && leaf != ".."
        && !leaf.contains(['/', '\\', ':'])
}

/// A file or folder name directly inside a run folder: no separators, no owner.json alias
/// (any case), no reserved Windows device names, no trailing dot/space, no wildcards.
fn safe_child_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 128 || name != name.trim() {
        return false;
    }
    if name == "." || name == ".." || name.ends_with('.') {
        return false;
    }
    if name.eq_ignore_ascii_case(OWNER_FILE) || is_reserved_device(name) {
        return false;
    }
    name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn is_reserved_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim().to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && matches!(stem.as_bytes()[3], b'1'..=b'9'))
}

fn path_key(path: &Path) -> Option<String> {
    let canon = std::fs::canonicalize(path).ok()?;
    let mut s = canon.to_string_lossy().replace('/', "\\").to_lowercase();
    if let Some(stripped) = s.strip_prefix("\\\\?\\") {
        s = stripped.to_string();
    }
    Some(s)
}

fn is_direct_child(root: &Path, path: &Path) -> bool {
    path.parent().is_some_and(|p| p == root) && path.file_name().is_some_and(|n| !n.is_empty())
}

fn dir_size(path: &Path) -> Result<u64> {
    let meta = std::fs::symlink_metadata(path)?;
    if is_link_like(&meta) {
        bail!("är en länk");
    }
    if meta.is_file() {
        return Ok(meta.len());
    }
    if !meta.is_dir() {
        return Ok(0);
    }
    let mut total = 0u64;
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        let meta = std::fs::symlink_metadata(entry.path())?;
        if is_link_like(&meta) {
            continue;
        }
        if meta.is_dir() {
            total = total.saturating_add(dir_size(&entry.path())?);
        } else if meta.is_file() {
            total = total.saturating_add(meta.len());
        }
    }
    Ok(total)
}

fn is_link_path(path: &Path) -> bool {
    std::fs::symlink_metadata(path).map(|m| is_link_like(&m)).unwrap_or(false)
}

/// A symbolic link, a junction or another reparse point: never follow it when files are removed.
pub(crate) fn is_link_like(meta: &std::fs::Metadata) -> bool {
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
