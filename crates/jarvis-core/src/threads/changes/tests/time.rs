//! The time machine: every turn is kept, and the way back changes everything or nothing.
use super::super::history::{go_back, keep, owner_request, PointKind};
use super::*;
use crate::org::{finish_run, start_run, RunLedgerStatus, StartRun};

impl Env {
    fn begin_run(&self, text: &str) -> String {
        self.store.post_display_message(&self.id, USER, NAME, text).unwrap();
        self.record_run()
    }

    fn record_run(&self) -> String {
        let run = start_run(&self.store, StartRun {
            team_id: self.id.clone(), member: NAME.into(), task_id: None, provider: "scripted".into(),
            provider_session_id: None, reason: "turn".into(), head_before: None, owner_identity: None,
        }).unwrap();
        self.status(RunStatus::Working);
        run.id
    }

    fn keep(&self) -> bool {
        // Points are named after the clock.
        std::thread::sleep(Duration::from_millis(5));
        keep(&self.store, &self.data, &self.id, None, None).unwrap()
    }

    fn points(&self) -> Vec<super::super::history::Point> {
        self.load().history(&self.store, &self.id).unwrap()
    }

    fn back(&self, version: &str) -> Result<String> {
        std::thread::sleep(Duration::from_millis(5));
        go_back(&self.store, &self.data, &self.id, &self.looked(), version)
    }
}

#[test]
fn every_turn_is_kept_and_the_owner_can_go_back_and_forth() {
    let e = Env::new();
    assert!(!e.keep(), "Git already has these files");
    let first = files(&e.dir);
    e.store.post_display_message(&e.id, USER, NAME, "Räkna till sex\nmed mera").unwrap();
    e.work();
    let before = (git(&e.dir, &["status", "--porcelain"]), git(&e.dir, &["rev-parse", "HEAD"]), fs::read(e.load().git.places().unwrap().index).unwrap());
    assert!(e.keep());
    assert!(!e.keep(), "the same files were kept twice");
    assert_eq!((git(&e.dir, &["status", "--porcelain"]), git(&e.dir, &["rev-parse", "HEAD"]), fs::read(e.load().git.places().unwrap().index).unwrap()), before);
    let second = files(&e.dir);
    put(&e.dir, "app/räkna.txt", "allt är borta\n");
    put(&e.dir, "tredje.txt", "3\n");
    assert!(e.keep());
    put(&e.dir, "aldrig sparad.txt", "min egen\n");
    let third = files(&e.dir);

    let points = e.points();
    let said: Vec<_> = points.iter().map(|p| (p.kind, p.title.as_str(), p.start)).collect();
    assert_eq!(said, [
        (PointKind::Commit, "first", true), (PointKind::Commit, "Trådens första", false),
        (PointKind::Turn, "Räkna till sex med mera", false), (PointKind::Turn, "Räkna till sex med mera", false),
    ]);
    let now = e.load();
    let diff = now.between(Some(&points[2].tree), &points[3].tree).unwrap();
    assert_eq!(diff.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["app/räkna.txt", "tredje.txt"]);
    assert!(now.compare(Some(&points[2].tree), &points[3].tree, &diff[0]).unwrap().lines.iter().any(|l| l.text == "allt är borta"));
    assert_eq!(now.between(None, &points[0].tree).unwrap().len(), 5);
    assert_eq!(now.file_at(&points[2].tree, "bild.bin").unwrap().unwrap(), [0u8, 9, 9, 9, 9]);
    assert!(now.file_at(&points[0].tree, "tredje.txt").unwrap().is_none());

    let tip = git(&e.dir, &["rev-parse", "HEAD"]);
    let undo = e.back(&points[2].commit).unwrap();
    assert!(files(&e.dir) == second, "{:?}", files(&e.dir).keys());
    assert_eq!(git(&e.dir, &["rev-parse", "HEAD"]), tip, "going back moved the branch");
    // All the way to the beginning, and then to what nobody had saved.
    e.back(&points[0].commit).unwrap();
    assert!(files(&e.dir) == first);
    assert_eq!(e.points().iter().filter(|p| p.kind == PointKind::Before).count(), 1, "the other is the same as the turn");
    e.back(&undo).unwrap();
    assert!(files(&e.dir) == third, "{:?}", files(&e.dir).keys());
    assert!(!is_unfinished(&e.data.join("worktrees").join(&e.id)));
}

/// A follow-up can already be in the chat when the previous answer's files are kept.
#[test]
fn a_queued_request_never_names_the_previous_turns_files() {
    let mut e = Env::new();
    let me = e.store.member_by_name(&e.id, NAME).unwrap().unwrap();
    let first = e.store.send_owner_message(&e.id, NAME, "Skriv ett").unwrap();
    let first_inbox = e.store.pending_inbox(&me.id).unwrap();
    let run = e.record_run();
    assert!(e.store.commit_turn_start(&me.id, std::slice::from_ref(&first.id), u32::MAX, "Jobbar", None).unwrap());
    put(&e.dir, "egen.txt", "ett\n");
    let next = e.store.send_owner_message(&e.id, NAME, "Skriv två").unwrap();

    let finish = |run: &str, request: &Message, inbox: &[Message]| {
        assert!(finish_run(&e.store, run, RunLedgerStatus::Completed, Some(0), None, None, "Klar").unwrap());
        e.store.finish_turn(&me.id, run, std::slice::from_ref(&request.id), None).unwrap();
        e.store.update_runtime(&me.id, |rt| { rt.status = RunStatus::Idle; rt.pid = None; }).unwrap();
        assert!(keep(&e.store, &e.data, &e.id, Some(run), owner_request(inbox).as_deref()).unwrap());
    };
    let versions = || {
        let now = e.load();
        now.history(&e.store, &e.id).unwrap().into_iter().filter(|p| p.kind == PointKind::Turn)
            .map(|p| (p.title, String::from_utf8(now.file_at(&p.tree, "egen.txt").unwrap().unwrap()).unwrap()))
            .collect::<Vec<_>>()
    };
    finish(&run, &first, &first_inbox);
    let pending = e.store.pending_inbox(&me.id).unwrap();
    assert_eq!(pending.iter().map(|m| &m.id).collect::<Vec<_>>(), [&next.id]);
    // History hides a point identical to the current files.
    put(&e.dir, "egen.txt", "egen ändring\n");
    let one = (first.text, "ett\n".to_owned());
    assert_eq!(versions(), [one.clone()]);

    let run = e.record_run();
    assert!(e.store.commit_turn_start(&me.id, std::slice::from_ref(&next.id), u32::MAX, "Jobbar", None).unwrap());
    put(&e.dir, "egen.txt", "två\n");
    finish(&run, &next, &pending);
    put(&e.dir, "egen.txt", "senare\n");
    let both = [one, (next.text, "två\n".to_owned())];
    assert_eq!(versions(), both);
    // Retrying clears the delivery timestamp but must not rename saved work.
    e.store.requeue(&me.id, &[next.id]).unwrap();
    assert_eq!(versions(), both);
}

#[test]
fn a_legacy_point_without_a_request_id_never_uses_a_later_delivery() {
    let mut e = Env::new();
    let me = e.store.member_by_name(&e.id, NAME).unwrap().unwrap();
    let later = e.store.send_owner_message(&e.id, NAME, "Nästa jobb").unwrap();
    put(&e.dir, "egen.txt", "tidigare\n");
    assert!(e.keep());
    put(&e.dir, "egen.txt", "senare\n");
    let title = || e.points().into_iter().find(|p| p.kind == PointKind::Turn).unwrap().title;
    assert!(title().is_empty());
    e.store.mark_delivered(&me.id, &[later.id]).unwrap();
    assert!(title().is_empty());
}

/// A report starts an internal turn after an earlier, unrelated owner request.
/// The Git version must survive an unavailable title store without borrowing the old request.
fn check_point_without_metadata(busy: bool) {
    let mut e = Env::new();
    let me = e.store.member_by_name(&e.id, NAME).unwrap().unwrap();
    let previous = e.store.send_owner_message(&e.id, NAME, "Tidigare fråga").unwrap();
    e.store.mark_delivered(&me.id, &[previous.id]).unwrap();
    assert!(crate::threads::deliver(&e.store, &e.id, "report", crate::delegation::RESULT, "Rapport").unwrap());
    let inbox = e.store.pending_inbox(&me.id).unwrap();
    assert_eq!(inbox.len(), 1);
    let request = owner_request(&inbox);
    assert!(request.is_none());
    let run = e.record_run();
    let ids = [inbox[0].id.clone()];
    assert!(e.store.commit_turn_start(&me.id, &ids, u32::MAX, "Jobbar", None).unwrap());
    put(&e.dir, "egen.txt", "rapport\n");
    assert!(finish_run(&e.store, &run, RunLedgerStatus::Completed, Some(0), None, None, "Klar").unwrap());
    e.store.finish_turn(&me.id, &run, &ids, None).unwrap();
    e.store.update_runtime(&me.id, |rt| { rt.status = RunStatus::Idle; rt.pid = None; }).unwrap();

    // Fill the retention window before making just the database write unavailable.
    let repo = Git::new(&e.dir, true).unwrap();
    let head = repo.text(&["rev-parse", "HEAD"]).unwrap();
    let prefix = format!("refs/anton/points/{}/turn-", e.id);
    let old: String = (0..200).map(|i| format!("create {prefix}{} {head}\n", 1_600_000_000_000_i64 + i)).collect();
    repo.run(&["update-ref", "--stdin"], old.as_bytes()).unwrap();
    let writer = rusqlite::Connection::open(e.store.path()).unwrap();
    if busy {
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        e.store.wait_at_most(Some(Duration::ZERO));
    } else {
        e.store.conn().execute_batch("CREATE TRIGGER refused BEFORE INSERT ON meta WHEN NEW.key GLOB 'point_request:*'
            BEGIN SELECT RAISE(ABORT, 'forced title failure'); END;").unwrap();
    }
    super::super::history::keep_or_say(&e.store, &e.data, &e.id, &run, request.as_deref());
    if busy {
        writer.execute_batch("ROLLBACK").unwrap();
        e.store.wait_at_most(None);
    }

    put(&e.dir, "egen.txt", "senare\n");
    let saved = e.points().pop().expect("the report was lost");
    assert_eq!(saved.kind, PointKind::Turn);
    assert_eq!(e.load().file_at(&saved.tree, "egen.txt").unwrap().unwrap(), "rapport\n".as_bytes());
    let count = repo.text(&["for-each-ref", "--format=x", &format!("{prefix}*")]).unwrap().lines().count();
    assert_eq!((saved.title.as_str(), count), ("", 200));
}

#[test]
fn a_point_without_metadata_keeps_its_files_and_no_wrong_title_when_busy() {
    check_point_without_metadata(true);
}

#[test]
fn a_point_without_metadata_keeps_its_files_and_no_wrong_title_when_refused() {
    check_point_without_metadata(false);
}

#[test]
fn a_point_without_metadata_still_shows_its_files_when_one_title_is_unreadable() {
    let mut e = Env::new();
    let me = e.store.member_by_name(&e.id, NAME).unwrap().unwrap();
    for (question, text) in [("Skriv ett", "ett\n"), ("Skriv två", "två\n")] {
        let asked = e.store.send_owner_message(&e.id, NAME, question).unwrap();
        let run = e.record_run();
        e.store.mark_delivered(&me.id, std::slice::from_ref(&asked.id)).unwrap();
        put(&e.dir, "egen.txt", text);
        assert!(finish_run(&e.store, &run, RunLedgerStatus::Completed, Some(0), None, None, "Klar").unwrap());
        e.status(RunStatus::Idle);
        assert!(keep(&e.store, &e.data, &e.id, Some(&run), Some(&asked.id)).unwrap());
    }
    put(&e.dir, "egen.txt", "senare\n");
    let versions = || {
        let now = e.load();
        now.history(&e.store, &e.id).expect("one broken title hid the history").into_iter()
            .filter(|p| p.kind == PointKind::Turn)
            .map(|p| (p.title, String::from_utf8(now.file_at(&p.tree, "egen.txt").unwrap().unwrap()).unwrap()))
            .collect::<Vec<_>>()
    };
    let mut expected = versions();
    assert_eq!(expected.len(), 2);
    assert_eq!(expected[0].0, "Skriv ett");
    assert_eq!(expected[1].0, "Skriv två");
    assert_eq!(e.store.conn().execute(
        "UPDATE meta SET value=CAST(value AS BLOB) WHERE key GLOB 'point_request:*'
         AND value=(SELECT id FROM messages WHERE text='Skriv ett')", [],
    ).unwrap(), 1);
    expected[0].0.clear();
    assert_eq!(versions(), expected);
}

/// A stopped turn releases its slot and closes its ledger entry before its watcher keeps the files.
#[test]
fn a_stopped_turn_never_keeps_the_next_turn_halfway_through() {
    let e = Env::new();
    let me = e.store.member_by_name(&e.id, NAME).unwrap().unwrap();
    let sup = crate::supervisor::Supervisor::new(e.data.join("jarvis.db"), e.data.clone(), PathBuf::new(), Arc::new(|_| None));
    let first = e.begin_run("Första jobbet");
    sup.owner_stop(&me.id).unwrap();
    assert_eq!(e.store.runtime(&me.id).status, RunStatus::Paused);
    assert!(finish_run(&e.store, &first, RunLedgerStatus::Cancelled, None, None, None, "Avbruten").unwrap());

    // The next agent has started and released the checkout lock. Only now does the old watcher run.
    let next = e.begin_run("Andra jobbet");
    put(&e.dir, "egen.txt", "halvfärdig\n");
    super::super::history::keep_or_say(&e.store, &e.data, &e.id, &first, None);
    put(&e.dir, "egen.txt", "färdig\n");
    assert!(finish_run(&e.store, &next, RunLedgerStatus::Completed, Some(0), None, None, "Klar").unwrap());
    e.status(RunStatus::Idle);
    assert!(keep(&e.store, &e.data, &e.id, Some(&next), None).unwrap());

    // Move on so even the latest saved version is visible in the owner's history.
    put(&e.dir, "egen.txt", "senare\n");
    let now = e.load();
    let saved: Vec<_> = now.history(&e.store, &e.id).unwrap().into_iter().filter(|p| p.kind == PointKind::Turn)
        .map(|p| String::from_utf8(now.file_at(&p.tree, "egen.txt").unwrap().unwrap()).unwrap()).collect();
    assert_eq!(saved, ["färdig\n"]);
}

/// Closing the run record may have to wait even though the agent has finished.
#[test]
fn a_turn_keeps_its_own_files_while_its_run_close_waits() {
    let e = Env::new();
    let own = e.begin_run("Skriv klart");
    put(&e.dir, "egen.txt", "färdig\n");
    e.status(RunStatus::Idle);
    super::super::history::keep_or_say(&e.store, &e.data, &e.id, &own, None);
    assert!(finish_run(&e.store, &own, RunLedgerStatus::Completed, Some(0), None, None, "Klar").unwrap());
    put(&e.dir, "egen.txt", "senare\n");
    let saved = e.points().into_iter().find(|p| p.kind == PointKind::Turn).expect("the finished work was lost");
    assert!(saved.title.is_empty(), "without an owner input the turn inherited an unrelated chat message");
    assert_eq!(e.load().file_at(&saved.tree, "egen.txt").unwrap().unwrap(), "färdig\n".as_bytes());
}

/// The replacement is already done. An old watcher must not publish the owner's later edits.
#[test]
fn a_stopped_turn_never_keeps_edits_after_the_next_turn_ends() {
    let e = Env::new();
    let first = e.begin_run("Första jobbet");
    e.status(RunStatus::Paused);
    assert!(finish_run(&e.store, &first, RunLedgerStatus::Cancelled, None, None, None, "Avbruten").unwrap());
    let next = e.begin_run("Andra jobbet");
    put(&e.dir, "egen.txt", "färdig\n");
    assert!(finish_run(&e.store, &next, RunLedgerStatus::Completed, Some(0), None, None, "Klar").unwrap());
    e.status(RunStatus::Idle);
    assert!(keep(&e.store, &e.data, &e.id, Some(&next), None).unwrap());
    put(&e.dir, "egen.txt", "ägarens ändring\n");
    super::super::history::keep_or_say(&e.store, &e.data, &e.id, &first, None);
    put(&e.dir, "egen.txt", "senare\n");
    let saved: Vec<_> = e.points().into_iter().filter(|p| p.kind == PointKind::Turn).collect();
    assert_eq!(saved.len(), 1, "an older watcher saved the owner's edit: {saved:?}");
    assert_eq!(e.load().file_at(&saved[0].tree, "egen.txt").unwrap().unwrap(), "färdig\n".as_bytes());
}

#[test]
fn going_back_keeps_the_previous_files_after_two_hundred_more_turns() {
    let e = Env::new();
    let repo = Git::new(&e.dir, true).unwrap();
    let head = repo.text(&["rev-parse", "HEAD"]).unwrap();
    put(&e.dir, "egen.txt", "före återställningen\n");
    let before = files(&e.dir);
    assert!(e.keep());

    // Give the automatic point a fixed age so the later turns need no clock delays.
    let prefix = format!("refs/anton/points/{}/turn-", e.id);
    let original = repo.text(&["for-each-ref", "--format=%(refname) %(objectname)", &format!("{prefix}*")]).unwrap();
    let (name, commit) = original.split_once(' ').unwrap();
    let at = 1_600_000_000_000_i64;
    let age = format!("delete {name} {commit}\ncreate {prefix}{at} {commit}\n");
    repo.run(&["update-ref", "--stdin"], age.as_bytes()).unwrap();
    let undo = e.back(&head).unwrap();
    assert_eq!(text(&e.dir.join("egen.txt")), "projektets\n");

    // Only the ref names matter for pruning. Fill 199 slots in one Git transaction,
    // then let a real turn take the last slot and prune the oldest automatic point.
    let later: String = (1..200).map(|i| format!("create {prefix}{} {head}\n", at + i)).collect();
    repo.run(&["update-ref", "--stdin"], later.as_bytes()).unwrap();
    put(&e.dir, "egen.txt", "senaste ändringen\n");
    assert!(e.keep());
    assert_eq!(repo.text(&["for-each-ref", "--format=x", &format!("{prefix}*")]).unwrap().lines().count(), 200);
    assert!(e.points().iter().any(|point| point.commit == undo), "the version before going back disappeared from history");
    e.back(&undo).unwrap();
    assert_eq!(files(&e.dir), before);
}

#[test]
fn what_anton_does_not_keep_is_never_touched() {
    let e = Env::new();
    let first = e.points()[0].commit.clone();
    put(&e.dir, ".gitignore", "bygge/\n");
    put(&e.dir, "bygge/stor.o", "o\n");
    put(&e.dir, ".env", "HEMLIGT=1\n");
    put(&e.dir, "egen.txt", "trådens\n");
    assert!(e.keep());
    let point = e.points().pop().unwrap();
    assert!(e.load().file_at(&point.tree, ".env").unwrap().is_none(), "a password was put in Git");
    e.back(&first).unwrap();
    assert_eq!(text(&e.dir.join("egen.txt")), "projektets\n");
    assert!(e.dir.join(".env").is_file() && e.dir.join("bygge/stor.o").is_file() && e.dir.join(".gitignore").is_file());
    assert!(e.back(&first).unwrap_err().to_string().contains("redan så"));
    // An ignored file where an old one belongs.
    put(&e.dir, ".gitignore", "bygge/\ngammal fil.txt\n");
    git(&e.dir, &["rm", "-q", "--cached", "gammal fil.txt"]);
    put(&e.dir, "gammal fil.txt", "bara här\n");
    let before = state(&e.dir);
    put(&e.dir, "egen.txt", "projektets\n");
    assert!(e.back(&first).unwrap_err().to_string().contains("gammal fil.txt är i vägen"));
    assert!(state(&e.dir) == before);
}

#[test]
fn a_changed_file_that_cannot_be_kept_stops_the_way_back() {
    let e = Env::new();
    put(&e.dir, "stor.bin", vec![1u8; COPY as usize + 1]);
    e.commit(&e.dir, "Stor");
    put(&e.dir, "stor.bin", vec![2u8; COPY as usize + 1]);
    let first = e.points()[0].commit.clone();
    let before = state(&e.dir);
    assert!(e.back(&first).unwrap_err().to_string().contains("stor.bin har ändringar som Anton inte kan spara undan"));
    assert!(state(&e.dir) == before);
    // It is no reason not to keep the rest.
    put(&e.dir, "liten.txt", "x\n");
    assert!(e.keep());
}

#[test]
fn going_back_waits_for_the_thread_and_needs_the_files_that_were_shown() {
    let e = Env::new();
    let first = e.points()[0].commit.clone();
    e.work();
    let looked = e.looked();
    put(&e.dir, "senare.txt", "x\n");
    let before = state(&e.dir);
    assert_eq!(go_back(&e.store, &e.data, &e.id, &looked, &first).unwrap_err().to_string(), CHANGED);
    assert!(e.back("HEAD").is_err() && e.back(&"0".repeat(40)).is_err());
    e.status(RunStatus::Working);
    assert!(e.back(&first).unwrap_err().to_string().contains("Tråden arbetar"));
    assert!(state(&e.dir) == before);
}

#[test]
fn a_way_back_that_is_cut_off_anywhere_changes_nothing_or_everything() {
    // The steps are counted first, and then it stops at each of them.
    let (mut stop, mut done) = (1, false);
    while !done {
        let e = Env::new();
        let first = e.points()[0].commit.clone();
        put(&e.dir, "app/räkna.txt", "ett\n");
        put(&e.dir, "app/ny fil ö.txt", "ny\n");
        fs::remove_file(e.dir.join("gammal fil.txt")).unwrap();
        let (old, new) = (files(&e.repo), files(&e.dir));
        let looked = e.looked();
        let mut left = stop;
        super::super::swap::STEP.set(Some(Box::new(move || { left -= 1; if left == 0 { panic!("cut off") } })));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| go_back(&e.store, &e.data, &e.id, &looked, &first)));
        super::super::swap::STEP.set(None);
        done = result.is_ok();
        assert!(mend(&e.store, &e.data, &e.id));
        let now = files(&e.dir);
        assert!(now == old || now == new, "stopped at {stop}: {:?}", now.keys());
        assert_eq!(git(&e.dir, &["for-each-ref", "--format=x", "refs/anton/points/"]).lines().count(), 1);
        stop += 3;
    }
    assert!(stop > 10, "nothing was interrupted");
}
