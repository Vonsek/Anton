//! Real, local repositories. No providers or existing checkouts are involved.
use super::*;
use std::process::Command;

fn git(repo: &Path, args: &[&str]) -> String {
    let mut command = Command::new("git");
    providers::hide_window(&mut command);
    let output = command
        .current_dir(repo)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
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
        "{args:?} {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

struct Fixture {
    _tmp: tempfile::TempDir,
    supervisor: Supervisor,
    team: Team,
    member: Member,
    checkout: PathBuf,
    repo: PathBuf,
    db: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("test.db");
        let repo = tmp.path().join("test repo");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-b", "main"]);
        git(&repo, &["commit", "--allow-empty", "-m", "first"]);
        let team = Team {
            id: new_id(),
            name: "demo".into(),
            description: String::new(),
            project_path: repo.display().to_string(),
            permission_mode: PermissionMode::Auto,
            isolate_plugins: false,
            created_at: now_ms(),
        };
        let mut member = Member::new(&team.id, "dev", false);
        member.worktree = true;
        let mut s = Store::open(&db).unwrap();
        s.create_team(
            &team,
            &[Member::new(&team.id, "lead", true), member.clone()],
        )
        .unwrap();
        let supervisor = Supervisor::new(
            db.clone(),
            tmp.path().to_owned(),
            tmp.path().join("mcp.exe"),
            Arc::new(|_| Some(CliCommand::plain("fake-cli"))),
        );
        let checkout = tmp.path().join("worktrees").join(&team.id).join("dev");
        Self {
            _tmp: tmp,
            supervisor,
            team,
            member,
            checkout,
            repo,
            db,
        }
    }

    fn create(&self) -> Result<PathBuf> {
        self.supervisor.worktree_for(&self.team, &self.member)
    }
}

#[test]
fn workspace_existing_divergent_branch_must_never_move() {
    let f = Fixture::new();
    let base = git(&f.repo, &["rev-parse", "HEAD"]);
    git(&f.repo, &["branch", "jarvis/demo/dev"]);
    git(&f.repo, &["commit", "--allow-empty", "-m", "next"]);
    let result = f.create();
    assert_eq!(
        git(&f.repo, &["rev-parse", "refs/heads/jarvis/demo/dev"]),
        base
    );
    assert!(result.is_err());
    assert!(!f.checkout.exists());
}

#[test]
fn workspace_refuses_unrelated_repository_in_member_directory() {
    let f = Fixture::new();
    std::fs::create_dir_all(&f.checkout).unwrap();
    git(&f.checkout, &["init", "-b", "jarvis/demo/dev"]);
    git(&f.checkout, &["commit", "--allow-empty", "-m", "other"]);
    let previous = git(&f.checkout, &["rev-parse", "HEAD"]);
    assert!(f.create().is_err(), "accepted an unrelated checkout");
    assert_eq!(previous, git(&f.checkout, &["rev-parse", "HEAD"]));
}

#[test]
fn workspace_parallel_requests_share_one_registration_and_keep_local_edits() {
    let f = Fixture::new();
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..3).map(|_| scope.spawn(|| f.create())).collect();
        for worker in workers {
            assert_eq!(worker.join().unwrap().unwrap(), f.checkout);
        }
    });
    let draft = f.checkout.join("work in progress");
    std::fs::write(&draft, "do not replace").unwrap();
    assert_eq!(f.create().unwrap(), f.checkout);
    assert_eq!(std::fs::read_to_string(draft).unwrap(), "do not replace");
    let store = Store::open(&f.db).unwrap();
    let ready: i64 = store.conn().query_row(
        "SELECT count(*) FROM org_workspaces WHERE team_id=?1 AND member_id=?2 AND status='ready'",
        [&f.team.id,&f.member.id], |r|r.get(0)).unwrap();
    assert_eq!(ready, 1);
}

#[test]
fn workspace_must_not_fall_back_to_shared_project_when_isolation_fails() {
    let f = Fixture::new();
    std::fs::write(f.checkout.parent().unwrap().parent().unwrap(), "occupied").unwrap();
    assert!(f.supervisor.preflight(&f.team.id).unwrap().is_empty());
    let result = f.supervisor.launch(&f.team.id, LaunchOptions::default());
    assert!(result.is_err(), "unexpected start in shared project");
    assert!(!f.supervisor.is_launched(&f.team.id));
}

fn interrupted(f: &Fixture) {
    let store = Store::open(&f.db).unwrap();
    let base = git(&f.repo, &["rev-parse", "HEAD"]);
    store
        .conn()
        .execute(
            "INSERT INTO org_workspaces(team_id,member_id,path,branch,base_commit,status)
         VALUES(?1,?2,?3,'jarvis/demo/dev',?4,'accepted')",
            [
                &f.team.id,
                &f.member.id,
                &f.checkout.display().to_string(),
                &base,
            ],
        )
        .unwrap();
}

fn status(f: &Fixture) -> String {
    Store::open(&f.db)
        .unwrap()
        .conn()
        .query_row(
            "SELECT status FROM org_workspaces WHERE team_id=?1 AND member_id=?2",
            [&f.team.id, &f.member.id],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn workspace_recovery_finishes_the_recorded_plan_even_after_the_source_advanced() {
    let f = Fixture::new();
    let base = git(&f.repo, &["rev-parse", "HEAD"]);
    interrupted(&f);
    git(&f.repo, &["commit", "--allow-empty", "-m", "unrelated"]);
    f.supervisor.recover().unwrap();
    assert_eq!(status(&f), "ready");
    assert_eq!(git(&f.checkout, &["rev-parse", "HEAD"]), base);
}

#[test]
fn workspace_recovery_adopts_only_the_exact_git_result() {
    for changed in [false, true] {
        let f = Fixture::new();
        interrupted(&f);
        git(
            &f.repo,
            &[
                "worktree",
                "add",
                "-b",
                "jarvis/demo/dev",
                f.checkout.to_str().unwrap(),
                "HEAD",
            ],
        );
        if changed {
            git(
                &f.checkout,
                &["commit", "--allow-empty", "-m", "unknown move"],
            );
        }
        let head = git(&f.checkout, &["rev-parse", "HEAD"]);
        f.supervisor.recover().unwrap();
        assert_eq!(status(&f), if changed { "indeterminate" } else { "ready" });
        assert_eq!(git(&f.checkout, &["rev-parse", "HEAD"]), head);
        assert_eq!(f.create().is_err(), changed);
    }
}

#[test]
fn workspace_refuses_unsafe_team_components_before_writing() {
    let mut f = Fixture::new();
    f.team.id = "../outside".into();
    f.member.team_id = f.team.id.clone();
    assert!(f.create().is_err());
    assert!(!f._tmp.path().join("outside").exists());
}

#[test]
fn workspace_ready_checkout_must_still_match_its_branch() {
    let f = Fixture::new();
    f.create().unwrap();
    git(&f.checkout, &["commit", "--allow-empty", "-m", "new work"]);
    assert_eq!(f.create().unwrap(), f.checkout);
    git(&f.checkout, &["switch", "-c", "user-work"]);
    assert!(f.create().is_err());
    assert_eq!(status(&f), "indeterminate");
    assert_eq!(git(&f.checkout, &["branch", "--show-current"]), "user-work");
}
