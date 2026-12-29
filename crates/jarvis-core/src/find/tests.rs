use super::*;
use crate::assistant::{ID, NAME};
use crate::model::{new_id, now_ms, Member, PermissionMode};
use std::sync::Arc;

struct Home { dir: tempfile::TempDir, s: Store }

fn home() -> Home {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Store::open(&dir.path().join("find.db")).unwrap();
    crate::assistant::ensure(&mut s, dir.path()).unwrap();
    Home { dir, s }
}

impl Home {
    fn project(&mut self, name: &str) -> (String, PathBuf) {
        let path = self.dir.path().join(name);
        std::fs::create_dir_all(&path).unwrap();
        let team = Team { id: new_id(), name: name.into(), project_path: path.to_string_lossy().into_owned(), description: "".into(),
            permission_mode: PermissionMode::Ask, isolate_plugins: false, created_at: now_ms() };
        self.s.create_team(&team, &[Member::new(&team.id, "lead", true)]).unwrap();
        (team.id, path)
    }

    fn all(&self, text: &str) -> Vec<Found> {
        let (mut seen, wanted) = (Vec::new(), Arc::new(()));
        Finder::open(self.s.path()).unwrap().find(text, &Arc::downgrade(&wanted), |f| seen.push(f.clone())).unwrap();
        seen
    }

    fn find(&self, text: &str) -> Found { self.all(text).pop().unwrap() }
}

fn put(dir: &Path, path: &str, text: impl AsRef<[u8]>) {
    let path = dir.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn git(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("git").args(args).current_dir(dir).output().unwrap();
    assert!(out.status.success(), "{args:?} {}", String::from_utf8_lossy(&out.stderr));
}

fn titles(found: &Found, kind: Kind) -> Vec<&str> {
    found.hits.iter().filter(|h| h.kind == kind).map(|h| h.title.as_str()).collect()
}

#[test]
fn marks_follow_the_letters_of_the_text_and_never_overlap() {
    let q = Query::new("kör KORA").unwrap();
    let text = "Vi körÅr. ÄKÖRA! İkör";
    let marked: Vec<&str> = q.marks(text).into_iter().map(|r| &text[r]).collect();
    assert_eq!(marked, ["körÅ", "KÖRA", "kör"]);
    assert!(Query::new("  \" \" ").is_none());
    assert_eq!(Query::new("a \"två ord\"").unwrap().marks("två ord två a").len(), 3);
    assert_eq!(cut("åäö åäö sök", "åäö åäö ".len(), 2, 4), "…ö sö…");
}

#[test]
fn one_search_finds_chats_messages_tasks_files_and_notes() {
    let mut h = home();
    let (team, path) = h.project("Skogsbanan");
    let alone = crate::threads::create(&mut h.s, h.dir.path(), "Kvastar", None).unwrap();
    assert_eq!(folder(&alone), "", "an internal id is not a place");
    h.s.post_display_message(ID, USER, NAME, "Minns du hur långt lingonspåret var?").unwrap();
    h.s.post_display_message(&team, "lead", USER, "Lingonspåret är 4 kilometer.").unwrap();
    // What the agents say to each other is not the owner's conversation.
    h.s.post_display_message(&team, "lead", "coder", "lingonspåret internt").unwrap();
    h.s.create_task(&team, "Måla Lingonspåret", "Blå skyltar", None, "lead").unwrap();
    crate::memory::remember(&h.s, "Lingonspåret öppnar i maj", USER).unwrap();
    let thread = crate::threads::create(&mut h.s, h.dir.path(), "Karta över lingonspåret", None).unwrap();
    put(&path, "kartor/lingonspåret.md", "# Karta\nHär börjar det.");
    put(&path, "src/bana.rs", "fn a() {}\n\nlet skylt = \"LINGONSPÅRET\";\nfn b() {}\n");
    put(&path, "bild.png", b"lingonsparet");
    put(&path, ".env", "SPAR=lingonsparet");
    let found = h.find("lingonsparet");
    assert!(!found.more && !found.cut);
    assert_eq!(titles(&found, Kind::Chat), ["Karta över lingonspåret"]);
    assert_eq!(found.hits[0].team.as_deref(), Some(thread.id.as_str()));
    assert_eq!(found.count(Kind::Message), 2);
    assert_eq!(titles(&found, Kind::Task), ["#1 Måla Lingonspåret"]);
    assert_eq!(titles(&found, Kind::Memory), ["Lingonspåret öppnar i maj"]);
    // The name counts more than the text, and neither pictures nor passwords are read.
    assert_eq!(titles(&found, Kind::File), ["lingonspåret.md", "bana.rs"]);
    let inside = found.hits.iter().find(|h| h.title == "bana.rs").unwrap();
    assert_eq!((inside.text.as_str(), inside.place.as_str(), inside.line), ("let skylt = \"LINGONSPÅRET\";", "Skogsbanan · src", 1));
    assert!(inside.around.contains("fn b()"));
    assert!(found.hits.iter().any(|h| h.title == "lingonspåret.md" && h.around.contains("Här börjar")));
}

#[test]
fn every_word_must_be_there_and_the_newest_message_comes_first() {
    let h = home();
    for text in ["Boka tåg till Umeå", "Tåget till Kiruna", "Umeå: tåget går 8"] { h.s.post_display_message(ID, USER, NAME, text).unwrap(); }
    let found = h.find("tag umea");
    assert_eq!(found.hits.iter().map(|h| h.text.as_str()).collect::<Vec<_>>(), ["Umeå: tåget går 8", "Boka tåg till Umeå"]);
    assert!(h.find("").hits.is_empty());
}

#[test]
fn only_some_are_shown_but_all_are_counted() {
    let mut h = home();
    let (_, path) = h.project("Många");
    for n in 0..SHOWN + 5 {
        h.s.post_display_message(ID, USER, NAME, &format!("trast {n}")).unwrap();
        put(&path, &format!("in/{n}.txt"), "en trast");
    }
    put(&path, "trast.txt", "x");
    let found = h.find("trast");
    assert_eq!((titles(&found, Kind::Message).len(), found.count(Kind::Message)), (SHOWN, SHOWN + 5));
    assert_eq!((titles(&found, Kind::File).len(), found.count(Kind::File)), (SHOWN, SHOWN + 6));
    assert_eq!(titles(&found, Kind::File)[0], "trast.txt");
}

#[test]
fn git_decides_which_files_count_and_nothing_is_changed() {
    let mut h = home();
    let (_, path) = h.project("Med git");
    git(&path, &["init", "-q", "-b", "main"]);
    put(&path, ".gitignore", "bygge/\n");
    put(&path, "bygge/ekorre.txt", "ekorre");
    put(&path, "ny ekorre.txt", "x");
    put(&path, "borta-ekorre.txt", "x");
    git(&path, &["add", "borta-ekorre.txt"]);
    std::fs::remove_file(path.join("borta-ekorre.txt")).unwrap();
    // A program that the project names must not start.
    let trap = path.join("started");
    git(&path, &["config", "core.fsmonitor", &format!("touch '{}'", trap.display())]);
    let index = std::fs::read(path.join(".git/index")).unwrap();
    // A second project inside the first one gives no doubles.
    let inner = path.join("inre");
    put(&inner, "ekorre2.txt", "x");
    let team = Team { id: new_id(), name: "Inre".into(), project_path: inner.to_string_lossy().into_owned(), description: "".into(),
        permission_mode: PermissionMode::Ask, isolate_plugins: false, created_at: now_ms() };
    h.s.create_team(&team, &[Member::new(&team.id, "lead", true)]).unwrap();
    let found = h.find("ekorre");
    assert_eq!(titles(&found, Kind::File), ["ekorre2.txt", "ny ekorre.txt"]);
    assert!(!trap.exists());
    assert_eq!(std::fs::read(path.join(".git/index")).unwrap(), index);
}

#[test]
fn a_search_nobody_waits_for_stops() {
    let mut h = home();
    let (_, path) = h.project("Stor");
    put(&path, "a.txt", "räv");
    h.s.post_display_message(ID, USER, NAME, "räv").unwrap();
    let mut finder = Finder::open(h.s.path()).unwrap();
    let mut wanted = Some(Arc::new(()));
    let asked = Arc::downgrade(wanted.as_ref().unwrap());
    let mut times = 0;
    finder.find("rav", &asked, |_| { times += 1; wanted = None; }).unwrap();
    assert_eq!(times, 1);
    // The next one starts over and is whole.
    let again = Arc::new(());
    let mut last = Found::default();
    finder.find("rav", &Arc::downgrade(&again), |f| last = f.clone()).unwrap();
    assert_eq!((last.count(Kind::Message), last.count(Kind::File)), (1, 1));
}
