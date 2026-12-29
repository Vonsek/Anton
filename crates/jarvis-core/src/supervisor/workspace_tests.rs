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
    f.supervisor.launch(&f.team.id, LaunchOptions::default()).unwrap();
    let mut store = Store::open(&f.db).unwrap();
    let lead = store.lead(&f.team.id).unwrap();
    assert_eq!(store.runtime(&lead.id).status, RunStatus::Idle, "one checkout stopped the whole team");
    let stopped = |store: &Store| {
        let rt = store.runtime(&f.member.id);
        assert_eq!(rt.status, RunStatus::Error);
        assert!(humanize_error(&rt.last_error.unwrap()).contains("arbetskopia"));
        assert!(!f.supervisor.is_running(&f.member.id), "unexpected start in shared project");
    };
    stopped(&store);
    // Asking for another try checks again. It still never uses the shared folder.
    store.send_message(&f.team.id, USER, "dev", "Try").unwrap();
    f.supervisor.tick_at(now_ms()).unwrap();
    let start = Instant::now();
    while f.supervisor.is_running(&f.member.id) && start.elapsed() < Duration::from_secs(30) {
        std::thread::sleep(Duration::from_millis(5));
    }
    stopped(&store);
    f.supervisor.stop_all_and_wait(Duration::from_secs(10));
}

#[test]
fn workspace_works_again_when_the_cause_is_gone() {
    let f = Fixture::new();
    f.create().unwrap();
    git(&f.checkout, &["commit", "--allow-empty", "-m", "work"]);
    // A failed check, and a lock from an earlier version.
    git(&f.checkout, &["switch", "-c", "elsewhere"]);
    assert!(f.create().is_err());
    git(&f.checkout, &["switch", "jarvis/demo/dev"]);
    f.create().unwrap();
    let store = Store::open(&f.db).unwrap();
    store.conn().execute("UPDATE org_workspaces SET status='indeterminate', reason='timeout'", []).unwrap();
    f.create().unwrap();
    assert_eq!(status(&f), "ready");
    // Another name for the member or the team still means the same checkout.
    let mut member = f.member.clone();
    member.name = "nova".into();
    let mut team = f.team.clone();
    team.name = "renamed".into();
    assert_eq!(f.supervisor.worktree_for(&team, &member).unwrap(), f.checkout);
    // The folder is gone, but the commits are not.
    let tip = git(&f.checkout, &["rev-parse", "HEAD"]);
    std::fs::remove_dir_all(&f.checkout).unwrap();
    f.create().unwrap();
    assert_eq!(git(&f.checkout, &["rev-parse", "HEAD"]), tip);
    // Without the branch nothing is left to protect, so the agent begins again.
    std::fs::remove_dir_all(&f.checkout).unwrap();
    git(&f.repo, &["worktree", "prune"]);
    git(&f.repo, &["branch", "-D", "jarvis/demo/dev"]);
    git(&f.repo, &["commit", "--allow-empty", "-m", "later"]);
    f.create().unwrap();
    assert_eq!(git(&f.checkout, &["rev-parse", "HEAD"]), git(&f.repo, &["rev-parse", "HEAD"]));
}

#[test]
fn workspace_checks_a_ready_checkout_with_few_git_processes() {
    use crate::storage::GIT_STARTS;
    let f = Fixture::new();
    f.create().unwrap();
    git(&f.checkout, &["commit", "--allow-empty", "-m", "work"]);
    GIT_STARTS.with(|n| n.set(0));
    let s = Store::open(&f.db).unwrap();
    let checkout = workspace::acquire(&s, f._tmp.path(), &f.team, &f.member).unwrap();
    assert!(GIT_STARTS.with(|n| n.get()) <= 3, "{}", GIT_STARTS.with(|n| n.get()));
    assert_eq!(checkout.head, git(&f.checkout, &["rev-parse", "HEAD"]), "the turn would record another start");
    assert_eq!(checkout.dir, f.checkout);
}

#[test]
fn workspace_works_in_a_project_with_a_tag_named_head() {
    let f = Fixture::new();
    git(&f.repo, &["update-ref", "refs/tags/HEAD", "HEAD"]);
    f.create().unwrap();
    git(&f.checkout, &["commit", "--allow-empty", "-m", "work"]);
    assert_eq!(f.create().unwrap(), f.checkout);
    git(&f.checkout, &["checkout", "--detach"]);
    assert!(f.create().is_err(), "accepted a checkout that has left its branch");
}

#[test]
fn workspace_for_a_name_that_was_used_before_gets_its_own_place() {
    let f = Fixture::new();
    f.create().unwrap();
    std::fs::write(f.checkout.join("draft"), "keep").unwrap();
    let mut new = Member::new(&f.team.id, "Dev", false);
    new.worktree = true;
    let place = f.supervisor.worktree_for(&f.team, &new).unwrap();
    assert_eq!(place, f.checkout.with_file_name("Dev-2"));
    assert_eq!(git(&place, &["branch", "--show-current"]), "jarvis/demo/Dev-2");
    assert_eq!(f.supervisor.worktree_for(&f.team, &new).unwrap(), place);
    assert_eq!(f.create().unwrap(), f.checkout);
    assert!(f.checkout.join("draft").exists());
}

#[test]
fn workspaces_of_projects_with_similar_names_get_different_branches() {
    let f = Fixture::new();
    let mut s = Store::open(&f.db).unwrap();
    let projects = ["Bygg å", "Bygg ä"].map(|name| {
        let team = Team { id: new_id(), name: name.into(), ..f.team.clone() };
        let mut member = Member::new(&team.id, "dev", true);
        member.worktree = true;
        s.create_team(&team, std::slice::from_ref(&member)).unwrap();
        (Store::open(&f.db).unwrap(), team, member)
    });
    // Nothing can be saved yet, so both starts have time to choose a name.
    s.conn().execute_batch("BEGIN IMMEDIATE").unwrap();
    let root = f._tmp.path();
    let started = projects.map(|(store, team, member)| {
        let root = root.to_owned();
        std::thread::spawn(move || workspace::acquire(&store, &root, &team, &member).map(|checkout| checkout.dir))
    });
    std::thread::sleep(Duration::from_secs(1));
    s.conn().execute_batch("COMMIT").unwrap();
    let mut branches = started.map(|start| git(&start.join().unwrap().unwrap(), &["branch", "--show-current"]));
    branches.sort();
    assert_eq!(branches, ["jarvis/Bygg--/dev", "jarvis/Bygg--/dev-2"]);
}

#[test]
fn workspace_that_was_cut_off_gets_the_rest_of_its_files() {
    let f = Fixture::new();
    for name in ["a.txt", "b.txt"] {
        std::fs::write(f.repo.join(name), name).unwrap();
    }
    git(&f.repo, &["add", "."]);
    git(&f.repo, &["commit", "-m", "files"]);
    interrupted(&f);
    git(&f.repo, &["worktree", "add", "-b", "jarvis/demo/dev", f.checkout.to_str().unwrap(), "HEAD"]);
    cut_off(&f.checkout);
    std::fs::remove_file(f.checkout.join("b.txt")).unwrap();
    assert_eq!(f.create().unwrap(), f.checkout);
    assert_eq!(std::fs::read_to_string(f.checkout.join("b.txt")).unwrap(), "b.txt");
    assert_eq!(git(&f.checkout, &["status", "--porcelain"]), "");
    // From now on the files are the agent's. A removed file stays removed.
    std::fs::remove_file(f.checkout.join("b.txt")).unwrap();
    f.create().unwrap();
    assert!(!f.checkout.join("b.txt").exists());
}

/// What is left when Git is stopped in the middle of a checkout. Returns Git's folder for it.
fn cut_off(checkout: &std::path::Path) -> PathBuf {
    let meta = PathBuf::from(git(checkout, &["rev-parse", "--absolute-git-dir"]));
    std::fs::remove_file(meta.join("index")).unwrap();
    std::fs::write(meta.join("index.lock"), "").unwrap();
    std::fs::write(meta.join("locked"), "initializing").unwrap();
    meta
}

#[test]
fn workspace_that_was_cut_off_when_it_was_made_again_gets_its_files_too() {
    for row in ["ready", "lost"] {
        let f = Fixture::new();
        f.create().unwrap();
        for name in ["a.txt", "b.txt"] { std::fs::write(f.checkout.join(name), name).unwrap(); }
        git(&f.checkout, &["add", "."]);
        git(&f.checkout, &["commit", "-m", "work"]);
        if row == "lost" {
            Store::open(&f.db).unwrap().conn().execute("DELETE FROM org_workspaces", []).unwrap();
            git(&f.repo, &["merge", "jarvis/demo/dev"]);
        }
        let tip = git(&f.checkout, &["rev-parse", "HEAD"]);
        let meta = cut_off(&f.checkout);
        std::fs::remove_file(f.checkout.join("b.txt")).unwrap();
        assert_eq!(f.create().unwrap(), f.checkout, "{row}");
        assert_eq!(std::fs::read_to_string(f.checkout.join("b.txt")).unwrap(), "b.txt", "{row}: the agent works without its files");
        assert_eq!(git(&f.checkout, &["rev-parse", "HEAD"]), tip, "{row}");
        assert!(!meta.join("locked").exists(), "{row}");
    }
}

#[test]
fn workspace_where_an_agent_works_is_never_reset_because_of_an_old_lock() {
    let f = Fixture::new();
    f.create().unwrap();
    std::fs::write(f.checkout.join("a.txt"), "first").unwrap();
    git(&f.checkout, &["add", "."]);
    git(&f.checkout, &["commit", "-m", "work"]);
    std::fs::write(f.checkout.join("a.txt"), "not saved in Git").unwrap();
    let meta = PathBuf::from(git(&f.checkout, &["rev-parse", "--absolute-git-dir"]));
    std::fs::write(meta.join("locked"), "initializing").unwrap();
    f.create().unwrap();
    assert_eq!(std::fs::read_to_string(f.checkout.join("a.txt")).unwrap(), "not saved in Git");
    assert!(!meta.join("locked").exists());
}

#[test]
fn workspace_in_the_middle_of_its_own_rebase_is_usable() {
    let f = Fixture::new();
    std::fs::write(f.repo.join("a.txt"), "start").unwrap();
    git(&f.repo, &["add", "a.txt"]);
    git(&f.repo, &["commit", "-m", "file"]);
    f.create().unwrap();
    std::fs::write(f.checkout.join("a.txt"), "agent").unwrap();
    git(&f.checkout, &["commit", "-am", "agent"]);
    std::fs::write(f.repo.join("a.txt"), "owner").unwrap();
    git(&f.repo, &["commit", "-am", "owner"]);
    let mut rebase = Command::new("git");
    providers::hide_window(&mut rebase);
    let stopped = rebase.current_dir(&f.checkout)
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false", "rebase", "main"])
        .output().unwrap();
    assert!(!stopped.status.success(), "the rebase should stop on the conflict");
    assert_eq!(f.create().unwrap(), f.checkout);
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
    f.supervisor.recover_checkouts().unwrap();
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
        f.supervisor.recover_checkouts().unwrap();
        assert_eq!(status(&f), if changed { "accepted" } else { "ready" });
        assert_eq!(git(&f.checkout, &["rev-parse", "HEAD"]), head);
        assert_eq!(f.create().is_err(), changed);
    }
}

#[test]
fn workspace_a_checkout_without_a_record_keeps_every_edit() {
    let f = Fixture::new();
    for name in ["kept.txt", "gone.txt"] { std::fs::write(f.repo.join(name), "first").unwrap(); }
    git(&f.repo, &["add", "."]);
    git(&f.repo, &["commit", "-m", "files"]);
    f.create().unwrap();
    std::fs::write(f.checkout.join("kept.txt"), "work in progress").unwrap();
    std::fs::remove_file(f.checkout.join("gone.txt")).unwrap();
    // Older data was put back.
    Store::open(&f.db).unwrap().conn().execute("DELETE FROM org_workspaces", []).unwrap();
    for _ in 0..2 {
        assert_eq!(f.create().unwrap(), f.checkout);
        assert_eq!(std::fs::read_to_string(f.checkout.join("kept.txt")).unwrap(), "work in progress");
        assert!(!f.checkout.join("gone.txt").exists());
    }
}

#[test]
fn workspace_an_old_row_never_takes_back_what_an_agent_has_changed() {
    let f = Fixture::new();
    for name in ["kept.txt", "gone.txt"] { std::fs::write(f.repo.join(name), "first").unwrap(); }
    git(&f.repo, &["add", "."]);
    git(&f.repo, &["commit", "-m", "files"]);
    f.create().unwrap();
    std::fs::write(f.checkout.join("kept.txt"), "work in progress").unwrap();
    std::fs::write(f.checkout.join("new.txt"), "also mine").unwrap();
    std::fs::remove_file(f.checkout.join("gone.txt")).unwrap();
    // A copy from the moment before the checkout was finished was put back.
    Store::open(&f.db).unwrap().conn().execute("UPDATE org_workspaces SET status='accepted'", []).unwrap();
    f.supervisor.recover_checkouts().unwrap();
    assert_eq!(status(&f), "ready");
    assert_eq!(f.create().unwrap(), f.checkout);
    assert_eq!(std::fs::read_to_string(f.checkout.join("kept.txt")).unwrap(), "work in progress");
    assert_eq!(std::fs::read_to_string(f.checkout.join("new.txt")).unwrap(), "also mine");
    assert!(!f.checkout.join("gone.txt").exists());
}

#[test]
fn an_agent_without_a_checkout_tries_again_by_itself() {
    let f = Fixture::new();
    std::fs::create_dir_all(&f.checkout).unwrap();
    f.supervisor.launch(&f.team.id, LaunchOptions::default()).unwrap();
    let rt = Store::open(&f.db).unwrap().runtime(&f.member.id);
    assert_eq!(rt.status, RunStatus::Error);
    assert!(rt.last_error.unwrap().ends_with(recover::AGAIN));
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
    assert_eq!(status(&f), "ready");
    assert_eq!(git(&f.checkout, &["branch", "--show-current"]), "user-work");
}
