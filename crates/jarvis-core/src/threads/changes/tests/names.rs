//! Somebody else can take a name at any moment. Then it is theirs.
use super::power::{Small, FOUR, OLD};
use super::safety::cut;
use super::*;

const SAVED: &str = "sparat av ägaren";

/// On the way in, and on the way back after a refusal.
#[test]
fn a_file_saved_just_before_ours_takes_the_name_stays() {
    let small = Small::new(FOUR);
    for (path, back) in [("ny.txt", false), ("ändrad.txt", true)] {
        let ready = small.swap();
        if back { small.stop_at_the_end(); }
        let (at, aside) = (small.repo.join(path), ready.j.room.join("old"));
        let was = fs::read(&at).ok();
        // The last file that is moved aside. After that the names are free, and again when ours has gone back.
        let (name, last, mut free) = (at.clone(), small.repo.join("ändrad.txt"), !back);
        swap::STEP.set(Some(Box::new(move || {
            free |= fs::read_to_string(&name).is_ok_and(|now| now.starts_with("trådens"));
            if free && !exists(&name) && !exists(&last) { fs::write(&name, SAVED).unwrap(); }
        })));
        let result = ready.run(|_| Ok(()));
        swap::STEP.set(None);
        let why = format!("{:#}", result.unwrap_err());
        assert_eq!(fs::read_to_string(&at).unwrap(), SAVED, "{why}");
        assert!(why.contains(if back { path } else { "ändrats sedan du tittade" }), "{why}");
        if let Some(was) = was { assert!(files(&aside).values().any(|bytes| *bytes == was), "the version from before is gone: {why}"); }
        for (other, old, _) in FOUR.iter().filter(|f| f.0 != path) {
            assert_eq!(small.repo.join(other).exists().then(|| text(&small.repo.join(other))).as_deref(), *old, "{other}");
        }
    }
}

/// A virus scanner makes Anton wait for a folder, and meanwhile the owner saves a file with the same
/// name. Windows then puts the folder on top of the file without an error.
#[cfg(windows)]
#[test]
fn a_folder_never_replaces_a_file_saved_meanwhile() {
    use std::os::windows::fs::OpenOptionsExt;
    let small = Small::new(FOUR);
    for back in [false, true] {
        let mut ready = small.swap();
        let (at, aside) = (small.repo.join("node_modules"), ready.j.room.join("old/mapp"));
        let folder = Some(Held { file: aside.clone(), sha: String::new() });
        let path = "node_modules".to_owned();
        // As the last thing in an undo, and as the first when a discard goes back.
        let before = if back {
            put(&at, "server.js", "kör\n");
            small.stop_at_the_end();
            ready.j.moves.push(Move { path, oid: String::new(), put: None, keep: folder });
            small.repo.join("ny.txt")
        } else {
            put(&aside, "server.js", "kör\n");
            ready.j.moves.push(Move { path, oid: String::new(), put: folder, keep: None });
            ready.j.room.join("new/ändrad.txt")
        };
        let (scanner, scanned) = std::sync::mpsc::channel::<File>();
        let (inside, mut scanner, mut seen) = (aside.join("server.js"), Some(scanner), false);
        swap::STEP.set(Some(Box::new(move || {
            // When this one has come and gone, the folder is next.
            seen |= exists(&before);
            if !seen || exists(&before) { return; }
            if let Some(scanner) = scanner.take() { scanner.send(File::options().read(true).share_mode(1).open(&inside).unwrap()).unwrap(); }
        })));
        let name = at.clone();
        let owner = std::thread::spawn(move || {
            let Ok(held) = scanned.recv() else { return false };
            // Anton has seen that the name is free. If this is too early or too late it only refuses.
            std::thread::sleep(Duration::from_millis(150));
            fs::write(name, SAVED).unwrap();
            drop(held);
            true
        });
        let result = ready.run(|_| Ok(()));
        swap::STEP.set(None);
        assert!(owner.join().unwrap(), "the folder was never next");
        assert_eq!(fs::read_to_string(&at).unwrap_or_default(), SAVED, "the owner's file is gone, going back: {back}, {result:?}");
        assert!(result.is_err());
        assert_eq!(text(&aside.join("server.js")), "kör\n");
    }
}

#[test]
fn gits_lock_is_whole_or_not_there() {
    let small = Small::new(&[("ändrad.txt", Some(OLD), None)]);
    let (ready, meta) = (small.swap(), small.repo.join(".git"));
    let lock = meta.join("index.lock");
    let halves = || fs::read_dir(&meta).unwrap().filter(|f| f.as_ref().unwrap().file_name().to_string_lossy().contains("anton-lock")).count();
    // Somebody else's, which Git leaves empty while it works.
    File::create(&lock).unwrap();
    assert!(ready.lock().is_err());
    ready.unlock().unwrap();
    assert_eq!((fs::read_to_string(&lock).unwrap().as_str(), halves()), ("", 0));
    fs::remove_file(&lock).unwrap();
    ready.lock().unwrap();
    assert_eq!((fs::read_to_string(&lock).unwrap(), halves()), (format!("anton {}\n", ready.folder.display()), 0));
    ready.unlock().unwrap();
    assert!(!lock.exists());
    // A lock without Anton's mark would stay for good.
    for n in 1.. {
        let ready = small.swap();
        if cut(n, || ready.lock()).is_some() {
            assert!(n > 1, "it was never cut off");
            return;
        }
        assert_eq!(settle(&small.group, &swap::answered).unwrap(), Vec::<String>::new());
        assert_eq!((lock.exists(), halves()), (false, 0), "step {n}");
    }
}
