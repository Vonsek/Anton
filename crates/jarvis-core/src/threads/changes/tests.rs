//! Real, local repositories in a folder with spaces and Swedish letters.
use super::*;
use std::collections::BTreeMap;
use std::sync::Arc;

struct Env {
    data: PathBuf,
    repo: PathBuf,
    store: Store,
    id: String,
    /// The thread's own checkout.
    dir: PathBuf,
    /// Last, so the database is closed before its folder is removed.
    _tmp: tempfile::TempDir,
}

fn try_git(dir: &Path, args: &[&str]) -> std::process::Output {
    let mut c = Command::new("git");
    crate::providers::hide_window(&mut c);
    c.args(args).current_dir(dir).output().unwrap()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = try_git(dir, args);
    assert!(out.status.success(), "{args:?} {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim_end().to_owned()
}

/// The text whichever line endings Git gave it.
fn text(path: &Path) -> String {
    fs::read_to_string(path).unwrap().replace("\r\n", "\n")
}

fn put(dir: &Path, path: &str, text: impl AsRef<[u8]>) {
    let path = dir.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// Every file on disk except Git's own.
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.file_name().unwrap() == ".git" { continue; }
            if path.is_dir() { walk(root, &path, out); continue; }
            out.insert(path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"), fs::read(&path).unwrap());
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// Everything a refusal must leave alone.
fn state(dir: &Path) -> (String, String, String, BTreeMap<String, Vec<u8>>) {
    (git(dir, &["symbolic-ref", "HEAD"]), git(dir, &["for-each-ref"]), git(dir, &["status", "--porcelain"]), files(dir))
}

impl Env {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("Antons data åäö");
        let repo = tmp.path().join("Mitt projekt åäö");
        fs::create_dir_all(&data).unwrap();
        fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        // Bytes on disk are compared below, whatever the machine converts by default.
        for (key, value) in [("user.name", "Ägaren"), ("user.email", "owner@example.invalid"), ("core.autocrlf", "false"), ("commit.gpgsign", "false")] {
            git(&repo, &["config", key, value]);
        }
        put(&repo, "app/räkna.txt", "ett\ntvå\ntre\nfyra\nfem\n");
        put(&repo, "gammal fil.txt", "bort\n");
        put(&repo, "byt namn.txt", "rad 1\nrad 2\nrad 3\nrad 4\n");
        put(&repo, "bild.bin", [0u8, 1, 2, 3]);
        put(&repo, "egen.txt", "projektets\n");
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "first"]);
        let mut store = Store::open(&data.join("jarvis.db")).unwrap();
        let team = create(&mut store, &data, "Räkna rätt", repo.to_str()).unwrap();
        let me = store.member_by_name(&team.id, NAME).unwrap().unwrap();
        assert!(load(&store, &team.id).unwrap().is_none(), "there is nothing before the first turn");
        let workspace::Taken { dir, lock, .. } = workspace::acquire(&store, &data, &team, &me).unwrap();
        drop(lock);
        Env { _tmp: tmp, data, repo, store, id: team.id, dir }
    }

    fn commit(&self, dir: &Path, text: &str) {
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "-m", text]);
    }

    /// One commit, and then work that is not committed: edited, new, deleted, renamed and binary files.
    fn work(&self) {
        put(&self.dir, "app/räkna.txt", "ett\nTVÅ\ntre\nfyra\nfem\n");
        self.commit(&self.dir, "Trådens första");
        put(&self.dir, "app/räkna.txt", "ett\nTVÅ\ntre\nfyra\nfem\nsex\n");
        put(&self.dir, "app/ny fil ö.txt", "ny\n");
        fs::remove_file(self.dir.join("gammal fil.txt")).unwrap();
        fs::rename(self.dir.join("byt namn.txt"), self.dir.join("nytt namn.txt")).unwrap();
        put(&self.dir, "bild.bin", [0u8, 9, 9, 9, 9]);
    }

    fn load(&self) -> Changes {
        load(&self.store, &self.id).unwrap().unwrap()
    }

    /// What the owner sees. A thread in another state is refused before it is compared.
    fn looked(&self) -> Looked {
        load(&self.store, &self.id).ok().flatten().map_or(Looked { tree: String::new(), into: None, base: String::new(), files: Vec::new() }, |c| c.looked())
    }

    fn merge(&self) -> Result<String> {
        merge(&self.store, &self.data, &self.id, &self.looked(), false)
    }

    fn discard(&self) -> Result<String> {
        discard(&self.store, &self.data, &self.id, &self.looked())
    }

    fn undo(&self, saved: &str) -> Result<()> {
        undo(&self.store, &self.data, &self.id, saved)
    }

    fn status(&self, status: RunStatus) {
        let me = self.store.member_by_name(&self.id, NAME).unwrap().unwrap();
        self.store.update_runtime(&me.id, |rt| rt.status = status).unwrap();
    }

    fn refused(&self, why: &str) {
        let before = (state(&self.repo), state(&self.dir));
        let error = format!("{:#}", self.merge().expect_err("it merged"));
        assert!(error.contains(why), "{error}");
        let after = (state(&self.repo), state(&self.dir));
        assert!(before == after, "a refused merge changed something: {before:?} {after:?}");
    }
}

#[test]
fn looking_shows_committed_and_uncommitted_work_and_writes_nothing() {
    let e = Env::new();
    assert!(e.load().files.is_empty());
    e.work();
    let before = (state(&e.repo), state(&e.dir), git(&e.repo, &["count-objects", "-v"]));
    let index = e.load().git.places().unwrap().index;
    let bytes = fs::read(&index).unwrap();
    let seen = e.load();
    let file = |path: &str| seen.files.iter().find(|f| f.path == path).unwrap_or_else(|| panic!("{path} is missing: {:?}", seen.files));
    assert_eq!(seen.files.len(), 5, "{:?}", seen.files);
    let edited = file("app/räkna.txt");
    assert_eq!((edited.kind, edited.added, edited.removed, edited.binary), (Kind::Changed, 2, 1, false));
    assert_eq!((file("app/ny fil ö.txt").kind, file("gammal fil.txt").kind), (Kind::New, Kind::Deleted));
    let renamed = file("nytt namn.txt");
    assert_eq!((renamed.kind, renamed.old.as_deref()), (Kind::Renamed, Some("byt namn.txt")));
    assert!(file("bild.bin").binary && seen.diff(file("bild.bin")).unwrap().lines.is_empty());
    assert_eq!((seen.added, seen.removed, seen.into.as_deref(), seen.uncommitted), (3, 2, Some("main"), true));

    let diff = seen.diff(edited).unwrap();
    let shown: Vec<_> = diff.lines.iter().map(|l| (l.kind, l.old, l.new, l.text.as_str())).collect();
    use LineKind::*;
    assert_eq!(shown, [
        (Gap, None, None, ""), (Same, Some(1), Some(1), "ett"), (Removed, Some(2), None, "två"), (Added, None, Some(2), "TVÅ"),
        (Same, Some(3), Some(3), "tre"), (Same, Some(4), Some(4), "fyra"), (Same, Some(5), Some(5), "fem"), (Added, None, Some(6), "sex"),
    ]);
    assert!(!diff.cut);
    assert!(seen.diff(renamed).unwrap().lines.is_empty(), "a new name alone changes no lines");
    assert_eq!(seen.diff(file("gammal fil.txt")).unwrap().lines[1].kind, Removed);

    assert!(fs::read(&index).unwrap() == bytes, "looking changed the thread's index");
    assert_eq!((state(&e.repo), state(&e.dir), git(&e.repo, &["count-objects", "-v"])), before, "looking changed the repository");
}

#[test]
fn looking_never_runs_what_the_repository_names() {
    let e = Env::new();
    let mark = e.data.join("ran");
    let run = format!("echo x >>'{}'", mark.to_string_lossy().replace('\\', "/"));
    let hooks = e.repo.join(".git/hooks");
    for hook in ["post-index-change", "reference-transaction", "post-checkout", "pre-commit", "post-merge", "pre-merge-commit"] {
        put(&hooks, hook, format!("#!/bin/sh\n{run}\n"));
        #[cfg(unix)]
        fs::set_permissions(hooks.join(hook), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }
    for (key, value) in [
        ("filter.evil=x.clean", format!("{run}; cat")), ("filter.evil=x.smudge", format!("{run}; cat")), ("filter.evil=x.required", "true".into()),
        ("diff.external", run.clone()), ("diff.evil.textconv", format!("{run}; cat")), ("diff.evil.command", run.clone()),
        ("core.fsmonitor", run.clone()), ("hook.evil.event", "post-index-change".into()), ("hook.evil.command", run.clone()),
    ] {
        git(&e.repo, &["config", key, &value]);
    }
    put(&e.dir, ".gitattributes", "*.txt filter=evil=x diff=evil\n");
    // The same size, so Git has to read the content to notice the edit.
    put(&e.dir, "app/räkna.txt", "ett\nTVÅ\ntre\nfyra\nfem\n");
    fs::remove_file(&mark).ok();
    let seen = e.load();
    for file in &seen.files {
        seen.diff(file).unwrap();
    }
    assert_eq!(seen.files.len(), 2);
    assert!(!mark.exists(), "looking ran a program from the repository");
    // The traps work: ordinary Git commands walk into them.
    try_git(&e.dir, &["status"]);
    assert!(mark.exists(), "the test proves nothing");
}

#[test]
fn merge_brings_all_work_into_the_projects_branch_and_keeps_unrelated_edits() {
    let e = Env::new();
    let hook = "#!/bin/sh\necho x >>\"$(git rev-parse --git-common-dir)/ran\"\nexit 1\n";
    for name in ["pre-commit", "pre-merge-commit", "post-merge", "commit-msg", "post-checkout", "reference-transaction"] {
        put(&e.repo.join(".git/hooks"), name, hook);
        #[cfg(unix)]
        fs::set_permissions(e.repo.join(".git/hooks").join(name), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }
    git(&e.repo, &["-c", "core.hooksPath=/dev/null", "branch", "annan"]);
    // The owner edits something else in the meantime, and leaves it uncommitted.
    put(&e.repo, "egen.txt", "min ändring\n");
    put(&e.repo, "min nya.txt", "min\n");
    let other = git(&e.repo, &["rev-parse", "annan"]);
    let first = git(&e.repo, &["rev-parse", "main"]);
    git(&e.dir, &["config", "core.hooksPath", "/dev/null"]);
    e.work();
    git(&e.dir, &["config", "--unset", "core.hooksPath"]);
    assert_eq!(e.merge().unwrap(), "main");
    assert_eq!(fs::read_to_string(e.repo.join("app/räkna.txt")).unwrap(), "ett\nTVÅ\ntre\nfyra\nfem\nsex\n");
    assert!(e.repo.join("app/ny fil ö.txt").is_file() && e.repo.join("nytt namn.txt").is_file());
    assert!(!e.repo.join("gammal fil.txt").exists() && !e.repo.join("byt namn.txt").exists());
    assert_eq!(git(&e.repo, &["-c", "core.quotepath=false", "status", "--porcelain"]), " M egen.txt\n?? \"min nya.txt\"");
    assert_eq!(git(&e.repo, &["log", "--format=%an %s", "main"]), "Ägaren Räkna rätt\nÄgaren Trådens första\nÄgaren first");
    assert!(!e.repo.join(".git/ran").exists(), "a merge ran a hook");
    assert_eq!(git(&e.dir, &["status", "--porcelain"]), "");
    let after = e.load();
    assert!(after.files.is_empty() && after.undo.is_none() && !after.uncommitted);
    assert_eq!(git(&e.repo, &["rev-parse", "annan"]), other);
    assert!(e.merge().unwrap_err().to_string().contains("inga ändringar"));

    // The project moves on and so does the thread. Both histories stay, and only new work is shown.
    git(&e.repo, &["config", "core.hooksPath", "/dev/null"]);
    git(&e.repo, &["commit", "-q", "-m", "min", "--", "egen.txt"]);
    put(&e.dir, "app/ny fil ö.txt", "ny\nigen\n");
    assert_eq!(e.load().files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["app/ny fil ö.txt"]);
    e.merge().unwrap();
    assert_eq!(git(&e.repo, &["log", "-1", "--format=%s"]), "Merge: Räkna rätt");
    assert_eq!(git(&e.repo, &["rev-list", "--count", "--merges", "main"]), "1");
    assert!(try_git(&e.repo, &["merge-base", "--is-ancestor", &first, "main"]).status.success());
    assert_eq!(fs::read_to_string(e.repo.join("egen.txt")).unwrap(), "min ändring\n");
    assert_eq!(fs::read_to_string(e.repo.join("app/ny fil ö.txt")).unwrap(), "ny\nigen\n");
}

#[test]
fn merge_refuses_when_unsaved_project_files_would_be_affected() {
    let e = Env::new();
    e.work();
    put(&e.repo, "app/räkna.txt", "ägarens egen\n");
    e.refused("osparade ändringar i app/räkna.txt");
    git(&e.repo, &["add", "."]);
    e.refused("osparade ändringar i app/räkna.txt");
    git(&e.repo, &["checkout", "-q", "HEAD", "--", "."]);
    // A file Git does not know, and one it was told to ignore.
    put(&e.repo, "app/ny fil ö.txt", "ägarens\n");
    e.refused("osparade ändringar i app/ny fil ö.txt");
    put(&e.repo, ".git/info/exclude", "*ö.txt\n");
    git(&e.dir, &["add", "-f", "app/ny fil ö.txt"]);
    e.refused("osparade ändringar i app/ny fil ö.txt");
    fs::rename(e.repo.join("app/ny fil ö.txt"), e.repo.join("undan.txt")).unwrap();
    assert_eq!(e.merge().unwrap(), "main");
    assert_eq!(fs::read_to_string(e.repo.join("undan.txt")).unwrap(), "ägarens\n");
}

/// On a busy computer each start of Git takes a tenth of a second or more, and the owner waits for all of them.
#[test]
fn a_merge_starts_git_few_times_and_says_no_at_once_to_unsaved_files() {
    use crate::storage::GIT_STARTS;
    let e = Env::new();
    e.work();
    let looked = e.looked();
    assert!(["app/räkna.txt", "byt namn.txt", "nytt namn.txt"].iter().all(|f| looked.files.iter().any(|l| l == f)), "{looked:?}");
    let try_it = || {
        GIT_STARTS.with(|n| n.set(0));
        let said = merge(&e.store, &e.data, &e.id, &looked, false).map_err(|why| why.to_string());
        assert_eq!(doing(&e.id), None, "it is over");
        (said, GIT_STARTS.with(|n| n.get()))
    };
    put(&e.repo, "app/räkna.txt", "ägarens egen\n");
    let (said, starts) = try_it();
    assert!(said.as_ref().is_err_and(|why| why.contains("osparade ändringar i app/räkna.txt")), "{said:?}");
    assert!(starts <= 13, "{starts} for a refusal");
    // Nothing in the file looks changed to the owner.
    put(&e.repo, "app/räkna.txt", "ett\r\ntvå\r\ntre\r\nfyra\r\nfem\r\n");
    let said = try_it().0;
    assert!(said.as_ref().is_err_and(|why| why.contains("Bara radsluten skiljer i app/räkna.txt")), "{said:?}");
    // Not when another text is staged. Throwing the file away would lose that one.
    put(&e.repo, "app/räkna.txt", "ägarens egen\n");
    git(&e.repo, &["add", "."]);
    put(&e.repo, "app/räkna.txt", "ett\r\ntvå\r\ntre\r\nfyra\r\nfem\r\n");
    let said = try_it().0;
    assert!(said.as_ref().is_err_and(|why| why.contains("osparade ändringar i app/räkna.txt")), "{said:?}");
    git(&e.repo, &["reset", "-q"]);
    put(&e.repo, "app/räkna.txt", "ett\ntvå\ntre\nfyra\nfem\n");
    // One that the thread has not touched is in nobody's way.
    put(&e.repo, "egen.txt", "osparat\n");
    let (said, starts) = try_it();
    assert_eq!(said, Ok("main".into()));
    assert!(starts <= 48, "{starts} for a merge");
    assert_eq!(fs::read_to_string(e.repo.join("egen.txt")).unwrap(), "osparat\n");
    assert_eq!(git(&e.repo, &["status", "--porcelain"]), " M egen.txt");
}

/// A letter that is not UTF-8 is as much of a change as any other.
#[test]
fn only_other_line_endings_is_not_said_about_another_text() {
    let e = Env::new();
    put(&e.repo, "latin.txt", b"Sj\xf6 p\xe5 kartan\nslut\n");
    e.commit(&e.repo, "Latin-1");
    let project = Git::new(&e.repo, false).unwrap();
    let said = |text: &[u8]| {
        put(&e.repo, "latin.txt", text);
        unsaved_in(&project, &["latin.txt".into()], &HashSet::new()).to_string()
    };
    assert!(said(b"Sj\xf6 p\xe5 kartan\r\nslut\r\n").contains("Bara radsluten"));
    for other in [&b"Sj\xf6 p\xe4 kartan\nslut\n"[..], b"Sj\xf6 p\xe4 kartan\r\nslut\r\n", b"Sj\xf6 p\xe5 kartan\rslut\n", b"Sj\xf6 p\xe5 kartan\n"] {
        assert!(!said(other).contains("Bara radsluten"), "{other:?}");
    }
}

/// The thread's last work is in its folder when the owner looks, and is committed while the merge reads.
#[test]
fn a_commit_in_the_thread_during_a_merge_comes_along() {
    let e = Env::new();
    e.work();
    let (looked, dir, mut done) = (e.looked(), e.dir.clone(), false);
    swap::STEP.set(Some(Box::new(move || if !std::mem::replace(&mut done, true) {
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "Mitt i"]);
    })));
    let merged = merge(&e.store, &e.data, &e.id, &looked, false);
    swap::STEP.set(None);
    assert_eq!(merged.unwrap(), "main");
    assert_eq!(git(&e.repo, &["show", "main:app/räkna.txt"]), "ett\nTVÅ\ntre\nfyra\nfem\nsex");
    assert_eq!(git(&e.repo, &["status", "--porcelain"]), "");
    assert_eq!(git(&e.dir, &["status", "--porcelain"]), "");
}

/// It is made without Git's lock, on the same commit, while the files move.
#[test]
fn a_new_branch_in_the_project_during_a_merge_stops_it() {
    let e = Env::new();
    e.work();
    let was = (git(&e.repo, &["rev-parse", "main"]), files(&e.repo));
    let (looked, repo, mut done) = (e.looked(), e.repo.clone(), false);
    swap::STEP.set(Some(Box::new(move || if !done && repo.join("nytt namn.txt").exists() {
        done = true;
        git(&repo, &["branch", "ny"]);
        git(&repo, &["symbolic-ref", "HEAD", "refs/heads/ny"]);
    })));
    let merged = merge(&e.store, &e.data, &e.id, &looked, false);
    swap::STEP.set(None);
    assert_eq!(merged.unwrap_err().to_string(), CHANGED);
    assert_eq!((git(&e.repo, &["rev-parse", "main"]), files(&e.repo)), was);
    assert_eq!((git(&e.repo, &["symbolic-ref", "HEAD"]).as_str(), git(&e.repo, &["status", "--porcelain"]).as_str()), ("refs/heads/ny", ""));
    assert_eq!(e.merge().unwrap(), "ny");
}

#[test]
fn merge_refuses_conflicts_and_unclear_situations() {
    let e = Env::new();
    e.work();
    put(&e.repo, "app/räkna.txt", "ett\n2\ntre\nfyra\nfem\n");
    e.commit(&e.repo, "Ägarens");
    e.refused("ändrat samma ställen i app/räkna.txt");
    git(&e.repo, &["checkout", "-q", "--detach"]);
    let error = e.merge().unwrap_err().to_string();
    assert!(error.contains("inte på någon gren"), "{error}");
    git(&e.repo, &["checkout", "-q", "main"]);
    // The owner is in the middle of a merge of their own.
    git(&e.repo, &["checkout", "-q", "-b", "sida", "HEAD~1"]);
    put(&e.repo, "app/räkna.txt", "ett\ntvå!\ntre\nfyra\nfem\n");
    e.commit(&e.repo, "Sida");
    assert!(!try_git(&e.repo, &["merge", "main"]).status.success());
    e.refused("mitt i en sammanslagning");
}

#[test]
fn nothing_changes_while_the_thread_works() {
    let e = Env::new();
    e.work();
    for status in [RunStatus::Working, RunStatus::Starting, RunStatus::NeedsApproval] {
        e.status(status);
        e.refused("Tråden arbetar");
        let before = state(&e.dir);
        assert!(e.discard().unwrap_err().to_string().contains("Tråden arbetar"));
        assert!(state(&e.dir) == before);
    }
    e.status(RunStatus::Idle);
    // A turn that has just begun holds the lock before its status shows.
    let (team, me) = anton(&e.store, &e.id).unwrap();
    let turn = workspace::lock(&e.data, &team, &me).unwrap();
    e.refused("Tråden arbetar");
    drop(turn);
    assert_eq!(e.load().files.len(), 5, "looking must work all the time");
    e.merge().unwrap();
}

#[test]
fn discarded_work_comes_back_exactly_as_it_was() {
    let e = Env::new();
    // Dependencies the thread told Git to ignore, a repository inside the checkout, and a file
    // taken out of Git but kept on disk.
    put(&e.dir, ".gitignore", "node_modules/\negen.txt\n");
    e.work();
    git(&e.dir, &["rm", "-q", "--cached", "egen.txt"]);
    put(&e.dir, "egen.txt", "trådens hemliga\n");
    put(&e.dir, "node_modules/paket/index.js", "1\n");
    git(&e.dir, &["init", "-q", "inre"]);
    put(&e.dir, "inre/a.txt", "a\n");
    // Staged one way, and edited again after that.
    put(&e.dir, "app/räkna.txt", "köad\n");
    git(&e.dir, &["add", "app/räkna.txt"]);
    put(&e.dir, "app/räkna.txt", "ett\nTVÅ\r\ntre\nolika radslut\r\n");
    let project = state(&e.repo).3;
    let before = state(&e.dir);
    let staged = git(&e.dir, &["show", ":app/räkna.txt"]);
    let shown = e.load();
    let first = git(&e.repo, &["rev-parse", "main"]);

    let saved = e.discard().unwrap();
    assert_eq!(files(&e.dir), files(&e.repo), "the thread is not back at the start");
    assert_eq!(git(&e.dir, &["status", "--porcelain"]), "");
    assert_eq!(git(&e.dir, &["rev-parse", "HEAD"]), first);
    assert_eq!(state(&e.repo).3, project, "discarding changed the project folder");
    // The commits and the rest can be reached without Anton too.
    assert_eq!(git(&e.repo, &["log", "-1", "--format=%s", &format!("{saved}^1")]), "Trådens första");
    assert_eq!(git(&e.repo, &["show", &format!("{saved}:app/ny fil ö.txt")]), "ny");
    let after = e.load();
    assert!(after.files.is_empty());
    assert_eq!(after.undo.as_deref(), Some(saved.as_str()));
    assert!(e.discard().unwrap_err().to_string().contains("inga ändringar"));
    // The next turn still accepts the checkout.
    let (team, me) = anton(&e.store, &e.id).unwrap();
    drop(workspace::acquire(&e.store, &e.data, &team, &me).unwrap());

    e.undo(&saved).unwrap();
    assert_eq!(state(&e.dir), before);
    assert_eq!(git(&e.dir, &["show", ":app/räkna.txt"]), staged);
    let again = e.load();
    assert_eq!((again.files, again.tree), (shown.files, shown.tree));
    assert_eq!(fs::read_dir(e.dir.parent().unwrap()).unwrap().filter(|f| f.as_ref().unwrap().file_name().to_string_lossy().starts_with(".discarded")).count(), 0);
    assert!(e.undo(&saved).unwrap_err().to_string().contains("inget att ångra"));
}

#[test]
fn undo_never_overwrites_newer_work() {
    let e = Env::new();
    e.work();
    let saved = e.discard().unwrap();
    put(&e.dir, "app/räkna.txt", "nyare\n");
    let refused = |what: &str| {
        let before = state(&e.dir);
        let error = e.undo(&saved).expect_err(what).to_string();
        assert!(error.contains("nya ändringar") && error.contains(&saved), "{error}");
        assert!(state(&e.dir) == before, "{what}");
        assert!(e.load().undo.is_none(), "{what}: undo is still offered");
    };
    refused("an edited file");
    e.commit(&e.dir, "Nyare");
    refused("a new commit");
    // Discarding the newer work makes the older undo possible again.
    let second = e.discard().unwrap();
    assert_eq!(e.load().undo.as_deref(), Some(second.as_str()));
    e.undo(&saved).unwrap();
    assert_eq!(e.load().files.len(), 5);
    for wrong in ["", "refs/heads/main", "refs/anton/discarded/", "refs/anton/discarded/anton-direct-x/1"] {
        assert!(e.undo(wrong).is_err(), "{wrong}");
    }
}

/// Windows refuses to replace a file that another program holds open, and Git then stops halfway.
#[cfg(windows)]
#[test]
fn a_file_in_use_leaves_everything_as_it_was() {
    use std::os::windows::fs::OpenOptionsExt;
    let e = Env::new();
    e.work();
    let hold = |dir: &Path| fs::OpenOptions::new().read(true).share_mode(1).open(dir.join("bild.bin")).unwrap();
    let project = state(&e.repo).3;
    let held = hold(&e.repo);
    let error = format!("{:#}", e.merge().unwrap_err());
    assert!(error.starts_with("Ett annat program använder filer i mappen"), "{error}");
    drop(held);
    assert_eq!(git(&e.repo, &["status", "--porcelain"]), "");
    assert_eq!(state(&e.repo).3, project);

    put(&e.dir, "app/räkna.txt", "nu\n");
    let before = files(&e.dir);
    let held = hold(&e.dir);
    let error = format!("{:#}", e.discard().unwrap_err());
    assert!(error.starts_with("Ett annat program använder filer i mappen"), "{error}");
    drop(held);
    assert_eq!(files(&e.dir), before);
    assert_eq!(e.load().files.iter().filter(|f| f.path == "app/räkna.txt").count(), 1);
    let saved = e.discard().unwrap();
    e.undo(&saved).unwrap();
    assert_eq!(files(&e.dir), before);
}

#[test]
fn only_the_threads_own_branch_can_be_changed() {
    let e = Env::new();
    e.work();
    // The agent moved its checkout to another branch.
    git(&e.dir, &["checkout", "-q", "-b", "någon-annans"]);
    e.refused("Trådens gren");
    let before = state(&e.dir);
    assert!(e.discard().unwrap_err().to_string().contains("Trådens gren"));
    assert!(state(&e.dir) == before);

    // Without a checkout of its own there is nothing to merge or discard.
    let mut store = Store::open(&e.data.join("jarvis.db")).unwrap();
    let plain = e.data.join("vanlig mapp");
    fs::create_dir(&plain).unwrap();
    let id = create(&mut store, &e.data, "Utan gren", plain.to_str()).unwrap().id;
    for result in [load(&store, &id).err(), merge(&store, &e.data, &id, &e.looked(), false).err(), discard(&store, &e.data, &id, &e.looked()).err()] {
        assert!(result.unwrap().to_string().contains("direkt i projektmappen"));
    }
    assert!(merge(&store, &e.data, ID, &e.looked(), false).is_err());
}

#[test]
fn long_files_and_lines_are_cut_and_say_so() {
    let e = Env::new();
    put(&e.dir, "stor.txt", (0..60_000).map(|i| format!("rad {i}\n")).collect::<String>());
    put(&e.dir, "minifierad.js", format!("\t{}\nkort", "å".repeat(5_000)));
    let seen = e.load();
    let diff = |path: &str| seen.diff(seen.files.iter().find(|f| f.path == path).unwrap()).unwrap();
    let big = diff("stor.txt");
    assert!(big.cut && big.lines.len() == MAX_LINES);
    assert_eq!(big.lines[MAX_LINES - 1].new, Some(MAX_LINES as u32 - 1));
    let long = diff("minifierad.js");
    assert!(!long.cut && long.lines[1].text.ends_with("å…"));
    assert_eq!((long.widest, long.lines[2].text.as_str()), (MAX_CHARS + 4, "kort"));
}

/// Git for Windows converts line endings by default. Agents often write files with the other kind.
#[test]
fn converted_line_endings_are_not_changes() {
    let e = Env::new();
    git(&e.repo, &["config", "core.autocrlf", "true"]);
    put(&e.dir, "gammal fil.txt", "bort\r\n");
    assert!(e.load().files.is_empty(), "only the line endings differ");
    put(&e.dir, "app/räkna.txt", "ett\r\nTVÅ\r\ntre\r\nfyra\r\nfem\r\n");
    put(&e.dir, "ny.txt", "a\nb\n");
    let seen = e.load();
    assert_eq!((seen.files.len(), seen.added, seen.removed), (2, 3, 1));
    let saved = e.discard().unwrap();
    assert!(e.load().files.is_empty());
    e.undo(&saved).unwrap();
    let again = e.load();
    assert_eq!((again.files, again.tree), (seen.files, seen.tree));
    e.merge().unwrap();
    assert_eq!(git(&e.repo, &["show", "main:app/räkna.txt"]), "ett\nTVÅ\ntre\nfyra\nfem");
    assert_eq!(git(&e.repo, &["status", "--porcelain"]), "");
}

/// The owner closes Anton, or merges, while a large project is still being read.
#[test]
fn a_look_that_nobody_waits_for_stops_with_all_its_programs() {
    let e = Env::new();
    e.work();
    let wanted = Arc::new(());
    assert_eq!(look(&e.store, &e.id, Arc::downgrade(&wanted)).unwrap().unwrap().files, e.load().files);
    assert!(look(&e.store, &e.id, Weak::new()).is_err());

    let git = Git { wanted: Some(Arc::downgrade(&wanted)), ..Git::new(&e.dir, true).unwrap() };
    let began = Instant::now();
    let closed = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(500));
        drop(wanted);
    });
    // Git and a program that Git started, both working in the checkout for a minute.
    assert!(git.run(&["-c", "alias.vila=!sleep 60", "vila"], b"").is_err());
    closed.join().unwrap();
    assert!(began.elapsed() < Duration::from_secs(30), "it stopped after {:?}", began.elapsed());
    // Windows refuses this while any program is in the folder.
    fs::rename(&e.dir, e.dir.with_extension("flyttad")).unwrap();
}

/// Whoever repairs has the thread's lock, so a Git that hangs would hold the thread for good.
#[test]
fn a_git_that_hangs_in_a_repair_is_stopped_with_all_its_programs() {
    let small = power::Small::new(&[("ändrad.txt", Some("gammal\n"), Some("ny\n"))]);
    let git = small.swap().new_index().unwrap();
    assert_eq!(git.limit, Some(LIMIT));
    let (git, began) = (Git { limit: Some(Duration::from_millis(500)), ..git }, Instant::now());
    let why = git.run(&["-c", "alias.vila=!sleep 60", "vila"], b"").unwrap_err();
    assert!(why.is::<TooSlow>() && began.elapsed() < Duration::from_secs(30), "{why:#} after {:?}", began.elapsed());
    // Windows refuses this while any program is in the folder.
    fs::rename(&small.repo, small.repo.with_file_name("flyttad")).unwrap();
}

mod letters;
mod safety;
mod kept;
mod names;
mod open_files;
mod orphans;
pub(super) mod power;
mod time;
