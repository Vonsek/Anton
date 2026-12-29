//! What a discard moves aside is the only copy of some files. It stays, or the owner is told what is missing.
use super::orphans::cut_when;
use super::safety::{link, new_thread, pc, plain};
use super::*;

/// A thread with two things that Git was told to ignore, and an edit.
fn with_ignored() -> Env {
    let e = pc();
    put(&e.dir, ".gitignore", "node_modules/\n.env.local\n");
    put(&e.dir, "node_modules/paket/index.js", "1\n");
    put(&e.dir, ".env.local", "hemligt\n");
    put(&e.dir, "app/räkna.txt", "trådens\n");
    e
}

fn stamp(saved: &str) -> &str {
    saved.rsplit('/').next().unwrap()
}

fn group(e: &Env) -> PathBuf {
    e.data.join("worktrees").join(&e.id)
}

fn folder(e: &Env, saved: &str) -> PathBuf {
    group(e).join(format!(".change-{}", stamp(saved)))
}

fn without<T>(mut all: BTreeMap<String, T>, gone: &[&str]) -> BTreeMap<String, T> {
    all.retain(|name, _| !gone.iter().any(|g| name.starts_with(g)));
    all
}

/// The same discard, as if it was made so many days ago. Returns its new name.
fn age(e: &Env, saved: &str, days: i64) -> String {
    let then = (stamp(saved).parse::<i64>().unwrap() - days * 24 * 3600 * 1000).to_string();
    let aged = saved.replace(stamp(saved), &then);
    let done = folder(e, saved).join("done.json");
    fs::write(&done, fs::read_to_string(&done).unwrap().replace(stamp(saved), &then)).unwrap();
    fs::rename(folder(e, saved), folder(e, &aged)).unwrap();
    git(&e.repo, &["update-ref", &aged, saved]);
    git(&e.repo, &["update-ref", "-d", saved]);
    aged
}

/// The day as it is written for the owner.
fn day(stamp: &str) -> String {
    chrono::DateTime::from_timestamp_millis(stamp.parse().unwrap()).unwrap().with_timezone(&chrono::Local).format("%Y-%m-%d").to_string()
}

#[test]
fn undo_names_what_was_deleted_by_hand() {
    let e = with_ignored();
    let before = plain(&e.dir);
    let saved = e.discard().unwrap();
    fs::remove_dir_all(folder(&e, &saved)).unwrap();
    e.undo(&saved).unwrap();
    assert_eq!(plain(&e.dir), without(before, &["node_modules/", ".env.local"]));
    let said = note(&e.store, &e.id).expect("the owner is not told that files are missing");
    assert!(said.contains("node_modules") && said.contains(".env.local"), "{said}");
}

/// A discard from before Anton remembered the names, or one that was cut off and finished later.
#[test]
fn undo_says_that_files_can_be_missing_when_nobody_knows_which() {
    let e = with_ignored();
    let saved = e.discard().unwrap();
    let key = kept_key(&e.id, stamp(&saved));
    assert_eq!(e.store.get_meta(&key).as_deref(), Some(r#"[".env.local","node_modules"]"#));
    e.store.set_meta(&key, "").unwrap();
    fs::remove_dir_all(folder(&e, &saved)).unwrap();
    e.undo(&saved).unwrap();
    let said = note(&e.store, &e.id).expect("the owner is not told that files can be missing");
    assert!(said.contains("Därför kan något saknas"), "{said}");
    assert_eq!(e.store.get_meta(&key), None, "it is remembered for good");
}

#[test]
fn undo_is_silent_when_nothing_is_missing() {
    let e = pc();
    // Everything in this discard is in Git too.
    e.work();
    let saved = e.discard().unwrap();
    fs::remove_dir_all(folder(&e, &saved)).unwrap();
    e.undo(&saved).unwrap();
    assert_eq!((e.load().files.len(), note(&e.store, &e.id)), (5, None));
}

/// The project ignores it as well now, and it has been installed since the copy was removed.
#[test]
fn what_is_there_again_is_not_named_as_missing() {
    let e = with_ignored();
    let saved = e.discard().unwrap();
    fs::remove_dir_all(folder(&e, &saved).join("old")).unwrap();
    put(&e.repo.join(".git"), "info/exclude", "node_modules/\n");
    put(&e.dir, "node_modules/paket/index.js", "2\n");
    e.undo(&saved).unwrap();
    assert_eq!(text(&e.dir.join("node_modules/paket/index.js")), "2\n");
    let said = note(&e.store, &e.id).unwrap();
    assert!(said.contains(".env.local") && !said.contains("node_modules"), "{said}");
}

/// The project ignores it as well now, so the owner sees no change in the thread.
#[test]
fn undo_names_an_ignored_file_that_is_there_again() {
    let e = with_ignored();
    let before = files(&e.dir);
    let saved = e.discard().unwrap();
    put(&e.repo.join(".git"), "info/exclude", "node_modules/\n");
    put(&e.dir, "node_modules/paket/index.js", "2\n");
    let now = state(&e.dir);
    let why = e.undo(&saved).unwrap_err().to_string();
    assert!(why.starts_with("node_modules är i vägen"), "{why}");
    assert!(state(&e.dir) == now, "a refused undo changed something");
    fs::remove_dir_all(e.dir.join("node_modules")).unwrap();
    e.undo(&saved).unwrap();
    assert_eq!(files(&e.dir), before);
}

/// The file went aside, was written again, and then went along with the rest of its folder.
#[test]
fn a_file_that_is_written_again_during_a_discard_is_kept_and_named() {
    let e = pc();
    put(&e.dir, ".gitignore", "node_modules/\n");
    put(&e.dir, "webb/sida.html", "trådens\n");
    put(&e.dir, "webb/node_modules/a.js", "1\n");
    let before = files(&e.dir);
    let (page, mut saves) = (e.dir.join("webb/sida.html"), true);
    swap::STEP.set(Some(Box::new(move || if saves && !exists(&page) && page.with_file_name("node_modules").is_dir() {
        saves = false;
        fs::write(&page, "senare\n").unwrap();
    })));
    let saved = e.discard();
    swap::STEP.set(None);
    let saved = saved.unwrap();
    assert!(!exists(&e.dir.join("webb")), "it did not go along");
    e.undo(&saved).unwrap();
    assert_eq!(files(&e.dir), before);
    let said = note(&e.store, &e.id).expect("the owner is not told");
    let place = Path::new(said.strip_prefix("webb/sida.html sparades igen medan ändringarna togs bort. Den senare versionen finns i ").expect(&said));
    assert_eq!(text(&place.join("webb/sida.html")), "senare\n");
    assert!(text(&place.with_file_name("LÄS MIG.txt")).contains("Räkna rätt"));
}

/// Git does not see it, so the owner cannot either in what has changed.
#[test]
fn an_empty_folder_with_the_same_name_does_not_stop_undo() {
    let e = with_ignored();
    let before = files(&e.dir);
    let saved = e.discard().unwrap();
    fs::create_dir_all(e.dir.join("node_modules/paket/tom")).unwrap();
    e.undo(&saved).unwrap();
    assert_eq!((files(&e.dir), note(&e.store, &e.id)), (before, None));
}

#[test]
fn undo_works_when_part_of_it_was_deleted() {
    let e = with_ignored();
    let before = files(&e.dir);
    let saved = e.discard().unwrap();
    // The largest one, which somebody who needs room finds first.
    let largest = fs::read_dir(folder(&e, &saved).join("old")).unwrap().map(|f| f.unwrap().path()).find(|f| f.join("paket/index.js").is_file()).unwrap();
    fs::remove_dir_all(largest).unwrap();
    e.undo(&saved).unwrap();
    assert_eq!(files(&e.dir), without(before, &["node_modules/"]));
    let said = note(&e.store, &e.id).expect("the owner is not told that files are missing");
    assert!(said.contains("node_modules") && !said.contains(".env.local"), "{said}");
    assert!(e.load().undo.is_none() && e.undo(&saved).is_err(), "it can be undone twice");
}

/// Git lists such folders as new although there is nothing new in them.
#[test]
fn a_folder_with_only_ignored_files_stays() {
    let e = pc();
    put(&e.repo.join(".git"), "info/exclude", "*.log\n");
    put(&e.dir, "loggar/idag.log", "x\n");
    put(&e.dir, "blandat/idag.log", "x\n");
    put(&e.dir, "blandat/ny.txt", "ny\n");
    fs::create_dir(e.dir.join("tom")).unwrap();
    let before = files(&e.dir);
    let saved = e.discard().unwrap();
    assert_eq!(files(&e.dir), without(before.clone(), &["blandat/ny.txt"]));
    assert!(e.dir.join("tom").is_dir(), "an empty folder was moved away");
    e.undo(&saved).unwrap();
    assert_eq!(files(&e.dir), before);
}

/// Git follows a link to see whether anything is new behind it, and never comes back from this one.
#[test]
fn a_link_that_leads_back_to_its_own_folder_does_not_stop_a_discard() {
    let e = pc();
    put(&e.repo.join(".git"), "info/exclude", "*.log\n");
    put(&e.dir, "runt/idag.log", "x\n");
    link(&e.dir.join("runt"), &e.dir.join("runt/igen"));
    put(&e.dir, "blandat/idag.log", "x\n");
    put(&e.dir, "ny.txt", "ny\n");
    let saved = e.discard().unwrap();
    // A folder with a link in it goes as a whole.
    assert!(!exists(&e.dir.join("runt")) && !exists(&e.dir.join("ny.txt")) && e.dir.join("blandat/idag.log").is_file());
    e.undo(&saved).unwrap();
    assert!(is_link(&e.dir.join("runt/igen")) && e.dir.join("runt/idag.log").is_file() && e.dir.join("ny.txt").is_file());
}

#[test]
fn what_was_moved_aside_has_its_own_name_and_a_note() {
    let e = with_ignored();
    let saved = e.discard().unwrap();
    let folder = folder(&e, &saved);
    for path in ["node_modules/paket/index.js", ".env.local", "app/räkna.txt"] {
        assert!(folder.join("old").join(path).is_file(), "{path} is not under its own name: {:?}", files(&folder).keys());
    }
    let said = text(&folder.join("LÄS MIG.txt"));
    for part in ["Räkna rätt", &day(stamp(&saved)), "Ångra"] { assert!(said.contains(part), "{part} is missing: {said}"); }
}

/// The file of its own goes first, and then the rest of the folder needs another name.
#[test]
fn what_is_left_of_a_new_folder_gets_a_name_beside_it() {
    let e = pc();
    put(&e.dir, ".gitignore", "node_modules/\n");
    put(&e.dir, "webb/sida.html", "ny\n");
    put(&e.dir, "webb/node_modules/a.js", "1\n");
    let saved = e.discard().unwrap();
    let old = files(&folder(&e, &saved).join("old"));
    assert_eq!(old.keys().collect::<Vec<_>>(), [".gitignore", "webb (2)/node_modules/a.js", "webb/sida.html"]);
}

#[test]
fn no_two_things_get_one_name_in_the_folder() {
    let mut shelf = Shelf::default();
    let mut place = |path: &str| shelf.place(path);
    assert_eq!(place("app/räkna.txt"), "app/räkna.txt");
    assert_eq!(place("app/ny.txt"), "app/ny.txt");
    assert_eq!(place("app"), "app (2)");
    assert_eq!(place("app"), "app (3)");
    // Windows takes these for one.
    assert_eq!((place("Öl.txt"), place("öl.txt")), ("Öl.txt".into(), "öl.txt (2)".into()));
    // Nothing may end up inside something that was moved.
    assert_eq!((place("a"), place("a/b"), place("a/c")), ("a".into(), "a (2)/b".into(), "a (2)/c".into()));
    // A change that goes back uses names like this one.
    assert_eq!((place("Back-1/x.txt"), place("back-up.txt")), ("Back-1 (2)/x.txt".into(), "back-up.txt".into()));
    // Git gets one name on each line.
    assert_eq!(place("två\nrader"), "två rader");
}

/// Git cannot give back these bytes, only the lines, so a merge leaves them in the project's Git folder.
#[test]
fn what_a_merge_keeps_has_a_note_too() {
    let mut e = pc();
    put(&e.repo, "bland.txt", "a\nb\n");
    e.commit(&e.repo, "bland");
    new_thread(&mut e);
    put(&e.repo, "bland.txt", "a\r\nb\n");
    put(&e.dir, "bland.txt", "a\nb\nc\n");
    e.merge().unwrap();
    let kept: BTreeMap<_, _> = files(&e.repo.join(".git")).into_iter().filter(|(name, _)| name.starts_with("anton-")).collect();
    let find = |end: &str| kept.iter().find(|(name, _)| name.ends_with(end)).unwrap_or_else(|| panic!("no {end}: {:?}", kept.keys())).1;
    assert_eq!(find("/old/bland.txt"), b"a\r\nb\n");
    assert!(String::from_utf8_lossy(find("/LÄS MIG.txt")).contains("Senare"));
}

/// An update can come between a change that was cut off and its repair.
#[test]
fn a_journal_from_an_older_version_can_still_be_read() {
    let e = with_ignored();
    let before = files(&e.dir);
    let at = e.dir.join("app/räkna.txt");
    cut_when(move || !exists(&at), || e.discard().map(drop));
    let journal = fs::read_dir(group(&e)).unwrap().map(|f| f.unwrap().path().join("journal.json")).find(|f| f.is_file()).unwrap();
    let mut fields: serde_json::Map<String, Value> = serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
    for new in ["title", "tidied", "listed"] { assert!(fields.remove(new).is_some(), "{new}"); }
    fs::write(&journal, json!(fields).to_string()).unwrap();
    assert!(mend(&e.store, &e.data, &e.id));
    assert_eq!((files(&e.dir), note(&e.store, &e.id)), (before, None));
}

/// Somebody went on by hand after a cut, so the repair touches nothing and keeps the older versions.
#[test]
fn what_a_repair_leaves_has_a_note_too() {
    let e = with_ignored();
    let at = e.dir.join("app/räkna.txt");
    cut_when(move || !exists(&at), || e.discard().map(drop));
    let index = PathBuf::from(git(&e.dir, &["rev-parse", "--path-format=absolute", "--git-path", "index"]));
    fs::remove_file(index.with_extension("lock")).unwrap();
    git(&e.dir, &["reset", "-q", "--hard"]);
    put(&e.dir, "app/räkna.txt", "senare\n");
    e.commit(&e.dir, "senare");
    assert!(mend(&e.store, &e.data, &e.id));
    let left = fs::read_dir(group(&e)).unwrap().map(|f| f.unwrap().path()).find(|f| f.join("left.json").is_file()).unwrap();
    assert_eq!(text(&left.join("old/app/räkna.txt")), "trådens\n");
    let said = text(&left.join("LÄS MIG.txt"));
    let stamp = left.file_name().unwrap().to_str().unwrap().trim_start_matches(".change-").to_owned();
    for part in ["Räkna rätt", &day(&stamp)] { assert!(said.contains(part), "{part} is missing: {said}"); }
}

#[test]
fn after_a_month_only_what_can_be_made_again_is_removed() {
    let e = with_ignored();
    // Git cannot give back these bytes, only the lines.
    put(&e.dir, "bland.txt", "a\r\nb\n");
    let (before, exact) = (plain(&e.dir), files(&e.dir));
    let saved = e.discard().unwrap();
    let young = files(&folder(&e, &saved));
    tidy_old(&e.store, &e.data, || false);
    assert!(files(&folder(&e, &saved)) == young, "it is not a month old");

    let aged = age(&e, &saved, 40);
    // Nobody has decided about this one yet, and it is even older.
    let left = group(&e).join(".change-1000");
    put(&left, "left.json", "{}");
    put(&left, "old/node_modules/a.js", "1\n");
    let undecided = files(&left);

    tidy_old(&e.store, &e.data, || false);
    assert!(files(&left) == undecided, "it removed what the owner has to decide about");
    let rest = files(&folder(&e, &aged));
    assert!(!rest.keys().any(|name| name.ends_with("index.js")), "node_modules is still there: {:?}", rest.keys());
    assert!(!rest.values().any(|bytes| bytes == "trådens\n".as_bytes()), "Git has this one: {:?}", rest.keys());
    for path in [".env.local", "bland.txt"] { assert!(rest.values().any(|bytes| *bytes == exact[path]), "{path} is gone: {:?}", rest.keys()); }

    e.undo(&aged).unwrap();
    assert_eq!(plain(&e.dir), without(before, &["node_modules/"]));
    for path in [".env.local", "bland.txt"] { assert_eq!(files(&e.dir)[path], exact[path], "{path}"); }
    let said = note(&e.store, &e.id).expect("the owner is not told that files are missing");
    assert!(said.contains("node_modules") && !said.contains(".env.local"), "{said}");
}

/// Somebody can have named a folder like that and told Git to ignore it. Then it is the only copy.
#[test]
fn a_folder_is_only_removed_when_it_shows_that_a_program_made_it() {
    let mut e = pc();
    for dir in ["a", "b"] { put(&e.repo, &format!("{dir}/kod.txt"), "kod\n"); }
    e.commit(&e.repo, "två delar");
    new_thread(&mut e);
    put(&e.dir, ".gitignore", "target/\nvenv/\n.venv/\n__pycache__/\n");
    for path in ["a/target/CACHEDIR.TAG", "a/target/x.exe", "a/venv/pyvenv.cfg", "a/__pycache__/x.pyc", "b/target/mål.txt", "b/venv/anteckning.txt", "b/.venv/x.txt"] {
        put(&e.dir, path, "x\n");
    }
    let before = plain(&e.dir);
    let aged = age(&e, &e.discard().unwrap(), 31);
    tidy_old(&e.store, &e.data, || false);
    let rest: Vec<String> = files(&folder(&e, &aged).join("old")).into_keys().collect();
    assert_eq!(rest, ["b/.venv/x.txt", "b/target/mål.txt", "b/venv/anteckning.txt"]);
    // Once is enough.
    assert!(swap::aside::aged(&group(&e)).is_empty());
    e.undo(&aged).unwrap();
    assert_eq!(plain(&e.dir), without(before, &["a/target/", "a/venv/", "a/__pycache__/"]));
    let said = note(&e.store, &e.id).unwrap();
    for path in ["a/target", "a/venv", "a/__pycache__"] { assert!(said.contains(path), "{said}"); }
}

/// Git may let go of the files then, so nothing here can be had again.
#[test]
fn nothing_is_removed_when_git_does_not_have_the_discard() {
    let e = with_ignored();
    let aged = age(&e, &e.discard().unwrap(), 40);
    git(&e.repo, &["update-ref", "-d", &aged]);
    let all = files(&folder(&e, &aged));
    tidy_old(&e.store, &e.data, || false);
    assert!(files(&folder(&e, &aged)) == all, "it removed the only copy");
}

/// Anton can run for months without a new start.
#[test]
fn a_discard_tidies_the_ones_that_are_a_month_old() {
    let e = with_ignored();
    let aged = age(&e, &e.discard().unwrap(), 40);
    put(&e.dir, "app/räkna.txt", "nytt försök\n");
    e.discard().unwrap();
    let rest: Vec<String> = files(&folder(&e, &aged).join("old")).into_keys().collect();
    assert_eq!(rest, [".env.local"]);
}

/// Half a folder would come back at an undo, and nobody would see that it is not whole.
#[cfg(windows)]
#[test]
fn a_folder_in_use_is_not_removed_in_part() {
    use std::os::windows::fs::OpenOptionsExt;
    let e = with_ignored();
    put(&e.dir, "node_modules/annat/index.js", "2\n");
    let aged = age(&e, &e.discard().unwrap(), 40);
    let old = folder(&e, &aged).join("old");
    let all = files(&old);
    let held = fs::OpenOptions::new().read(true).share_mode(1).open(old.join("node_modules/paket/index.js")).unwrap();
    tidy_old(&e.store, &e.data, || false);
    assert!(files(&old) == all, "{:?}", files(&old).keys());
    drop(held);
    tidy_old(&e.store, &e.data, || false);
    assert_eq!(files(&old).into_keys().collect::<Vec<_>>(), [".env.local"]);
}

/// The new files in the folder are moved aside one by one, and the rest of it as a whole. On the way
/// back the first of them made the folder, and then there was no room for the rest.
#[test]
fn a_new_folder_with_ignored_files_in_it_comes_back() {
    for by_the_project in [false, true] {
        let e = pc();
        if by_the_project { put(&e.repo.join(".git"), "info/exclude", "node_modules/\n"); } else { put(&e.dir, ".gitignore", "node_modules/\n"); }
        put(&e.dir, "webb/sida.html", "ny\n");
        put(&e.dir, "webb/node_modules/a.js", "1\n");
        let before = files(&e.dir);
        let saved = e.discard().unwrap();
        e.undo(&saved).unwrap();
        assert_eq!(files(&e.dir), before, "ignored by the project: {by_the_project}");
    }
}
