//! Integration tests for run-owned temp folders and allow-list clean-up (task #39 step 2b).

use jarvis_core::paths::Paths;
use jarvis_core::storage::*;
use std::path::Path;
use std::process::Command;


    fn cfg_with(root: &Path, build: &Path, wt: &Path) -> CleanupConfig {
        CleanupConfig {
            build_root: build.to_path_buf(),
            worktrees_root: wt.to_path_buf(),
            paths: Paths::with_root(root),
            main_ref: "main".into(),
            now_ms: 1_000_000_000,
            stale_run_temp_ms: RUN_TEMP_STALE_MS,
            active_build: false,
            live_build_check: None,
        }
    }

    fn git(cwd: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
            .args(args)
            .current_dir(cwd)
            .output()
            .expect("git must run");
        assert!(
            out.status.success(),
            "git {:?} failed: {}{}",
            args,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn write_file(path: &Path, bytes: usize) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, vec![b'x'; bytes]).unwrap();
    }

    #[test]
    fn default_mode_is_dry_run() {
        assert_eq!(CleanupMode::default(), CleanupMode::DryRun);
    }

    #[test]
    fn run_temp_folder_is_created_owned_and_removed_on_drop() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths::with_root(tmp.path());
        let run = RunTemp::create_with_id(&paths, "run-abc_1").unwrap();
        let dir = run.dir().to_path_buf();
        assert!(paths.is_run_temp_dir(&dir));
        assert_eq!(dir, tmp.path().join("Temp").join("runs").join("run-abc_1"));
        let owner: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("owner.json")).unwrap()).unwrap();
        assert_eq!(owner["pid"], std::process::id());
        assert!(owner["created_ms"].as_i64().unwrap() > 0);
        std::fs::write(run.child("work.txt").unwrap(), b"data").unwrap();
        assert!(run.child("../escape").is_err());
        drop(run);
        assert!(!dir.exists(), "run folder is removed when the guard drops");
        assert!(tmp.path().join("Temp").join("runs").is_dir(), "the runs folder stays");
    }

    #[test]
    fn run_temp_can_be_kept_and_duplicate_ids_are_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths::with_root(tmp.path());
        let run = RunTemp::create_with_id(&paths, "run-keep").unwrap();
        let dir = run.dir().to_path_buf();
        assert!(RunTemp::create_with_id(&paths, "run-keep").is_err());
        assert!(RunTemp::create_with_id(&paths, "../bad").is_err());
        let run = run.keep();
        drop(run);
        assert!(dir.exists(), "kept run folder survives");
        let auto = RunTemp::create(&paths).unwrap();
        let auto_dir = auto.dir().to_path_buf();
        assert!(auto.run_id().starts_with("run-"));
        drop(auto);
        assert!(!auto_dir.exists());
    }

    #[test]
    fn dry_run_lists_only_stale_dead_runs_and_removes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = Paths::with_root(tmp.path());
        let runs = tmp.path().join("Temp").join("runs");
        std::fs::create_dir_all(&runs).unwrap();
        let now = 1_000_000_000i64;
        let stale_ms = now - RUN_TEMP_STALE_MS - 1000;
        let make = |id: &str, pid: u32, created_ms: i64, bytes: usize| {
            let d = runs.join(id);
            std::fs::create_dir_all(&d).unwrap();
            let owner = format!(r#"{{"pid":{pid},"created_ms":{created_ms}}}"#);
            std::fs::write(d.join("owner.json"), owner).unwrap();
            write_file(&d.join("file.bin"), bytes);
            d
        };
        let stale = make("run-stale", 4001, stale_ms, 10);
        let fresh = make("run-fresh", 4002, now - 1000, 10);
        let live = make("run-live", 4003, stale_ms, 10);
        let unmarked = runs.join("run-unmarked");
        std::fs::create_dir_all(unmarked.join("nested")).unwrap();
        std::fs::write(unmarked.join("nested").join("keep.txt"), b"x").unwrap();
        let other = tmp.path().join("Temp").join("not-runs");
        std::fs::create_dir_all(&other).unwrap();

        let mut cfg = CleanupConfig {
            build_root: tmp.path().join("no-build-root"),
            worktrees_root: tmp.path().join("no-worktrees"),
            paths: paths.clone(),
            main_ref: "main".into(),
            now_ms: now,
            stale_run_temp_ms: RUN_TEMP_STALE_MS,
            active_build: false,
            live_build_check: None,
        };
        let alive = |pid: u32| pid == 4003;
        let plan = plan_cleanup_with(&cfg, &alive);
        let expected_bytes = std::fs::metadata(stale.join("owner.json")).unwrap().len() + 10;
        let listed: Vec<_> = plan.candidates.iter().map(|c| c.path.clone()).collect();
        assert_eq!(listed, vec![stale.clone()]);
        assert_eq!(plan.total_bytes, expected_bytes);
        assert!(plan.skipped.iter().any(|s| s.path == fresh));
        assert!(plan.skipped.iter().any(|s| s.path == live));
        assert!(plan.skipped.iter().any(|s| s.path == unmarked));

        let dry = run_cleanup_with(&cfg, CleanupMode::DryRun, &alive).unwrap();
        assert!(dry.removed.is_empty());
        assert_eq!(dry.removed_bytes, 0);
        assert!(stale.exists(), "dry-run removes nothing");
        let text = dry.to_text();
        assert!(text.contains("Torrkörning"));
        assert!(text.contains("run-stale"));
        assert!(text.contains("Inget raderades"));

        cfg.active_build = false;
        let done = run_cleanup_with(&cfg, CleanupMode::Execute, &alive).unwrap();
        assert_eq!(done.removed.len(), 1);
        assert_eq!(done.removed_bytes, expected_bytes);
        assert!(!stale.exists());
        assert!(fresh.exists() && live.exists() && unmarked.exists(), "non-stale or owned folders stay");
        assert!(other.exists());
    }

    #[test]
    fn cleanup_lists_only_merged_clean_worktree_targets_and_dry_run_removes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let build = tmp.path().join("Jarvis-build");
        let wt = tmp.path().join("Jarvis-wt");
        let storage = tmp.path().join("Jarvis");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&build).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        git(&repo, &["init", "-b", "main"]);
        std::fs::write(repo.join("base.txt"), b"base").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "base"]);

        git(&repo, &["switch", "-c", "merged-branch"]);
        std::fs::write(repo.join("merged.txt"), b"m").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "merged work"]);
        git(&repo, &["switch", "main"]);
        git(&repo, &["merge", "--no-ff", "-m", "merge merged-branch", "merged-branch"]);

        git(&repo, &["switch", "-c", "dirty-branch"]);
        std::fs::write(repo.join("dirty.txt"), b"d").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "dirty work"]);
        git(&repo, &["switch", "main"]);
        git(&repo, &["merge", "--no-ff", "-m", "merge dirty-branch", "dirty-branch"]);

        git(&repo, &["switch", "-c", "unmerged-branch"]);
        std::fs::write(repo.join("unmerged.txt"), b"u").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "unmerged work"]);
        git(&repo, &["switch", "main"]);

        git(&repo, &["worktree", "add", wt.join("merged").to_str().unwrap(), "merged-branch"]);
        git(&repo, &["worktree", "add", wt.join("dirty").to_str().unwrap(), "dirty-branch"]);
        git(&repo, &["worktree", "add", wt.join("unmerged").to_str().unwrap(), "unmerged-branch"]);
        std::fs::write(wt.join("dirty").join("untracked.txt"), b"wip").unwrap();

        let target_merged = build.join("target-merged");
        let target_dirty = build.join("target-dirty");
        let target_unmerged = build.join("target-unmerged");
        let target_orphan = build.join("target-orphan");
        write_file(&target_merged.join("out.bin"), 100);
        write_file(&target_dirty.join("out.bin"), 100);
        write_file(&target_unmerged.join("out.bin"), 100);
        write_file(&target_orphan.join("out.bin"), 100);
        write_file(&build.join("target").join("out.bin"), 100);

        let cfg = cfg_with(&storage, &build, &wt);
        let alive = |_pid: u32| false;
        let plan = plan_cleanup_with(&cfg, &alive);
        let listed: Vec<_> = plan.candidates.iter().map(|c| c.path.clone()).collect();
        assert_eq!(listed, vec![target_merged.clone()], "only the merged, clean worktree target is listed");
        assert_eq!(plan.candidates[0].branch.as_deref(), Some("merged-branch"));
        assert_eq!(plan.candidates[0].worktree.as_deref(), Some(wt.join("merged").as_path()));
        assert_eq!(plan.total_bytes, 100);
        assert!(plan.skipped.iter().any(|s| s.path == target_dirty && s.reason.contains("oincheckade")));
        assert!(plan.skipped.iter().any(|s| s.path == target_unmerged && s.reason.contains("inte mergad")));
        assert!(plan.skipped.iter().any(|s| s.path == target_orphan && s.reason.contains("ingen worktree")));

        let dry = run_cleanup_with(&cfg, CleanupMode::DryRun, &alive).unwrap();
        assert!(dry.removed.is_empty());
        assert!(target_merged.exists(), "dry-run keeps every folder");
        let text = dry.to_text();
        assert!(text.contains("Torrkörning") && text.contains("target-merged") && text.contains("Inget raderades"));

        let done = run_cleanup_with(&cfg, CleanupMode::Execute, &alive).unwrap();
        assert_eq!(done.removed.len(), 1);
        assert_eq!(done.removed_bytes, 100);
        assert!(!target_merged.exists());
        assert!(target_dirty.exists() && target_unmerged.exists() && target_orphan.exists(), "other targets stay");
        assert!(build.join("target").exists());
        assert!(wt.join("merged").join("base.txt").exists(), "the worktree itself is never touched");
    }

    #[test]
    fn active_build_lists_no_build_targets() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let build = tmp.path().join("Jarvis-build");
        let wt = tmp.path().join("Jarvis-wt");
        let storage = tmp.path().join("Jarvis");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&build).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        git(&repo, &["init", "-b", "main"]);
        std::fs::write(repo.join("a.txt"), b"a").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "base"]);
        git(&repo, &["branch", "b"]);
        git(&repo, &["worktree", "add", wt.join("w").to_str().unwrap(), "b"]);
        write_file(&build.join("target-w").join("out.bin"), 10);

        let mut cfg = cfg_with(&storage, &build, &wt);
        cfg.active_build = true;
        let plan = plan_cleanup_with(&cfg, &|_| false);
        assert!(plan.candidates.is_empty(), "no target while cargo/rustc is active");
        assert!(plan.skipped.iter().any(|s| s.reason.contains("cargo eller rustc")));
    }

    #[cfg(windows)]
    #[test]
    fn linked_target_folder_is_skipped_and_never_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let build = tmp.path().join("Jarvis-build");
        let wt = tmp.path().join("Jarvis-wt");
        let outside = tmp.path().join("outside");
        let storage = tmp.path().join("Jarvis");
        for d in [&repo, &build, &wt, &outside] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(outside.join("precious.txt"), b"keep").unwrap();
        git(&repo, &["init", "-b", "main"]);
        std::fs::write(repo.join("a.txt"), b"a").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "base"]);
        git(&repo, &["branch", "b"]);
        git(&repo, &["worktree", "add", wt.join("w").to_str().unwrap(), "b"]);
        let link = build.join("target-w");
        let ok = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&outside)
            .output()
            .unwrap();
        assert!(ok.status.success(), "mklink /J failed: {}", String::from_utf8_lossy(&ok.stderr));

        let cfg = cfg_with(&storage, &build, &wt);
        let plan = plan_cleanup_with(&cfg, &|_| false);
        assert!(plan.candidates.is_empty(), "a junction is never followed or listed");
        assert!(plan.skipped.iter().any(|s| s.path == link && s.reason.contains("länk")));
        let done = run_cleanup_with(&cfg, CleanupMode::Execute, &|_| false).unwrap();
        assert!(done.removed.is_empty());
        assert!(outside.join("precious.txt").exists(), "link target is untouched");
        let _ = std::fs::remove_dir(&link);
    }

#[test]
fn qa_drop_preserves_a_replacement_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let run = RunTemp::create_with_id(&Paths::with_root(tmp.path()), "run-old").unwrap();
    let dir = run.dir().to_owned();
    std::fs::rename(&dir, tmp.path().join("original")).unwrap();
    write_file(&dir.join("unrelated.txt"), 1);
    drop(run);
    assert!(dir.join("unrelated.txt").exists(), "old guard removed a new directory");
}

#[test]
fn qa_children_cannot_alias_owner_or_devices() {
    let tmp = tempfile::tempdir().unwrap();
    let run = RunTemp::create(&Paths::with_root(tmp.path())).unwrap();
    for name in ["OWNER.JSON", "NUL.txt", "end.", "name ", "bad*"] {
        assert!(run.child(name).is_err(), "accepted {name}");
    }
}

#[cfg(windows)]
#[test]
fn qa_dry_run_does_not_follow_a_redirected_runs_parent() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("storage");
    let other = tmp.path().join("other");
    let runs = root.join("Temp").join("runs");
    std::fs::create_dir_all(runs.parent().unwrap()).unwrap();
    std::fs::create_dir_all(other.join("run-1")).unwrap();
    std::fs::write(other.join("run-1/owner.json"), r#"{"pid":123,"created_ms":1}"#).unwrap();
    let result = Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&runs).arg(&other).output().unwrap();
    assert!(result.status.success());
    let cfg = cfg_with(&root, &tmp.path().join("build"), &tmp.path().join("wt"));
    let plan = plan_cleanup_with(&cfg, &|_| false);
    std::fs::remove_dir(&runs).unwrap();
    assert!(plan.candidates.is_empty(), "listed a directory outside storage");
}

#[test]
fn execute_rechecks_live_builds_after_planning() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let build = tmp.path().join("Jarvis-build");
    let wt = tmp.path().join("Jarvis-wt");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&build).unwrap();
    std::fs::create_dir_all(&wt).unwrap();
    git(&repo, &["init", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), b"a").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "base"]);
    git(&repo, &["branch", "b"]);
    git(&repo, &["worktree", "add", wt.join("w").to_str().unwrap(), "b"]);
    let target = build.join("target-w");
    write_file(&target.join("out.bin"), 10);
    let flag = Arc::new(AtomicBool::new(false));
    let mut cfg = cfg_with(&tmp.path().join("storage"), &build, &wt);
    let f = flag.clone();
    cfg.live_build_check = Some(LiveBuildCheck::new(move || f.load(Ordering::SeqCst)));
    let plan = plan_cleanup_with(&cfg, &|_| false);
    assert_eq!(plan.candidates.len(), 1, "listed while idle");
    // Run-temp checks happen after target planning, before Execute revalidates the target.
    let runs = tmp.path().join("storage/Temp/runs/run-live");
    std::fs::create_dir_all(&runs).unwrap();
    std::fs::write(runs.join("owner.json"), r#"{"pid":123,"created_ms":1}"#).unwrap();
    let done = run_cleanup_with(&cfg, CleanupMode::Execute, &|_| {
        flag.store(true, Ordering::SeqCst);
        true
    }).unwrap();
    assert_eq!(done.planned.candidates.len(), 1);
    assert!(done.removed.is_empty(), "live build detected at Execute re-check");
    assert!(target.exists());
}

#[test]
fn target_qa_is_protected_even_for_a_merged_clean_worktree() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let build = tmp.path().join("Jarvis-build");
    let wt = tmp.path().join("Jarvis-wt");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&build).unwrap();
    std::fs::create_dir_all(&wt).unwrap();
    git(&repo, &["init", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), b"a").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "base"]);
    git(&repo, &["branch", "qa-branch"]);
    git(&repo, &["worktree", "add", wt.join("qa").to_str().unwrap(), "qa-branch"]);
    let target = build.join("target-qa");
    write_file(&target.join("out.bin"), 10);
    let cfg = cfg_with(&tmp.path().join("storage"), &build, &wt);
    let plan = plan_cleanup_with(&cfg, &|_| false);
    assert!(plan.candidates.is_empty(), "target-qa must never be listed");
    assert!(plan.skipped.iter().any(|s| s.path == target && s.reason.contains("skyddat")));
    #[cfg(windows)]
    {
        let mixed = build.join("target-QA");
        std::fs::rename(&target, build.join("staging")).unwrap();
        std::fs::rename(build.join("staging"), &mixed).unwrap();
        assert!(plan_cleanup_with(&cfg, &|_| false).candidates.is_empty(), "target-QA aliases target-qa");
    }
    let done = run_cleanup_with(&cfg, CleanupMode::Execute, &|_| false).unwrap();
    assert!(done.removed.is_empty());
    assert!(target.exists());
}

#[test]
fn qa_nested_directory_is_not_a_worktree_root() {
    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path().join("wt");
    let build = tmp.path().join("build");
    write_file(&wt.join("nested/fixture"), 1);
    git(&wt, &["init", "-b", "main"]);
    git(&wt, &["add", "."]);
    git(&wt, &["commit", "-m", "base"]);
    git(&wt, &["switch", "-c", "merged"]);
    write_file(&build.join("target-nested/out"), 1);
    let cfg = cfg_with(&tmp.path().join("storage"), &build, &wt);
    assert!(plan_cleanup_with(&cfg, &|_| false).candidates.is_empty());
}
