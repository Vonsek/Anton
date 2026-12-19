//! Owner-triggered checks in a disposable source copy.
use crate::archive;
use anyhow::Result;
use std::path::{Path, PathBuf};
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Check {
    #[default]
    Rust,
    Python,
    Node,
    AntonUi,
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
        }
        Ok(())
    }

    pub(crate) fn command_label(self) -> &'static str {
        match self {
            Self::Rust => "cargo test --workspace --locked --offline",
            Self::Python => "Python unittest discovery in tests/",
            Self::Node => "node:test discovery in test/ and tests/",
            Self::AntonUi => "Anton UI tests",
        }
    }

    pub(crate) fn runner(self) -> &'static str {
        match self {
            Self::Rust => "cargo-test",
            Self::Python => "python-unittest",
            Self::Node => "node-test",
            Self::AntonUi => "anton-ui",
        }
    }
}

pub fn verify(snapshot: &Path, run: &Path, check: Check) -> Result<PathBuf> {
    verify_while(snapshot, run, check, None)
}

/// Stop only the process started for this test. Reap it before deleting the
/// copy and releasing its resource lease.
fn guarded_status(
    cmd: &mut std::process::Command,
    permitted: &dyn Fn() -> Result<()>,
) -> Result<std::process::ExitStatus> {
    use std::time::Duration;
    permitted()?;
    let mut child = cmd.spawn()?;
    let reason = loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) => {}
            Err(error) => break anyhow::Error::from(error),
        }
        if let Err(error) = permitted() {
            break error;
        }
        std::thread::sleep(Duration::from_millis(180));
    };
    crate::supervisor::kill_tree(child.id());
    if child.try_wait()?.is_none() {
        child.kill()?;
    }
    child.wait()?;
    Err(reason)
}

pub(crate) fn verify_while(
    snapshot: &Path,
    run: &Path,
    check: Check,
    permitted: Option<&dyn Fn() -> Result<()>>,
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
    let mut cmd = if matches!(check, Check::Python | Check::Node) {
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
    let status = match permitted {
        Some(guard) => guarded_status(&mut cmd, guard),
        None => cmd.status().map_err(Into::into),
    };
    builds.close()?;
    let status = status?;
    ensure!(
        status.success(),
        "Testerna misslyckades. Se {}",
        log.display()
    );
    let mut passed = false;
    for line in BufReader::new(fs::File::open(&log)?).lines() {
        let line = line?;
        let proof = match check {
            Check::Python => line.strip_prefix("Anton unittest: ").and_then(|s| s.strip_suffix(" passed")),
            Check::Node => line.strip_prefix("Anton node:test: ").and_then(|s| s.strip_suffix(" passed")),
            Check::Rust | Check::AntonUi => line.strip_prefix("test result: ok. "),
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
