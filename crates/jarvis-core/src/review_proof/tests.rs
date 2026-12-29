//! End to end checks against temporary Git repositories and local test runners.
use super::*;
use crate::{
    model::{new_id, Member, PermissionMode, Provider, Team},
    org::{latest_runner_test, VerificationStatus},
};
use std::fs;

fn git(source: &Path, args: &[&str]) -> String {
    let mut cmd = std::process::Command::new("git");
    crate::providers::hide_window(&mut cmd);
    let output = cmd
        .current_dir(source)
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=.git/no-hooks",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// As if the owner had allowed Rust tests in the project's present folder.
fn allow_tests(store: &Store, team: &Team) {
    let grant = serde_json::json!({"id": new_id(), "source": team.project_path});
    store.set_meta(&format!("lab:trust:{}", team.id), &grant.to_string()).unwrap();
}

struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    team: Team,
    task: Task,
    head: String,
}

impl Fixture {
    fn new() -> Self {
        Self::with_lead_prompt(crate::templates::NEON_GATE)
    }

    fn with_lead_prompt(prompt: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("repo");
        fs::create_dir_all(source.join("src")).unwrap();
        fs::write(
            source.join("Cargo.toml"),
            "[package]\nname='fixture'\nversion='1.0.0'\nedition='2021'\n",
        )
        .unwrap();
        fs::write(
            source.join("Cargo.lock"),
            "version = 4\n\n[[package]]\nname = \"fixture\"\nversion = \"1.0.0\"\n",
        )
        .unwrap();
        fs::write(
            source.join("src/lib.rs"),
            r#"#[test] fn check() {
            assert!(!std::path::Path::new("../../fail").exists());
        }"#,
        )
        .unwrap();
        fs::write(source.join(".gitignore"), "ignored.rs\n").unwrap();
        git(&source, &["init", "-b", "main"]);
        git(&source, &["add", "."]);
        git(&source, &["commit", "-m", "Implement #1"]);
        let head = git(&source, &["rev-parse", "HEAD"]);
        let mut store = Store::open_in_memory().unwrap();
        let team = Team {
            id: new_id(),
            name: "Example".into(),
            description: String::new(),
            project_path: source.to_str().unwrap().into(),
            permission_mode: PermissionMode::Auto,
            isolate_plugins: false,
            created_at: 0,
        };
        let mut lead = Member::new(&team.id, "lead", true);
        lead.provider = Provider::Antigravity;
        lead.prompt = prompt.into();
        let mut reviewer = Member::new(&team.id, "reviewer", false);
        reviewer.provider = Provider::Antigravity;
        store
            .create_team(
                &team,
                &[lead, reviewer, Member::new(&team.id, "developer", false)],
            )
            .unwrap();
        allow_tests(&store, &team);
        let mut task = store
            .create_task(&team.id, "Feature", "", Some("developer"), "lead")
            .unwrap();
        task.status = TaskStatus::Review;
        store.update_task_checked(&task, "developer", false).unwrap();
        Self {
            dir,
            store,
            team,
            task,
            head,
        }
    }

    fn run(&self, name: &str) -> Result<PathBuf> {
        let snapshot = self.dir.path().join(format!("{name}-archive"));
        archive::snapshot_source(Path::new(&self.team.project_path), &snapshot)?;
        verify_rust(&self.store, &self.team.id, &snapshot, &self.dir.path().join(name))
    }

    fn approval(&self) -> Result<()> {
        let mut task = self.task.clone();
        task.status = TaskStatus::Done;
        self.store
            .add_comment(&task.id, "reviewer", "TEST PASS: cargo test")
            .unwrap();
        self.store.update_task_checked(&task, "reviewer", false)
    }
}

#[test]
fn python_review_rejects_undiscovered_nested_tests() {
    let mut f = Fixture::new();
    let source = f.dir.path().join("python suite");
    let tests = source.join("tests");
    fs::create_dir_all(tests.join("api")).unwrap();
    fs::create_dir_all(tests.join("helpers")).unwrap();
    fs::write(source.join("pyproject.toml"), "[project]\nname = 'fixture'\n").unwrap();
    fs::write(source.join("exporter.py"), "def export(): return 'old'\n").unwrap();
    // Re-exporting one test must neither hide its siblings nor run it twice.
    fs::write(
        tests.join("test_export.py"),
        "import unittest\nfrom tests.api.test_export import Shared\nclass Root(unittest.TestCase):\n    def test_root(self): self.assertTrue(True)\n",
    ).unwrap();
    // The nested module has the same basename, relative imports and no package marker.
    fs::write(tests.join("api/tools.py"), "expected = 'new'\n").unwrap();
    fs::write(
        tests.join("api/test_export.py"),
        r#"import unittest
from exporter import export
from .tools import expected
class Shared(unittest.TestCase):
    def test_shared(self): self.assertTrue(True)
class Api(unittest.TestCase):
    def test_format(self): self.assertEqual(export(), expected)
"#,
    ).unwrap();
    fs::write(
        tests.join("helpers/test_skipped.py"),
        "import unittest\nraise unittest.SkipTest('offline')\n",
    ).unwrap();
    fs::write(tests.join("helpers/test_support.py"), "# Shared helpers only\n").unwrap();
    git(&source, &["init", "-b", "main"]);
    git(&source, &["add", "."]);
    git(&source, &["commit", "-m", "Implement export #1"]);
    let before = git(&source, &["rev-parse", "HEAD"]);
    f.team.project_path = source.display().to_string();
    let s = &f.store;
    s.update_team(&f.team).unwrap();
    let run = |name: &str| -> Result<PathBuf> {
        let snapshot = f.dir.path().join(format!("{name}-archive"));
        archive::snapshot_source(&source, &snapshot)?;
        verify_python(s, &f.team.id, &snapshot, &f.dir.path().join(name))
    };
    let receipt = || latest_runner_test(s, &f.team.id, Some(&f.task.id)).unwrap().unwrap();
    assert!(run("broken").is_err(), "a passing top-level test hid a failing nested test");
    let failed = receipt();
    assert_eq!(failed.status, VerificationStatus::Fail);
    assert_eq!(failed.commit_sha, before);
    assert!(fs::read_to_string(failed.artifact_path.unwrap()).unwrap().contains("test_format"));
    let mut done = f.task.clone();
    done.status = TaskStatus::Done;
    s.add_comment(&done.id, "reviewer", "TEST PASS: unittest").unwrap();
    assert!(s.update_task_checked(&done, "reviewer", false).is_err());

    fs::write(source.join("exporter.py"), "def export(): return 'new'\n").unwrap();
    git(&source, &["commit", "-am", "Correct export #1"]);
    let after = git(&source, &["rev-parse", "HEAD"]);
    assert_ne!(before, after);
    let log = fs::read_to_string(run("fixed").unwrap()).unwrap();
    assert!(log.contains("Anton unittest: 3 passed"), "{log}");
    let passed = receipt();
    assert_eq!(passed.verified_by, "python-unittest");
    assert_eq!(passed.status, VerificationStatus::Pass);
    assert_eq!(passed.commit_sha, after);
    assert!(s.update_task_checked(&done, "reviewer", false).is_err());
    s.add_comment(&done.id, "reviewer", "TEST PASS: unittest, three cases").unwrap();
    s.update_task_checked(&done, "reviewer", false).unwrap();
}

#[test]
fn formatted_review_rejects_stale_approval_after_manual_return_and_rewrite() {
    let f = Fixture::with_lead_prompt(&format!("\r\n\t{} Plan the work.", crate::templates::NEON_GATE));
    let s = &f.store;
    let team = &f.team.id;
    let source = Path::new(&f.team.project_path);
    // Changing service opens a real independent review even for a team
    // created from an indented prompt in an existing profile.
    crate::adaptive::switch(s, team, Provider::Codex).unwrap();
    assert!(crate::adaptive::managed(&s.lead(team).unwrap().prompt));
    let first = marker(s, &f.task.id).unwrap().unwrap();
    f.run("original").unwrap();
    let receipt = || latest_runner_test(s, team, Some(&f.task.id)).unwrap();
    assert_eq!(receipt().unwrap().commit_sha, f.head);
    s.add_comment(&f.task.id, "reviewer", "TEST PASS: original cargo run").unwrap();

    s.set_task_status(&f.task.id, TaskStatus::Todo).unwrap();
    fs::write(source.join("src/lib.rs"), "#[test] fn revised() { assert_eq!(2 + 2, 4); }\n").unwrap();
    git(source, &["commit", "-am", "Rewrite #1 after owner feedback"]);
    let rewritten = git(source, &["rev-parse", "HEAD"]);
    assert_ne!(rewritten, f.head);
    s.update_task_checked(&f.task, "developer", false).unwrap();
    assert!(receipt().is_none());
    let mut done = f.task.clone();
    done.status = TaskStatus::Done;
    assert!(
        s.update_task_checked(&done, "reviewer", false).is_err(),
        "the reviewer approved rewritten code using the previous round's test"
    );
    assert_ne!(marker(s, &done.id).unwrap().unwrap(), first);
    assert!(f.approval().is_err(), "a fresh comment cannot substitute for a retest");
    f.run("rewritten").unwrap();
    assert_eq!(receipt().unwrap().commit_sha, rewritten);
    assert!(s.update_task_checked(&done, "reviewer", false).is_err(),
        "a reviewer verdict must follow the latest run");
    f.approval().unwrap();
}

#[test]
fn formatted_review_survives_an_ordinary_planner_edit() {
    let f = Fixture::with_lead_prompt(&format!("\n\t{} Plan the work.", crate::templates::NEON_GATE));
    let mut lead = f.store.lead(&f.team.id).unwrap();
    assert!(crate::adaptive::managed(&lead.prompt));
    lead.prompt = "Define the acceptance criteria first.".into();
    f.store.update_member(&lead).unwrap();
    let mut done = f.task.clone();
    done.status = TaskStatus::Done;
    assert!(f.store.update_task_checked(&done, "developer", false).is_err(),
        "changing planner instructions allowed a developer to self-approve");
    let saved = f.store.lead(&f.team.id).unwrap();
    assert!(crate::adaptive::managed(&saved.prompt));
    assert!(saved.prompt.ends_with(&lead.prompt));
}

#[test]
fn a_pause_before_lab_admission_keeps_the_unstarted_request() {
    let f = Fixture::new();
    let s = &f.store;
    let team = &f.team.id;
    let reviewer = s.member_by_name(team, "reviewer").unwrap().unwrap();
    automatic::permission(s, team, Path::new(&f.team.project_path), true).unwrap();
    let request = serde_json::json!({"number": f.task.number});
    automatic::request(s, &reviewer, &request).unwrap();
    let job = automatic::queued(s, team).unwrap().unwrap();
    let home = f.dir.path().join("lab-home");
    let initial = s.pending_inbox(&reviewer.id).unwrap();

    crate::monitor::set_anton_paused(s, true).unwrap();
    job.run(s, team, &home, || true).unwrap();
    assert_eq!(
        automatic::queued(s, team).unwrap().as_ref(), Some(&job),
        "pausing before reservation discarded an unstarted review"
    );
    assert!(!home.exists());
    assert!(s.get_meta(&format!("lab:last:{}", f.task.id)).is_none());
    assert!(s.get_meta(&format!("lab_result:{team}")).is_none());
    assert_eq!(s.pending_inbox(&reviewer.id).unwrap(), initial);

    crate::monitor::set_anton_paused(s, false).unwrap();
    crate::delegation::set_owner_stopped(s, team, true).unwrap();
    job.run(s, team, &home, || true).unwrap();
    assert_eq!(automatic::queued(s, team).unwrap().as_ref(), Some(&job));
    crate::delegation::set_owner_stopped(s, team, false).unwrap();
    job.run(s, team, &home, || false).unwrap();
    assert_eq!(automatic::queued(s, team).unwrap().as_ref(), Some(&job));
    assert!(!home.exists());
    assert!(s.get_meta(&format!("lab:last:{}", f.task.id)).is_none());
    assert!(automatic::request(s, &reviewer, &request).unwrap().contains("already queued"));
    job.run(s, team, &home, || true).unwrap();
    assert!(automatic::queued(s, team).unwrap().is_none());
    let receipt = latest_runner_test(s, team, Some(&f.task.id)).unwrap().unwrap();
    assert_eq!(receipt.status, VerificationStatus::Pass);
    assert_eq!(receipt.commit_sha, f.head);
    assert_eq!(s.pending_inbox(&reviewer.id).unwrap().len(), initial.len() + 1);
    assert_eq!(s.task(&f.task.id).unwrap().status, TaskStatus::Review);
    f.approval().unwrap();
}

#[test]
fn a_board_edit_replaces_a_queued_lab_request_without_running_the_old_one() {
    let f = Fixture::new();
    let s = &f.store;
    let team = &f.team.id;
    let reviewer = s.member_by_name(team, "reviewer").unwrap().unwrap();
    automatic::permission(s, team, Path::new(&f.team.project_path), true).unwrap();
    let request = serde_json::json!({"number": f.task.number});
    automatic::request(s, &reviewer, &request).unwrap();
    let first = automatic::queued(s, team).unwrap().unwrap();
    let mut task = s.task(&f.task.id).unwrap();
    s.update_task(&task).unwrap();
    first.ensure_current(s, team).unwrap();
    task.description = "Check that the result covers every work item".into();
    s.update_task(&task).unwrap();
    assert!(
        first.ensure_current(s, team).is_err(),
        "the lab still accepts a request for the previous acceptance criteria"
    );
    let home = f.dir.path().join("lab-home");
    first.run(s, team, &home, || true).unwrap();
    assert!(!home.exists(), "an obsolete request started a test");
    assert!(automatic::queued(s, team).unwrap().is_none());
    assert!(s.get_meta(&format!("lab:last:{}", task.id)).is_none());
    automatic::request(s, &reviewer, &request).unwrap();
    let next = automatic::queued(s, team).unwrap().unwrap();
    assert_ne!(first, next);
    next.ensure_current(s, team).unwrap();
    assert_eq!(s.get_meta(&key(&task.id)).as_deref(), Some("pending"));
}

#[test]
fn a_board_review_can_request_tests_and_reopening_it_retires_only_its_own_request() {
    let f = Fixture::new();
    let s = &f.store;
    let team = &f.team.id;
    let reviewer = s.member_by_name(team, "reviewer").unwrap().unwrap();
    automatic::permission(s, team, Path::new(&f.team.project_path), true).unwrap();
    let task = s.create_task(team, "From board", "", Some("developer"), "user").unwrap();
    let request = serde_json::json!({"number": task.number});
    s.set_task_status(&task.id, TaskStatus::Review).unwrap();
    automatic::request(s, &reviewer, &request).unwrap();
    let first = automatic::queued(s, team).unwrap().unwrap();
    s.set_task_status(&task.id, TaskStatus::Review).unwrap();
    s.set_task_status(&f.task.id, TaskStatus::InProgress).unwrap();
    s.set_task_status(&f.task.id, TaskStatus::Review).unwrap();
    first.ensure_current(s, team).unwrap();
    s.set_task_status(&task.id, TaskStatus::InProgress).unwrap();
    s.set_task_status(&task.id, TaskStatus::Review).unwrap();
    assert!(first.ensure_current(s, team).is_err());
    automatic::request(s, &reviewer, &request).unwrap();
    let next = automatic::queued(s, team).unwrap().unwrap();
    assert_ne!(first.round, next.round);
    first.run(s, team, &f.dir.path().join("lab-home"), || true).unwrap();
    next.ensure_current(s, team).unwrap();
}

#[test]
fn a_board_edit_rolls_back_if_its_review_marker_cannot_be_saved() {
    let f = Fixture::new();
    let s = &f.store;
    s.conn().execute_batch(
        "CREATE TRIGGER reject_review BEFORE INSERT ON task_comments
         WHEN NEW.author='[review]' BEGIN SELECT RAISE(ABORT,'disk error'); END;",
    ).unwrap();
    let mut changed = f.task.clone();
    changed.title.push_str(" revised");
    assert!(s.update_task(&changed).is_err());
    assert_eq!(s.task(&changed.id).unwrap().title, f.task.title);
    s.set_task_status(&changed.id, TaskStatus::InProgress).unwrap();
    assert!(s.set_task_status(&changed.id, TaskStatus::Review).is_err());
    assert_eq!(s.task(&changed.id).unwrap().status, TaskStatus::InProgress);

    // Neither write can survive the failure of the other one.
    let before = marker(s, &changed.id).unwrap();
    s.conn().execute_batch(
        "DROP TRIGGER reject_review;
         CREATE TRIGGER reject_move BEFORE UPDATE ON tasks
         WHEN NEW.status='review' BEGIN SELECT RAISE(ABORT,'disk error'); END;",
    ).unwrap();
    assert!(s.update_task(&changed).is_err());
    assert!(s.set_task_status(&changed.id, TaskStatus::Review).is_err());
    assert_eq!(marker(s, &changed.id).unwrap(), before);
}

#[test]
fn a_board_edit_during_reviewer_replacement_preserves_owner_access_without_approval() {
    let f = Fixture::new();
    let s = &f.store;
    let team = &f.team.id;
    let mut reviewer = s.member_by_name(team, "reviewer").unwrap().unwrap();
    let original = marker(s, &f.task.id).unwrap();
    s.delete_member(&reviewer.id).unwrap();
    let mut edited = s.task(&f.task.id).unwrap();
    edited.description = "Check the revised owner requirements".into();
    s.update_task(&edited).unwrap();
    s.set_task_status(&edited.id, TaskStatus::InProgress).unwrap();
    s.set_task_status(&edited.id, TaskStatus::Review).unwrap();
    assert_eq!(s.task(&edited.id).unwrap().description, edited.description);

    let mut verdict = edited.clone();
    verdict.status = TaskStatus::Done;
    assert!(s.update_task_checked(&verdict, "reviewer", false).is_err());
    reviewer.id = new_id();
    s.add_member(&reviewer).unwrap();
    assert_ne!(marker(s, &edited.id).unwrap(), original);
    assert!(s.update_task_checked(&verdict, "reviewer", false).is_err());
    automatic::permission(s, team, Path::new(&f.team.project_path), true).unwrap();
    automatic::request(s, &reviewer, &serde_json::json!({"number":edited.number})).unwrap();
    automatic::queued(s, team).unwrap().unwrap().ensure_current(s, team).unwrap();
}

#[test]
fn a_project_folder_change_retires_tested_status_and_approval_even_for_the_same_commit() {
    let f = Fixture::new();
    let s = &f.store;
    let team = &f.team.id;
    f.run("before-move").unwrap();
    let receipt = || latest_runner_test(s, team, Some(&f.task.id)).unwrap();
    let mut renamed = f.team.clone();
    renamed.name.push_str(" renamed");
    s.update_team(&renamed).unwrap();
    let previous = receipt().unwrap();
    assert_eq!(previous.commit_sha, f.head);

    // Keep the Git revision and file bytes identical. Only the trusted location changed.
    let moved = f.dir.path().join("moved");
    fs::rename(&f.team.project_path, &moved).unwrap();
    renamed.project_path = moved.to_str().unwrap().into();
    s.update_team(&renamed).unwrap();
    assert!(receipt().is_none(), "the replacement folder inherited a tested badge");
    allow_tests(s, &renamed);
    assert!(f.approval().is_err(), "the replacement folder inherited permission to approve");
    fs::rename(&moved, &f.team.project_path).unwrap();
    s.update_team(&f.team).unwrap();
    allow_tests(s, &f.team);
    assert!(receipt().is_none());
    assert!(f.approval().is_err());
    let history: i64 = s.conn().query_row(
        "SELECT count(*) FROM org_verified_results WHERE id=?1", [&previous.id], |r| r.get(0),
    ).unwrap();
    assert_eq!(history, 1, "the original evidence must remain available for audit");
    f.run("after-move").unwrap();
    assert_ne!(receipt().unwrap().id, previous.id);
    f.approval().unwrap();
}

#[test]
fn a_profile_with_task_retirement_already_installed_gains_project_retirement_once() {
    let f = Fixture::new();
    let db = f.dir.path().join("previous.db");
    f.store.conn().backup("main", &db, rusqlite::backup::NO_PROGRESS).unwrap();
    {
        let previous = Store::open(&db).unwrap();
        previous.conn().execute_batch("DROP TRIGGER IF EXISTS org_retire_project_checks").unwrap();
        previous.conn().execute(
            "INSERT INTO org_verified_results(
              id,team_id,task_id,kind,commit_sha,branch,status,summary,verified_by,verified_at,origin)
             VALUES('old-test',?1,?2,'test',?3,'main','pass','check','fixture',10,'runner')",
            rusqlite::params![f.team.id, f.task.id, f.head],
        ).unwrap();
        previous.set_meta(&key(&f.task.id), "old-proof").unwrap();
    }
    let current = Store::open(&db).unwrap();
    let version = current.data_version();
    assert!(version > 0);
    let reader = Store::open_reader(&db, std::time::Duration::from_secs(1)).unwrap();
    let reopened = Store::open(&db).unwrap();
    assert_eq!(current.data_version(), version, "normal opens must not write");
    let active = || latest_runner_test(&reader, &f.team.id, Some(&f.task.id)).unwrap().is_some();
    assert!(active(), "upgrading must preserve results for the same project");
    let mut moved = f.team.clone();
    moved.project_path = f.dir.path().join("another").to_str().unwrap().into();
    reopened.update_team(&moved).unwrap();
    assert!(!active(), "an upgraded profile still credited the previous folder");
    assert_eq!(current.get_meta(&key(&f.task.id)).as_deref(), Some("pending"));
}

#[test]
fn same_files_on_a_new_git_commit_need_new_tests_and_new_approval() {
    let f = Fixture::new();
    let source = Path::new(&f.team.project_path);
    f.run("original").unwrap();
    let original = archive::source_digest(source).unwrap();
    git(source, &["commit", "--allow-empty", "-m", "New revision of #1"]);
    let head = git(source, &["rev-parse", "HEAD"]);
    assert_ne!(f.head, head);
    assert_eq!(archive::source_digest(source).unwrap(), original);
    assert!(f.approval().is_err(), "a pass for another commit approved the new HEAD");
    assert_eq!(f.store.task(&f.task.id).unwrap().status, TaskStatus::Review);
    f.run("updated").unwrap();
    let mut task = f.task.clone();
    task.status = TaskStatus::Done;
    assert!(f.store.update_task_checked(&task, "reviewer", false).is_err(),
        "reviewer must return after the new run");
    f.approval().unwrap();
    let receipt = latest_runner_test(&f.store, &f.team.id, Some(&task.id)).unwrap().unwrap();
    assert_eq!(receipt.commit_sha, head);
}

// One test for each change, so their cargo runs do not have to wait for each other.
#[test]
fn importing_a_team_cannot_reuse_the_previous_report_or_test() { reviewer_replaced("import"); }
#[test]
fn removing_a_reviewer_cannot_reuse_the_previous_report_or_test() { reviewer_replaced("remove"); }
#[test]
fn renaming_a_reviewer_cannot_reuse_the_previous_report_or_test() { reviewer_replaced("rename"); }
#[test]
fn moving_a_reviewer_to_an_account_cannot_reuse_the_previous_report_or_test() { reviewer_replaced("account"); }
#[test]
fn deleting_a_reviewers_account_cannot_reuse_the_previous_report_or_test() { reviewer_replaced("delete-account"); }

fn reviewer_replaced(change: &str) {
    use crate::{model::{now_ms, Account}, portable::PortableMember};
    let mut f = Fixture::new();
    let team = &f.team.id;
    let mut reviewer = f.store.member_by_name(team, "reviewer").unwrap().unwrap();
    let account = Account {
        id: new_id(), name: "Review fixture".into(), provider: reviewer.provider,
        config_dir: String::new(), created_at: now_ms(),
    };
    f.store.add_account(&account).unwrap();
    if change == "delete-account" {
        reviewer.account_id = Some(account.id.clone());
        f.store.update_member(&reviewer).unwrap();
    }
    f.run("first").unwrap();
    let first = marker(&f.store, &f.task.id).unwrap();
    f.store.add_comment(&f.task.id, "reviewer", "TEST PASS: original report").unwrap();
    f.store.update_member(&reviewer).unwrap();
    assert_eq!(marker(&f.store, &f.task.id).unwrap(), first, "re-saving reset a valid review");
    assert!(latest_runner_test(&f.store, team, Some(&f.task.id)).unwrap().is_some());
    match change {
        "import" => {
            let roster = f.store.members(team).unwrap();
            let input: Vec<_> = roster.iter().filter(|m| !m.is_lead)
                .map(|m| PortableMember::from_member(m, None)).collect();
            f.store.replace_members(team, &input).unwrap();
        }
        "remove" => {
            f.store.delete_member(&reviewer.id).unwrap();
            reviewer.id = new_id();
            f.store.add_member(&reviewer).unwrap();
        }
        "rename" => {
            reviewer.name = "previous".into();
            f.store.update_member(&reviewer).unwrap();
            reviewer.name = "reviewer".into();
            f.store.update_member(&reviewer).unwrap();
        }
        "account" => {
            reviewer.account_id = Some(account.id.clone());
            f.store.update_member(&reviewer).unwrap();
        }
        "delete-account" => f.store.delete_account(&account.id).unwrap(),
        _ => unreachable!(),
    }
    assert_ne!(marker(&f.store, &f.task.id).unwrap(), first, "{change} reused review round");
    assert!(latest_runner_test(&f.store, team, Some(&f.task.id)).unwrap().is_none());
    let next = f.store.member_by_name(team, "reviewer").unwrap().unwrap();
    assert!(f.store.pending_inbox(&next.id).unwrap().iter().any(|m| m.text.contains("Review #")));
    assert!(f.approval().is_err(), "{change} reused the previous test");
    f.run("fresh").unwrap();
    let mut task = f.task.clone();
    task.status = TaskStatus::Done;
    assert!(f.store.update_task_checked(&task, "reviewer", false).is_err(),
        "{change} credited a report written before the latest test");
    f.approval().unwrap();
}

#[test]
fn changing_review_service_retires_test_evidence_until_the_new_round_passes() {
    let f = Fixture::new();
    let latest = || latest_runner_test(&f.store, &f.team.id, Some(&f.task.id)).unwrap();
    f.run("first-service").unwrap();
    assert_eq!(latest().unwrap().commit_sha, f.head);
    let first = marker(&f.store, &f.task.id).unwrap();
    crate::adaptive::switch(&f.store, &f.team.id, Provider::Codex).unwrap();
    let second = marker(&f.store, &f.task.id).unwrap();
    assert_ne!(first, second);
    assert!(latest().is_none(), "the previous reviewer still shows as tested");
    assert_eq!(f.store.get_meta(&key(&f.task.id)).as_deref(), Some("pending"));
    assert!(f.approval().is_err(), "the replacement reviewer needs a new run");
    f.run("new-service").unwrap();
    crate::adaptive::switch(&f.store, &f.team.id, Provider::Codex).unwrap();
    assert_eq!(marker(&f.store, &f.task.id).unwrap(), second);
    assert_eq!(latest().unwrap().commit_sha, f.head);
    f.approval().unwrap();
}

#[test]
fn cargo_evidence_tracks_only_the_reviewed_git_task_and_its_latest_verdict() {
    let f = Fixture::new();
    let mut other = f
        .store
        .create_task(&f.team.id, "Something else", "", None, "lead")
        .unwrap();
    other.status = TaskStatus::Review;
    f.store.update_task_checked(&other, "developer", false).unwrap();
    let latest = |id: &str| latest_runner_test(&f.store, &f.team.id, Some(id)).unwrap();
    let log = f.run("first").unwrap();
    let receipt = latest(&f.task.id).expect("no runner evidence for a real cargo test");
    assert_eq!(receipt.status, VerificationStatus::Pass);
    assert_eq!(receipt.commit_sha, f.head);
    assert_eq!(receipt.branch, "main");
    assert_eq!(receipt.artifact_path.as_deref(), log.to_str());
    assert!(
        receipt.commit_author.is_empty(),
        "never attribute a Git user to a member"
    );
    assert!(latest(&other.id).is_none());
    fs::write(f.dir.path().join("fail"), "").unwrap();
    assert!(f.run("retry").is_err());
    assert_eq!(latest(&f.task.id).unwrap().status, VerificationStatus::Fail);
    assert!(f.approval().is_err());
}

#[test]
fn failed_cargo_retry_invalidates_earlier_digest_before_reviewer_approval() {
    let f = Fixture::new();
    f.run("pass").unwrap();
    fs::write(f.dir.path().join("fail"), "").unwrap();
    assert!(f.run("fail-again").is_err());
    assert!(f.approval().is_err(), "a stale pass was reused");
    assert_eq!(f.store.task(&f.task.id).unwrap().status, TaskStatus::Review);
}

#[test]
fn ignored_local_source_is_not_the_head_revision() {
    let f = Fixture::new();
    fs::write(
        Path::new(&f.team.project_path).join("ignored.rs"),
        "// local only",
    )
    .unwrap();
    f.run("local").unwrap();
    assert!(latest_runner_test(&f.store, &f.team.id, Some(&f.task.id))
        .unwrap()
        .is_none());
    f.approval().unwrap();
}

#[test]
fn reopened_or_edited_work_requires_new_evidence_in_status_and_roadmap() {
    use crate::{
        roadmap,
        status::{status_of, State},
    };
    let f = Fixture::new();
    let s = &f.store;
    roadmap::execute(
        s,
        "set_roadmap",
        &serde_json::json!({
            "team": f.team.id, "title": "Ship",
            "milestones": [{"title":"Final check", "acceptance":"Pass",
                            "tasks":[{"team":f.team.id,"number":f.task.number}]}]
        }),
    )
    .unwrap();
    let record = |status: &str| {
        s.conn()
            .execute(
                "INSERT INTO org_verified_results(
          id,team_id,task_id,kind,commit_sha,branch,status,summary,verified_by,verified_at,origin)
          VALUES(?1,?2,?3,'test',?4,'main',?5,'check','fixture',10,'runner')",
                rusqlite::params![new_id(), f.team.id, f.task.id, f.head, status],
            )
            .unwrap();
    };
    let tested = || {
        roadmap::read(s, &f.team.id).unwrap().unwrap().milestones[0].tasks[0]
            .tested_revision
            .is_some()
    };
    let state = || status_of(s, Some(&f.team.id), "#1").unwrap().unwrap().state;
    record("pass");
    s.set_task_status(&f.task.id, TaskStatus::Done).unwrap();
    assert!(tested());
    assert_eq!(state(), State::Tested);
    s.set_task_status(&f.task.id, TaskStatus::Review).unwrap();
    assert!(!tested(), "an old round still appears tested");
    assert_eq!(state(), State::Implemented);
    record("pass");
    assert!(tested());
    let mut task = s.task(&f.task.id).unwrap();
    task.description = "New acceptance criteria".into();
    s.update_task(&task).unwrap();
    assert!(!tested());
    assert_eq!(state(), State::Implemented);
    record("pass");
    assert!(tested());
    let count: i64 = s
        .conn()
        .query_row("SELECT COUNT(*) FROM org_verified_results", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 3, "the audit trail must survive invalidation");
}

#[test]
fn verification_requires_a_known_positive_verdict() {
    assert_eq!(VerificationStatus::parse("timeout"), VerificationStatus::Fail);
    assert_eq!(VerificationStatus::parse(""), VerificationStatus::Fail);
    assert_eq!(VerificationStatus::parse("pass"), VerificationStatus::Pass);
}

#[test]
fn a_project_rename_rechecks_reviewer_eligibility_before_accepting_a_verdict() {
    let f = Fixture::new();
    let s = &f.store;
    let team = &f.team.id;
    crate::adaptive::switch(s, team, Provider::Claude).unwrap();
    let reviewer = s.member_by_name(team, "reviewer").unwrap().unwrap();
    assert!(automatic::selected(s, &reviewer).unwrap());
    f.run("before-rename").unwrap();
    let mut renamed = f.team.clone();
    renamed.name = "QA-A1".into();
    s.update_team(&renamed).unwrap();
    assert!(crate::adaptive::check_service(&renamed, reviewer.provider).is_err());
    assert!(
        f.approval().is_err(),
        "a reviewer excluded by the current project still approved the task"
    );
    assert_eq!(s.task(&f.task.id).unwrap().status, TaskStatus::Review);
    assert!(!automatic::selected(s, &reviewer).unwrap());
    crate::adaptive::switch(s, team, Provider::Codex).unwrap();
    let next = s.member_by_name(team, "reviewer").unwrap().unwrap();
    assert!(automatic::selected(s, &next).unwrap());
    assert!(f.approval().is_err(), "a replacement reviewer cannot reuse earlier evidence");
}

/// A project that the built-in test runners cannot run, with a task that waits for review.
fn unsupported(kind: &str) -> Fixture {
    let mut f = Fixture::new();
    let source = f.dir.path().join(kind);
    fs::create_dir_all(source.join("tests")).unwrap();
    match kind {
        "vite" => {
            fs::write(source.join("package.json"),
                r#"{"scripts":{"test":"vitest run"},"devDependencies":{"vite":"8","vitest":"4"}}"#).unwrap();
            fs::write(source.join("package-lock.json"), "{}").unwrap();
            fs::write(source.join("tests/sum.test.ts"), "import {test} from 'vitest'; test('sum', () => {});").unwrap();
        }
        _ => {
            fs::write(source.join("pyproject.toml"),
                "[project]\nname = 'fixture'\ndependencies = ['requests']\n[tool.pytest.ini_options]\n").unwrap();
            fs::write(source.join("tests/test_sum.py"), "def test_sum(): assert 1 + 1 == 2\n").unwrap();
        }
    }
    f.team.project_path = source.display().to_string();
    f.store.update_team(&f.team).unwrap();
    f.store.set_task_status(&f.task.id, TaskStatus::InProgress).unwrap();
    f.store.update_task_checked(&f.task, "developer", false).unwrap();
    f
}

#[test]
fn a_project_the_lab_cannot_run_is_finished_on_the_reviewers_report_and_says_so() {
    for (kind, command) in [("vite", "npm ci && npm test"), ("pytest", "python -m pytest")] {
        let f = unsupported(kind);
        let (s, team) = (&f.store, &f.team.id);
        assert_eq!(automatic::question(s, team).unwrap().as_deref(), Some(command));
        let mut done = f.task.clone();
        done.status = TaskStatus::Done;
        assert!(s.update_task_checked(&done, "developer", false).is_err());
        assert!(s.update_task_checked(&done, "reviewer", false).is_err(), "no report at all");
        f.approval().unwrap();
        assert_eq!(s.task(&done.id).unwrap().status, TaskStatus::Done);
        let last = s.comments(&done.id).unwrap().pop().unwrap();
        assert!(last.author == "[lab]" && last.text.contains("Inte bekräftad av labbet"), "{last:?}");
        assert!(latest_runner_test(s, team, Some(&done.id)).unwrap().is_none(), "a report became a test result");
    }
}

#[test]
fn tests_that_were_stopped_do_not_block_the_reviewers_report() {
    let f = Fixture::new();
    let source = Path::new(&f.team.project_path);
    automatic::permission(&f.store, &f.team.id, source, false).unwrap();
    let snapshot = f.dir.path().join("stopped-archive");
    archive::snapshot_source(source, &snapshot).unwrap();
    assert!(verify_for_owner(&f.store, &f.team.id, &snapshot, &f.dir.path().join("stopped"), lab::Check::Rust, || false).is_err());
    assert_eq!(saved(&f.store, &f.task.id).unwrap().as_deref(), Some("pending"));
    // An earlier answer stays, both in the review and in the record of tests.
    let answered = |f: &Fixture| f.store.conn().query_row(
        "SELECT COUNT(*) FROM org_verified_results WHERE id NOT IN (SELECT result_id FROM org_retired_tests)", [], |r| r.get::<_, i64>(0)).unwrap();
    f.run("passes").unwrap();
    let evidence = saved(&f.store, &f.task.id).unwrap();
    assert!(evidence.as_ref().is_some_and(|v| v != "pending"));
    assert_eq!(answered(&f), 1);
    assert!(verify_for_owner(&f.store, &f.team.id, &snapshot, &f.dir.path().join("stopped-again"), lab::Check::Rust, || false).is_err());
    assert_eq!((saved(&f.store, &f.task.id).unwrap(), answered(&f)), (evidence, 1));
    // Anton was closed while they ran.
    f.store.set_meta(&key(&f.task.id), "running:1").unwrap();
    assert!(f.approval().is_err(), "tests are running");
    f.store.reconcile_stale_runtimes(|_| false).unwrap();
    f.approval().unwrap();
}

#[test]
fn a_report_alone_never_approves_antons_own_source() {
    let f = unsupported("pytest");
    fs::create_dir_all(Path::new(&f.team.project_path).join("crates/jarvis-app")).unwrap();
    fs::write(Path::new(&f.team.project_path).join("crates/jarvis-app/Cargo.toml"), "").unwrap();
    assert!(f.approval().unwrap_err().to_string().contains("passing test"));
    assert_eq!(f.store.task(&f.task.id).unwrap().status, TaskStatus::Review);
}

#[test]
fn the_owner_is_asked_once_for_each_project_folder() {
    let f = unsupported("vite");
    let (s, team) = (&f.store, &f.team.id);
    automatic::decline(s, team).unwrap();
    let again = |f: &Fixture| {
        f.store.set_task_status(&f.task.id, TaskStatus::InProgress).unwrap();
        f.store.update_task_checked(&f.task, "developer", false).unwrap();
        automatic::question(&f.store, &f.team.id).unwrap()
    };
    assert_eq!(again(&f), None);
    let moved = f.dir.path().join("elsewhere");
    fs::rename(&f.team.project_path, &moved).unwrap();
    let mut team_there = f.team.clone();
    team_there.project_path = moved.display().to_string();
    s.update_team(&team_there).unwrap();
    assert!(again(&f).is_some());
    automatic::permission_command(s, team, &moved, "echo ok").unwrap();
    assert_eq!(again(&f), None);
    assert_eq!(automatic::own_command(s, team).as_deref(), Some("echo ok"));
}

#[test]
fn a_question_about_another_folder_is_not_shown() {
    let f = unsupported("vite");
    let (s, team) = (&f.store, &f.team.id);
    assert!(automatic::question(s, team).unwrap().is_some());
    let other = f.dir.path().join("other");
    fs::create_dir_all(other.join("tests")).unwrap();
    fs::write(other.join("pytest.ini"), "").unwrap();
    fs::write(other.join("pyproject.toml"), "").unwrap();
    let mut moved = f.team.clone();
    moved.project_path = other.display().to_string();
    s.update_team(&moved).unwrap();
    assert_eq!(automatic::question(s, team).unwrap(), None);
    s.set_task_status(&f.task.id, TaskStatus::InProgress).unwrap();
    s.update_task_checked(&f.task, "developer", false).unwrap();
    assert_eq!(automatic::question(s, team).unwrap().as_deref(), Some("python -m pytest"));
}

#[test]
fn a_review_after_tests_were_turned_off_does_not_wait_for_them() {
    let f = unsupported("vite");
    let (s, team) = (&f.store, &f.team.id);
    let source = Path::new(&f.team.project_path);
    automatic::permission_command(s, team, source, "echo ok").unwrap();
    let review = || {
        s.set_task_status(&f.task.id, TaskStatus::InProgress).unwrap();
        s.update_task_checked(&f.task, "developer", false).unwrap();
    };
    review();
    let reviewer = s.member_by_name(team, "reviewer").unwrap().unwrap();
    automatic::request(s, &reviewer, &serde_json::json!({"number": f.task.number})).unwrap();
    automatic::queued(s, team).unwrap().unwrap().run(s, team, f.dir.path(), || true).unwrap();
    automatic::permission(s, team, source, false).unwrap();
    // Nothing here is a project the built-in lab knows, like a Go project.
    fs::remove_file(source.join("package.json")).unwrap();
    review();
    f.approval().unwrap();
}

#[test]
fn the_owners_own_test_command_decides_the_review() {
    let f = unsupported("vite");
    let (s, team) = (&f.store, &f.team.id);
    let source = Path::new(&f.team.project_path);
    for bad in ["", "  ", "a\nb"] {
        assert!(automatic::permission_command(s, team, source, bad).is_err());
    }
    // Runs in a copy, may leave new files behind, and its exit code is the answer.
    let command = if cfg!(windows) {
        r#"echo "made here" > made.txt && if exist fail.txt (exit 3) else (echo done)"#
    } else {
        r#"echo "made here" > made.txt; if [ -e fail.txt ]; then exit 3; else echo done; fi"#
    };
    automatic::permission_command(s, team, source, command).unwrap();
    assert_eq!(automatic::access(s, team).unwrap(), automatic::Access::Allowed(lab::Check::Own));
    let reviewer = s.member_by_name(team, "reviewer").unwrap().unwrap();
    let round = |fails: bool| {
        s.set_task_status(&f.task.id, TaskStatus::InProgress).unwrap();
        if fails {
            fs::write(source.join("fail.txt"), "").unwrap();
        }
        s.update_task_checked(&f.task, "developer", false).unwrap();
        assert!(f.approval().is_err(), "approved before the tests the owner allowed");
        automatic::request(s, &reviewer, &serde_json::json!({"number": f.task.number})).unwrap();
        let job = automatic::queued(s, team).unwrap().unwrap();
        job.run(s, team, f.dir.path(), || true).unwrap();
        assert!(!source.join("made.txt").exists(), "the command ran in the real folder");
        f.approval()
    };
    assert!(round(true).is_err());
    fs::remove_file(source.join("fail.txt")).unwrap();
    round(false).unwrap();
    let comments = s.comments(&f.task.id).unwrap();
    assert!(comments.iter().any(|c| c.author == "[lab]" && c.text.contains("eget testkommando · godkänd")), "{comments:?}");
    assert!(!comments.iter().any(|c| c.text.contains("Inte bekräftad")));
}

#[test]
fn a_test_command_is_suggested_from_the_projects_own_files() {
    let dir = tempfile::tempdir().unwrap();
    let suggest = |name: &str, files: &[(&str, &str)]| {
        let root = dir.path().join(name);
        fs::create_dir_all(root.join("tests")).unwrap();
        for (file, text) in files {
            fs::write(root.join(file), text).unwrap();
        }
        lab::suggest(&root)
    };
    assert_eq!(suggest("docs", &[("readme.md", "")]), None);
    assert_eq!(suggest("rust", &[("Cargo.toml", ""), ("Cargo.lock", "")]).as_deref(), Some(""));
    assert_eq!(suggest("go", &[("go.mod", "")]).as_deref(), Some("go test ./..."));
    assert_eq!(suggest("plain-node", &[("package.json", "{}")]).as_deref(), Some(""));
    assert_eq!(suggest("no-script", &[("package.json", r#"{"dependencies":{"vite":"8"}}"#)]), None);
    assert_eq!(suggest("pnpm", &[("package.json", r#"{"scripts":{"test":"jest"}}"#), ("pnpm-lock.yaml", "")]).as_deref(),
        Some("pnpm install --frozen-lockfile && pnpm test"));
    assert_eq!(suggest("plain-python", &[("pyproject.toml", "[project]\ndependencies = []\n")]).as_deref(), Some(""));
    assert_eq!(suggest("python", &[("pyproject.toml", "dependencies = [\n 'requests',\n]\n")]).as_deref(),
        Some("python -m unittest discover -s tests"));
}
