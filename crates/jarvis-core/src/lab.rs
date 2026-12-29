//! Owner-triggered checks in a disposable source copy.
use crate::archive;
use anyhow::Result;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Check {
    #[default]
    Rust,
    Python,
    Node,
    AntonUi,
    /// A command that the owner wrote for this project.
    Own,
}

impl Check {
    /// A Cargo project never silently falls back to another suite if its lock
    /// file is missing. A different project type requires a fresh grant.
    pub(crate) fn project(root: &Path) -> Result<Option<Self>> {
        if root.as_os_str().is_empty() {
            return Ok(None);
        }
        if root.join("Cargo.toml").try_exists()? {
            return Ok(Some(Self::Rust));
        }
        if root.join("pyproject.toml").try_exists()? {
            return Ok(Some(Self::Python));
        }
        if root.join("package.json").try_exists()? {
            return Ok(Some(Self::Node));
        }
        Ok(None)
    }

    pub(crate) fn require_layout(self, root: &Path) -> Result<()> {
        match self {
            Self::Rust | Self::AntonUi => anyhow::ensure!(
                root.join("Cargo.toml").is_file() && root.join("Cargo.lock").is_file(),
                "Select a project containing Cargo.toml and Cargo.lock."
            ),
            Self::Python => anyhow::ensure!(
                root.join("pyproject.toml").is_file() && root.join("tests").is_dir()
                    && !root.join("Cargo.toml").try_exists()?,
                "Select a Python project containing pyproject.toml and a tests folder."
            ),
            Self::Node => anyhow::ensure!(
                root.join("package.json").is_file()
                    && (root.join("test").is_dir() || root.join("tests").is_dir())
                    && Self::project(root)? == Some(Self::Node),
                "Select a Node.js project containing package.json and a test or tests folder."
            ),
            Self::Own => anyhow::ensure!(root.is_dir(), "Select a project folder."),
        }
        Ok(())
    }

    pub(crate) fn command_label(self) -> &'static str {
        match self {
            Self::Rust => "cargo test --workspace --locked --offline",
            Self::Python => "Python unittest discovery in tests/",
            Self::Node => "node:test discovery in test/ and tests/",
            Self::AntonUi => "Anton UI tests",
            Self::Own => "Projektets eget testkommando",
        }
    }

    pub(crate) fn runner(self) -> &'static str {
        match self {
            Self::Rust => "cargo-test",
            Self::Python => "python-unittest",
            Self::Node => "node-test",
            Self::AntonUi => "anton-ui",
            Self::Own => "own-command",
        }
    }
}

/// The answer to whether a test may continue, for a caller that can only say yes or no.
pub fn go_on(running: &dyn Fn() -> bool) -> Result<()> {
    anyhow::ensure!(running(), "Testerna stoppades.");
    Ok(())
}

pub fn verify(snapshot: &Path, run: &Path, check: Check) -> Result<PathBuf> {
    verify_while(snapshot, run, check, None, &|| Ok(()))
}

/// A test that hangs would hold the only place for heavy work for ever.
pub(crate) struct Limit {
    /// Without a new line in the log. Cargo reports long before this.
    quiet: Duration,
    total: Duration,
    /// Bytes in the log. A test that prints in a loop can fill the disk within the time.
    size: u64,
}

/// Far above the log of any normal test.
const LOG_SIZE: u64 = 200 << 20;

/// For a step of Anton's change to himself. It can wait in the line for builds, and a release build is quiet.
pub(crate) const STEP_LIMIT: Limit = Limit { quiet: Duration::from_secs(3 * 60 * 60), total: Duration::from_secs(8 * 60 * 60), size: LOG_SIZE };

const LIMIT: Limit = Limit { quiet: Duration::from_secs(20 * 60), total: Duration::from_secs(60 * 60), size: LOG_SIZE };

impl Limit {
    fn check(&self, started: Instant, log: &Path, seen: &mut (u64, Instant)) -> Result<()> {
        let size = std::fs::metadata(log).map_or(0, |meta| meta.len());
        if size != seen.0 {
            *seen = (size, Instant::now());
        }
        anyhow::ensure!(size <= self.size, "Testerna stoppades. Loggen blev större än {} MB.", self.size >> 20);
        let minutes = |limit: Duration| limit.as_secs() / 60;
        anyhow::ensure!(seen.1.elapsed() < self.quiet,
            "Testerna stoppades. De skrev inget på {} minuter.", minutes(self.quiet));
        anyhow::ensure!(started.elapsed() < self.total,
            "Testerna stoppades. De blev inte klara på {} minuter.", minutes(self.total));
        Ok(())
    }
}

/// A test command to suggest for this project. Empty when a built-in runner can run its tests as
/// they are, and nothing when the project has no tests that Anton knows how to start.
pub(crate) fn suggest(root: &Path) -> Option<String> {
    let read = |name: &str| std::fs::read_to_string(root.join(name)).unwrap_or_default();
    let has = |name: &str| root.join(name).is_file();
    let command = match Check::project(root).ok()? {
        Some(Check::Rust) if has("Cargo.lock") => "",
        Some(Check::Rust) => "cargo test --workspace",
        Some(Check::Python) => {
            let text = read("pyproject.toml");
            // An empty list of packages, or none at all. The built-in runner installs nothing.
            let packages = text.lines().map(str::trim).any(|l| {
                l.strip_prefix("dependencies").map(|v| v.trim_start_matches([' ', '=']).replace(' ', ""))
                    .is_some_and(|v| !v.starts_with("[]"))
            }) || has("requirements.txt");
            if text.contains("pytest") || has("pytest.ini") || has("conftest.py") || root.join("tests/conftest.py").is_file() {
                "python -m pytest"
            } else if packages {
                "python -m unittest discover -s tests"
            } else if root.join("tests").is_dir() {
                ""
            } else {
                return None;
            }
        }
        Some(Check::Node) => {
            let package: serde_json::Value = serde_json::from_str(&read("package.json")).ok()?;
            let packages = ["dependencies", "devDependencies"].iter()
                .any(|k| package[k].as_object().is_some_and(|o| !o.is_empty()));
            let script = package["scripts"]["test"].as_str().filter(|s| !s.contains("no test specified"));
            let folder = root.join("test").is_dir() || root.join("tests").is_dir();
            if !packages && folder && script.is_none_or(|s| s.starts_with("node ")) {
                ""
            } else if script.is_none() {
                return None;
            } else if has("pnpm-lock.yaml") {
                "pnpm install --frozen-lockfile && pnpm test"
            } else if has("yarn.lock") {
                "yarn install --frozen-lockfile && yarn test"
            } else if has("package-lock.json") {
                "npm ci && npm test"
            } else {
                "npm install --no-package-lock && npm test"
            }
        }
        _ if has("go.mod") => "go test ./...",
        _ => return None,
    };
    Some(command.into())
}

/// The owner's command in the shell the owner writes it for. Keys that Anton itself was started
/// with are not passed on.
fn own_command(command: &str, temp: &Path) -> std::process::Command {
    #[cfg(windows)]
    let mut cmd = {
        use std::os::windows::process::CommandExt;
        let mut cmd = std::process::Command::new("cmd");
        // /s keeps every quote in the command as it was written.
        cmd.args(["/d", "/s", "/c"]).raw_arg(format!("\"{command}\""));
        cmd
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let mut cmd = std::process::Command::new("sh");
        cmd.args(["-c", command]);
        cmd
    };
    for (name, _) in std::env::vars_os() {
        let upper = name.to_string_lossy().to_uppercase();
        if ["KEY", "TOKEN", "SECRET", "PASSWORD", "CREDENTIAL"].iter().any(|part| upper.contains(part)) {
            cmd.env_remove(&name);
        }
    }
    for name in ["TMP", "TEMP", "TMPDIR"] {
        cmd.env(name, temp);
    }
    // Test runners that would otherwise wait for changes run once.
    cmd.env("CI", "1").env("PYTHONDONTWRITEBYTECODE", "1").env("CARGO_TARGET_DIR", temp);
    cmd
}

/// Copies kept beside the restore point. The newest are the ones a test message points at.
const KEPT_COPIES: usize = 3;
/// Logs of automatic tests that are kept per project.
const KEPT_LOGS: usize = 50;
/// An interrupted test run leaves its folder. No run lasts this long.
const ABANDONED: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

/// Removes old source copies and test folders of one project from Anton's own `data/lab/<project>`.
/// `restored-…` folders are the owner's. The newest logs of automatic tests stay.
pub fn tidy_copies(root: &Path, restore_point: Option<&str>) {
    let is_id = |name: &str| name.len() == 12 && name.bytes().all(|c| c.is_ascii_hexdigit());
    let mut copies = Vec::new();
    let mut logs = Vec::new();
    for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let Ok(meta) = std::fs::symlink_metadata(entry.path()) else { continue };
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else { continue };
        let made = meta.created().or_else(|_| meta.modified()).unwrap_or_else(|_| std::time::SystemTime::now());
        if meta.is_file() && name.starts_with("auto-") && name.ends_with(".log") {
            logs.push((made, entry.path()));
            continue;
        }
        if !meta.is_dir() || crate::storage::is_link_like(&meta) {
            continue;
        }
        let id = name.strip_prefix("check-").unwrap_or(&name).to_owned();
        if is_id(&id) {
            copies.push((made, id, entry.path()));
        } else if name.starts_with(".tmp") && made.elapsed().is_ok_and(|age| age > ABANDONED) {
            remove_copy(&entry.path());
        }
    }
    copies.sort_by_key(|(made, ..)| std::cmp::Reverse(*made));
    let mut kept: Vec<String> = Vec::new();
    for (_, id, path) in copies {
        if Some(id.as_str()) == restore_point || kept.contains(&id) {
            continue;
        }
        if kept.len() < KEPT_COPIES {
            kept.push(id);
        } else {
            remove_copy(&path);
        }
    }
    logs.sort_by_key(|(made, _)| std::cmp::Reverse(*made));
    for (_, path) in logs.into_iter().skip(KEPT_LOGS) {
        if let Err(e) = std::fs::remove_file(&path) {
            eprintln!("Could not remove an old test log: {e}");
        }
    }
}

/// How much of a long log is kept from its beginning, and from its end.
const LOG_END: u64 = 2 << 20;

/// Copies a test log. The middle of a very long one says nothing that its ends do not.
pub(crate) fn copy_log(log: &Path, copy: &Path) -> std::io::Result<()> {
    use std::io::{copy as write, Read, Seek, SeekFrom, Write};
    let mut log = std::fs::File::open(log)?;
    let mut copy = std::fs::File::create(copy)?;
    let left_out = log.metadata()?.len().saturating_sub(2 * LOG_END);
    if left_out > 0 {
        write(&mut (&mut log).take(LOG_END), &mut copy)?;
        writeln!(copy, "\n[… {left_out} bytes …]")?;
        log.seek(SeekFrom::End(-(LOG_END as i64)))?;
    }
    write(&mut log, &mut copy)?;
    Ok(())
}

fn remove_copy(path: &Path) {
    if let Err(e) = std::fs::remove_dir_all(path) {
        eprintln!("Could not remove an old test copy: {e}");
    }
}

#[test]
fn old_test_copies_are_removed_but_never_the_restore_point_or_restored_files() {
    let dir = tempfile::tempdir().unwrap();
    let ids: Vec<String> = (0..6).map(|n| format!("{n:012x}")).collect();
    for id in &ids {
        for name in [id.clone(), format!("check-{id}")] {
            std::fs::create_dir(dir.path().join(&name)).unwrap();
            std::fs::write(dir.path().join(name).join("file"), "x").unwrap();
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    for name in ["restored-000000000001", ".tmpNow", "notes"] {
        std::fs::create_dir(dir.path().join(name)).unwrap();
    }
    std::fs::write(dir.path().join("auto-1.log"), "log").unwrap();
    tidy_copies(dir.path(), Some(&ids[0]));
    let mut left: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    left.sort();
    let mut expected: Vec<String> = [&ids[0], &ids[3], &ids[4], &ids[5]].iter().flat_map(|id| [id.to_string(), format!("check-{id}")]).collect();
    expected.extend([".tmpNow", "auto-1.log", "notes", "restored-000000000001"].map(String::from));
    expected.sort();
    assert_eq!(left, expected);
}

#[test]
fn only_the_newest_logs_of_automatic_tests_are_kept() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("auto-first.log"), "log").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(50));
    for n in 0..KEPT_LOGS {
        std::fs::write(dir.path().join(format!("auto-{n}.log")), "log").unwrap();
    }
    std::fs::write(dir.path().join("notes.log"), "the owner's").unwrap();
    tidy_copies(dir.path(), None);
    assert!(!dir.path().join("auto-first.log").exists());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), KEPT_LOGS + 1);
}

#[test]
fn a_very_long_log_is_copied_with_only_its_beginning_and_its_end() {
    let dir = tempfile::tempdir().unwrap();
    let (log, copy) = (dir.path().join("test.log"), dir.path().join("auto-1.log"));
    for (size, whole) in [(10, true), (3 * LOG_END as usize, false)] {
        std::fs::write(&log, format!("first{}the reason", "x".repeat(size))).unwrap();
        copy_log(&log, &copy).unwrap();
        let text = std::fs::read_to_string(&copy).unwrap();
        assert!(text.starts_with("first") && text.ends_with("the reason"));
        assert_eq!(text == std::fs::read_to_string(&log).unwrap(), whole);
        assert!(text.len() < 2 * LOG_END as usize + 100);
    }
}

/// The tested copy must still be the source that was reviewed. An own command may add files, such
/// as a build or a cache, but not change the ones it tests.
pub(crate) fn source_kept(copy: &Path, check: Check, entries: &[archive::ArchiveEntry], digest: &str) -> Result<bool> {
    if check != Check::Own {
        return Ok(archive::source_digest(copy)? == digest);
    }
    for entry in entries {
        match std::fs::read(copy.join(&entry.path)) {
            Ok(bytes) if archive::sha256_hex(&bytes) == entry.sha256 => {}
            Ok(_) => return Ok(false),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(true)
}

/// Stop only the process started for this test. Reap it before deleting the
/// copy and releasing its resource lease.
pub(crate) fn guarded_status(
    cmd: &mut std::process::Command,
    permitted: &dyn Fn() -> Result<()>,
    log: &Path,
    limit: &Limit,
) -> Result<std::process::ExitStatus> {
    permitted()?;
    let mut child = cmd.spawn()?;
    let started = Instant::now();
    let mut seen = (0, started);
    let reason = loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {}
            Err(error) => break anyhow::Error::from(error),
        }
        if let Err(error) = permitted().and_then(|()| limit.check(started, log, &mut seen)) {
            break error;
        }
        std::thread::sleep(Duration::from_millis(180));
    };
    crate::supervisor::kill_tree(child.id());
    if child.try_wait()?.is_none() {
        child.kill()?;
    }
    child.wait()?;
    if let Ok(mut file) = std::fs::OpenOptions::new().append(true).open(log) {
        use std::io::Write;
        let _ = writeln!(file, "\n{reason:#}");
    }
    Err(reason)
}

pub fn verify_while(
    snapshot: &Path,
    run: &Path,
    check: Check,
    command: Option<&str>,
    permitted: &dyn Fn() -> Result<()>,
) -> Result<PathBuf> {
    use anyhow::ensure;
    use std::{
        fs,
        io::{BufRead, BufReader},
        process::{Command, Stdio},
    };
    fs::create_dir(run)?;
    let copy = run.join("project");
    ensure!(
        archive::restore_archive(snapshot, &copy)?.verified,
        "Kopian kunde inte verifieras."
    );
    check.require_layout(&copy)?;
    let log = run.join("test.log");
    let file = fs::File::create_new(&log)?;
    let builds = tempfile::tempdir_in(run)?;
    let mut cmd = if check == Check::Own {
        own_command(command.ok_or_else(|| anyhow::anyhow!("Testkommandot saknas."))?, builds.path())
    } else if matches!(check, Check::Python | Check::Node) {
        // Use the built-in runners. Never invoke project install hooks or
        // inherit provider settings. Test code still has local OS privileges.
        let mut runner = if check == Check::Python {
            let mut python = Command::new(if cfg!(windows) { "python" } else { "python3" });
            python.args(["-I", "-B", "-S", "-X", "utf8", "-c", include_str!("lab/python_suite.py")]);
            python
        } else {
            // Run from a file outside the source snapshot. Eval arguments can
            // be inherited by test children instead of running their files.
            let script = builds.path().join("node_suite.cjs");
            fs::write(&script, include_str!("lab/node_suite.cjs"))?;
            let mut node = Command::new("node");
            // The test copy and runner directory are siblings. Node 22 on
            // Windows rejects Rust's canonical drive prefix before startup.
            let folder = builds.path().file_name()
                .ok_or_else(|| anyhow::anyhow!("Missing temporary runner directory."))?;
            node.arg(Path::new("..").join(folder).join("node_suite.cjs"));
            node
        };
        runner.env_clear();
        for name in ["SystemRoot", "WINDIR", "PATH"] {
            if let Some(value) = std::env::var_os(name) {
                runner.env(name, value);
            }
        }
        for name in ["TMP", "TEMP", "TMPDIR"] {
            runner.env(name, builds.path());
        }
        runner
    } else {
        let mut cargo = Command::new("cargo");
        cargo.args(["test", "--locked", "--offline", "-j", "2"])
            .env("CARGO_TARGET_DIR", builds.path())
            .env("JARVIS_SHOTS", run.join("shots"));
        cargo
    };
    crate::providers::hide_window(&mut cmd);
    cmd.current_dir(&copy)
        .stdin(Stdio::null())
        .stdout(file.try_clone()?)
        .stderr(file);
    if check == Check::AntonUi {
        ensure!(
            crate::selfbuild::is_source(&copy),
            "Välj Antons källkod för visuell QA."
        );
        cmd.args([
            "-p",
            "jarvis-app",
            "--bin",
            "jarvis",
            "--",
            "every_page_renders",
            "subscription_center",
            "usage_page",
            "clicking_an_agent",
            "--test-threads=1",
        ]);
    } else if check == Check::Rust {
        cmd.arg("--workspace");
    }
    let status = guarded_status(&mut cmd, permitted, &log, &LIMIT);
    builds.close()?;
    let status = status?;
    ensure!(
        status.success(),
        "Testerna misslyckades. Se {}",
        log.display()
    );
    if check == Check::Own {
        return Ok(log);
    }
    let mut passed = false;
    for line in BufReader::new(fs::File::open(&log)?).lines() {
        let line = line?;
        let proof = match check {
            Check::Python => line.strip_prefix("Anton unittest: ").and_then(|s| s.strip_suffix(" passed")),
            Check::Node => line.strip_prefix("Anton node:test: ").and_then(|s| s.strip_suffix(" passed")),
            Check::Rust | Check::AntonUi | Check::Own => line.strip_prefix("test result: ok. "),
        };
        if let Some(result) = proof {
            passed |= result
                .split_whitespace()
                .next()
                .and_then(|n| n.parse::<u64>().ok())
                .is_some_and(|n| n > 0);
        }
    }
    ensure!(
        passed,
        "Inga godkända tester registrerades i {}",
        log.display()
    );
    if check == Check::AntonUi {
        for shot in [
            "01-kommandocentral.png",
            "02-team.png",
            "19f-forbrukning.png",
        ] {
            ensure!(
                run.join("shots").join(shot).metadata()?.len() > 0,
                "Saknad bild {shot}"
            );
        }
    }
    Ok(log)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn lab_snapshot_restores_source_without_secrets_or_builds() {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("source");
        fs::create_dir(&project).unwrap();
        for name in [
            ".git",
            "target",
            "node_modules",
            ".env",
            "key.pem",
            "main.rs",
        ] {
            fs::write(project.join(name), "original").unwrap();
        }
        let snapshot = tmp.path().join("snapshot");
        let report = archive::snapshot_source(&project, &snapshot).unwrap();
        assert_eq!(report.files, 1);
        fs::write(project.join("main.rs"), "changed").unwrap();
        let restore = tmp.path().join("restore");
        assert!(
            archive::restore_archive(&snapshot, &restore)
                .unwrap()
                .verified
        );
        assert_eq!(
            fs::read_to_string(restore.join("main.rs")).unwrap(),
            "original"
        );
        assert_eq!(
            fs::read_to_string(project.join("main.rs")).unwrap(),
            "changed"
        );
    }

    #[test]
    fn a_test_that_hangs_is_stopped_and_the_log_says_why() {
        let tmp = tempfile::tempdir().unwrap();
        let log = tmp.path().join("test.log");
        let minute = Duration::from_secs(60);
        for (quiet, total, size, prints) in [
            (Duration::from_secs(1), minute, LOG_SIZE, false),
            (minute, Duration::from_secs(1), LOG_SIZE, true),
            (minute, minute, 5, true),
        ] {
            let file = fs::File::create(&log).unwrap();
            let loops = if prints { "echo still here" } else { "ver >nul" };
            let mut cmd = if cfg!(windows) {
                let mut cmd = std::process::Command::new("cmd");
                cmd.args(["/d", "/c", &format!("for /l %i in (1,1,60) do @({loops} & ping -n 2 127.0.0.1 >nul)")]);
                cmd
            } else {
                let mut cmd = std::process::Command::new("sleep");
                cmd.arg("60");
                cmd
            };
            crate::providers::hide_window(&mut cmd);
            cmd.stdin(std::process::Stdio::null()).stdout(file);
            let started = Instant::now();
            let error = guarded_status(&mut cmd, &|| Ok(()), &log, &Limit { quiet, total, size }).unwrap_err();
            assert!(started.elapsed() < Duration::from_secs(20));
            assert!(fs::read_to_string(&log).unwrap().contains(&error.to_string()), "{error:#}");
        }
    }

    #[test]
    fn lab_runs_real_cargo_and_refuses_a_failed_or_empty_suite() {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("source");
        fs::create_dir_all(project.join("src")).unwrap();
        fs::write(
            project.join("Cargo.toml"),
            "[package]\nname='lab_fixture'\nversion='1.0.0'\nedition='2021'\n",
        )
        .unwrap();
        fs::write(
            project.join("Cargo.lock"),
            "version = 4\n\n[[package]]\nname = \"lab_fixture\"\nversion = \"1.0.0\"\n",
        )
        .unwrap();
        for (i, body) in [
            "#[test] fn check() {assert!(true);}",
            "#[test] fn check() {panic!()}",
            "",
        ]
        .iter()
        .enumerate()
        {
            fs::write(project.join("src/lib.rs"), body).unwrap();
            let snapshot = tmp.path().join(format!("backup{i}"));
            archive::snapshot_source(&project, &snapshot).unwrap();
            let run = tmp.path().join(format!("run{i}"));
            let result = verify(&snapshot, &run, Check::Rust);
            assert_eq!(result.is_ok(), i == 0, "{result:?}");
            assert!(run.join("test.log").exists());
            let leftovers: Vec<_> = fs::read_dir(&run)
                .unwrap()
                .map(|e| e.unwrap().path())
                .filter(|path| {
                    path.is_dir() && *path != run.join("project") && *path != run.join("shots")
                })
                .collect();
            fn bytes(path: &Path) -> u64 {
                if path.is_file() {
                    return path.metadata().unwrap().len();
                }
                fs::read_dir(path)
                    .unwrap()
                    .map(|entry| bytes(&entry.unwrap().path()))
                    .sum()
            }
            let retained: u64 = leftovers.iter().map(|p| bytes(p)).sum();
            eprintln!("lab {i} retained build bytes {retained}");
            assert!(leftovers.is_empty(), "{leftovers:?}");
            assert!(!project.join("target").exists());
        }
    }
}
