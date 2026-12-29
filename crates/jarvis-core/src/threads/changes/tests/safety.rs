//! Ways an independent review made the first version lose files. Every one runs with the settings
//! of an ordinary Windows PC, `core.autocrlf=true` included.
use super::*;

pub(super) fn pc() -> Env {
    let e = Env::new();
    git(&e.repo, &["config", "core.autocrlf", "true"]);
    e
}

/// A folder outside the thread, with files that must never change.
fn precious(e: &Env) -> PathBuf {
    let dir = e.data.join("Viktiga filer åäö");
    put(&dir, "a.txt", "viktig\n");
    put(&dir, "under/b.txt", "också viktig\n");
    dir
}

/// A junction on Windows, which needs no special rights and which Git takes for a folder.
pub(super) fn link(target: &Path, at: &Path) {
    fs::create_dir_all(at.parent().unwrap()).unwrap();
    #[cfg(windows)]
    {
        let out = Command::new("cmd").args(["/c", "mklink", "/J"]).arg(at).arg(target).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, at).unwrap();
}

#[test]
fn discard_never_reaches_through_a_link() {
    // The link itself, one deeper down, and one whose content the agent committed.
    for (at, committed) in [("länk", false), ("app/djup/länk", false), ("länk", true)] {
        let e = pc();
        let outside = precious(&e);
        e.work();
        link(&outside, &e.dir.join(at));
        if committed {
            git(&e.dir, &["add", "-f", "länk/a.txt", "länk/under/b.txt"]);
            git(&e.dir, &["commit", "-q", "-m", "genom länken"]);
        }
        let before = files(&outside);
        assert_eq!(e.load().left_out, if committed { vec![] } else { vec![at.to_owned()] }, "the owner is not told about the link");
        let result = e.discard();
        assert_eq!(files(&outside), before, "{at}: discarding changed files behind a link");
        if committed {
            assert!(result.unwrap_err().to_string().contains("en länk"), "files behind a link were discarded");
            continue;
        }
        let saved = result.unwrap();
        // A folder that is new moves aside as a whole, with the link in it.
        assert_eq!(is_link(&e.dir.join(at)), at == "länk", "{at}");
        assert!(e.load().files.is_empty(), "{at}");
        e.undo(&saved).unwrap();
        assert!(is_link(&e.dir.join(at)) && e.load().files.len() == 5, "{at}: undo did not bring everything back");
        assert_eq!(files(&outside), before, "{at}: undo changed files behind a link");
    }
}

#[test]
fn merge_never_writes_through_a_link_in_the_project() {
    for at in ["delad", "app/delad"] {
        let e = pc();
        let outside = precious(&e);
        link(&outside, &e.repo.join(at));
        put(&e.repo.join(".git"), "info/exclude", "delad\n");
        put(&e.dir, &format!("{at}/a.txt"), "trådens\n");
        put(&e.dir, &format!("{at}/under/ny.txt"), "trådens\n");
        git(&e.dir, &["add", "-f", "."]);
        git(&e.dir, &["commit", "-q", "-m", "delad"]);
        let before = files(&outside);
        assert!(e.merge().is_err(), "{at}: it merged through a link");
        assert_eq!(files(&outside), before, "{at}: a merge wrote through a link");
    }
}

/// The owner moved a folder of the project to another disk and left a link in its place.
#[test]
fn merge_never_changes_tracked_files_behind_a_link() {
    let e = pc();
    put(&e.repo, "delad/a.txt", "gemensam\n");
    put(&e.repo, "delad/bort.txt", "gemensam\n");
    e.commit(&e.repo, "delad");
    git(&e.dir, &["merge", "-q", "main"]);
    let outside = e.data.join("Flyttad mapp");
    fs::rename(e.repo.join("delad"), &outside).unwrap();
    link(&outside, &e.repo.join("delad"));
    put(&e.dir, "delad/a.txt", "trådens\n");
    put(&e.dir, "delad/ny.txt", "trådens\n");
    fs::remove_file(e.dir.join("delad/bort.txt")).unwrap();
    let before = files(&outside);
    e.refused("en länk");
    assert_eq!(files(&outside), before, "a merge changed files behind a link");
}

/// The owner saves a file while Git is changing the folder, and then a file turns out to be in use.
#[cfg(windows)]
#[test]
fn a_file_saved_meanwhile_is_never_put_back_or_removed() {
    use std::os::windows::fs::OpenOptionsExt;
    let e = pc();
    let owner = e.repo.join("app/räkna.txt").to_string_lossy().replace('\\', "/");
    put(&e.dir, ".gitattributes", "*.spara filter=spara\n");
    put(&e.dir, "a.spara", "x\n");
    put(&e.dir, "app/räkna.txt", "trådens\n");
    put(&e.dir, "bild.bin", [0u8, 7, 7]);
    e.commit(&e.dir, "arbete");
    git(&e.repo, &["config", "filter.spara.clean", "cat"]);
    git(&e.repo, &["config", "filter.spara.smudge", &format!("cat; printf 'sparat av ägaren' >'{owner}'")]);
    let held = fs::OpenOptions::new().read(true).share_mode(1).open(e.repo.join("bild.bin")).unwrap();
    assert!(e.merge().is_err());
    drop(held);
    assert_eq!(fs::read_to_string(&owner).unwrap(), "sparat av ägaren");
}

#[test]
fn ignored_files_in_a_replaced_folder_survive() {
    // The project has an ignored file in a folder that the thread turned into a file.
    let e = pc();
    put(&e.repo.join(".git"), "info/exclude", "*.log\n");
    put(&e.repo, "app/dagbok.log", "bara här\n");
    fs::rename(e.dir.join("app"), e.data.join("undan")).unwrap();
    put(&e.dir, "app", "nu en fil\n");
    e.refused("app/dagbok.log");
    assert_eq!(fs::read_to_string(e.repo.join("app/dagbok.log")).unwrap(), "bara här\n");

    // The thread turned a file into a folder, with an ignored file in it.
    let e = pc();
    put(&e.repo.join(".git"), "info/exclude", "*.log\n");
    fs::remove_file(e.dir.join("egen.txt")).unwrap();
    put(&e.dir, "egen.txt/ny.txt", "ny\n");
    put(&e.dir, "egen.txt/dagbok.log", "bara här\n");
    let before = state(&e.dir);
    let why = e.discard().unwrap_err().to_string();
    assert!(why.contains("egen.txt/dagbok.log är i vägen"), "{why}");
    assert_eq!(state(&e.dir), before);
}

#[test]
fn a_file_can_become_a_folder_with_the_same_name() {
    let e = pc();
    fs::remove_file(e.dir.join("egen.txt")).unwrap();
    put(&e.dir, "egen.txt/ny.txt", "ny\n");
    let before = files(&e.dir);
    assert_eq!(e.load().files.len(), 2);
    let saved = e.discard().unwrap();
    assert!(e.dir.join("egen.txt").is_file());
    e.undo(&saved).unwrap();
    assert_eq!(files(&e.dir), before);
    e.merge().unwrap();
    assert_eq!(text(&e.repo.join("egen.txt/ny.txt")), "ny\n");
}

/// A new folder with files of its own and others that Git ignores, as for every new Node package.
fn new_package(e: &Env, dir: &str) {
    put(&e.dir, &format!("{dir}/sida.html"), "ny\n");
    put(&e.dir, &format!("{dir}/src/a.js"), "ny\n");
    put(&e.dir, &format!("{dir}/node_modules/b.js"), "1\n");
}

/// A folder that undo has put back goes away as a whole when undo is cut off or has to stop.
#[test]
fn what_is_saved_in_a_folder_while_undo_goes_back_is_left_and_named() {
    for cut_off in [false, true] {
        let e = pc();
        put(&e.dir, ".gitignore", "node_modules/\n");
        put(&e.dir, "node_modules/a/b.js", "x\n");
        e.work();
        let work = files(&e.dir);
        let saved = e.discard().unwrap();
        let lock = e.repo.join(".git").join(git(&e.dir, &["symbolic-ref", "HEAD"]) + ".lock");
        let dir = e.dir.clone();
        let save = move || {
            let there = dir.join("node_modules/a/b.js").exists();
            if there { for new in ["node_modules/a/min.txt", "node_modules/min/ny.txt"] { put(&dir, new, "ägarens\n"); } }
            there
        };
        let why = if cut_off {
            super::orphans::cut_when(save, || e.undo(&saved));
            recover(&e.store, &e.data, || false);
            note(&e.store, &e.id).expect("the owner is not told")
        } else {
            // Git cannot move the branch.
            File::create(&lock).unwrap();
            let mut done = false;
            swap::STEP.set(Some(Box::new(move || if !done { done = save(); })));
            let why = e.undo(&saved).unwrap_err();
            swap::STEP.set(None);
            fs::remove_file(&lock).unwrap();
            format!("{why:#}")
        };
        for mine in ["node_modules/a/min.txt", "node_modules/min/ny.txt"] {
            assert!(why.contains(mine), "{why}");
            assert_eq!(text(&e.dir.join(mine)), "ägarens\n");
        }
        assert!(!e.dir.join("node_modules/a/b.js").exists());
        fs::remove_dir_all(e.dir.join("node_modules")).unwrap();
        e.undo(&saved).unwrap();
        assert_eq!(files(&e.dir), work);
    }
}

/// An older Anton began the undo. It made no list of what is in the folders.
#[test]
fn an_undo_without_a_list_is_still_reversed() {
    let e = pc();
    put(&e.dir, ".gitignore", "node_modules/\n");
    put(&e.dir, "node_modules/a/b.js", "x\n");
    let work = files(&e.dir);
    let saved = e.discard().unwrap();
    let before = state(&e.dir);
    let back = e.dir.join("node_modules");
    super::orphans::cut_when(move || back.exists(), || e.undo(&saved));
    let group = e.data.join("worktrees").join(&e.id);
    let lists: Vec<_> = fs::read_dir(&group).unwrap().map(|f| f.unwrap().path().join("inside.json")).filter(|f| f.exists()).collect();
    assert_eq!(lists.len(), 1);
    fs::remove_file(&lists[0]).unwrap();
    recover(&e.store, &e.data, || false);
    assert_eq!(note(&e.store, &e.id), None);
    assert!(state(&e.dir) == before && !is_unfinished(&group));
    e.undo(&saved).unwrap();
    assert_eq!(files(&e.dir), work);
}

/// The merge is done. Then somebody removes Anton's lock by hand, and another Git takes its place.
#[test]
fn a_finished_merge_that_is_not_tidied_does_not_say_that_nothing_has_changed() {
    let e = pc();
    e.work();
    let branch = e.repo.join(".git/refs/heads/main");
    let first = fs::read(&branch).unwrap();
    super::orphans::cut_when(move || fs::read(&branch).unwrap() != first, || e.merge().map(drop));
    let lock = e.repo.join(".git/index.lock");
    fs::write(&lock, "").unwrap();
    recover(&e.store, &e.data, || false);
    let why = note(&e.store, &e.id).expect("the owner is not told");
    assert!(why.contains("Ändringen är gjord") && why.contains("index.lock"), "{why}");
    assert!(!why.contains("Ingenting har ändrats") && !why.contains("läggas tillbaka"), "{why}");
    fs::remove_file(&lock).unwrap();
    recover(&e.store, &e.data, || false);
    assert_eq!(note(&e.store, &e.id), None);
    assert_eq!(git(&e.repo, &["status", "--porcelain"]), "");
}

/// Its own files are moved aside one by one, and the rest of the folder as a whole.
#[test]
fn a_new_folder_with_ignored_files_can_be_discarded_and_undone_again_and_again() {
    for by_the_project in [false, true] {
        let e = Env::new();
        if by_the_project { put(&e.repo.join(".git"), "info/exclude", "node_modules/\n"); } else { put(&e.dir, ".gitignore", "node_modules/\n"); }
        let mut start = files(&e.repo);
        for dir in ["webb", "app/webb", "Översikt", "ny/inre"] { new_package(&e, dir); }
        let before = state(&e.dir);
        // What the project ignores too is nothing new without the thread's work, so it stays where it is.
        if by_the_project { start.extend(before.3.clone().into_iter().filter(|(name, _)| name.contains("node_modules/"))); }
        for _ in 0..2 {
            let saved = e.discard().unwrap();
            assert_eq!(files(&e.dir), start, "the thread is not back at the start");
            e.undo(&saved).unwrap();
            assert!(state(&e.dir) == before, "not everything came back: {:?}", files(&e.dir).keys());
        }
        e.merge().unwrap();
        assert_eq!(text(&e.repo.join("Översikt/src/a.js")), "ny\n");
        assert!(!e.repo.join("webb/node_modules").exists());
    }
}

#[test]
fn an_undo_that_stops_halfway_leaves_nothing_behind() {
    let e = Env::new();
    put(&e.dir, ".gitignore", "node_modules/\n");
    new_package(&e, "webb");
    e.work();
    let work = files(&e.dir);
    let saved = e.discard().unwrap();
    let before = state(&e.dir);
    // Git cannot move the branch, and by then every file is in its place.
    let lock = e.repo.join(".git").join(git(&e.dir, &["symbolic-ref", "HEAD"]) + ".lock");
    File::create(&lock).unwrap();
    let why = e.undo(&saved).unwrap_err().to_string();
    assert!(!why.contains("ändrats sedan") && !why.contains("ändrades"), "nobody has changed anything: {why}");
    assert!(state(&e.dir) == before, "something is left: {:?}", files(&e.dir).keys());

    // The owner saves one of the files meanwhile. That one stays, and only that one is named.
    let (mine, mut saves) = (e.dir.join("webb/sida.html"), true);
    let at = mine.clone();
    swap::STEP.set(Some(Box::new(move || if saves && at.exists() { saves = false; fs::write(&at, "ägarens\n").unwrap(); })));
    let why = e.undo(&saved).unwrap_err().to_string();
    swap::STEP.set(None);
    assert!(why.starts_with("webb/sida.html ändrades medan det pågick"), "{why}");
    let mut now = files(&e.dir);
    assert_eq!(now.remove("webb/sida.html").as_deref(), Some("ägarens\n".as_bytes()));
    assert_eq!(now, before.3);

    fs::remove_dir_all(e.dir.join("webb")).unwrap();
    fs::remove_file(&lock).unwrap();
    e.undo(&saved).unwrap();
    assert_eq!(files(&e.dir), work);
}

/// A program that runs in node_modules keeps the folder from being moved.
#[cfg(windows)]
#[test]
fn an_ignored_folder_in_use_never_blocks_undo() {
    use std::os::windows::fs::OpenOptionsExt;
    let e = pc();
    put(&e.dir, ".gitignore", "node_modules/\n");
    put(&e.dir, "node_modules/server.js", "kör\n");
    e.work();
    let before = files(&e.dir);
    let held = fs::OpenOptions::new().read(true).share_mode(1).open(e.dir.join("node_modules/server.js")).unwrap();
    let why = format!("{:#}", e.discard().unwrap_err());
    assert!(why.contains("använder filer i mappen"), "{why}");
    drop(held);
    assert_eq!(files(&e.dir), before);
    assert_eq!(e.load().files.len(), 6);
    let saved = e.discard().unwrap();
    e.undo(&saved).unwrap();
    assert_eq!(files(&e.dir), before);
}

#[test]
fn new_files_that_look_like_secrets_are_not_merged() {
    for name in [".env", "app/.env.production", "nycklar/server.PEM", "a.key", "cert.pfx", "id_ed25519", "id_rsa.old", ".npmrc"] {
        let e = pc();
        put(&e.dir, name, "hemligt\n");
        e.refused(name);
        // The owner can say otherwise by having it committed.
        e.commit(&e.dir, "med flit");
        e.merge().unwrap();
    }
    let e = pc();
    for name in [".env.example", "src/id_map.py", "tangent.keys.md"] { put(&e.dir, name, "x\n"); }
    e.merge().unwrap();
}

/// The first version had already moved the thread's branch when the project turned out to be in use.
#[cfg(windows)]
#[test]
fn a_refusal_leaves_both_sides_untouched() {
    use std::os::windows::fs::OpenOptionsExt;
    let e = pc();
    e.work();
    git(&e.dir, &["add", "app/ny fil ö.txt"]);
    let held = fs::OpenOptions::new().read(true).share_mode(1).open(e.repo.join("bild.bin")).unwrap();
    e.refused("använder filer i mappen");
    drop(held);
    assert_eq!(e.merge().unwrap(), "main");
}

#[test]
fn undo_gives_back_the_exact_bytes_whatever_git_converts() {
    let e = pc();
    put(&e.dir, "bygg.sh", "#!/bin/sh\necho hej\n");
    put(&e.dir, "bland.txt", "a\r\nb\nc\r\n");
    put(&e.dir, "app/räkna.txt", "ett\nTVÅ\ntre\n");
    let before = files(&e.dir);
    let saved = e.discard().unwrap();
    e.undo(&saved).unwrap();
    assert_eq!(files(&e.dir), before);
}

#[test]
fn very_long_paths_are_not_skipped() {
    let e = pc();
    let long = format!("{}fil.txt", "en ganska lång mapp med många tecken/".repeat(9));
    // Rust reaches paths this long by itself. Git needs core.longpaths.
    put(&e.dir, &long, "djupt\n");
    let before = files(&e.dir);
    assert!(before.contains_key(&long));
    assert_eq!(e.load().files.iter().map(|f| f.path.clone()).collect::<Vec<_>>(), [long.clone()]);
    let saved = e.discard().unwrap();
    assert!(!e.dir.join(&long).exists());
    e.undo(&saved).unwrap();
    assert_eq!(files(&e.dir), before);
    e.merge().unwrap();
    assert_eq!(text(&e.repo.join(&long)), "djupt\n");
}

#[test]
fn looking_writes_no_shared_index() {
    let e = pc();
    git(&e.repo, &["config", "core.splitIndex", "true"]);
    e.work();
    git(&e.dir, &["update-index", "--split-index"]);
    let meta = PathBuf::from(git(&e.dir, &["rev-parse", "--path-format=absolute", "--git-dir"]));
    let list = || {
        let mut all: Vec<_> = fs::read_dir(&meta).unwrap().map(|f| f.unwrap().file_name()).collect();
        all.sort();
        all
    };
    let before = list();
    assert_eq!(e.load().files.len(), 5);
    assert_eq!(list(), before);
}

#[test]
fn a_moved_submodule_is_left_to_the_owner() {
    let e = pc();
    let lib = e.data.join("bibliotek");
    fs::create_dir(&lib).unwrap();
    git(&lib, &["init", "-q", "-b", "main"]);
    for (k, v) in [("user.name", "B"), ("user.email", "b@example.invalid")] { git(&lib, &["config", k, v]); }
    put(&lib, "lib.txt", "1\n");
    git(&lib, &["add", "."]);
    git(&lib, &["commit", "-q", "-m", "1"]);
    git(&e.dir, &["-c", "protocol.file.allow=always", "submodule", "add", "-q", lib.to_str().unwrap(), "lib"]);
    put(&e.dir, "lib/osparat.txt", "bara här\n");
    let before = files(&e.dir);
    e.refused("lib");
    assert!(e.discard().unwrap_err().to_string().contains("lib"));
    assert_eq!(files(&e.dir), before);
}

#[test]
fn looking_at_a_huge_file_copies_none_of_it() {
    let e = pc();
    put(&e.dir, "liten.txt", "x\n");
    File::create(e.dir.join("film.mp4")).unwrap().set_len(120 * 1024 * 1024).unwrap();
    let seen = e.load();
    assert_eq!(seen.files.len(), 2);
    let copied: usize = files(seen._scratch.path()).values().map(Vec::len).sum();
    assert!(copied < 4 * 1024 * 1024, "looking copied {copied} bytes");
}

/// Runs `job` and cuts it off at step `n`, like a power cut. `None` when it had fewer steps.
pub(super) fn cut<T>(n: usize, job: impl FnOnce() -> T) -> Option<T> {
    let mut left = n;
    swap::STEP.set(Some(Box::new(move || {
        left -= 1;
        if left == 0 { std::panic::resume_unwind(Box::new("cut")); }
    })));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
    swap::STEP.set(None);
    result.ok()
}

/// Interrupts at every third step from `first`, and the repair as well, and expects all or nothing in
/// both folders.
fn survives_a_cut(first: usize, prepare: impl Fn(&Env) -> String, job: impl Fn(&Env, &str) -> Result<()>) {
    let both = |e: &Env| (state(&e.repo), state(&e.dir));
    let fresh = || {
        let e = pc();
        put(&e.repo.join(".git"), "info/exclude", "*.log\n");
        put(&e.dir, "egen.log", "ignorerad\n");
        let saved = prepare(&e);
        let before = both(&e);
        (e, saved, before)
    };
    let (mut e, mut saved, mut before) = fresh();
    let (mut reversed, mut finished) = (0, 0);
    for n in (first..).step_by(3) {
        if let Some(result) = cut(n, || job(&e, &saved)) {
            result.unwrap();
            // Without a commit neither the branch nor the index changes, so only three steps are left when it is done.
            assert!(reversed > 1 && finished > 0, "only {reversed} and {finished} steps");
            return;
        }
        for k in 1.. {
            if cut(k + n % 3, || recover(&e.store, &e.data, || false)).is_some() { break; }
        }
        recover(&e.store, &e.data, || false);
        assert_eq!(note(&e.store, &e.id), None, "step {n}");
        let after = both(&e);
        for dir in [&e.repo, &e.dir] {
            let index = PathBuf::from(git(dir, &["rev-parse", "--path-format=absolute", "--git-path", "index"]));
            assert!(!index.with_extension("lock").exists(), "step {n}: Git is still locked");
        }
        assert!(!is_unfinished(&e.data.join("worktrees").join(&e.id)), "step {n}");
        assert_eq!(after.1.3.get("egen.log").map(Vec::as_slice), Some(&b"ignorerad\n"[..]), "step {n}");
        if after == before {
            // The next round does it again in the same folders, and gets one step further.
            reversed += 1;
            continue;
        }
        // Then it must be done completely, as a second one confirms.
        assert!(job(&e, &saved).is_err(), "step {n}: neither done nor undone: {after:?}");
        assert!(both(&e) == after, "step {n}");
        for dir in [&e.repo, &e.dir] { git(dir, &["fsck", "--no-dangling"]); }
        finished += 1;
        (e, saved, before) = fresh();
    }
}

/// Every step of a change takes minutes, so three tests share them.
macro_rules! at_every_step {
    ($name:ident, $prepare:expr, $job:expr) => {
        mod $name {
            use super::*;
            #[test]
            fn from_the_first() { survives_a_cut(1, $prepare, $job); }
            #[test]
            fn from_the_second() { survives_a_cut(2, $prepare, $job); }
            #[test]
            fn from_the_third() { survives_a_cut(3, $prepare, $job); }
        }
    };
}

at_every_step!(an_interrupted_merge_is_finished_or_reversed, |e| {
    e.work();
    put(&e.repo, "osparat.txt", "ägarens\n");
    put(&e.repo, "annat.txt", "ägarens\n");
    git(&e.repo, &["add", "annat.txt"]);
    String::new()
}, |e, _| e.merge().map(drop));

at_every_step!(an_interrupted_discard_is_finished_or_reversed, |e| {
    put(&e.dir, ".gitignore", "node_modules/\n");
    put(&e.dir, "node_modules/a/b.js", "x\n");
    new_package(e, "Översikt");
    e.work();
    String::new()
}, |e, _| e.discard().map(drop));

// Without a commit the branch does not move, so only the journal knows whether it was done.
at_every_step!(an_interrupted_discard_of_unsaved_work_is_finished_or_reversed, |e| {
    put(&e.dir, "app/räkna.txt", "trådens\n");
    put(&e.dir, "app/ny/a.txt", "ny\n");
    put(&e.dir, "app/ny/b.txt", "ny\n");
    String::new()
}, |e, _| e.discard().map(drop));

at_every_step!(an_interrupted_undo_is_finished_or_reversed, |e| {
    put(&e.dir, ".gitignore", "node_modules/\n");
    put(&e.dir, "node_modules/a/b.js", "x\n");
    new_package(e, "Översikt");
    e.work();
    e.discard().unwrap()
}, |e, saved| e.undo(saved));

/// The owner saves a file at any moment while something else makes the merge stop at the very end.
/// They can save exactly what the thread wrote, too.
fn save_during_a_merge(path: &str, same: bool) {
    use std::{cell::Cell, rc::Rc};
    let e = pc();
    put(&e.dir, "app/räkna.txt", "trådens\n");
    put(&e.dir, "app/ny fil ö.txt", "ny\n");
    fs::remove_file(e.dir.join("gammal fil.txt")).unwrap();
    // Git cannot move the branch, and by then every file is in its new place.
    File::create(e.repo.join(".git/refs/heads/main.lock")).unwrap();
    let mine = e.repo.join(path);
    let was = fs::read(&mine).ok();
    let saved = if same { text(&e.dir.join(path)).replace('\n', "\r\n") } else { "sparat av ägaren".to_owned() };
    let (looked, mut named, mut times) = (e.looked(), false, 0);
    for n in 1.. {
        match &was {
            Some(was) => fs::write(&mine, was).unwrap(),
            None => { fs::remove_file(&mine).ok(); }
        }
        // 1 when the step was reached, 2 when there was something to save, 3 when it could not be saved.
        let fired = Rc::new(Cell::new(0));
        let (mut left, at, bytes, told) = (n, mine.clone(), saved.clone(), fired.clone());
        swap::STEP.set(Some(Box::new(move || {
            left -= 1;
            if left != 0 { return; }
            told.set(1);
            // A program that finds its own text there already has nothing to save.
            if fs::read(&at).is_ok_and(|now| now == bytes.as_bytes()) { return; }
            fs::create_dir_all(at.parent().unwrap()).unwrap();
            told.set(match fs::write(&at, &bytes) {
                Ok(()) => 2,
                // Anton is moving that very file. The program says so and still has the text.
                Err(why) => { assert_eq!(why.raw_os_error(), Some(32), "{why}"); 3 }
            });
        })));
        let result = merge(&e.store, &e.data, &e.id, &looked, false);
        swap::STEP.set(None);
        let why = format!("{:#}", result.expect_err("it merged although Git was locked"));
        if fired.get() == 0 { break; }
        assert_eq!(text(&e.repo.join("gammal fil.txt")), "bort\n", "{path}, step {n}");
        assert_eq!(git(&e.repo, &["log", "--format=%s"]), "first", "{path}, step {n}");
        if fired.get() == 1 { continue; }
        if fired.get() == 3 {
            assert_eq!(fs::read(&mine).ok(), was, "{path}, step {n}: {why}");
            continue;
        }
        times += 1;
        assert_eq!(fs::read_to_string(&mine).ok().as_ref(), Some(&saved), "{path}, step {n}: {why}");
        // The version from before is still there too, and the error says where. Before anything is moved,
        // the owner is only asked to save the file.
        if let Some(was) = was.as_ref().filter(|_| why.contains(path) && !why.contains("osparade ändringar i")) {
            named = true;
            let room = PathBuf::from(why.rsplit(" finns i ").next().unwrap());
            assert!(files(&room).values().any(|bytes| bytes == was), "{path}, step {n}: {why}");
        }
    }
    assert!(times > 5 && (named || was.is_none()), "{path}: {times} steps, none in the middle of a move");
}

#[test]
fn what_the_owner_saves_during_a_merge_is_never_touched() {
    std::thread::scope(|s| for path in ["app/räkna.txt", "app/ny fil ö.txt"] {
        for same in [false, true] { s.spawn(move || save_during_a_merge(path, same)); }
    });
}

/// `git mv` of files and a folder to the same names in other letters, which are the same files on
/// Windows. An ignored file keeps the folder from going away in between.
fn rename_case(e: &Env) {
    put(&e.repo.join(".git"), "info/exclude", "*.log\n");
    put(&e.dir, "app/bygge.log", "bara här\n");
    for (from, to) in [("egen.txt", "Egen.TXT"), ("app/räkna.txt", "app/r"), ("app/r", "app/RÄKNA.txt"), ("app", "tillfällig"), ("tillfällig", "App")] {
        git(&e.dir, &["mv", from, to]);
    }
    git(&e.dir, &["commit", "-q", "-m", "andra bokstäver"]);
}

/// Names exactly as they are on disk, and texts whichever line endings Git gave them.
pub(super) fn plain(dir: &Path) -> BTreeMap<String, String> {
    files(dir).into_iter().map(|(name, bytes)| (name, String::from_utf8_lossy(&bytes).replace("\r\n", "\n"))).collect()
}

#[test]
fn a_name_in_other_letters_can_be_discarded_undone_and_merged() {
    for edited in [false, true] {
        let e = pc();
        rename_case(&e);
        if edited { put(&e.dir, "Egen.TXT", "trådens\n"); }
        let before = files(&e.dir);
        assert!(before.contains_key("App/RÄKNA.txt") && before.contains_key("Egen.TXT") && before.contains_key("App/bygge.log"));
        put(&e.repo, "app/bygge.log", "bara här\n");
        let saved = e.discard().unwrap();
        assert_eq!(plain(&e.dir), plain(&e.repo), "the thread is not back at the start");
        assert_eq!(git(&e.dir, &["status", "--porcelain"]), "");
        e.undo(&saved).unwrap();
        assert_eq!(files(&e.dir), before);
        e.merge().unwrap();
        assert_eq!(plain(&e.repo), plain(&e.dir));
        assert_eq!(git(&e.repo, &["status", "--porcelain"]), "");
    }
}

at_every_step!(an_interrupted_merge_of_names_in_other_letters_is_finished_or_reversed, |e| { rename_case(e); String::new() }, |e, _| e.merge().map(drop));

at_every_step!(an_interrupted_discard_of_names_in_other_letters_is_finished_or_reversed, |e| { rename_case(e); String::new() }, |e, _| e.discard().map(drop));

/// Going back after a refusal took the owner's file for Anton's own.
#[test]
fn a_refused_merge_of_a_name_in_other_letters_removes_nothing() {
    let e = pc();
    // The same bytes as Git would write for the new names.
    for path in ["egen.txt", "app/räkna.txt"] { put(&e.repo, path, text(&e.repo.join(path)).replace('\n', "\r\n")); }
    rename_case(&e);
    let lock = e.repo.join(".git/index.lock");
    File::create(&lock).unwrap();
    e.refused("Git används redan i mappen");
    fs::remove_file(&lock).unwrap();
    assert_eq!(e.merge().unwrap(), "main");
}

#[test]
fn a_merge_that_the_owner_makes_meanwhile_is_left_alone() {
    let e = pc();
    e.work();
    e.commit(&e.dir, "klart");
    let (repo, branch) = (e.repo.clone(), git(&e.dir, &["symbolic-ref", "--short", "HEAD"]));
    let merged = std::rc::Rc::new(std::cell::Cell::new(false));
    let done = merged.clone();
    // Anton has compared everything and written down what to do, but does not have Git's lock yet.
    swap::STEP.set(Some(Box::new(move || if !done.get() && repo.join(".git/jarvis-changes").exists() {
        done.set(true);
        git(&repo, &["merge", "-q", &branch]);
    })));
    let result = e.merge();
    swap::STEP.set(None);
    assert!(merged.get(), "the owner never got to merge");
    let why = result.unwrap_err().to_string();
    assert!(why.contains("ändrats sedan du tittade"), "{why}");
    assert_eq!(git(&e.repo, &["status", "--porcelain"]), "", "files that the owner's merge brought in are gone");
    assert_eq!(plain(&e.repo), plain(&e.dir));
}

/// Anton looks for changes that were cut off when it starts, and the owner merges at that very moment.
#[test]
fn a_repair_never_takes_a_merge_that_has_just_begun_for_an_old_one() {
    let e = pc();
    e.work();
    let (looked, before) = (e.looked(), files(&e.dir));
    let (begin, begun) = std::sync::mpsc::channel();
    let (half, is_half) = std::sync::mpsc::channel();
    let (go, goes_on) = std::sync::mpsc::channel::<()>();
    let (data, id, moved) = (e.data.clone(), e.id.clone(), e.repo.join("app/räkna.txt"));
    let owner = std::thread::spawn(move || {
        let store = Store::open(&data.join("jarvis.db")).unwrap();
        begun.recv().unwrap();
        let mut told = false;
        swap::STEP.set(Some(Box::new(move || if !told && !moved.exists() {
            told = true;
            half.send(()).unwrap();
            goes_on.recv().unwrap();
        })));
        merge(&store, &data, &id, &looked, false)
    });
    // Nothing was cut off when it looked, and right after that some files have been moved.
    let (mut first, gone) = (true, e.repo.join("app/räkna.txt"));
    swap::STEP.set(Some(Box::new(move || if std::mem::take(&mut first) {
        begin.send(()).unwrap();
        is_half.recv().unwrap();
        assert!(!gone.exists(), "the merge is not in the middle");
    })));
    assert!(mend(&e.store, &e.data, &e.id));
    swap::STEP.set(None);
    go.send(()).unwrap();
    assert_eq!(owner.join().unwrap().unwrap(), "main");
    assert_eq!((files(&e.dir), git(&e.repo, &["status", "--porcelain"])), (before, String::new()));
    assert_eq!(plain(&e.repo), plain(&e.dir));
}

/// Cuts a merge off at every step before it is done. `job` is what happens after each cut, and then
/// the project is put back for the next one.
pub(super) fn at_every_cut(job: impl Fn(&Env, usize)) {
    let e = pc();
    put(&e.dir, "app/räkna.txt", "trådens\n");
    put(&e.dir, "ny.txt", "trådens\n");
    fs::remove_file(e.dir.join("gammal fil.txt")).unwrap();
    let (first, looked) = (git(&e.repo, &["rev-parse", "main"]), e.looked());
    for n in 1.. {
        if cut(n, || merge(&e.store, &e.data, &e.id, &looked, false)).is_some() || git(&e.repo, &["rev-parse", "main"]) != first {
            assert!(n > 8, "only {n} steps");
            return;
        }
        job(&e, n);
        assert!(!is_unfinished(&e.data.join("worktrees").join(&e.id)), "step {n}");
        forget_note(&e.store, &e.id).unwrap();
        fs::remove_file(e.repo.join(".git/index.lock")).ok();
        git(&e.repo, &["switch", "-q", "--discard-changes", "-C", "main", &first]);
        git(&e.repo, &["clean", "-fdq"]);
        for (dir, ours) in [(e.data.join("worktrees").join(&e.id), ".change-"), (e.repo.join(".git"), "anton-")] {
            for left in fs::read_dir(dir).unwrap().flatten().filter(|f| f.file_name().to_string_lossy().starts_with(ours)) {
                fs::remove_dir_all(left.path()).unwrap();
            }
        }
    }
}

/// What was moved aside in the project and has not come back.
fn aside(e: &Env) -> BTreeMap<String, Vec<u8>> {
    files(&e.repo.join(".git")).into_iter().filter(|(name, _)| name.starts_with("anton-") && name.contains("/old/")).collect()
}

/// Git itself says that the lock may be left from a crash. The owner removes it and goes on by hand
/// before Anton starts again.
#[test]
fn a_repair_never_goes_over_what_was_done_since() {
    let told = std::cell::Cell::new(0);
    at_every_cut(|e, n| {
        fs::remove_file(e.repo.join(".git/index.lock")).ok();
        if n % 3 > 0 { git(&e.repo, &["reset", "-q", "--hard"]); }
        if n % 3 == 1 { git(&e.repo, &["switch", "-q", "-C", "annan"]); }
        if n % 3 != 1 {
            put(&e.repo, "app/räkna.txt", "ägarens nya\n");
            e.commit(&e.repo, "ägarens");
        }
        let (before, was) = (state(&e.repo), aside(e));
        recover(&e.store, &e.data, || false);
        assert!(state(&e.repo) == before, "step {n}: the repair changed what the owner had done");
        if was.is_empty() { return; }
        told.set(told.get() + 1);
        assert_eq!(aside(e), was, "step {n}: the older versions are gone");
        let note = note(&e.store, &e.id).unwrap_or_else(|| panic!("step {n}: the owner is not told"));
        let room = PathBuf::from(note.rsplit(" finns i ").next().unwrap());
        assert_eq!(files(&room).len(), was.len(), "{note}");
        assert!(note.contains("app/räkna.txt") || note.contains("gammal fil.txt"), "{note}");
    });
    assert!(told.get() > 3, "only {} steps were in the middle", told.get());
}

/// The repair that runs beside the window when Anton starts.
#[test]
fn a_cut_merge_is_repaired_when_anton_starts() {
    let e = pc();
    e.work();
    let start = state(&e.repo);
    assert!(cut(7, || e.merge()).is_none());
    assert!(files(&e.repo) != start.3 || e.repo.join(".git/index.lock").exists(), "it was not in the middle");
    let sup = crate::supervisor::Supervisor::new(e.data.join("jarvis.db"), e.data.clone(), PathBuf::new(), Arc::new(|_| None));
    sup.repair_changes().unwrap();
    assert!(!e.repo.join(".git/index.lock").exists(), "Git was left locked");
    assert!(state(&e.repo) == start, "the merge is still half made");
    e.merge().unwrap();
}

/// The owner has had enough of a repair that does not succeed.
#[test]
fn a_change_that_was_cut_off_can_be_left_as_it_is() {
    let e = pc();
    e.work();
    assert!(cut(7, || e.merge()).is_none());
    let there = files(&e.repo);
    let own = [e.id.clone()];
    assert_eq!(cut_off_in(&e.store, &e.data, &e.repo), own);
    assert_eq!(cut_off_in(&e.store, &e.data, e.repo.parent().unwrap()), own, "a team above it could commit half of it");
    assert_eq!(cut_off_in(&e.store, &e.data, &e.repo.join("app")), own);
    assert!(cut_off_in(&e.store, &e.data, &e.repo.with_file_name("Annat")).is_empty());
    leave_as_it_is(&e.store, &e.data, &e.id).unwrap();
    assert!(files(&e.repo) == there, "it moved files");
    assert!(!e.repo.join(".git/index.lock").exists(), "Git is locked for good");
    assert!(cut_off_in(&e.store, &e.data, &e.repo).is_empty() && !waits(&e.store, &e.id));
    let said = note(&e.store, &e.id).unwrap();
    assert!(said.contains("blandning av gammalt och nytt"), "{said}");
    assert!(named(&said) == old(&e) && !files(&old(&e)).is_empty(), "{said}");
}

/// The folder at the end of a note.
pub(super) fn named(note: &str) -> PathBuf {
    let path = note.rsplit(" finns i ").next().unwrap();
    fs::canonicalize(path).unwrap_or_else(|why| panic!("{path}: {why}"))
}

/// Where the thread's latest merge puts what it moves aside.
pub(super) fn old(e: &Env) -> PathBuf {
    let stamp = change(e).file_name().unwrap().to_string_lossy().replace(".change-", "");
    fs::canonicalize(e.repo.join(".git").join(format!("{}-{stamp}", e.id)).join("old")).unwrap()
}

/// Where the thread's latest change is written down.
pub(super) fn change(e: &Env) -> PathBuf {
    let group = e.data.join("worktrees").join(&e.id);
    fs::read_dir(group).unwrap().flatten().map(|f| f.path()).filter(|f| f.file_name().unwrap().to_string_lossy().starts_with(".change-")).max().unwrap()
}

/// The owner must find what was moved aside, also when the database does not answer or Anton is cut off
/// right then.
#[test]
fn a_change_never_ends_before_the_owner_is_told() {
    for worked in [false, true] {
        let e = pc();
        e.work();
        assert!(cut(7, || e.merge()).is_none());
        // Somebody has used Git since, and then the repair lets go by itself.
        if worked {
            fs::remove_file(e.repo.join(".git/index.lock")).unwrap();
            put(&e.repo, "egen.txt", "ägarens\n");
            git(&e.repo, &["add", "egen.txt"]);
        }
        let end = || if worked { mend(&e.store, &e.data, &e.id) } else { leave_as_it_is(&e.store, &e.data, &e.id).is_ok() };
        let (group, told) = (e.data.join("worktrees").join(&e.id), || e.store.get_meta(&note_key(&e.id)).unwrap_or_default());
        e.store.conn().execute_batch("CREATE TRIGGER full BEFORE INSERT ON meta WHEN NEW.key LIKE 'changes_note:%' BEGIN SELECT RAISE(ABORT, 'full'); END;").unwrap();
        assert!(!end() && is_unfinished(&group), "it ended, and nobody knows");
        e.store.conn().execute_batch("DROP TRIGGER full;").unwrap();
        for n in 1.. {
            let ended = cut(n, end).is_some();
            assert!(is_unfinished(&group) || told().contains(" finns i "), "step {n}: it ended, and nobody knows");
            if ended { break; }
        }
        assert!(!is_unfinished(&group));
        assert_eq!(told().lines().count(), 1, "{}", told());
    }
}

/// A team that works in the project itself could otherwise commit half of the merge.
#[test]
fn whoever_works_in_a_half_changed_folder_is_told_once() {
    for worked in [false, true] {
        let e = pc();
        e.work();
        let before = files(&e.repo);
        assert!(cut(7, || e.merge()).is_none());
        let now = files(&e.repo);
        if worked {
            fs::remove_file(e.repo.join(".git/index.lock")).unwrap();
            put(&e.repo, "egen.txt", "ägarens\n");
            git(&e.repo, &["add", "egen.txt"]);
            assert!(mend(&e.store, &e.data, &e.id));
        } else {
            leave_as_it_is(&e.store, &e.data, &e.id).unwrap();
        }
        let (text, which) = half_in(&e.store, "lead", &e.repo);
        for (path, was) in &before {
            assert_eq!(text.contains(&format!("- {path}\n")), now.get(path) != Some(was), "{path}: {text}");
        }
        assert!(told_aside(&text) == old(&e) && !text.contains("egen.txt"), "{text}");
        assert_eq!(half_in(&e.store, "lead", &e.repo.join("app")).1, which);
        assert!(half_in(&e.store, "lead", &e.dir).1.is_empty(), "nothing is wrong in the thread's own folder");

        told(&e.store, "lead", &which).unwrap();
        assert_eq!(half_in(&e.store, "lead", &e.repo), (String::new(), Vec::new()));
        assert_eq!(half_in(&e.store, "dev", &e.repo).1, which);
    }
}

/// Where an agent is told to find the earlier versions.
pub(super) fn told_aside(text: &str) -> PathBuf {
    fs::canonicalize(text.lines().find_map(|line| line.strip_prefix("The versions from before are in ")).unwrap()).unwrap()
}

/// A program holds the last file of the change, so the change goes on after all.
#[cfg(windows)]
#[test]
fn a_note_is_taken_back_when_the_change_did_not_end() {
    use std::os::windows::fs::OpenOptionsExt;
    let e = pc();
    e.work();
    assert!(cut(7, || e.merge()).is_none());
    e.store.set_meta(&note_key(&e.id), "Förut").unwrap();
    let held = fs::OpenOptions::new().read(true).share_mode(1).open(change(&e).join("journal.json")).unwrap();
    assert!(leave_as_it_is(&e.store, &e.data, &e.id).is_err());
    assert_eq!(note(&e.store, &e.id).as_deref(), Some("Förut"));
    assert!(half_in(&e.store, "lead", &e.repo).1.is_empty());
    drop(held);
    leave_as_it_is(&e.store, &e.data, &e.id).unwrap();
    let told = note(&e.store, &e.id).unwrap();
    assert!(told.starts_with("Förut\n") && told.contains(" finns i "), "{told}");
}

/// The branch has moved. With Git's old index the next commit would take the whole merge away again.
#[test]
fn a_merge_that_is_done_stays_done_when_the_owner_leaves_it() {
    let e = pc();
    e.work();
    super::orphans::cut_when_merged(&e);
    let (merged, lock) = (files(&e.repo), e.repo.join(".git/index.lock"));
    let leave = || leave_as_it_is(&e.store, &e.data, &e.id);
    let refused = |what: &str| {
        let why = leave().expect_err("it left the merge to the next commit").to_string();
        assert!(why.starts_with("Ändringen är gjord, men Anton kunde inte städa") && why.contains(what), "{why}");
        assert!(!why.contains("blandning") && !why.contains("Ingenting har ändrats"), "{why}");
        assert!(is_unfinished(&e.data.join("worktrees").join(&e.id)) && note(&e.store, &e.id).is_none());
    };
    // Another program holds Git's index, and then another Git has its lock.
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let held = fs::OpenOptions::new().read(true).share_mode(1).open(e.repo.join(".git/index")).unwrap();
        refused("index");
        drop(held);
    }
    fs::write(&lock, "").unwrap();
    refused("index.lock finns kvar");
    fs::remove_file(&lock).unwrap();

    leave().unwrap();
    assert!(files(&e.repo) == merged && !lock.exists(), "it moved files, or Git is locked for good");
    let said = note(&e.store, &e.id).unwrap();
    assert!(said.starts_with("Ändringen är gjord. ") && !said.contains("blandning"), "{said}");
    assert!(named(&said) == old(&e) && !files(&old(&e)).is_empty(), "{said}");
    put(&e.repo, "egen.txt", "ägarens\n");
    git(&e.repo, &["add", "egen.txt"]);
    git(&e.repo, &["commit", "-q", "-m", "bara en fil"]);
    assert_eq!(git(&e.repo, &["diff", "--name-only", "HEAD~1", "HEAD"]), "egen.txt", "the commit took the merge away");
    assert_eq!(git(&e.repo, &["status", "--porcelain"]), "");
}

#[test]
fn a_discard_that_is_done_can_be_undone_after_the_owner_left_it() {
    let e = pc();
    e.work();
    let work = files(&e.dir);
    cut_when_the_branch_moved(&e, &e.dir, || e.discard(), || {});
    leave_as_it_is(&e.store, &e.data, &e.id).unwrap();
    assert!(note(&e.store, &e.id).unwrap().starts_with("Ändringen är gjord. "));
    assert!(e.load().files.is_empty(), "{:?}", e.load().files.iter().map(|f| &f.path).collect::<Vec<_>>());
    e.undo(&e.load().undo.unwrap()).unwrap();
    assert!(files(&e.dir) == work, "the work is gone");
}

/// A disk can be away for a moment. What waits must not begin when the project comes back half merged.
#[test]
fn a_team_waits_also_while_the_project_is_away() {
    let e = pc();
    e.work();
    assert!(cut(7, || e.merge()).is_none());
    fs::rename(&e.repo, e.repo.with_file_name("Frånkopplad")).unwrap();
    for folder in [e.repo.as_path(), e.repo.parent().unwrap()] {
        assert_eq!(cut_off_in(&e.store, &e.data, folder), [e.id.clone()], "{}", folder.display());
    }
}

/// A large project takes minutes to repair. The thread waits for that, and so does the owner.
#[test]
fn a_thread_that_is_being_repaired_says_so() {
    let e = pc();
    e.work();
    assert!(cut(7, || e.merge()).is_none());
    let (data, id, asked) = (e.data.clone(), e.id.clone(), std::rc::Rc::new(std::cell::Cell::new(false)));
    let (now, mut steps) = (asked.clone(), 0);
    swap::STEP.set(Some(Box::new(move || {
        steps += 1;
        // The first step is before the repair has the lock.
        if steps != 2 { return; }
        now.set(true);
        let (data, id) = (&data, &id);
        let open_store = || Store::open(&data.join("jarvis.db")).unwrap();
        assert_eq!(note(&open_store(), id).as_deref(), Some(MENDING));
        let all: [fn(&Store, &Path, &str) -> Result<()>; 3] =
            [|s, data, id| open(s, data, id).map(drop), |s, data, id| hold(s, data, id).map(drop), leave_as_it_is];
        std::thread::scope(|s| {
            let all = all.map(|ask| s.spawn(move || ask(&open_store(), data, id).unwrap_err().to_string()));
            for said in all { assert_eq!(said.join().unwrap(), CHANGING); }
        });
    })));
    assert!(mend(&e.store, &e.data, &e.id));
    swap::STEP.set(None);
    assert!(asked.get());
    assert_eq!(note(&e.store, &e.id), None, "it still says so afterwards");
}

/// Whoever removes a conversation first gets its checkout whole, and no new change can begin meanwhile.
#[test]
fn a_thread_that_is_being_removed_has_no_change_under_way() {
    let e = pc();
    e.work();
    let start = state(&e.repo);
    assert!(cut(7, || e.merge()).is_none());
    let held = hold(&e.store, &e.data, &e.id).unwrap();
    assert!(state(&e.repo) == start, "the project stays half changed");
    assert_eq!(e.merge().err().expect("it began").to_string(), WORKING);
    drop(held);
    e.merge().unwrap();
}

/// An agent may rest in the middle of its own rebase. Nothing is built on that.
#[test]
fn a_checkout_in_a_rebase_is_refused_in_plain_words() {
    let e = pc();
    e.work();
    e.commit(&e.dir, "allt");
    git(&e.dir, &["checkout", "-q", "--detach"]);
    let meta = PathBuf::from(git(&e.dir, &["rev-parse", "--path-format=absolute", "--git-dir"]));
    let branch = git(&e.repo, &["for-each-ref", "--format=%(refname)", "refs/heads/jarvis"]);
    put(&meta, "rebase-merge/head-name", format!("{branch}\n"));
    let why = format!("{:#}", load(&e.store, &e.id).err().expect("it was shown"));
    assert_eq!(why, "Tråden är mitt i en sammanslagning i git. Be den avsluta den först.");
}

/// The same in the thread's own checkout, where somebody goes on by hand after a cut.
#[test]
fn a_repair_of_a_discard_or_undo_never_goes_over_what_was_done_since() {
    for undoes in [false, true] {
        let e = pc();
        e.work();
        let saved = if undoes { e.discard().unwrap() } else { String::new() };
        let (start, group) = (files(&e.dir), e.data.join("worktrees").join(&e.id));
        assert!(cut(7, || if undoes { e.undo(&saved) } else { e.discard().map(drop) }).is_none());
        assert_ne!(files(&e.dir), start, "it was not in the middle");
        fs::remove_file(PathBuf::from(git(&e.dir, &["rev-parse", "--path-format=absolute", "--git-path", "index"])).with_extension("lock")).unwrap();
        git(&e.dir, &["reset", "-q", "--hard"]);
        put(&e.dir, "app/räkna.txt", "senare\n");
        e.commit(&e.dir, "senare");
        let before = state(&e.dir);
        assert!(mend(&e.store, &e.data, &e.id));
        assert!(state(&e.dir) == before, "the repair changed what was done since");
        let note = note(&e.store, &e.id).expect("the owner is not told");
        let room = PathBuf::from(note.rsplit(" finns i ").next().unwrap());
        assert!(note.contains("har Anton inte rört något") && room.starts_with(&group), "{note}");
        if !undoes { assert!(files(&room).values().any(|bytes| start.values().any(|was| was == bytes)), "{note}"); }
    }
}

/// The project looks half merged after a crash, so the owner copies the thread's files in by hand.
#[test]
fn files_copied_in_by_hand_before_a_repair_stay() {
    let kept = std::cell::Cell::new(0);
    at_every_cut(|e, n| {
        let copied: Vec<&str> = ["app/räkna.txt", "ny.txt"].into_iter().filter(|path| {
            if fs::read(e.repo.join(path)).is_ok_and(|now| now == b"tr\xc3\xa5dens\r\n") { return false; }
            put(&e.repo, path, "trådens\r\n");
            true
        }).collect();
        recover(&e.store, &e.data, || false);
        for path in copied {
            kept.set(kept.get() + 1);
            assert_eq!(fs::read_to_string(e.repo.join(path)).unwrap_or_default(), "trådens\r\n", "step {n}: {path} was changed");
        }
        assert_eq!(text(&e.repo.join("gammal fil.txt")), "bort\n", "step {n}");
    });
    assert!(kept.get() > 6, "only {} files were copied", kept.get());
}

/// Cuts `job` off when the branch in `dir` has moved but the index has not. Then somebody works there,
/// and some program asks Git for the status, which writes the index anew.
fn cut_when_the_branch_moved<T>(e: &Env, dir: &Path, job: impl FnOnce() -> Result<T>, then: impl FnOnce()) {
    let branch = e.repo.join(".git").join(git(dir, &["symbolic-ref", "HEAD"]));
    let was = fs::read(&branch).unwrap();
    swap::STEP.set(Some(Box::new(move || if fs::read(&branch).unwrap() != was { std::panic::resume_unwind(Box::new("cut")); })));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job().map(drop)));
    swap::STEP.set(None);
    assert!(result.is_err() && is_unfinished(&e.data.join("worktrees").join(&e.id)), "it was not cut off: {result:?}");
    let index = PathBuf::from(git(dir, &["rev-parse", "--path-format=absolute", "--git-path", "index"]));
    fs::remove_file(index.with_extension("lock")).unwrap();
    then();
    let before = fs::read(&index).unwrap();
    File::options().write(true).open(dir.join("egen.txt")).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(3600)).unwrap();
    git(dir, &["status"]);
    assert!(fs::read(&index).unwrap() != before, "Git did not write its index");
}

/// A plain commit after that used to undo the merge.
#[test]
fn a_finished_merge_never_leaves_its_own_reversal_staged() {
    let e = pc();
    let staged = || git(&e.repo, &["-c", "core.quotepath=false", "diff", "--cached", "--name-only"]);
    let shown = |name: &str| git(&e.repo, &["show", name]) + "\n";
    let merge_cut = |edited: &str, gone: &str, n: u8, then: &dyn Fn()| {
        put(&e.dir, edited, format!("trådens {n}\n"));
        put(&e.dir, &format!("ny {n}.txt"), "ny\n");
        fs::remove_file(e.dir.join(gone)).unwrap();
        cut_when_the_branch_moved(&e, &e.repo, || e.merge(), then);
        assert!(staged().contains(gone) || n == 3, "nothing was wrong before the repair");
        recover(&e.store, &e.data, || false);
        assert_eq!(note(&e.store, &e.id), None);
        assert!(e.repo.join(format!("ny {n}.txt")).is_file() && !e.repo.join(gone).exists());
    };
    merge_cut("app/räkna.txt", "gammal fil.txt", 1, &|| {});
    assert_eq!(git(&e.repo, &["status", "--porcelain"]), "", "the next commit would undo the merge");
    assert_eq!(plain(&e.repo), plain(&e.dir));

    // The owner stages a file of their own, and their version of one that was merged.
    merge_cut("app/räkna.txt", "byt namn.txt", 2, &|| for path in ["app/räkna.txt", "ägarens.txt"] {
        put(&e.repo, path, "ägarens\n");
        git(&e.repo, &["add", path]);
    });
    assert_eq!((staged(), shown(":app/räkna.txt")), ("app/räkna.txt\nägarens.txt".into(), "ägarens\n".into()));
    assert_eq!(git(&e.repo, &["diff", "--name-only"]), "");

    // The owner commits, and takes the merge back with it. That is not staged again behind their back.
    git(&e.repo, &["commit", "-qm", "Ägarens"]);
    merge_cut("ny 1.txt", "bild.bin", 3, &|| { git(&e.repo, &["commit", "-qm", "Utan trådens"]); });
    assert_eq!((staged(), shown("HEAD:ny 1.txt")), (String::new(), "ny\n".into()));
    assert_eq!(text(&e.repo.join("ny 1.txt")), "trådens 3\n");
}

/// The lock is gone after such a cut, so the owner can stage a file in the middle of the repair.
#[test]
fn a_repair_never_writes_over_what_is_staged_meanwhile() {
    let e = pc();
    put(&e.dir, "app/räkna.txt", "trådens\n");
    cut_when_the_branch_moved(&e, &e.repo, || e.merge(), || {});
    put(&e.repo, "ägarens.txt", "ägarens\n");
    let (repo, added) = (e.repo.clone(), std::rc::Rc::new(std::cell::Cell::new(None)));
    let told = added.clone();
    swap::STEP.set(Some(Box::new(move || if told.get().is_none() && repo.join(".git/index.anton").exists() {
        told.set(Some(Command::new("git").arg("-C").arg(&repo).args(["add", "ägarens.txt"]).output().unwrap().status.success()));
    })));
    recover(&e.store, &e.data, || false);
    swap::STEP.set(None);
    assert_eq!(note(&e.store, &e.id), None);
    let staged = git(&e.repo, &["-c", "core.quotepath=false", "diff", "--cached", "--name-only"]);
    let added = added.get().expect("the index was not written");
    assert_eq!(staged, if added { "ägarens.txt" } else { "" }, "Git said that it was staged, and it is not");
    git(&e.repo, &["add", "ägarens.txt"]);
}

/// The same in the thread's own checkout, where the next commit would bring back what was discarded.
#[test]
fn a_finished_discard_or_undo_leaves_only_what_was_staged_before() {
    let e = Env::new();
    let start = files(&e.dir);
    e.work();
    git(&e.dir, &["add", "app", "bild.bin"]);
    let status = || git(&e.dir, &["-c", "core.quotepath=false", "status", "--porcelain"]);
    let (work, was) = (files(&e.dir), status());
    cut_when_the_branch_moved(&e, &e.dir, || e.discard(), || {});
    assert!(status().contains("bild.bin"), "nothing was wrong before the repair");
    assert!(mend(&e.store, &e.data, &e.id));
    assert_eq!((files(&e.dir), status()), (start, String::new()));
    let saved = e.load().undo.unwrap();
    cut_when_the_branch_moved(&e, &e.dir, || e.undo(&saved), || {});
    assert!(mend(&e.store, &e.data, &e.id));
    assert_eq!((files(&e.dir), status()), (work, was));
}

/// A project can have a file with the same name as Anton's journal.
#[test]
fn a_journal_in_the_project_is_not_antons() {
    let e = pc();
    put(&e.dir, "journal.json", "{}\n");
    assert!(mend(&e.store, &e.data, &e.id), "{:?}", note(&e.store, &e.id));
    e.merge().unwrap();
    assert_eq!(text(&e.repo.join("journal.json")), "{}\n");
}

/// The files are half moved and cannot come back yet. No turn may begin on top of that.
#[cfg(windows)]
#[test]
fn a_half_made_discard_holds_the_thread_until_it_is_repaired() {
    use std::os::windows::fs::OpenOptionsExt;
    let e = pc();
    e.work();
    let before = files(&e.dir);
    let aside = || files(&e.data.join("worktrees").join(&e.id)).into_keys().find(|name| name.starts_with(".change-") && name.contains("/old/"));
    let mend = || mend(&e.store, &e.data, &e.id);
    let half = (1..).find_map(|n| {
        assert!(cut(n, || e.discard()).is_none(), "no step was in the middle of a move");
        aside().or_else(|| { assert!(mend()); None })
    }).unwrap();
    let held = fs::OpenOptions::new().read(true).share_mode(1).open(e.data.join("worktrees").join(&e.id).join(half)).unwrap();
    for _ in 0..2 {
        assert!(!mend(), "a turn would begin in a half moved folder");
        let why = note(&e.store, &e.id).unwrap();
        assert!(why.starts_with("Tråden kan inte arbeta förrän") && why.contains("använder filer i mappen"), "{why}");
    }
    drop(held);
    assert!(mend());
    assert_eq!(note(&e.store, &e.id), None, "the reason is still shown");
    assert_eq!(files(&e.dir), before);
    let saved = e.discard().unwrap();
    e.undo(&saved).unwrap();
}

/// The project is on a disk that is not connected when Anton starts. Git then finds neither the project
/// nor its branches, which is not the same as somebody having worked there.
#[test]
fn a_change_that_was_cut_off_waits_for_a_project_that_is_away() {
    let e = pc();
    e.work();
    let both = || (files(&e.repo), files(&e.dir));
    let before = both();
    for discards in [false, true] {
        assert!(cut(7, || if discards { e.discard().map(drop) } else { e.merge().map(drop) }).is_none());
        assert_ne!(both(), before, "it was not in the middle");
        let elsewhere = e.repo.with_file_name("Frånkopplad");
        fs::rename(&e.repo, &elsewhere).unwrap();
        for _ in 0..2 {
            assert!(!mend(&e.store, &e.data, &e.id));
            let why = note(&e.store, &e.id).unwrap();
            assert!(why.contains("går inte att nå just nu") && why.contains("Mitt projekt åäö"), "{why}");
        }
        fs::rename(&elsewhere, &e.repo).unwrap();
        assert!(mend(&e.store, &e.data, &e.id));
        assert_eq!((both(), note(&e.store, &e.id)), (before.clone(), None));
    }
    e.merge().unwrap();
}

/// A new thread in the same project, from where the project is now.
pub(super) fn new_thread(e: &mut Env) {
    let team = create(&mut e.store, &e.data, "Senare", e.repo.to_str()).unwrap();
    let me = e.store.member_by_name(&team.id, NAME).unwrap().unwrap();
    e.dir = workspace::acquire(&e.store, &e.data, &team, &me).unwrap().dir;
    e.id = team.id;
}

/// The project no longer has the version the thread began on. Git would bring in everything up to it,
/// which the owner never saw.
#[test]
fn a_merge_never_brings_in_work_that_was_not_shown() {
    for amended in [false, true] {
        let mut e = pc();
        put(&e.repo, "lösenord.txt", "hemligt\n");
        put(&e.repo, "annat.txt", "x\n");
        e.commit(&e.repo, "inte klart");
        new_thread(&mut e);
        put(&e.dir, "egen.txt", "trådens\n");
        if amended {
            git(&e.repo, &["rm", "-q", "lösenord.txt"]);
            git(&e.repo, &["commit", "-q", "--amend", "-m", "utan lösenord"]);
        } else {
            git(&e.repo, &["switch", "-q", "-c", "utgåva", "HEAD~1"]);
        }
        assert_eq!(e.load().files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["egen.txt"]);
        let count = || git(&e.repo, &["count-objects"]);
        let before = count();
        e.refused("skulle också ta med annat arbete som inte visas här");
        assert_eq!(count(), before, "a refused merge wrote to Git");
        // Both ways out that the message names.
        if !amended {
            git(&e.repo, &["switch", "-q", "main"]);
            assert_eq!(e.merge().unwrap(), "main");
        }
        new_thread(&mut e);
        put(&e.dir, "bild.bin", [7u8]);
        e.merge().unwrap();
        assert_eq!(e.repo.join("lösenord.txt").exists(), !amended);
    }
}

/// The owner takes the first merge back. The thread's branch still has it, so the next merge would
/// bring it along although only the later file was shown.
#[test]
fn a_merge_that_was_taken_back_does_not_return_unasked() {
    let e = pc();
    put(&e.dir, "a.txt", "första\n");
    e.merge().unwrap();
    put(&e.dir, "b.txt", "andra\n");
    let seen = e.load();
    let shown = |c: &Changes| c.files.iter().map(|f| f.path.clone()).collect::<Vec<_>>();
    assert_eq!(shown(&seen), ["b.txt"]);
    git(&e.repo, &["reset", "-q", "--hard", "HEAD~1"]);
    let before = (state(&e.repo), state(&e.dir));
    let looked = seen.looked();
    for result in [merge(&e.store, &e.data, &e.id, &looked, false), discard(&e.store, &e.data, &e.id, &looked)] {
        let why = result.unwrap_err().to_string();
        assert!(why.contains("ändrats sedan du tittade"), "{why}");
    }
    assert!((state(&e.repo), state(&e.dir)) == before, "a refusal changed something");
    // After another look the owner knows.
    assert_eq!(shown(&e.load()), ["a.txt", "b.txt"]);
    e.merge().unwrap();
    assert_eq!(plain(&e.repo), plain(&e.dir));
}

/// Such a lock stays when Git is stopped in the middle. The merge used to be done, and then never tidied up.
/// Trying again never helps, so the message has to name the file.
#[test]
fn a_lock_that_was_left_stops_a_change_and_the_owner_reads_which_file_it_is() {
    let e = pc();
    e.work();
    for dir in [&e.dir, &e.repo] {
        let lock = format!("{}.lock", git(dir, &["rev-parse", "--path-format=absolute", "--git-path", "index"]));
        File::create(&lock).unwrap();
        e.refused(&format!("Om det inte hjälper är låset kvar från ett avbrott. Stäng då alla program som använder git och ta bort {lock}."));
        if dir == &e.dir {
            let why = e.discard().unwrap_err().to_string();
            assert!(why.contains(&format!("ta bort {lock}.")), "{why}");
        }
        fs::remove_file(&lock).unwrap();
    }
    let saved = e.discard().unwrap();
    let lock = format!("{}.lock", git(&e.dir, &["rev-parse", "--path-format=absolute", "--git-path", "index"]));
    File::create(&lock).unwrap();
    let why = e.undo(&saved).unwrap_err().to_string();
    assert!(why.contains(&format!("ta bort {lock}.")), "{why}");
    fs::remove_file(&lock).unwrap();
    e.undo(&saved).unwrap();
    e.merge().unwrap();
}

/// Two threads are merged into one project at the same moment.
#[test]
fn two_changes_never_share_a_lock() {
    let e = pc();
    let lock = e.repo.join(".git/index.lock");
    let had = [0, 0].map(std::sync::atomic::AtomicUsize::new);
    std::thread::scope(|s| for (i, who) in ["a", "b"].into_iter().enumerate() {
        let (e, lock, had) = (&e.repo, &lock, &had);
        let group = e.with_file_name(format!("grupp-{who}"));
        s.spawn(move || {
            use std::sync::atomic::Ordering::SeqCst;
            fs::create_dir(&group).unwrap();
            let git = Git::new(e, false).unwrap();
            let swap = Swap::begin(&group, 1, Some(e.join(".git").join(format!("{who}-1"))), &git).unwrap();
            let until = Instant::now() + Duration::from_secs(60);
            // Until both have had it many times, so that neither only met an empty place.
            while had.iter().any(|n| n.load(SeqCst) < 40) {
                assert!(Instant::now() < until, "{who} waited, and they have had the lock {had:?} times");
                if swap.lock().is_err() { std::thread::yield_now(); continue; }
                had[i].fetch_add(1, SeqCst);
                for _ in 0..3 {
                    let said = fs::read_to_string(lock).unwrap_or_default();
                    assert!(said.contains(&format!("grupp-{who}")), "{who} has the lock, but it says {said:?}");
                }
                swap.unlock().unwrap();
                std::thread::yield_now();
            }
        });
    });
}

#[test]
fn only_what_the_owner_looked_at_is_merged_or_discarded() {
    let e = pc();
    e.work();
    let looked = e.load().looked();
    let both = |e: &Env| (state(&e.repo), state(&e.dir));
    let refused = |e: &Env| {
        let before = both(e);
        for result in [merge(&e.store, &e.data, &e.id, &looked, false), discard(&e.store, &e.data, &e.id, &looked)] {
            let why = result.unwrap_err().to_string();
            assert!(why.contains("ändrats sedan du tittade"), "{why}");
        }
        assert!(both(e) == before, "a refusal changed something");
    };
    put(&e.dir, "senare.txt", "ny\n");
    refused(&e);
    fs::remove_file(e.dir.join("senare.txt")).unwrap();
    git(&e.repo, &["switch", "-q", "-c", "annan"]);
    refused(&e);
    git(&e.repo, &["switch", "-q", "main"]);
    assert_eq!(merge(&e.store, &e.data, &e.id, &looked, false).unwrap(), "main");
}

#[test]
fn a_very_large_file_needs_a_yes_before_it_is_merged() {
    let e = pc();
    File::create(e.dir.join("film.mp4")).unwrap().set_len(LARGE + 1).unwrap();
    let count = || git(&e.repo, &["count-objects"]);
    let before = count();
    e.refused("film.mp4 är mycket stort");
    assert_eq!(count(), before, "a refused file was copied into Git");
    // Also when the thread has staged it, but not committed it.
    git(&e.dir, &["add", "film.mp4"]);
    let before = count();
    e.refused("film.mp4 är mycket stort");
    assert_eq!(count(), before, "a refused file was copied into Git");
    let looked = e.load();
    assert_eq!(looked.large, ["film.mp4"]);
    assert!(looked.files[0].large && looked.diff(&looked.files[0]).unwrap().lines.is_empty());
    merge(&e.store, &e.data, &e.id, &looked.looked(), true).unwrap();
    assert_eq!(fs::metadata(e.repo.join("film.mp4")).unwrap().len(), LARGE + 1);
}

/// `assume-unchanged` makes Git say that nothing has changed.
#[test]
fn edits_that_git_was_told_to_overlook_are_not_overwritten() {
    let e = pc();
    git(&e.repo, &["update-index", "--assume-unchanged", "app/räkna.txt"]);
    put(&e.repo, "app/räkna.txt", "ägarens hemliga ändring\n");
    e.work();
    e.refused("app/räkna.txt");
}

/// The same mark in the thread's folder. Git then says nothing about the file, whatever has become of it.
#[test]
fn work_in_files_that_git_was_told_to_overlook_is_shown_and_merged() {
    for mark in ["--assume-unchanged", "--skip-worktree"] {
        let e = pc();
        git(&e.dir, &["update-index", mark, "app/räkna.txt", "egen.txt"]);
        put(&e.dir, "app/räkna.txt", "trådens\n");
        fs::remove_file(e.dir.join("egen.txt")).unwrap();
        put(&e.dir, "egen.txt/djup/ny.txt", "ny\n");
        // One that was never fetched is not deleted.
        git(&e.dir, &["update-index", "--skip-worktree", "bild.bin"]);
        fs::remove_file(e.dir.join("bild.bin")).unwrap();
        assert_eq!(git(&e.dir, &["status", "--porcelain"]), "", "Git said something this time");
        let mut shown = e.looked().files;
        shown.sort();
        assert_eq!(shown, ["app/räkna.txt", "egen.txt", "egen.txt/djup/ny.txt"], "{mark}");
        let before = files(&e.dir);
        let saved = e.discard().unwrap();
        assert_eq!((text(&e.dir.join("app/räkna.txt")), text(&e.dir.join("egen.txt"))), ("ett\ntvå\ntre\nfyra\nfem\n".into(), "projektets\n".into()));
        e.undo(&saved).unwrap();
        assert_eq!(files(&e.dir), before, "{mark}");
        assert_eq!(e.merge().unwrap(), "main", "{mark}");
        assert_eq!((text(&e.repo.join("app/räkna.txt")), text(&e.repo.join("egen.txt/djup/ny.txt"))), ("trådens\n".into(), "ny\n".into()));
        assert!(e.repo.join("bild.bin").exists());
    }
}

/// Git shows only that the file is gone, and nothing at all of what is in the folder of a project of its own.
#[test]
fn projects_of_their_own_that_git_says_nothing_about_are_named() {
    let e = pc();
    let empty = git(&e.dir, &["rev-parse", "HEAD"]);
    for name in ["djup", "ej hämtad", "hämtad", "orörd"] {
        git(&e.dir, &["update-index", "--add", "--cacheinfo", &format!("160000,{empty},{name}")]);
        fs::create_dir(e.dir.join(name)).unwrap();
    }
    for name in ["djup", "hämtad"] {
        git(&e.dir, &["clone", "-q", e.repo.to_str().unwrap(), name]);
        for (key, value) in [("user.name", "B"), ("user.email", "b@example.invalid"), ("status.showUntrackedFiles", "no")] { git(&e.dir.join(name), &["config", key, value]); }
        git(&e.dir.join(name), &["checkout", "-q", &empty]);
    }
    // This one has a project of its own in it.
    let deep = e.dir.join("djup");
    git(&deep, &["update-index", "--add", "--cacheinfo", &format!("160000,{empty},inre")]);
    fs::create_dir(deep.join("inre")).unwrap();
    git(&deep, &["commit", "-q", "-m", "inre"]);
    git(&e.dir, &["add", "djup"]);
    git(&e.dir, &["commit", "-q", "-m", "egna projekt"]);
    put(&e.dir, "ej hämtad/ny.txt", "ny\n");
    assert_eq!(e.load().left_out, ["ej hämtad"], "the ones that are fetched have nothing new");
    put(&e.dir, "hämtad/ny.txt", "ny\n");
    put(&deep, "inre/ny.txt", "ny\n");
    fs::remove_file(e.dir.join("egen.txt")).unwrap();
    git(&e.dir, &["init", "-q", "egen.txt"]);
    put(&e.dir, "egen.txt/ny.txt", "ny\n");
    let seen = e.load();
    assert_eq!(seen.left_out, ["djup", "egen.txt", "ej hämtad", "hämtad"]);
    assert!(seen.files.iter().any(|f| f.path == "egen.txt"), "the file is gone");
}

/// The owner has given a file new letters and not committed it. Nothing is wrong with the names.
#[test]
fn new_letters_that_the_owner_has_staged_wait_for_a_commit() {
    for goes_on in [false, true] {
        let e = pc();
        put(&e.dir, "egen.txt", "trådens\n");
        if goes_on {
            put(&e.repo, "projektet.txt", "går vidare\n");
            e.commit(&e.repo, "projektet går vidare");
        }
        git(&e.repo, &["mv", "egen.txt", "Egen.txt"]);
        e.refused("osparade ändringar i egen.txt");
    }
}

/// Git then keeps whole folders as one name in the index, and tells of it each time it has to open them.
#[test]
fn a_thread_that_has_only_some_folders_on_disk_can_be_read_and_merged() {
    let e = pc();
    put(&e.dir, "stor/x.txt", "x\n");
    e.commit(&e.dir, "en mapp till");
    git(&e.dir, &["sparse-checkout", "set", "--cone", "--sparse-index", "app"]);
    assert!(!e.dir.join("stor").exists());
    put(&e.dir, "app/räkna.txt", "trådens\n");
    let mut shown = e.looked().files;
    shown.sort();
    assert_eq!(shown, ["app/räkna.txt", "stor/x.txt"]);
    assert_eq!(e.merge().unwrap(), "main");
    assert_eq!((text(&e.repo.join("app/räkna.txt")), text(&e.repo.join("stor/x.txt"))), ("trådens\n".into(), "x\n".into()));
}

/// The project has one of the thread's changes already, and the owner goes on with that file.
#[test]
fn an_unsaved_file_that_a_merge_does_not_touch_is_in_nobodys_way() {
    let e = pc();
    e.work();
    put(&e.repo, "app/ny fil ö.txt", "ny\n");
    e.commit(&e.repo, "samma fil");
    put(&e.repo, "app/ny fil ö.txt", "ägaren går vidare\n");
    assert_eq!(e.merge().unwrap(), "main");
    assert_eq!(text(&e.repo.join("app/ny fil ö.txt")), "ägaren går vidare\n");
    assert_eq!(text(&e.repo.join("nytt namn.txt")), "rad 1\nrad 2\nrad 3\nrad 4\n");
}

#[test]
fn read_only_files_can_be_changed_and_come_back() {
    let e = pc();
    e.work();
    for path in ["app/räkna.txt", "app/ny fil ö.txt"] {
        let mut rights = fs::metadata(e.dir.join(path)).unwrap().permissions();
        rights.set_readonly(true);
        fs::set_permissions(e.dir.join(path), rights).unwrap();
    }
    let before = files(&e.dir);
    let saved = e.discard().unwrap();
    e.undo(&saved).unwrap();
    assert_eq!(files(&e.dir), before);
    e.merge().unwrap();
}

/// Nothing of ours stays behind when all went well.
#[test]
fn finished_changes_leave_no_copies() {
    let e = pc();
    e.work();
    let saved = e.discard().unwrap();
    e.undo(&saved).unwrap();
    e.merge().unwrap();
    for dir in [e.data.join("worktrees").join(&e.id), e.repo.join(".git")] {
        let left: Vec<_> = fs::read_dir(dir).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.starts_with(".change-") || n.starts_with("anton-") || n.contains(".anton")).collect();
        assert!(left.is_empty(), "{left:?}");
    }
}
