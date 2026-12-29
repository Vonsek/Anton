//! Names in other letters. Windows takes Ö and ö for the same, Git only A and a.
use super::safety::{new_thread, pc, plain};
use super::*;

const PLAN: &str = "ett\ntvå\ntre\nfyra\nfem\nsex\n";

/// A thread in a project with names that Git and Windows compare differently.
fn swedish() -> Env {
    let mut e = pc();
    put(&e.repo, ".gitignore", "*.log\n");
    for path in ["Översikt.txt", "Åtgärder/plan.txt", "Åtgärder/kör.sh", "Åtgärder/spårad.log", "src/Öppna.cs", "Résumé.txt", "Дом/план.txt"] {
        put(&e.repo, path, format!("{path}\n{PLAN}"));
    }
    git(&e.repo, &["add", "-f", "."]);
    git(&e.repo, &["update-index", "--chmod=+x", "Åtgärder/kör.sh"]);
    git(&e.repo, &["commit", "-q", "-m", "svenska"]);
    new_thread(&mut e);
    e
}

/// The way every program but Git does it, and without a word to Git.
fn rename(dir: &Path, from: &str, to: &str) {
    fs::rename(dir.join(from), dir.join("tillfällig")).unwrap();
    fs::rename(dir.join("tillfällig"), dir.join(to)).unwrap();
}

/// Everything but the file that Git is told to ignore.
fn known(dir: &Path) -> BTreeMap<String, String> {
    plain(dir).into_iter().filter(|(name, _)| !name.ends_with("bygge.log")).collect()
}

/// Discards, undoes and merges. After each step both folders must be exactly what Git says they are.
fn there_and_back(e: &Env, renamed: &[&str]) {
    let (before, start) = (files(&e.dir), known(&e.dir));
    let status = |dir: &Path| git(dir, &["status", "--porcelain"]);
    let seen = e.load();
    let (mut shown, mut expected) = (seen.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), renamed.to_vec());
    shown.sort_unstable();
    expected.sort_unstable();
    assert_eq!(shown, expected);
    assert!(seen.files.iter().all(|f| f.kind == Kind::Renamed), "{:?}", seen.files);

    let saved = e.discard().unwrap();
    assert_eq!(known(&e.dir), known(&e.repo), "the thread is not back at the start");
    assert_eq!(status(&e.dir), "");
    assert!(e.load().files.is_empty());
    let log = |dir: &Path| plain(dir).into_iter().find(|(name, _)| name.ends_with("bygge.log"));
    assert_eq!(log(&e.dir).map(|l| l.1), before.iter().find(|(name, _)| name.ends_with("bygge.log")).map(|l| String::from_utf8_lossy(l.1).into_owned()));

    e.undo(&saved).unwrap();
    assert_eq!(files(&e.dir), before, "undo did not bring everything back");

    assert_eq!(e.merge().unwrap(), "main");
    assert_eq!(known(&e.repo), start);
    assert_eq!((status(&e.repo), status(&e.dir)), Default::default());
    assert!(git(&e.repo, &["-c", "core.quotepath=false", "ls-files", "-s"]).lines().any(|l| l.starts_with("100755 ") && l.ends_with("/kör.sh")), "the script cannot be run any more");
    assert!(e.load().files.is_empty());
}

#[test]
fn a_file_renamed_by_letters_alone_can_be_discarded_undone_and_merged() {
    let e = swedish();
    for (from, to) in [("Översikt.txt", "översikt.txt"), ("src/Öppna.cs", "src/öppna.cs"), ("Résumé.txt", "RÉSUMÉ.txt")] { rename(&e.dir, from, to); }
    there_and_back(&e, &["översikt.txt", "src/öppna.cs", "RÉSUMÉ.txt"]);
}

#[test]
fn a_file_renamed_by_letters_and_edited_can_be_discarded_undone_and_merged() {
    let e = swedish();
    rename(&e.dir, "Översikt.txt", "översikt.txt");
    put(&e.dir, "översikt.txt", format!("Översikt.txt\n{PLAN}trådens\n"));
    there_and_back(&e, &["översikt.txt"]);
}

#[test]
fn a_folder_renamed_by_letters_alone_can_be_discarded_undone_and_merged() {
    let e = swedish();
    rename(&e.dir, "Åtgärder", "åtgärder");
    rename(&e.dir, "Дом", "дом");
    // Git ignores this one by its new name, although it knows the old one.
    there_and_back(&e, &["åtgärder/plan.txt", "åtgärder/kör.sh", "åtgärder/spårad.log", "дом/план.txt"]);
}

/// The ignored file keeps the folder, and its old name, from going away.
#[test]
fn a_folder_with_an_ignored_file_gets_its_new_letters_everywhere() {
    let e = swedish();
    for dir in [&e.repo, &e.dir] { put(dir, "Åtgärder/bygge.log", "bara här\n"); }
    for (from, to) in [("Åtgärder", "tillfällig"), ("tillfällig", "åtgärder")] { git(&e.dir, &["mv", from, to]); }
    there_and_back(&e, &["åtgärder/plan.txt", "åtgärder/kör.sh", "åtgärder/spårad.log"]);
    assert_eq!(text(&e.repo.join("åtgärder/bygge.log")), "bara här\n");
}

/// `git add -A` puts both names of a folder in the index, because Git does not see that they are one.
#[test]
fn a_rename_that_git_has_committed_as_a_second_file_is_still_one_file() {
    let e = swedish();
    rename(&e.dir, "Översikt.txt", "översikt.txt");
    rename(&e.dir, "Åtgärder", "åtgärder");
    git(&e.dir, &["add", "-A", "-f"]);
    git(&e.dir, &["update-index", "--chmod=+x", "åtgärder/kör.sh"]);
    git(&e.dir, &["commit", "-q", "-m", "båda"]);
    assert!(git(&e.dir, &["-c", "core.quotepath=false", "ls-files"]).contains("Åtgärder/plan.txt"));
    there_and_back(&e, &["översikt.txt", "åtgärder/plan.txt", "åtgärder/kör.sh", "åtgärder/spårad.log"]);
}

/// The project and the thread each have a new one. Git has both, but there is only room for one here.
#[test]
fn two_names_that_are_one_on_this_disk_are_never_merged() {
    let e = swedish();
    for (project, thread) in [("Öl/a.txt", "öl/b.txt"), ("Läs.txt", "läs.txt"), ("Readme.md", "README.md")] {
        put(&e.repo, project, "projektets\n");
        put(&e.dir, thread, "trådens\n");
        e.commit(&e.repo, project);
        let part = |path: &str| path.split('/').next().unwrap().to_owned();
        e.refused(&format!("{}, {} är olika namn i git men samma på den här datorn", part(project), part(thread)));
        // What the message says to do.
        let free = format!("fri {}", part(thread));
        fs::rename(e.dir.join(part(thread)), e.dir.join(&free)).unwrap();
        assert_eq!(e.merge().unwrap(), "main", "{project}");
        assert_eq!(text(&e.repo.join(project)), "projektets\n");
        assert_eq!(git(&e.repo, &["status", "--porcelain"]), "");
    }
    // Git knows that these two are one folder.
    put(&e.repo, "Docs/a.txt", "projektets\n");
    e.commit(&e.repo, "Docs");
    put(&e.dir, "docs/b.txt", "trådens\n");
    e.merge().unwrap();
    assert_eq!((text(&e.repo.join("Docs/a.txt")), text(&e.repo.join("Docs/b.txt"))), ("projektets\n".into(), "trådens\n".into()));
    assert_eq!(git(&e.repo, &["status", "--porcelain"]), "");
}

/// A project made on Linux can have a folder in two spellings from the start. That is no work of the thread's.
#[test]
fn a_folder_that_the_project_spells_in_two_ways_loses_nothing() {
    let mut e = pc();
    let object = git(&e.repo, &["rev-parse", "main:egen.txt"]);
    for path in ["Öppna/x.txt", "öppna/y.txt", "Src/x.txt", "src/y.txt"] {
        git(&e.repo, &["update-index", "--add", "--cacheinfo", &format!("100644,{object},{path}")]);
    }
    git(&e.repo, &["commit", "-q", "-m", "från Linux"]);
    git(&e.repo, &["reset", "-q", "--hard"]);
    new_thread(&mut e);
    let start = files(&e.dir);
    assert_eq!(start.len(), 9, "{:?}", start.keys());
    assert!(e.load().files.is_empty(), "a new thread has changes: {:?}", e.load().files);
    put(&e.dir, "egen.txt", "trådens\n");
    put(&e.dir, "ny.txt", "ny\n");
    let before = files(&e.dir);
    let saved = e.discard().unwrap();
    assert_eq!(files(&e.dir), start, "files that the thread never touched are gone");
    e.undo(&saved).unwrap();
    assert_eq!(files(&e.dir), before);
    e.merge().unwrap();
    assert_eq!(plain(&e.repo), plain(&e.dir));
}

/// Then only one of them is on disk, and the other looks as if the thread had written over it.
#[test]
fn two_files_of_the_project_that_are_one_on_this_disk_are_not_mixed_up() {
    for same in [true, false] {
        let mut e = pc();
        for (path, from) in [("Öl.txt", "egen.txt"), ("öl.txt", if same { "egen.txt" } else { "gammal fil.txt" })] {
            let object = git(&e.repo, &["rev-parse", &format!("main:{from}")]);
            git(&e.repo, &["update-index", "--add", "--cacheinfo", &format!("100644,{object},{path}")]);
        }
        git(&e.repo, &["commit", "-q", "-m", "från Linux"]);
        git(&e.repo, &["reset", "-q", "--hard"]);
        new_thread(&mut e);
        put(&e.dir, "app/räkna.txt", "trådens\n");
        if same {
            e.merge().unwrap();
            assert_eq!(text(&e.repo.join("app/räkna.txt")), "trådens\n");
            continue;
        }
        let why = "är olika namn i git men samma på den här datorn";
        e.refused(why);
        let before = state(&e.dir);
        let error = e.discard().unwrap_err().to_string();
        assert!(error.contains(why) && error.contains("Öl.txt") && error.contains("öl.txt"), "{error}");
        assert!(state(&e.dir) == before, "a refused discard changed something");
    }
}

/// Windows does not rename a folder while a program has a file open in it.
#[cfg(windows)]
#[test]
fn a_folder_in_use_keeps_its_letters_only_when_git_still_finds_it() {
    use std::os::windows::fs::OpenOptionsExt;
    let e = swedish();
    let hold = |path: &str| {
        put(&e.repo, path, "kör\n");
        fs::OpenOptions::new().read(true).share_mode(1).open(e.repo.join(path)).unwrap()
    };
    rename(&e.dir, "Åtgärder", "åtgärder");
    let held = hold("Åtgärder/bygge.log");
    e.refused("använder filer i mappen");
    drop(held);
    e.merge().unwrap();
    assert_eq!(known(&e.repo), known(&e.dir));

    for (from, to) in [("app", "tillfällig"), ("tillfällig", "App")] { git(&e.dir, &["mv", from, to]); }
    let held = hold("app/bygge.log");
    e.merge().unwrap();
    drop(held);
    assert!(known(&e.repo).contains_key("app/räkna.txt"));
    assert_eq!(git(&e.repo, &["status", "--porcelain"]), "");
}

#[test]
fn only_the_disk_knows_what_a_file_is_called() {
    let tmp = tempfile::tempdir().unwrap();
    put(tmp.path(), "Åtgärder/Översikt.txt", "x");
    fs::hard_link(tmp.path().join("Åtgärder/Översikt.txt"), tmp.path().join("länk.txt")).unwrap();
    let disk = Disk::new(tmp.path()).unwrap();
    assert_eq!(disk.name("Åtgärder/Översikt.txt").as_deref(), Some("Åtgärder/Översikt.txt"));
    // On Windows and Mac, but not where the letters make two files.
    let other = disk.name("åtgärder/ÖVERSIKT.TXT");
    assert_eq!(other.is_some(), tmp.path().join("ÅTGÄRDER").exists());
    assert!(other.is_none_or(|name| name == "Åtgärder/Översikt.txt"));
    // A second name for the same content is another file.
    assert_eq!(disk.name("länk.txt").as_deref(), Some("länk.txt"));
    assert_eq!((disk.name("saknas.txt"), disk.name("Åtgärder/saknas")), (None, None));
}
