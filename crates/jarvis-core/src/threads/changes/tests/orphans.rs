//! A change was cut off, and then its thread, its checkout or all of Anton's data went away.
use super::safety::{at_every_cut, change, cut, named, new_thread, old, pc, told_aside};
use super::*;

/// Runs `job` and cuts it off, like a crash, at the first step where `now` says so.
pub(super) fn cut_when(now: impl Fn() -> bool + 'static, job: impl FnOnce() -> Result<()>) {
    swap::STEP.set(Some(Box::new(move || if now() { std::panic::resume_unwind(Box::new("cut")); })));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
    swap::STEP.set(None);
    assert!(result.is_err(), "it was not cut off: {result:?}");
}

/// A merge that stopped right after the branch moved, so it is done but not tidied.
pub(super) fn cut_when_merged(e: &Env) {
    let branch = e.repo.join(".git/refs/heads/main");
    let first = fs::read(&branch).unwrap();
    cut_when(move || fs::read(&branch).unwrap() != first, || e.merge().map(drop));
}

/// A merge that stopped with files moved out of the project and one moved in.
fn half_merged(e: &Env) {
    put(&e.dir, "app/räkna.txt", "trådens\n");
    put(&e.dir, "app/ny.txt", "ny\n");
    fs::remove_file(e.dir.join("gammal fil.txt")).unwrap();
    let came = e.repo.join("app/ny.txt");
    cut_when(move || exists(&came), || e.merge().map(drop));
    assert!(!e.repo.join("app/räkna.txt").exists() && locked(&e.repo), "it was not in the middle");
}

fn locked(repo: &Path) -> bool {
    repo.join(".git/index.lock").exists()
}

/// What Anton has put in the project's Git folder.
fn rooms(repo: &Path) -> BTreeMap<String, Vec<u8>> {
    files(&repo.join(".git")).into_iter().filter(|(name, _)| name.starts_with("anton-") || name.starts_with("jarvis-changes/")).collect()
}

/// An Anton with a main chat and nothing else.
fn another(data: &Path) -> Store {
    let mut store = Store::open(&data.join("ny.db")).unwrap();
    assistant::ensure(&mut store, data).unwrap();
    store
}

fn told(store: &Store) -> bool {
    store.messages(ID, 50).unwrap().iter().any(|m| m.text.contains("Mitt projekt åäö"))
}

/// The database was replaced by an older or an empty one, so nobody knows the thread any more.
#[test]
fn a_change_of_a_thread_that_is_gone_is_repaired_at_start() {
    let e = pc();
    let before = state(&e.repo);
    half_merged(&e);
    let store = another(&e.data);
    recover(&store, &e.data, || false);
    assert!(!locked(&e.repo), "Git is locked for good");
    assert!(state(&e.repo) == before, "the project is half merged");
    git(&e.repo, &["add", "."]);
    assert!(rooms(&e.repo).is_empty() && !is_unfinished(&e.data.join("worktrees").join(&e.id)));
    assert!(told(&store), "the owner is not told");
}

/// The same trouble at every start is told once.
#[test]
fn a_project_that_is_away_is_repaired_when_it_is_back() {
    let e = pc();
    let before = state(&e.repo);
    half_merged(&e);
    let store = another(&e.data);
    let away = e.repo.with_file_name("Frånkopplad");
    fs::rename(&e.repo, &away).unwrap();
    for _ in 0..2 { recover(&store, &e.data, || false); }
    let said = || -> Vec<String> { store.messages(ID, 50).unwrap().into_iter().map(|m| m.text).filter(|t| t.contains("Mitt projekt åäö")).collect() };
    assert_eq!(said().len(), 1, "{:?}", said());
    assert!(said()[0].contains("går inte att nå") && said()[0].contains("nästa start"), "{:?}", said());
    fs::rename(&away, &e.repo).unwrap();
    // Anton is about to be replaced, so nothing may begin.
    recover(&store, &e.data, || true);
    assert!(locked(&e.repo) && said().len() == 1);
    recover(&store, &e.data, || false);
    assert!(state(&e.repo) == before && !locked(&e.repo), "the project is half merged");
    assert_eq!(said().len(), 2, "{:?}", said());
}

#[test]
fn a_finished_merge_is_tidied_without_the_checkout() {
    for branch_too in [false, true] {
        let e = pc();
        e.work();
        let branch = e.repo.join(".git/refs/heads/main");
        let first = fs::read(&branch).unwrap();
        cut_when(move || fs::read(&branch).unwrap() != first, || e.merge().map(drop));
        let own = git(&e.dir, &["symbolic-ref", "HEAD"]);
        fs::rename(&e.dir, e.data.join("undan")).unwrap();
        if branch_too { git(&e.repo, &["update-ref", "-d", &own]); }
        for _ in 0..2 { recover(&e.store, &e.data, || false); }
        assert_eq!(note(&e.store, &e.id), None, "the thread waits for good");
        assert!(!is_unfinished(&e.data.join("worktrees").join(&e.id)));
        assert_eq!(rooms(&e.repo).into_keys().collect::<Vec<_>>(), Vec::<String>::new(), "copies are left");
        assert!(!locked(&e.repo));
        assert_eq!(git(&e.repo, &["status", "--porcelain"]), "");
        assert_eq!(text(&e.repo.join("app/ny fil ö.txt")), "ny\n");
        // The next turn makes a new checkout from the branch, and the work must be there.
        if !branch_too { assert_eq!(git(&e.repo, &["rev-parse", &own]), git(&e.repo, &["rev-parse", "main"])); }
    }
}

/// Anton was installed anew, or its disk broke. Only the project still knows of the change.
#[test]
fn a_project_is_repaired_without_antons_data() {
    for moved in [false, true] {
        let e = pc();
        let before = state(&e.repo);
        half_merged(&e);
        let mut lost = Lost::from(e);
        if moved {
            let to = lost.repo.with_file_name("Mitt projekt åäö 2");
            fs::rename(&lost.repo, &to).unwrap();
            lost.repo = to;
        }
        lost.search();
        let repo = &lost.repo;
        assert!(!locked(repo), "Git is locked for good");
        assert!(state(repo) == before, "the project is half merged");
        git(repo, &["add", "."]);
        assert!(rooms(repo).is_empty(), "{:?}", rooms(repo).keys());
        assert!(told(&lost.store), "the owner is not told");
    }
}

/// A project whose Anton is gone, and a new Anton that knows the project.
struct Lost {
    repo: PathBuf,
    data: PathBuf,
    store: Store,
    _tmp: tempfile::TempDir,
}

impl From<Env> for Lost {
    fn from(e: Env) -> Lost {
        // Windows does not move a folder with an open database in it.
        let Env { data, repo, store, _tmp, .. } = e;
        drop(store);
        fs::rename(&data, data.with_file_name("Borta")).unwrap();
        let data = data.with_file_name("Ny data");
        Lost { store: another(&data), repo, data, _tmp }
    }
}

impl Lost {
    fn search(&self) {
        self.store.touch_project(self.repo.to_str().unwrap()).unwrap();
        recover_projects(&self.store, &self.data, || false);
    }
}

/// The new index was in Anton's data. Without it the next commit would take the merge back.
#[test]
fn a_finished_merge_is_tidied_without_antons_data() {
    let e = pc();
    e.work();
    let own = git(&e.dir, &["symbolic-ref", "HEAD"]);
    let branch = e.repo.join(".git/refs/heads/main");
    let first = fs::read(&branch).unwrap();
    cut_when(move || fs::read(&branch).unwrap() != first, || e.merge().map(drop));
    let lost = Lost::from(e);
    lost.search();
    let repo = &lost.repo;
    assert!(!locked(repo) && rooms(repo).is_empty(), "{:?}", rooms(repo).keys());
    assert_eq!(git(repo, &["status", "--porcelain"]), "");
    assert_eq!(text(&repo.join("app/ny fil ö.txt")), "ny\n");
    assert_eq!(git(repo, &["rev-parse", &own]), git(repo, &["rev-parse", "main"]));
}

#[test]
fn a_project_without_antons_journal_is_repaired_at_every_step() {
    at_every_cut(|e, n| {
        for entry in fs::read_dir(e.data.join("worktrees").join(&e.id)).unwrap().flatten() {
            if entry.file_name().to_string_lossy().starts_with(".change-") { fs::remove_dir_all(entry.path()).unwrap(); }
        }
        recover_projects(&e.store, &e.data, || false);
        assert!(!locked(&e.repo), "step {n}: Git is locked for good");
        assert_eq!(git(&e.repo, &["status", "--porcelain"]), "", "step {n}");
        assert!(rooms(&e.repo).is_empty(), "step {n}: {:?}", rooms(&e.repo).keys());
    });
}

/// The list lies in the project, which can come from anywhere.
#[test]
fn a_list_that_reaches_out_of_the_project_is_left_alone() {
    let e = pc();
    let before = state(&e.repo);
    half_merged(&e);
    let lost = Lost::from(e);
    let list = fs::read_dir(lost.repo.join(".git/jarvis-changes")).unwrap().next().unwrap().unwrap().path().join("of.json");
    let good: Value = serde_json::from_slice(&fs::read(&list).unwrap()).unwrap();
    assert!(good[1]["moves"][1]["keep"]["file"].is_string());
    let outside = lost.data.with_file_name("viktig.txt");
    fs::write(&outside, "viktig\n").unwrap();
    let out = outside.to_str().unwrap();
    let half = (state(&lost.repo), rooms(&lost.repo).len());
    let ways: [fn(&mut Value, &str); 6] = [
        |j, out| j["moves"][1]["keep"]["file"] = json!(out),
        |j, _| j["moves"][1]["path"] = json!("../annat.txt"),
        |j, _| j["moves"][1]["path"] = json!(".git/config"),
        |j, out| j["undone"] = json!(["refs/heads/main", "0", out]),
        |j, _| j["old"] = json!("--output=annat.txt"),
        |j, _| j["branch"] = json!("HEAD"),
    ];
    for (n, way) in ways.into_iter().enumerate() {
        let mut bad = good.clone();
        way(&mut bad[1], out);
        fs::write(&list, bad.to_string()).unwrap();
        lost.search();
        assert!((state(&lost.repo), rooms(&lost.repo).len()) == half, "way {n} changed the project");
        assert_eq!(fs::read_to_string(&outside).unwrap(), "viktig\n");
    }
    fs::write(&list, good.to_string()).unwrap();
    lost.search();
    assert!(state(&lost.repo) == before && !locked(&lost.repo), "the right one is not repaired either");
}

/// The lock in the project and its list both name the folder where Anton's data was then.
#[test]
fn a_change_is_repaired_after_antons_data_has_moved() {
    let e = pc();
    let before = state(&e.repo);
    half_merged(&e);
    let Env { data, repo, id, store, _tmp, .. } = e;
    drop(store);
    let to = data.with_file_name("Flyttad data");
    fs::rename(&data, &to).unwrap();
    let store = Store::open(&to.join("jarvis.db")).unwrap();
    assert!(mend(&store, &to, &id), "{:?}", note(&store, &id));
    assert!(state(&repo) == before && !locked(&repo), "the project is half merged");
    assert!(rooms(&repo).is_empty(), "{:?}", rooms(&repo).keys());
}

/// Two Antons know the project. Then the first one's disk is away for a while.
#[test]
fn another_antons_change_is_left_alone() {
    let e = pc();
    let before = state(&e.repo);
    half_merged(&e);
    let other_data = e.data.with_file_name("Den andra");
    let other = another(&other_data);
    other.touch_project(e.repo.to_str().unwrap()).unwrap();
    let all = |repo: &Path| (state(repo), rooms(repo), fs::read(repo.join(".git/index.lock")).unwrap());
    let half = all(&e.repo);
    recover_projects(&other, &other_data, || false);
    assert!(all(&e.repo) == half, "it changed what another Anton is doing");

    let Env { data, repo, id, store, _tmp, .. } = e;
    drop(store);
    let away = data.with_file_name("Frånkopplad");
    fs::rename(&data, &away).unwrap();
    recover_projects(&other, &other_data, || false);
    assert!(state(&repo) == before && !locked(&repo), "the project is half merged");
    put(&repo, "app/räkna.txt", "ägarens nya\n");
    fs::rename(&away, &data).unwrap();
    let store = Store::open(&data.join("jarvis.db")).unwrap();
    recover(&store, &data, || false);
    assert_eq!(text(&repo.join("app/räkna.txt")), "ägarens nya\n", "an old version went over the owner's");
    assert_eq!(text(&repo.join("gammal fil.txt")), "bort\n");
    assert!(!repo.join("app/ny.txt").exists());
    assert!(!locked(&repo) && !is_unfinished(&data.join("worktrees").join(&id)));
}

/// Without its disk nobody can repair the project or take Anton's lock away there. The owner goes on, and
/// nothing is lost when the disk comes back.
#[test]
fn a_change_left_while_its_folder_is_away_is_repaired_when_it_is_back() {
    for (what, next) in [("half", "start"), ("done", "start"), ("discard", "start"), ("half", "merge"), ("half", "removal")] {
        let e = pc();
        let start = files(&e.repo);
        let mut own = None;
        match what {
            "half" => half_merged(&e),
            "done" => { e.work(); cut_when_merged(&e); }
            _ => {
                e.work();
                own = Some(files(&e.dir));
                assert!(cut(7, || e.discard()).is_none());
            }
        }
        let away = e.repo.with_file_name("Frånkopplad");
        fs::rename(&e.repo, &away).unwrap();
        assert!(!mend(&e.store, &e.data, &e.id) && waits(&e.store, &e.id));
        leave_as_it_is(&e.store, &e.data, &e.id).unwrap();
        let said = note(&e.store, &e.id).unwrap();
        assert!(said.contains("Mitt projekt åäö") && said.contains("gick inte att nå") && !said.contains("blandning"), "{said}");
        assert!(cut_off_in(&e.store, &e.data, &e.repo).is_empty() && !waits(&e.store, &e.id), "{what}: it still waits");
        let told = || half_in(&e.store, "lead", if what == "discard" { &e.dir } else { &e.repo }).0;
        assert!(told().contains("Anton repairs it by himself"), "{what}: {}", told());
        recover(&e.store, &e.data, || false);
        assert_eq!(note(&e.store, &e.id), Some(said), "{what}: a start without the folder");

        fs::rename(&away, &e.repo).unwrap();
        assert!(swap::adopt(&e.repo, &e.data.join("worktrees")).is_empty(), "the change belongs to somebody already");
        match next {
            "start" => recover(&e.store, &e.data, || false),
            "merge" => { e.merge().unwrap(); }
            _ => drop(hold(&e.store, &e.data, &e.id).unwrap()),
        }
        assert_eq!(note(&e.store, &e.id), None, "{what}, {next}: the owner still reads that it is not repaired");
        assert_eq!(told(), "", "{what}, {next}");
        assert!(!locked(&e.repo) && rooms(&e.repo).is_empty(), "{what}, {next}: {:?}", rooms(&e.repo).keys());
        assert_eq!(files(&e.repo) == start, what != "done" && next != "merge", "{what}, {next}");
        assert_eq!(git(&e.repo, &["status", "--porcelain"]), "", "{what}, {next}");
        if let Some(own) = own { assert!(files(&e.dir) == own, "the discard is still half made"); }
        git(&e.dir, &["add", "-A"]);
    }
}

/// Git's lock there is Anton's own, and the owner was told to remove it by hand.
#[test]
fn a_merge_first_repairs_what_another_thread_left_in_the_project() {
    for later in [false, true] {
        let mut e = pc();
        half_merged(&e);
        if later {
            let away = e.repo.with_file_name("Frånkopplad");
            fs::rename(&e.repo, &away).unwrap();
            leave_as_it_is(&e.store, &e.data, &e.id).unwrap();
            fs::rename(&away, &e.repo).unwrap();
        }
        new_thread(&mut e);
        put(&e.dir, "egen.txt", "trådens\n");
        e.merge().unwrap();
        assert_eq!(git(&e.repo, &["diff", "--name-only", "HEAD~1", "HEAD"]), "egen.txt");
        assert_eq!(git(&e.repo, &["status", "--porcelain"]), "");
        assert!(!locked(&e.repo) && rooms(&e.repo).is_empty(), "{:?}", rooms(&e.repo).keys());
    }
}

/// The power went while Git moved a branch. Its locks stay then, and nobody could commit there.
#[test]
fn what_git_had_locked_when_it_was_cut_off_is_free_again() {
    for (merged, leaves) in [(false, false), (false, true), (true, false), (true, true)] {
        let e = pc();
        e.work();
        if merged { cut_when_merged(&e); } else { assert!(cut(7, || e.merge()).is_none()); }
        let journal: Value = serde_json::from_slice(&fs::read(change(&e).join("journal.json")).unwrap()).unwrap();
        let follow = &journal["follow"];
        let meta = e.repo.join(".git");
        let own = PathBuf::from(git(&e.dir, &["rev-parse", "--path-format=absolute", "--git-dir"]));
        for lock in [meta.join("HEAD.lock"), meta.join("packed-refs.lock"), own.join("HEAD.lock")] { fs::write(lock, "").unwrap(); }
        fs::write(own.join("index.lock"), "DIRC").unwrap();
        for (branch, to) in [("refs/heads/main", &journal["new"]), (follow[1].as_str().unwrap(), &follow[3])] {
            fs::write(meta.join(format!("{branch}.lock")), format!("{}\n", to.as_str().unwrap())).unwrap();
        }
        if leaves { leave_as_it_is(&e.store, &e.data, &e.id).unwrap(); } else { recover(&e.store, &e.data, || false); }
        let left: Vec<String> = files(&meta).into_keys().filter(|name| name.ends_with(".lock")).collect();
        // A merge removes no reference, so this one is somebody else's.
        assert_eq!(left, ["packed-refs.lock"], "merged {merged}, left {leaves}");
        assert!(!is_unfinished(&e.data.join("worktrees").join(&e.id)));
        put(&e.repo, "egen.txt", "ägarens\n");
        git(&e.repo, &["add", "egen.txt"]);
        git(&e.repo, &["commit", "-q", "-m", "bara en fil"]);
        git(&e.dir, &["add", "-A"]);
    }
}

/// Git is stopped when it takes too long, and that can be before or after it has moved the branch.
#[test]
fn a_git_that_hangs_when_it_moves_the_branch_leaves_no_half_merge() {
    for moved in [false, true] {
        let e = pc();
        e.work();
        let (before, looked) = (state(&e.repo), e.looked());
        let hook = e.repo.join(".git/hooks/reference-transaction");
        put(&e.repo, ".git/test-hooks", "");
        let when = if moved { "committed" } else { "prepared" };
        put(&e.repo, ".git/hooks/reference-transaction", format!("#!/bin/sh\n[ \"$1\" = {when} ] || exit 0\ngrep -q refs/heads/main || exit 0\n: > .git/did\n: > ../hangs\nexec sleep 20\n"));
        #[cfg(unix)]
        fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let said = merge(&e.store, &e.data, &e.id, &looked, false);
        assert!(e.repo.join(".git/did").exists(), "Git did not hang");
        fs::remove_file(hook).unwrap();
        let locks: Vec<String> = files(&e.repo.join(".git")).into_keys().filter(|name| name.ends_with(".lock")).collect();
        assert!(locks.is_empty() && rooms(&e.repo).is_empty(), "moved {moved}: {locks:?}");
        if !moved {
            assert!(said.unwrap_err().is::<TooSlow>());
            assert!(state(&e.repo) == before);
            e.merge().unwrap();
        }
        assert_eq!(git(&e.repo, &["show", "main:app/räkna.txt"]), "ett\nTVÅ\ntre\nfyra\nfem\nsex");
        assert_eq!(git(&e.repo, &["status", "--porcelain"]), "");
        assert_eq!(git(&e.dir, &["status", "--porcelain"]), "");
    }
}

/// The files in a folder that was just made are as new as its index, and then Git reads them again.
#[test]
fn a_filter_that_never_ends_does_not_leave_the_thread_locked() {
    for used in [false, true] {
        let e = pc();
        e.work();
        cut_when_merged(&e);
        if used {
            // The owner freed the project and staged a file, so its index is put together again.
            fs::remove_file(e.repo.join(".git/index.lock")).unwrap();
            put(&e.repo, "ägarens.txt", "ägarens\n");
            git(&e.repo, &["add", "ägarens.txt"]);
        }
        let (ran, index) = (e.data.join("filter.txt"), |dir: &Path| PathBuf::from(git(dir, &["rev-parse", "--path-format=absolute", "--git-path", "index"])));
        put(&e.repo, ".git/info/attributes", "* filter=evig\n");
        git(&e.repo, &["config", "filter.evig.clean", &format!("echo x >>'{}'; : > ../hangs; sleep 20", ran.display().to_string().replace('\\', "/"))]);
        for dir in [&e.repo, &e.dir] {
            let old = std::time::SystemTime::now() - Duration::from_secs(3600);
            File::options().write(true).open(index(dir)).unwrap().set_modified(old).unwrap();
        }
        recover(&e.store, &e.data, || false);
        assert!(ran.exists(), "the filter never ran, so this shows nothing");
        assert!(!is_unfinished(&e.data.join("worktrees").join(&e.id)), "used {used}");
        let locks: Vec<String> = files(&e.repo.join(".git")).into_keys().filter(|name| name.ends_with(".lock")).collect();
        assert!(locks.is_empty(), "used {used}: {locks:?}");
        git(&e.repo, &["config", "--unset", "filter.evig.clean"]);
        for (dir, staged) in [(&e.repo, if used { "ägarens.txt" } else { "" }), (&e.dir, "")] {
            assert_eq!(git(dir, &["-c", "core.quotePath=false", "diff", "--cached", "--name-only"]), staged);
            assert_eq!(git(dir, &["diff", "--name-only"]), "");
        }
    }
}

#[test]
fn a_branch_that_another_git_has_locked_is_left_to_it() {
    let e = pc();
    let start = files(&e.repo);
    half_merged(&e);
    let (branch, head) = (e.repo.join(".git/refs/heads/main.lock"), e.repo.join(".git/HEAD.lock"));
    fs::write(&branch, "1".repeat(40) + "\n").unwrap();
    fs::write(&head, "").unwrap();
    recover(&e.store, &e.data, || false);
    assert!(branch.exists() && head.exists(), "it took somebody else's lock");
    assert!(files(&e.repo) == start && !locked(&e.repo));
}

/// The journal of a merge is on the project's list too. Without that, names tell what is Anton's.
#[test]
fn a_change_whose_journal_cannot_be_read_is_repaired_or_left() {
    for (discards, list, leaves) in [(false, true, false), (false, true, true), (false, false, true), (true, false, true)] {
        let e = pc();
        let before = state(&e.repo);
        let dir = if discards { &e.dir } else { &e.repo };
        if discards { e.work(); assert!(cut(7, || e.discard()).is_none()); } else { half_merged(&e); }
        let lock = PathBuf::from(git(dir, &["rev-parse", "--path-format=absolute", "--git-path", "index"])).with_extension("lock");
        assert!(lock.exists());
        fs::write(change(&e).join("journal.json"), "{").unwrap();
        if !list { fs::remove_dir_all(e.repo.join(".git/jarvis-changes")).ok(); }
        assert!(!mend(&e.store, &e.data, &e.id) && waits(&e.store, &e.id));
        if !leaves {
            e.store.touch_project(e.repo.to_str().unwrap()).unwrap();
            recover_projects(&e.store, &e.data, || false);
            assert!(state(&e.repo) == before && !lock.exists() && note(&e.store, &e.id).is_none());
            continue;
        }
        leave_as_it_is(&e.store, &e.data, &e.id).unwrap();
        assert!(!lock.exists(), "Git is locked for good");
        let said = note(&e.store, &e.id).unwrap();
        let aside = if discards { fs::canonicalize(change(&e).join("old")).unwrap() } else { old(&e) };
        assert!(said.contains("blandning") && named(&said) == aside && !files(&aside).is_empty(), "{said}");
        assert!(!waits(&e.store, &e.id) && !is_unfinished(&e.data.join("worktrees").join(&e.id)));
        let told = half_in(&e.store, "lead", dir).0;
        assert!(told.contains("It is not known which files") != list && told_aside(&told) == aside, "{told}");
    }
}

/// Nobody reads the note of a thread that is archived or gone, and its button is not there either. Teams in the
/// project would wait for good.
#[test]
fn the_main_chat_shows_what_waits_in_threads_that_are_not_shown() {
    for gone in [false, true] {
        let e = pc();
        half_merged(&e);
        let away = e.repo.with_file_name("Frånkopplad");
        fs::rename(&e.repo, &away).unwrap();
        recover(&e.store, &e.data, || false);
        assert!(waits(&e.store, &e.id) && !waits(&e.store, ID) && note(&e.store, ID).is_none(), "the thread shows it itself");
        let other = another(&e.data);
        let store = if gone { &other } else { &e.store };
        if gone { recover(store, &e.data, || false); } else { crate::threads::set_archived(store, &e.id, true).unwrap(); }
        let said = note(store, ID).expect("the owner is not told");
        let who = if gone { "En tråd som inte längre finns i Anton:" } else { "Den arkiverade tråden \"Räkna rätt\":" };
        assert_eq!(said.lines().next(), Some(who));
        assert!(said.contains("går inte att nå just nu") && waits(store, ID), "{said}");
        fs::rename(&away, &e.repo).unwrap();

        leave_as_it_is(store, &e.data, ID).unwrap();
        assert!(!locked(&e.repo) && cut_off_in(store, &e.data, &e.repo).is_empty() && !waits(store, ID));
        let said = note(store, ID).unwrap();
        assert!(said.starts_with(who) && named(&said) == old(&e), "{said}");
        forget_note(store, ID).unwrap();
        assert_eq!(note(store, ID), None);
    }
}
