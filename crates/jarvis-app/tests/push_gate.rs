//! The Git hook and the programs in front that every agent service gets, with real Git, a local
//! server folder, stand-ins for `gh` and `npm`, and the real `jarvis-mcp`. Nothing leaves the
//! temporary folder.

use jarvis_core::gate;
use jarvis_core::model::*;
use jarvis_core::store::Store;
use std::path::Path;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

fn git(dir: &Path, env: Option<&(String, String)>, args: &[&str]) -> Output {
    let mut c = Command::new("git");
    c.current_dir(dir).args(["-c", "user.name=Dev", "-c", "user.email=dev@example.com"]).args(args);
    c.env_remove("GIT_CONFIG_PARAMETERS");
    if let Some((k, v)) = env {
        // `git -c` would start its own list, so set the names through the environment.
        c = Command::new("git");
        c.current_dir(dir).args(args).env(k, v).env("GIT_AUTHOR_NAME", "Dev").env("GIT_AUTHOR_EMAIL", "dev@example.com")
            .env("GIT_COMMITTER_NAME", "Dev").env("GIT_COMMITTER_EMAIL", "dev@example.com");
    }
    c.output().unwrap()
}

fn ok(out: Output) {
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

/// Answers the next question the way the owner's window does.
fn answer(db: &Path, allow: bool) -> std::thread::JoinHandle<String> {
    let db = db.to_owned();
    std::thread::spawn(move || {
        let s = Store::open(&db).unwrap();
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(30) {
            if let Some(p) = s.pending_permissions(None).unwrap().first() {
                s.decide_permission(&p.id, allow, None).unwrap();
                return p.input.clone();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("the owner was never asked");
    })
}

#[test]
fn a_push_from_any_service_waits_for_the_owner_and_keeps_the_projects_own_hooks() {
    let dir = tempfile::tempdir().unwrap();
    let (project, server, db) = (dir.path().join("my project"), dir.path().join("server"), dir.path().join("it's here.db"));
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(&server).unwrap();
    ok(git(&server, None, &["init", "-q", "--bare"]));
    ok(git(&project, None, &["init", "-q", "-b", "main"]));
    ok(git(&project, None, &["remote", "add", "origin", &server.display().to_string()]));
    for (hook, text) in [("pre-commit", "echo commit >> hooks.txt"), ("pre-push", "cat >> hooks.txt; echo \"$1\" >> hooks.txt")] {
        std::fs::write(project.join(".git/hooks").join(hook), format!("#!/bin/sh\n{text}\n")).unwrap();
        #[cfg(unix)]
        std::fs::set_permissions(project.join(".git/hooks").join(hook), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }
    let team = Team {
        id: new_id(), name: "alpha".into(), description: String::new(), project_path: project.display().to_string(),
        permission_mode: PermissionMode::Full, isolate_plugins: true, created_at: 0,
    };
    Store::open(&db).unwrap().create_team(&team, &[Member::new(&team.id, "lead", true), Member::new(&team.id, "dev", false)]).unwrap();
    let args = ["--db", &db.display().to_string(), "--team", &team.id, "--member", "dev"].map(str::to_owned);
    let env = gate::install(&dir.path().join("run time/githooks"), Path::new(env!("CARGO_BIN_EXE_jarvis-mcp")), &args).unwrap();

    std::fs::write(project.join("a.txt"), "a").unwrap();
    ok(git(&project, Some(&env), &["add", "a.txt"]));
    ok(git(&project, Some(&env), &["commit", "-qm", "first"]));
    let ran = || std::fs::read_to_string(project.join("hooks.txt")).unwrap();
    assert!(ran().contains("commit"), "the project's own hook was lost");

    let owner = answer(&db, false);
    let refused = git(&project, Some(&env), &["push", "origin", "main"]);
    assert!(owner.join().unwrap().contains("main"));
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("Nothing was pushed"));
    assert!(!git(&server, None, &["rev-parse", "main"]).status.success(), "the server got the branch");
    assert!(!ran().contains("refs/heads/main"), "the project's hook ran before the answer");

    let owner = answer(&db, true);
    ok(git(&project, Some(&env), &["push", "origin", "main"]));
    owner.join().unwrap();
    assert!(git(&server, None, &["rev-parse", "main"]).status.success());
    assert!(ran().contains("refs/heads/main") && ran().contains("origin"), "{}", ran());
}

/// A program that writes down how it was started, runs `then`, and ends with code 7.
fn stand_in(dir: &Path, name: &str, then: &str) {
    #[cfg(windows)]
    std::fs::write(dir.join(format!("{name}.cmd")), format!("@echo off\r\necho {name} %*>>\"%~dp0ran.txt\"\r\n{then}\r\nexit /b 7\r\n")).unwrap();
    #[cfg(unix)]
    {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\necho {name} \"$@\" >> \"$(dirname \"$0\")/ran.txt\"\n{then}\nexit 7\n")).unwrap();
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }
}

#[test]
fn a_program_that_publishes_waits_for_the_owner_and_everything_else_goes_straight_through() {
    let dir = tempfile::tempdir().unwrap();
    let (project, server, bin, db) = (dir.path().join("my project"), dir.path().join("server"), dir.path().join("bin"), dir.path().join("j.db"));
    for d in [&project, &server, &bin] {
        std::fs::create_dir_all(d).unwrap();
    }
    stand_in(&bin, "gh", "");
    stand_in(&bin, "ssh", "");
    // The project's own script publishes with another program.
    stand_in(&bin, "npm", if cfg!(windows) { "call gh release create v2" } else { "gh release create v2" });
    let path = std::env::join_paths(std::iter::once(bin.clone()).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap()))).unwrap();
    std::env::set_var("PATH", path);
    let team = Team {
        id: new_id(), name: "alpha".into(), description: String::new(), project_path: project.display().to_string(),
        permission_mode: PermissionMode::Full, isolate_plugins: true, created_at: 0,
    };
    Store::open(&db).unwrap().create_team(&team, &[Member::new(&team.id, "lead", true), Member::new(&team.id, "dev", false)]).unwrap();
    let args = ["--db", &db.display().to_string(), "--team", &team.id, "--member", "dev"].map(str::to_owned);
    let shared = dir.path().join("front");
    let env = gate::environment(&dir.path().join("githooks"), &shared, Path::new(env!("CARGO_BIN_EXE_jarvis-mcp")), &args, true).unwrap();
    let on_path = env.iter().find(|(k, _)| k == "PATH").unwrap().1.clone();
    let start = |name: &str, args: &[&str]| {
        let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
        let program = std::env::split_paths(&on_path).map(|d| d.join(&file)).find(|p| p.is_file()).unwrap();
        assert!(program.starts_with(&shared), "the real {name} comes first: {}", program.display());
        let mut c = Command::new(program);
        c.args(args).current_dir(&project).envs(env.iter().map(|(k, v)| (k, v)));
        c
    };
    let ran = || std::fs::read_to_string(bin.join("ran.txt")).unwrap_or_default();
    let said = |out: &Output| String::from_utf8_lossy(&out.stderr).into_owned();

    let out = start("gh", &["pr", "list"]).output().unwrap();
    assert_eq!(out.status.code(), Some(7), "{}", said(&out));
    assert!(ran().contains("gh pr list"), "{}", ran());

    let owner = answer(&db, false);
    let out = start("gh", &["release", "create", "v1"]).output().unwrap();
    assert!(owner.join().unwrap().contains("gh release create v1"));
    assert_eq!(out.status.code(), Some(1));
    assert!(said(&out).contains("not run"), "{}", said(&out));
    let lost = start("gh", &["release", "create", "v1"]).env_remove("ANTON_GATE").output().unwrap();
    assert!(lost.status.code() == Some(1) && said(&lost).contains("which agent"), "{}", said(&lost));
    assert!(!ran().contains("v1"), "{}", ran());

    // One yes covers what the approved program starts, and nothing after it.
    let owner = answer(&db, true);
    let out = start("npm", &["run", "deploy"]).output().unwrap();
    owner.join().unwrap();
    assert_eq!(out.status.code(), Some(7), "{}", said(&out));
    assert!(ran().contains("npm run deploy") && ran().contains("gh release create v2"), "{}", ran());
    let owner = answer(&db, false);
    assert_eq!(start("gh", &["release", "create", "v2"]).output().unwrap().status.code(), Some(1));
    owner.join().unwrap();

    #[cfg(windows)]
    {
        // The name with its ending, as many write it in PowerShell.
        let cmd = |line: &[&str]| Command::new("cmd").arg("/c").args(line).current_dir(&project).envs(env.iter().map(|(k, v)| (k, v))).output().unwrap();
        let owner = answer(&db, false);
        let out = cmd(&["npm.cmd", "publish"]);
        owner.join().unwrap();
        assert!(out.status.code() == Some(1) && said(&out).contains("not run"), "{}", said(&out));
        // Git Bash has its own ssh before everything on PATH. The name leads nowhere.
        let git = String::from_utf8(git(&project, None, &["--exec-path"]).stdout).unwrap();
        let bash = Path::new(git.trim()).ancestors().map(|d| d.join("bin/bash.exe")).find(|p| p.is_file()).expect("Git for Windows");
        for how in ["-c", "-lc"] {
            let owner = answer(&db, false);
            let out = Command::new(&bash).args([how, "ssh server.invalid 'ls /var/www' /srv"]).current_dir(&project).envs(env.iter().map(|(k, v)| (k, v))).output().unwrap();
            let asked = owner.join().unwrap();
            assert!(asked.contains("ls /var/www") && asked.contains(" /srv"), "{asked}");
            assert!(out.status.code() == Some(1) && said(&out).contains("not run"), "{how}: {}", said(&out));
        }
    }

    // A push that skips the hook meets the same question.
    ok(git(&server, None, &["init", "-q", "--bare"]));
    ok(git(&project, None, &["init", "-q", "-b", "main"]));
    ok(git(&project, None, &["remote", "add", "origin", &server.display().to_string()]));
    ok(git(&project, None, &["commit", "-qm", "first", "--allow-empty"]));
    let owner = answer(&db, false);
    assert!(!start("git", &["push", "--no-verify", "origin", "main"]).output().unwrap().status.success());
    owner.join().unwrap();
    assert!(!git(&server, None, &["rev-parse", "--verify", "main"]).status.success(), "the server got the branch");
    ok(start("git", &["status"]).output().unwrap());
}
