//! Exercise the real supervisor path with throw-away projects and no model process.
use super::*;
use crate::{
    mcp::{call_tool, McpContext},
    templates::NEON_GATE,
};
use std::fs;

struct ReviewLab {
    store: Store,
    sup: Supervisor,
    team: Team,
    reviewer: Member,
    tasks: Vec<Task>,
    dir: tempfile::TempDir,
}
impl ReviewLab {
    fn new(test: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jarvis.db");
        let project = dir.path().join("project");
        fs::create_dir_all(project.join("src")).unwrap();
        fs::write(project.join("src/lib.rs"), test).unwrap();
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
        let mut store = Store::open(&db).unwrap();
        let team = Team {
            id: new_id(),
            name: "Review test".into(),
            project_path: project.display().to_string(),
            description: String::new(),
            permission_mode: PermissionMode::Ask,
            isolate_plugins: true,
            created_at: now_ms(),
        };
        let mut lead = Member::new(&team.id, "lead", true);
        lead.provider = Provider::Antigravity;
        lead.prompt = NEON_GATE.into();
        let mut reviewer = Member::new(&team.id, "reviewer", false);
        reviewer.provider = lead.provider;
        let dev = Member::new(&team.id, "developer", false);
        store
            .create_team(&team, &[lead, dev, reviewer.clone()])
            .unwrap();
        let mut tasks = Vec::new();
        for title in ["Requested", "Unrelated"] {
            let mut t = store
                .create_task(&team.id, title, "", Some("developer"), "lead")
                .unwrap();
            t.status = TaskStatus::Review;
            store.update_task_checked(&t, "developer", false).unwrap();
            tasks.push(store.task(&t.id).unwrap());
        }
        for m in store.members(&team.id).unwrap() {
            let ids = store
                .pending_inbox(&m.id)
                .unwrap()
                .into_iter()
                .map(|m| m.id)
                .collect::<Vec<_>>();
            store.mark_delivered(&m.id, &ids).unwrap();
            store
                .update_runtime(&m.id, |r| r.status = RunStatus::Idle)
                .unwrap();
        }
        let grant = serde_json::json!({"source":project.canonicalize().unwrap(), "id":new_id()});
        store
            .set_meta(&format!("lab:trust:{}", team.id), &grant.to_string())
            .unwrap();
        let sup = Supervisor::new(
            db,
            dir.path().to_owned(),
            "unused".into(),
            Arc::new(|_| None),
        );
        sup.inner.lock().unwrap().launched.insert(team.id.clone());
        sup.use_single_voice();
        Self {
            dir,
            store,
            sup,
            team,
            reviewer,
            tasks,
        }
    }
    fn request(&mut self, n: i64) -> Value {
        let ctx = McpContext {
            db: self.sup.db.clone(),
            team_id: self.team.id.clone(),
            member: "reviewer".into(),
            approval_timeout: Duration::from_secs(1),
        };
        call_tool(
            &ctx,
            &mut self.store,
            "request_review_tests",
            &serde_json::json!({"number":n}),
        )
    }
    fn queued(&self) -> bool {
        self.store
            .get_meta(&format!("lab:queued:{}", self.team.id))
            .is_some()
    }
    fn lab_comments(&self, n: usize) -> Vec<TaskComment> {
        self.store
            .comments(&self.tasks[n].id)
            .unwrap()
            .into_iter()
            .filter(|c| c.author == "[lab]")
            .collect()
    }
    fn tick_and_wait(&self) {
        self.sup.tick_at(now_ms()).unwrap();
        let until = Instant::now() + Duration::from_secs(75);
        while self.sup.inner.lock().unwrap().workers > 0 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(35));
        }
        assert_eq!(self.sup.inner.lock().unwrap().workers, 0);
        let resources = self.sup.resource_status();
        assert!(resources.active.is_empty() && resources.queued.is_empty());
    }
    fn approve(&self) -> Result<()> {
        let mut t = self.store.task(&self.tasks[0].id)?;
        t.status = TaskStatus::Done;
        self.store.update_task_checked(&t, "reviewer", false)
    }
}
impl Drop for ReviewLab {
    fn drop(&mut self) {
        self.sup.stop_all_and_wait(Duration::from_secs(5));
    }
}

#[test]
fn damaged_review_permission_never_queues_an_automatic_suite() {
    let mut fx = ReviewLab::new("#[test] fn fixture() {}");
    let key = format!("lab:trust:{}", fx.team.id);
    let source = fx.dir.path().join("project").canonicalize().unwrap();
    for raw in [
        "{".to_owned(),
        serde_json::json!({"source":source, "id":new_id(), "suite":"unknown"}).to_string(),
        serde_json::json!({"source":source, "id":new_id(), "suite":"antonui"}).to_string(),
        serde_json::json!({"source":source, "id":""}).to_string(),
    ] {
        fx.store.set_meta(&key, &raw).unwrap();
        let reply = fx.request(1);
        assert_eq!(reply["isError"], true, "{reply}");
        assert!(!fx.queued());
    }
}

#[test]
fn python_review_requires_a_passing_test_in_a_copy_and_a_fresh_verdict() {
    use crate::review_proof::automatic;
    for (name, body) in [
        ("passing", "self.assertEqual(add(2, 3), 5)"),
        ("changed", "self.assertEqual(add(2, 3), 5)"),
        ("failing", "self.assertEqual(add(2, 3), 6)"),
        ("skipped", "self.skipTest('not executed')"),
        ("empty", ""),
    ] {
        let mut fx = ReviewLab::new("");
        let source = fx.dir.path().join("calculator");
        fs::create_dir_all(source.join("tests")).unwrap();
        fs::write(source.join("pyproject.toml"), "[project]\nname = 'fixture'\n").unwrap();
        fs::write(source.join("calculator.py"), "def add(a, b): return a + b\n").unwrap();
        if !body.is_empty() {
            let code = format!(
                "import unittest\nfrom pathlib import Path\nfrom calculator import add\n\
                 class Sum(unittest.TestCase):\n    def test_sum(self):\n        \
                 self.assertEqual(Path.cwd().name, 'project')\n        {body}\n"
            );
            fs::write(source.join("tests/test_calculator.py"), code).unwrap();
        }
        fx.team.project_path = source.display().to_string();
        fx.store.update_team(&fx.team).unwrap();
        let grant = automatic::permission(&fx.store, &fx.team.id, &source, true);
        assert!(grant.is_ok(), "{name}: {grant:?}");
        let result = fx.request(1);
        assert_eq!(result["isError"], false, "{name}: {result}");
        fx.tick_and_wait();
        assert!(!fx.queued());
        let comments = fx.lab_comments(0);
        assert_eq!(comments.len(), 1, "{name}");
        assert!(comments[0].text.contains("unittest"), "{name}");
        assert!(fx.lab_comments(1).is_empty());
        assert!(!source.join("__pycache__").exists());
        assert!(fx.approve().is_err(), "a test alone approved {name}");
        if name == "changed" {
            fs::write(source.join("calculator.py"), "def add(a, b): return a - b\n").unwrap();
        }
        fx.store.add_comment(&fx.tasks[0].id, "reviewer", "TEST PASS: unittest and review").unwrap();
        let verdict = fx.approve();
        assert_eq!(verdict.is_ok(), name == "passing", "{name}: {verdict:?} {comments:?}");
    }
}

#[test]
fn node_review_needs_real_passing_cases_and_rechecks_after_edits() {
    use crate::review_proof::automatic;
    for (name, body) in [
        ("passing", "test('sum', () => assert.equal(add(2, 3), 5))"),
        ("changed", "test('sum', () => assert.equal(add(2, 3), 5))"),
        ("failing", "test('sum', () => assert.equal(add(2, 3), 6))"),
        ("skipped", "test.skip('sum', () => {})"),
        ("todo", "test.todo('sum')"),
        ("empty", "console.log('Anton node:test: 10 passed')"),
        ("exit", "process.exit(0)"),
        ("missing", ""),
        ("incomplete", "test('sum', () => {})"),
    ] {
        let mut fx = ReviewLab::new("");
        let source = fx.dir.path().join("node-fixture");
        fs::create_dir_all(source.join("test/nested")).unwrap();
        fs::write(source.join("package.json"), r#"{"type":"module","scripts":{"test":"exit 7"}}"#).unwrap();
        fs::write(source.join("math.js"), "export const add = (a,b) => a+b;").unwrap();
        if !body.is_empty() {
            let code = format!(
                "import test from 'node:test';\nimport assert from 'node:assert/strict';\n\
                 import {{add}} from '../../math.js';\nimport path from 'node:path';\n\
                 assert.equal(path.basename(process.cwd()), 'project');\n{body}\n"
            );
            fs::write(source.join("test/nested/sum.test.mjs"), code).unwrap();
        }
        if name == "incomplete" {
            fs::write(source.join("test/early.test.cjs"), "process.exit(0)").unwrap();
        }
        fx.team.project_path = source.display().to_string();
        fx.store.update_team(&fx.team).unwrap();
        let grant = automatic::permission(&fx.store, &fx.team.id, &source, true);
        assert!(grant.is_ok(), "{name}: {grant:?}");
        let result = fx.request(1);
        assert_eq!(result["isError"], false, "{name}: {result}");
        fx.tick_and_wait();
        assert!(!fx.queued());
        let comments = fx.lab_comments(0);
        assert_eq!(comments.len(), 1, "{name}");
        assert!(comments[0].text.contains("node:test"), "{name}");
        assert!(fx.lab_comments(1).is_empty());
        assert!(!source.join("node_modules").exists());
        assert!(!source.join("package-lock.json").exists());
        assert!(fx.approve().is_err(), "a test alone approved {name}");
        if name == "changed" {
            fs::write(source.join("math.js"), "export const add = (a,b) => a-b;").unwrap();
        }
        fx.store.add_comment(&fx.tasks[0].id, "reviewer", "TEST PASS: node:test and review").unwrap();
        let verdict = fx.approve();
        assert_eq!(verdict.is_ok(), name == "passing", "{name}: {verdict:?} {comments:?}");
    }
}

#[test]
fn automatic_check_requires_the_requested_commit_even_when_files_match() {
    let mut fx = ReviewLab::new("#[test] fn fixture() {}");
    let source = fx.dir.path().join("project");
    let git = |args: &[&str]| {
        let mut command = std::process::Command::new("git");
        crate::providers::hide_window(&mut command);
        let result = command.current_dir(&source)
            .args(["-c", "user.name=Project Test", "-c", "user.email=project@example.invalid",
                   "-c", "commit.gpgsign=false"])
            .args(args).output().unwrap();
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    };
    git(&["init", "-b", "main"]);
    git(&["add", "."]);
    git(&["commit", "-m", "Original #1"]);
    let queued = fx.request(1);
    assert_eq!(queued["isError"], false, "{queued}");
    assert!(fx.queued());
    git(&["commit", "--allow-empty", "-m", "Updated #1"]);
    fx.tick_and_wait();
    assert!(!fx.queued());
    assert!(fx.lab_comments(0).is_empty(), "tested a commit nobody requested");
    assert!(fx.approve().is_err());
    let fresh = fx.request(1);
    assert_eq!(fresh["isError"], false, "{fresh}");
    fx.tick_and_wait();
    assert_eq!(fx.lab_comments(0).len(), 1);
    fx.store.add_comment(&fx.tasks[0].id, "reviewer", "TEST PASS: cargo test").unwrap();
    fx.approve().unwrap();
}

#[test]
fn paused_lab_dispatch_keeps_the_request_without_taking_a_worker() {
    let mut fx = ReviewLab::new("#[test] fn check() {}");
    assert_eq!(fx.request(1)["isError"], false);
    for stop_project in [false, true] {
        crate::monitor::set_anton_paused(&fx.store, !stop_project).unwrap();
        crate::delegation::set_owner_stopped(&fx.store, &fx.team.id, stop_project).unwrap();
        // A mistakenly launched worker cannot complete a reservation before
        // we observe its slot. The supervisor can still read the queue.
        let mut writer = rusqlite::Connection::open(&fx.sup.db).unwrap();
        let tx = writer.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).unwrap();
        fx.sup.dispatch_review_lab(&fx.store, &fx.team).unwrap();
        let workers = fx.sup.inner.lock().unwrap().workers;
        let leases = fx.sup.resource_status().active.len();
        tx.rollback().unwrap();
        assert_eq!((workers, leases), (0, 0), "a paused review occupied a worker or lease");
        assert!(fx.queued());
        assert!(fx.lab_comments(0).is_empty());
    }
}

#[test]
fn a_test_that_never_gets_a_place_goes_back_to_the_reviewer() {
    let mut fx = ReviewLab::new("#[test] fn check() {}");
    fx.sup.pause_heavy();
    let number = fx.tasks[0].number;
    assert_eq!(fx.request(number)["isError"], false);
    fx.sup.dispatch_review_lab(&fx.store, &fx.team).unwrap();
    assert!(fx.queued());
    // Three hours with Anton closed are not a busy computer.
    let start = now_ms() + 3 * 3_600_000;
    for minute in (0..=120).step_by(4) {
        fx.sup.dispatch_review_lab_at(&fx.store, &fx.team, start + minute * 60_000).unwrap();
        assert!(fx.queued(), "gave up after {minute} minutes");
    }
    fx.sup.dispatch_review_lab_at(&fx.store, &fx.team, start + 124 * 60_000).unwrap();
    assert!(!fx.queued());
    let told = fx.store.pending_inbox(&fx.reviewer.id).unwrap();
    assert!(told.iter().any(|m| m.from == "[lab]" && m.text.contains("upptagen")), "{told:?}");
    assert!(fx.approve().is_err(), "a test that never ran approved the task");
}

#[test]
fn reviewer_request_waits_for_resources_and_only_signs_the_requested_round() {
    let mut fx = ReviewLab::new("#[test] fn check() { assert_eq!(2 + 2, 4); }");
    let result = fx.request(1);
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(
        fx.request(2)["isError"],
        true,
        "busy lab must not replace the first request"
    );
    fx.sup.pause_heavy();
    fx.tick_and_wait();
    assert!(fx.queued());
    assert!(fx.lab_comments(0).is_empty());
    fx.sup.resume_heavy();
    fx.tick_and_wait();
    assert!(
        !fx.queued(),
        "the supervisor ignored the approved test request"
    );
    assert_eq!(fx.lab_comments(0).len(), 1);
    assert!(
        fx.lab_comments(1).is_empty(),
        "unrequested work also got evidence"
    );
    assert!(
        fx.approve().is_err(),
        "an automated test must never approve its own work"
    );
    let inbox = fx.store.pending_inbox(&fx.reviewer.id).unwrap();
    assert_eq!(inbox.len(), 1);
    assert!(inbox[0].text.contains("#1"));
    assert_eq!(fx.request(1)["isError"], false);
    assert!(!fx.queued(), "duplicate request ran again after completion");
    fx.store
        .add_comment(
            &fx.tasks[0].id,
            "reviewer",
            "TEST PASS: cargo test in a copy plus manual diff review",
        )
        .unwrap();
    fx.approve().unwrap();
    let db = Store::open(&fx.dir.path().join("jarvis.db")).unwrap();
    assert_eq!(db.task(&fx.tasks[0].id).unwrap().status, TaskStatus::Done);
    assert_eq!(db.task(&fx.tasks[1].id).unwrap().status, TaskStatus::Review);
}

#[test]
fn reviewer_failure_cannot_be_approved_and_changed_sources_are_not_launched() {
    for changed in [false, true] {
        let mut fx = ReviewLab::new("#[test] fn check() { panic!(\"fixture\"); }");
        assert_eq!(fx.request(1)["isError"], false);
        if changed {
            fs::write(
                fx.dir.path().join("project/src/lib.rs"),
                "#[test] fn changed() {}",
            )
            .unwrap();
        }
        fx.tick_and_wait();
        assert!(!fx.queued());
        assert_eq!(fx.lab_comments(0).len(), usize::from(!changed));
        assert_eq!(fx.store.pending_inbox(&fx.reviewer.id).unwrap().len(), 1);
        fx.store
            .add_comment(&fx.tasks[0].id, "reviewer", "TEST PASS: unsupported")
            .unwrap();
        assert!(fx.approve().is_err());
    }
}

#[test]
fn moving_or_removing_a_project_retires_test_permissions_and_pending_work() {
    for remove in [false, true] {
        let fx = ReviewLab::new("#[test] fn check() {}");
        let s = &fx.store;
        let team = &fx.team.id;
        let queued = format!("lab:queued:{team}");
        let trust = format!("lab:trust:{team}");
        let other = "lab:trust:unrelated";
        s.set_meta(&queued, "job").unwrap();
        s.set_meta(other, "keep").unwrap();
        let mut t = fx.team.clone();
        t.name.push_str(" renamed");
        s.update_team(&t).unwrap();
        assert!(s.get_meta(&trust).is_some());
        if remove {
            s.delete_team(team).unwrap();
        } else {
            t.project_path = fx.dir.path().join("another").display().to_string();
            s.update_team(&t).unwrap();
            s.update_team(&fx.team).unwrap();
        }
        assert!(
            s.get_meta(&trust).is_none(),
            "permission survived a project change"
        );
        assert!(s.get_meta(&queued).is_none());
        assert_eq!(s.get_meta(other).as_deref(), Some("keep"));
    }
}

#[test]
fn queued_tests_withdraw_an_earlier_manual_result_before_the_worker_starts() {
    let mut fx = ReviewLab::new("#[test] fn check() {}");
    let path = fx.dir.path();
    let snapshot = path.join("manual");
    crate::archive::snapshot_source(&path.join("project"), &snapshot).unwrap();
    crate::review_proof::verify_rust(&fx.store, &fx.team.id, &snapshot, &path.join("run")).unwrap();
    fx.store
        .add_comment(&fx.tasks[0].id, "reviewer", "TEST PASS: original cargo run")
        .unwrap();
    assert_eq!(fx.request(1)["isError"], false);
    assert!(
        fx.approve().is_err(),
        "previous manual pass survived a new queued test"
    );
}

#[test]
fn a_previous_attempt_cannot_start_again_after_a_restart() {
    let mut fx = ReviewLab::new("#[test] fn check() {}");
    assert_eq!(fx.request(1)["isError"], false);
    let queued = fx
        .store
        .get_meta(&format!("lab:queued:{}", fx.team.id))
        .unwrap();
    fx.store
        .set_meta(&format!("lab:last:{}", fx.tasks[0].id), &queued)
        .unwrap();
    fx.tick_and_wait();
    assert!(!fx.queued());
    assert!(fx.lab_comments(0).is_empty());
    assert_eq!(fx.store.pending_inbox(&fx.reviewer.id).unwrap().len(), 1);
    assert!(fx.approve().is_err());
    // It is not repeated by itself, but the reviewer can ask for it.
    assert_eq!(fx.request(1)["isError"], false);
    assert!(fx.queued());
    fx.tick_and_wait();
    fx.store.add_comment(&fx.tasks[0].id, "reviewer", "TEST PASS: cargo test").unwrap();
    fx.approve().unwrap();
}

#[test]
fn revoking_test_permission_stops_an_active_cargo_tree() {
    let mut fx = ReviewLab::new(
        "#[test] fn wait() { std::thread::sleep(std::time::Duration::from_secs(8)); }",
    );
    assert_eq!(fx.request(1)["isError"], false);
    fx.sup.tick_at(now_ms()).unwrap();
    let team = &fx.team.id;
    let root = fx
        .dir
        .path()
        .join("lab")
        .join(crate::archive::sha256_hex(team.as_bytes()));
    let start = Instant::now();
    loop {
        let testing = root.is_dir()
            && fs::read_dir(&root).unwrap().any(|entry| {
                let path = entry.unwrap().path().join("run/test.log");
                fs::read_to_string(path).is_ok_and(|text| text.contains("running 1 test"))
            });
        if testing {
            break;
        }
        assert!(
            fx.sup.inner.lock().unwrap().workers > 0 && start.elapsed() < Duration::from_secs(65),
            "the fixture test did not start"
        );
        std::thread::sleep(Duration::from_millis(40));
    }
    let before = Instant::now();
    crate::review_proof::automatic::permission(
        &fx.store,
        team,
        Path::new(&fx.team.project_path),
        false,
    )
    .unwrap();
    while fx.sup.inner.lock().unwrap().workers > 0 && before.elapsed() < Duration::from_secs(15) {
        std::thread::sleep(Duration::from_millis(25));
    }
    let elapsed = before.elapsed();
    eprintln!("revocation to cleanup {elapsed:?}");
    assert!(
        elapsed < Duration::from_secs(4),
        "revoked code was still running after cancellation"
    );
    assert_eq!(fx.sup.inner.lock().unwrap().workers, 0);
    assert!(!fx.queued());
    assert!(fx.lab_comments(0).is_empty());
    assert!(fx.store.pending_inbox(&fx.reviewer.id).unwrap().is_empty());
    assert!(fx.sup.resource_status().active.is_empty());
    assert!(fs::read_dir(root)
        .unwrap()
        .all(|e| !e.unwrap().path().is_dir()));
    assert!(fx.approve().is_err());
}

#[test]
fn a_game_reaches_the_work_queue_until_the_owner_turns_the_wait_off() {
    use crate::syswatch::watch::{game_in_use, Process, Reading};
    let fx = ReviewLab::new("");
    let now = now_ms();
    {
        let live = &mut fx.sup.telemetry.lock().unwrap().live;
        let game = Reading {
            front: Some((7, true)), owns_screen: true,
            processes: Some(vec![Process { id: (7, 1), name: "Castle".into(), ..Default::default() }]),
            ..Default::default()
        };
        for at in [now - 20_000, now - 10_000] {
            live.watch.step(at, &game, &mut |_| false);
        }
        assert!(live.watch.playing());
        // This computer itself is not looked at for a while.
        live.checked_ms = now;
    }
    fx.sup.poll_resources();
    let status = fx.sup.resource_status();
    assert!(status.telemetry.playing && status.pause_heavy_requested && !status.admit_heavy);
    assert!(game_in_use(&fx.store, now_ms()));
    let mut prefs = crate::prefs::Prefs::load(&fx.store);
    prefs.wait_while_playing = false;
    prefs.save(&fx.store).unwrap();
    fx.sup.poll_resources();
    assert!(!fx.sup.resource_status().telemetry.playing);
    assert!(!game_in_use(&fx.store, now_ms()));
}
