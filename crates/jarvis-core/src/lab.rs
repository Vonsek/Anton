//! Owner-triggered checks in a disposable source copy.
use crate::archive;
use anyhow::Result;
use std::path::{Path, PathBuf};
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Check {
    Rust,
    AntonUi,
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
    ensure!(
        copy.join("Cargo.toml").is_file() && copy.join("Cargo.lock").is_file(),
        "Cargo.toml eller Cargo.lock saknas."
    );
    let log = run.join("test.log");
    let file = fs::File::create_new(&log)?;
    let mut cmd = Command::new("cargo");
    let builds = tempfile::tempdir_in(run)?;
    crate::providers::hide_window(&mut cmd);
    cmd.current_dir(&copy)
        .args(["test", "--locked", "--offline", "-j", "2"])
        .env("CARGO_TARGET_DIR", builds.path())
        .env("JARVIS_SHOTS", run.join("shots"))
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
    } else {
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
        if let Some(result) = line?.strip_prefix("test result: ok. ") {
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
