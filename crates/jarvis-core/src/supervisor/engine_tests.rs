//! The scheduler serves every conversation from one thread, so nothing slow may run on it.
use super::*;
use std::cell::Cell;

thread_local! {
    /// How often this thread has opened the whole database through a supervisor.
    pub(super) static OPENED: Cell<usize> = const { Cell::new(0) };
}

struct Engine {
    s: Store,
    sup: Supervisor,
    tmp: tempfile::TempDir,
}

impl Engine {
    fn new(resolver: Resolver) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("jarvis.db");
        let s = Store::open(&db).unwrap();
        let sup = Supervisor::new(db, tmp.path().join("data"), "unused".into(), resolver);
        sup.use_single_voice();
        Self { s, sup, tmp }
    }

    /// A launched team with only a lead.
    fn team(&mut self, name: &str) -> Member {
        let team = Team { id: new_id(), name: name.into(), description: String::new(),
            project_path: self.tmp.path().display().to_string(), permission_mode: PermissionMode::Auto,
            isolate_plugins: true, created_at: now_ms() };
        let lead = Member::new(&team.id, "lead", true);
        self.s.create_team(&team, std::slice::from_ref(&lead)).unwrap();
        self.sup.inner.lock().unwrap().launched.insert(team.id);
        lead
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.sup.stop_all_and_wait(Duration::from_secs(10));
    }
}

#[test]
fn a_quiet_pass_opens_the_database_once_however_many_teams_run() {
    let mut e = Engine::new(Arc::new(|_| None));
    for n in 0..10 {
        e.team(&format!("Quiet {n}"));
    }
    // The first pass also does what is only due now and then.
    e.sup.tick_at(now_ms()).unwrap();
    OPENED.with(|n| n.set(0));
    e.sup.tick_at(now_ms()).unwrap();
    assert_eq!(OPENED.with(Cell::get), 1);
}

#[test]
fn nothing_starts_before_a_busy_database_has_let_anton_clean_up_after_the_last_run() {
    let mut e = Engine::new(Arc::new(|_| None));
    let lead = e.team("Left behind");
    // The owner has not started it since.
    e.sup.inner.lock().unwrap().launched.clear();
    e.s.update_runtime(&lead.id, |rt| rt.status = RunStatus::Working).unwrap();
    // Each write gets one try, as when no time is left.
    let _ = e.sup.close_by.set(Instant::now());
    let writer = Store::open(&e.tmp.path().join("jarvis.db")).unwrap();
    writer.conn().execute_batch("BEGIN IMMEDIATE").unwrap();
    let busy = e.sup.recover_before_starts().unwrap_err();
    assert!(crate::store::is_busy_anyhow(&busy), "{busy:#}");
    assert!(e.sup.starts_held());
    let refused = e.sup.launch(&lead.team_id, LaunchOptions::default()).unwrap_err();
    assert_eq!(refused.to_string(), crate::store::NOT_SAVED);
    assert!(e.sup.finish_recovery().is_err());

    writer.conn().execute_batch("ROLLBACK").unwrap();
    // The engine asks again and again, and another thread can write in between.
    let until = Instant::now() + Duration::from_secs(20);
    while e.sup.finish_recovery().is_err() { assert!(Instant::now() < until, "nothing ever starts"); }
    assert!(!e.sup.starts_held());
    assert_eq!(e.s.runtime(&lead.id).status, RunStatus::Offline, "it is shown as working for ever");
    e.s.update_runtime(&lead.id, |rt| rt.status = RunStatus::Working).unwrap();
    e.sup.finish_recovery().unwrap();
    assert_eq!(e.s.runtime(&lead.id).status, RunStatus::Working, "it is done again and again");
}

#[test]
fn a_row_that_cannot_be_read_at_the_start_does_not_stop_all_work_for_ever() {
    let mut e = Engine::new(Arc::new(|_| None));
    let lead = e.team("Left behind");
    e.sup.inner.lock().unwrap().launched.clear();
    e.s.update_runtime(&lead.id, |rt| rt.status = RunStatus::Working).unwrap();
    e.s.conn().execute(
        "INSERT INTO org_runs(id,team_id,member,provider,reason,status,started_at) VALUES('one',?1,'lead','claude','','running','soon')",
        [&lead.team_id],
    ).unwrap();
    assert!(e.sup.sweep_orphan_runs().is_err(), "the row can be read, so this proves nothing");
    e.sup.recover_before_starts().unwrap();
    assert!(!e.sup.starts_held());
    assert_eq!(e.s.runtime(&lead.id).status, RunStatus::Offline, "the rest was not cleaned up");
}

/// An agent that never answers.
fn waits() -> Option<CliCommand> {
    Some(CliCommand { program: "cmd".into(), prefix_args: vec!["/C".into(), "ping -n 60 127.0.0.1 >nul & rem".into()] })
}

/// Some starts hang until the test lets go. Every other agent starts at once.
struct Gate {
    entered: std::sync::mpsc::Receiver<()>,
    open: Arc<AtomicBool>,
}

impl Gate {
    /// Holds every start for Codex.
    fn new() -> (Self, Resolver) {
        Self::holding(|p, _| p == Provider::Codex)
    }
    /// Holds the first start.
    fn first() -> (Self, Resolver) {
        Self::holding(|_, n| n == 0)
    }
    fn holding(holds: fn(Provider, u32) -> bool) -> (Self, Resolver) {
        let (tell, entered) = std::sync::mpsc::channel();
        let open = Arc::new(AtomicBool::new(false));
        let (hold, tell, asked) = (open.clone(), Mutex::new(tell), AtomicU32::new(0));
        let resolver: Resolver = Arc::new(move |p| {
            if holds(p, asked.fetch_add(1, Ordering::SeqCst)) && !hold.load(Ordering::SeqCst) {
                let _ = tell.lock().unwrap().send(());
                let start = Instant::now();
                while !hold.load(Ordering::SeqCst) && start.elapsed() < Duration::from_secs(60) {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            waits()
        });
        (Self { entered, open }, resolver)
    }
    fn release(&self) {
        self.open.store(true, Ordering::SeqCst);
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        self.release();
    }
}

impl Engine {
    fn main_chat(&mut self) {
        crate::assistant::ensure(&mut self.s, &self.tmp.path().join("data")).unwrap();
        self.sup.inner.lock().unwrap().launched.insert(crate::assistant::ID.into());
    }

    /// Like `team`, in a Git project where the lead gets a checkout of its own.
    fn team_in_git(&mut self, name: &str) -> Member {
        let repo = self.tmp.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        let git = |args: &[&str]| crate::storage::git_text(&repo, args).unwrap();
        git(&["init", "-q", "-b", "main"]);
        git(&["-c", "user.name=Test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false",
            "commit", "-q", "--allow-empty", "-m", "first"]);
        let mut lead = self.team(name);
        let mut team = self.s.team(&lead.team_id).unwrap();
        team.project_path = repo.display().to_string();
        self.s.update_team(&team).unwrap();
        lead.worktree = true;
        self.s.update_member(&lead).unwrap();
        lead
    }

    /// A thread that the main chat has given work, so it waits for its start.
    fn queued(&mut self, name: &str) -> String {
        let data = self.tmp.path().join("data");
        let id = crate::threads::create(&mut self.s, &data, name, None).unwrap().id;
        let mut me = self.s.member_by_name(&id, crate::assistant::NAME).unwrap().unwrap();
        (me.provider, me.model) = (Provider::Codex, "fixture".into());
        self.s.update_member(&me).unwrap();
        crate::threads::deliver(&self.s, &id, &format!("brief-{name}"), crate::delegation::REQUEST, "Work").unwrap();
        id
    }

    /// One pass, which must end although something else hangs.
    fn pass(&self) {
        let (sup, (done, ended)) = (self.sup.clone(), std::sync::mpsc::channel());
        std::thread::spawn(move || {
            let _ = done.send(sup.tick().map_err(|e| format!("{e:#}")));
        });
        ended.recv_timeout(Duration::from_secs(30)).expect("one start held the engine").unwrap();
    }

    fn until(&self, what: &str, done: impl Fn() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(30), "timed out: {what}");
            self.pass();
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Waits until nothing runs beside the scheduler.
    fn rest(&self) {
        let start = Instant::now();
        while self.sup.inner.lock().unwrap().workers > 0 {
            assert!(start.elapsed() < Duration::from_secs(30), "a worker never ended");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn requested(&self) -> Vec<String> {
        crate::delegation::requested_starts(&self.s).unwrap()
    }

    fn told(&self) -> Vec<Message> {
        self.s.messages(crate::assistant::ID, 20).unwrap().into_iter().filter(|m| m.to == USER).collect()
    }
}

#[test]
fn other_conversations_go_on_while_one_start_hangs() {
    let (gate, resolver) = Gate::new();
    let mut e = Engine::new(resolver);
    e.main_chat();
    let slow = e.queued("Slow");
    let other = e.team("Other");
    e.s.send_message(&other.team_id, USER, "lead", "Work").unwrap();
    e.pass();
    assert!(e.sup.is_running(&other.id), "the other team did not start");
    gate.entered.recv_timeout(Duration::from_secs(30)).unwrap();
    for _ in 0..3 {
        e.pass();
    }
    assert!(gate.entered.try_recv().is_err(), "the same start ran twice");
    assert!(!e.sup.is_launched(&slow));
    assert_eq!(e.requested(), [slow.clone()], "closing Anton now would lose the start");
    gate.release();
    e.until("the slow thread", || e.sup.is_launched(&slow) && e.requested().is_empty());
    assert!(e.told().is_empty());
}

#[test]
fn a_codex_that_does_not_answer_holds_only_its_own_turn_and_the_owner_sees_why() {
    for stopped in [true, false] {
        let folder = tempfile::tempdir().unwrap();
        let codex = CliCommand::plain(folder.path().join("no-such-codex.exe"));
        let found = codex.clone();
        let mut e = Engine::new(Arc::new(move |p| if p == Provider::Codex { Some(found.clone()) } else { waits() }));
        e.sup.mcp_exe = folder.path().join("jarvis-mcp.exe");
        std::fs::write(&e.sup.mcp_exe, "x").unwrap();
        crate::gate::calls::never_answers(&codex);
        let mut slow = e.team("Slow");
        (slow.provider, slow.model) = (Provider::Codex, "fixture".into());
        e.s.update_member(&slow).unwrap();
        let other = e.team("Other");
        for team in [&slow.team_id, &other.team_id] {
            e.s.send_message(team, USER, "lead", "Work").unwrap();
        }
        e.pass();
        assert!(e.sup.is_running(&other.id) && e.sup.is_running(&slow.id));
        if stopped {
            e.sup.stop(&slow.team_id).unwrap();
            e.sup.stop(&other.team_id).unwrap();
            e.rest();
            assert_eq!(Waiting::of(&e.s.runtime(&slow.id)), None);
            continue;
        }
        e.until("the reason", || Waiting::of(&e.s.runtime(&slow.id)) == Some(Waiting::Codex));
        // The button asks again. This Codex is not there, so the answer is a no and the turn goes on without the check.
        e.sup.try_now(&slow.team_id).unwrap();
        let logs = || e.s.recent_logs(&slow.team_id, 20).unwrap();
        e.until("the turn", || logs().iter().any(|l| l.text.starts_with("Codex tog inte emot")) && e.s.runtime(&slow.id).status == RunStatus::Error);
    }
}

#[test]
fn a_click_during_the_start_of_the_same_chat_counts() {
    let (gate, resolver) = Gate::new();
    let mut e = Engine::new(resolver);
    e.main_chat();
    let chat = e.queued("Slow");
    let me = e.s.member_by_name(&chat, crate::assistant::NAME).unwrap().unwrap();
    e.pass();
    gate.entered.recv_timeout(Duration::from_secs(30)).unwrap();
    e.s.update_runtime(&me.id, |rt| rt.status = RunStatus::Error).unwrap();
    let rt = e.s.runtime(&me.id);
    assert!(e.sup.try_resume_current(&me.id, Some((rt.status, rt.updated_at))).unwrap());
    assert_eq!(e.s.runtime(&me.id).status, RunStatus::Idle);
    gate.release();
    e.until("the chat", || e.sup.is_running(&me.id) && e.requested().is_empty());
    assert!(e.told().is_empty());
}

#[test]
fn many_queued_starts_take_turns() {
    let (gate, resolver) = Gate::new();
    let mut e = Engine::new(resolver);
    e.main_chat();
    let ids: Vec<String> = (0..queued::AT_ONCE + 2).map(|n| e.queued(&format!("Thread {n}"))).collect();
    e.pass();
    e.pass();
    assert_eq!(e.sup.inner.lock().unwrap().starting.len(), queued::AT_ONCE);
    gate.release();
    e.until("every thread", || ids.iter().all(|id| e.sup.is_launched(id)));
    e.until("free places", || e.sup.inner.lock().unwrap().starting.is_empty());
}

#[test]
fn a_queued_start_that_fails_or_crashes_is_told_once() {
    for crash in [false, true] {
        let mut e = Engine::new(Arc::new(move |p| match p {
            Provider::Codex if crash => panic!("expected in this test"),
            Provider::Codex => None,
            _ => waits(),
        }));
        e.main_chat();
        let id = e.queued("Broken");
        e.until("the message", || !e.told().is_empty());
        for _ in 0..3 {
            e.pass();
        }
        let told = e.told();
        assert!(told.len() == 1 && told[0].text.starts_with("Jag kunde inte starta"), "{told:?}");
        assert_eq!(told[0].text.contains("Internt fel: expected in this test"), crash, "{told:?}");
        assert!(e.requested().is_empty() && !e.sup.is_launched(&id));
        let me = e.s.member_by_name(&id, crate::assistant::NAME).unwrap().unwrap();
        assert_eq!(e.s.pending_inbox(&me.id).unwrap().len(), 1, "the work is still there");
    }
}

#[test]
fn a_crash_while_a_turn_is_prepared_is_shown_and_not_repeated_for_ever() {
    let asked = Arc::new(AtomicU32::new(0));
    let count = asked.clone();
    let mut e = Engine::new(Arc::new(move |_| -> Option<CliCommand> {
        count.fetch_add(1, Ordering::SeqCst);
        panic!("expected in this test")
    }));
    let lead = e.team_in_git("Crash");
    e.s.send_message(&lead.team_id, USER, "lead", "Work").unwrap();
    for _ in 0..10 {
        e.pass();
        e.rest();
        assert_eq!(e.s.runtime(&lead.id).status, RunStatus::Error);
        // The wait before the next try is over at once.
        e.s.conn().execute("UPDATE meta SET value='0'||substr(value,instr(value,':')) WHERE key=?1",
            [format!("anton_retry:{}", lead.id)]).unwrap();
        e.sup.inner.lock().unwrap().recovered_at = 0;
    }
    let tries = asked.load(Ordering::SeqCst);
    assert!(tries < 10, "still tries after {tries} crashes");
    assert_eq!(e.s.runtime(&lead.id).last_error.as_deref(), Some("Internt fel: expected in this test"));
    assert!(!e.sup.is_running(&lead.id));
    assert_eq!(e.s.pending_inbox(&lead.id).unwrap().len(), 1, "the message is still there");
}

#[test]
fn a_start_that_was_stopped_or_archived_on_the_way_does_not_run() {
    for case in ["owner", "archived", "closing"] {
        let (gate, resolver) = Gate::new();
        let mut e = Engine::new(resolver);
        e.main_chat();
        let id = e.queued("Unwanted");
        e.pass();
        gate.entered.recv_timeout(Duration::from_secs(30)).unwrap();
        match case {
            "owner" => crate::delegation::set_owner_stopped(&e.s, &id, true).unwrap(),
            "archived" => crate::threads::set_archived(&e.s, &id, true).unwrap(),
            _ => e.sup.stop_all(),
        }
        gate.release();
        e.rest();
        assert!(!e.sup.is_launched(&id), "{case}");
        assert!(e.told().is_empty(), "{case}");
        assert_eq!(e.requested(), [id.clone()], "{case}: only a pass may take the request away");
        if case == "owner" {
            e.pass();
            assert!(e.requested().is_empty() && !e.sup.is_launched(&id));
        }
    }
}

#[test]
fn a_thread_that_is_brought_back_from_the_archive_starts_what_waited() {
    let mut e = Engine::new(Arc::new(|_| waits()));
    e.main_chat();
    let id = e.queued("Back");
    crate::threads::set_archived(&e.s, &id, true).unwrap();
    for _ in 0..2 {
        e.pass();
        e.rest();
    }
    assert!(!e.sup.is_launched(&id), "an archived thread started");
    crate::threads::set_archived(&e.s, &id, false).unwrap();
    e.until("the thread", || e.sup.is_launched(&id) && e.requested().is_empty());
}

#[test]
fn queued_starts_wait_for_a_waiting_update() {
    let mut e = Engine::new(Arc::new(|_| waits()));
    e.main_chat();
    let id = e.queued("Later");
    e.sup.set_draining(true);
    e.pass();
    assert!(e.sup.inner.lock().unwrap().starting.is_empty() && !e.sup.is_launched(&id));
    assert_eq!(e.requested(), [id.clone()], "the new version would not start it");
    e.sup.set_draining(false);
    e.until("the thread", || e.sup.is_launched(&id));
}

#[test]
fn a_message_during_the_owners_own_start_of_a_stopped_thread_keeps_its_request() {
    let (gate, resolver) = Gate::new();
    let mut e = Engine::new(resolver);
    e.main_chat();
    let id = e.queued("Stopped");
    crate::delegation::set_owner_stopped(&e.s, &id, true).unwrap();
    e.s.set_meta(&crate::delegation::start_key(&id), "").unwrap();
    let (sup, thread) = (e.sup.clone(), id.clone());
    let start = std::thread::spawn(move || sup.launch(&thread, LaunchOptions::default()).map(drop));
    gate.entered.recv_timeout(Duration::from_secs(30)).unwrap();
    e.sup.deliver_personal(&mut e.s, &id, "Go on with the map".into()).unwrap();
    assert!(!crate::delegation::is_owner_stopped(&e.s, &id), "his message waits behind his old stop");
    crate::delegation::set_owner_stopped(&e.s, &id, true).unwrap();
    e.pass();
    assert_eq!(e.requested(), [id.clone()], "if that start fails, nobody answers him");
    gate.release();
    start.join().unwrap().unwrap();
    e.until("the thread", || e.sup.is_launched(&id) && e.requested().is_empty());
}

#[test]
fn a_restart_that_a_close_cuts_off_goes_on_at_the_next_start() {
    let (gate, resolver) = Gate::first();
    let mut e = Engine::new(resolver);
    let project = e.team("Project").team_id;
    e.s.send_message(&project, "tester", "lead", "Work").unwrap();
    let (sup, team) = (e.sup.clone(), project.clone());
    let restart = std::thread::spawn(move || sup.relaunch(&team, LaunchOptions::default()).map(drop));
    gate.entered.recv_timeout(Duration::from_secs(30)).unwrap();
    assert!(e.requested().is_empty());
    e.sup.end_all_turns();
    gate.release();
    assert!(restart.join().unwrap().is_err());
    assert_eq!(e.requested(), [project], "the message waits until the owner starts it");
}

#[test]
fn a_message_that_was_given_out_before_its_program_existed_is_found_again() {
    let mut e = Engine::new(Arc::new(|_| waits()));
    e.main_chat();
    let id = e.queued("Thread");
    let me = e.s.member_by_name(&id, crate::assistant::NAME).unwrap().unwrap();
    let (project, stopped) = (e.team("Project"), e.team("Stopped"));
    for m in [&project, &stopped] {
        e.s.send_message(&m.team_id, "tester", "lead", "Work").unwrap();
    }
    for m in [&me, &project, &stopped] {
        let ids: Vec<String> = e.s.pending_inbox(&m.id).unwrap().into_iter().map(|x| x.id).collect();
        e.s.reserve_argument_turn(&m.id, &ids, &[]).unwrap();
    }
    e.sup.stop_all();
    crate::delegation::set_owner_stopped(&e.s, &stopped.team_id, true).unwrap();
    let next = Supervisor::new(e.tmp.path().join("jarvis.db"), e.tmp.path().join("data"), "unused".into(), Arc::new(|_| None));
    next.recover().unwrap();
    let rt = e.s.runtime(&me.id);
    assert_eq!((rt.status, rt.last_error.as_deref()), (RunStatus::Error, Some(recover::CUT_OFF)), "no card");
    assert_eq!(crate::threads::resume(&e.s, |_| false).unwrap(), [id]);
    // A project goes on by itself, once.
    let rt = e.s.runtime(&project.id);
    assert!(rt.status == RunStatus::Error && recover::goes_on_by_itself(rt.last_error.as_deref().unwrap()), "{rt:?}");
    assert!(e.requested().contains(&project.team_id));
    assert_eq!(e.s.runtime(&stopped.id).status, RunStatus::Offline);
    assert!(!e.requested().contains(&stopped.team_id));
}

#[test]
fn a_message_during_an_automatic_start_does_not_wait_for_the_next_try() {
    let (gate, resolver) = Gate::new();
    let mut e = Engine::new(resolver);
    e.main_chat();
    let id = e.queued("Waits");
    let me = e.s.member_by_name(&id, crate::assistant::NAME).unwrap().unwrap();
    let given = vec![e.s.pending_inbox(&me.id).unwrap().remove(0).id];
    let why = "getaddrinfo ENOTFOUND api.example.invalid";
    assert!(e.s.commit_turn_start(&me.id, &given, u32::MAX, "Works", None).unwrap());
    e.s.fail_turn(&me.id, &given, &format!("{why}{}", recover::AGAIN), true).unwrap();
    // The fifth failure in a row waits for an hour.
    for _ in 0..5 {
        assert_eq!(e.sup.note_failure(&e.s, &me, why, recover::Facts::default()), Some(true));
    }
    e.pass();
    gate.entered.recv_timeout(Duration::from_secs(30)).unwrap();
    // Later than the error also when the clock is coarse.
    std::thread::sleep(Duration::from_millis(20));
    e.sup.deliver_personal(&mut e.s, &id, "Go on with the map".into()).unwrap();
    std::thread::sleep(Duration::from_millis(20));
    gate.release();
    e.until("the answer to the message", || e.sup.is_running(&me.id));
}

#[test]
fn the_main_chat_is_started_when_nothing_else_runs() {
    let mut e = Engine::new(Arc::new(|_| waits()));
    e.main_chat();
    let project = e.team("Project").team_id;
    e.sup.inner.lock().unwrap().launched.clear();
    e.s.set_meta(&crate::delegation::start_key(&project), &project).unwrap();
    for _ in 0..2 {
        e.pass();
        e.rest();
    }
    assert!(!e.sup.is_launched(&project), "a project started without Anton");
    e.s.set_meta(&crate::delegation::start_key(crate::assistant::ID), crate::assistant::ID).unwrap();
    e.until("the main chat and then the project", || {
        e.sup.is_launched(crate::assistant::ID) && e.sup.is_launched(&project) && e.requested().is_empty()
    });
}

#[test]
fn a_queued_start_leaves_a_team_to_the_update_that_takes_it_back() {
    let mut e = Engine::new(Arc::new(|_| waits()));
    e.main_chat();
    let id = e.queued("Cut off");
    e.sup.inner.lock().unwrap().relaunching.insert(id.clone(), 1);
    e.pass();
    assert!(e.sup.inner.lock().unwrap().starting.is_empty() && !e.sup.is_launched(&id));
    assert_eq!(e.requested(), [id.clone()]);
    e.sup.inner.lock().unwrap().relaunching.clear();
    e.until("the thread", || e.sup.is_launched(&id));
}

#[test]
#[cfg(windows)]
fn a_start_that_meets_an_old_git_in_its_checkout_is_tried_again_by_itself() {
    use std::os::windows::fs::OpenOptionsExt;
    let mut e = Engine::new(Arc::new(|_| waits()));
    e.main_chat();
    let lead = e.team_in_git("Old Git");
    let id = lead.team_id.clone();
    e.sup.inner.lock().unwrap().launched.remove(&id);
    let dir = e.sup.worktree_for(&e.s.team(&id).unwrap(), &lead).unwrap();
    let meta = PathBuf::from(crate::storage::git_text(&dir, &["rev-parse", "--absolute-git-dir"]).unwrap().trim());
    std::fs::remove_file(meta.join("index")).unwrap();
    std::fs::write(meta.join("locked"), "initializing").unwrap();
    // Git lets others read and write its lock while it works, but not remove it.
    let git = std::fs::File::options().write(true).create_new(true).share_mode(3).open(meta.join("index.lock")).unwrap();
    e.sup.launch_automatically(&id).unwrap();
    assert!(!e.sup.is_launched(&id), "the agent works while Git writes the files");
    assert_eq!(e.requested(), [id.clone()], "nobody would start the team");
    drop(git);
    e.until("the team", || e.sup.is_launched(&id) && e.requested().is_empty());
    assert!(e.told().is_empty());
}

#[test]
fn a_turn_that_is_slow_to_start_holds_nobody_else() {
    for in_git in [true, false] {
        let (gate, resolver) = Gate::first();
        let mut e = Engine::new(resolver);
        let slow = if in_git { e.team_in_git("Slow") } else { e.team("Slow") };
        let other = e.team("Other");
        e.s.send_message(&slow.team_id, USER, "lead", "Work").unwrap();
        e.pass();
        gate.entered.recv_timeout(Duration::from_secs(30)).unwrap();
        e.s.send_message(&other.team_id, USER, "lead", "Work").unwrap();
        e.until("the other team", || e.s.runtime(&other.id).pid.is_some());
        let runs = |e: &Engine| crate::org::list_runs_for_team(&e.s, &slow.team_id, 10).unwrap();
        assert!(e.sup.is_running(&slow.id) && runs(&e).is_empty(), "the slot is what keeps a second start away");
        assert_eq!(e.s.pending_inbox(&slow.id).unwrap().len(), 1, "read before the agent started");
        gate.release();
        e.until("the slow turn", || e.s.runtime(&slow.id).pid.is_some());
        let runs = runs(&e);
        assert_eq!(runs.len(), 1, "{runs:?}");
        if in_git {
            let head = crate::storage::git_text(&e.tmp.path().join("repo"), &["rev-parse", "HEAD"]).unwrap();
            assert_eq!(runs[0].head_before.as_deref(), Some(head.as_str()));
        }
    }
}

#[test]
fn a_stop_wins_over_a_turn_that_waits_for_its_checkout() {
    let (gate, resolver) = Gate::first();
    let mut e = Engine::new(resolver);
    let lead = e.team_in_git("Stopped");
    e.s.send_message(&lead.team_id, USER, "lead", "Work").unwrap();
    e.pass();
    gate.entered.recv_timeout(Duration::from_secs(30)).unwrap();
    e.sup.stop(&lead.team_id).unwrap();
    gate.release();
    e.rest();
    let rt = e.s.runtime(&lead.id);
    assert!(rt.status == RunStatus::Offline && rt.pid.is_none() && rt.last_error.is_none(), "{rt:?}");
    assert!(!e.sup.is_running(&lead.id));
    assert!(crate::org::list_runs_for_team(&e.s, &lead.team_id, 10).unwrap().is_empty());
    assert_eq!(e.s.pending_inbox(&lead.id).unwrap().len(), 1, "the message is still there");
}

#[test]
fn a_start_with_new_conversations_does_not_hold_the_window_while_it_saves() {
    let mut e = Engine::new(Arc::new(|_| waits()));
    let lead = e.team("Fresh");
    e.sup.stop(&lead.team_id).unwrap();
    // The write that forgets the old conversation takes long, as on a busy database.
    e.s.conn().execute_batch(&format!(
        "INSERT INTO meta(key,value) VALUES('account_handoff:{}','1');
         CREATE VIEW work AS WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<4000000) SELECT i FROM n;
         CREATE TRIGGER slow BEFORE DELETE ON meta WHEN OLD.key GLOB 'account_handoff:*' BEGIN SELECT sum(i) FROM work; END;",
        lead.id)).unwrap();
    let (sup, team) = (e.sup.clone(), lead.team_id.clone());
    let start = Instant::now();
    let launch = std::thread::spawn(move || sup.launch(&team, LaunchOptions { fresh_sessions: true, ..Default::default() }).map(drop));
    let mut longest = Duration::ZERO;
    while !launch.is_finished() {
        let asked = Instant::now();
        e.sup.is_launched(&lead.team_id);
        longest = longest.max(asked.elapsed());
        std::thread::sleep(Duration::from_millis(1));
    }
    let took = start.elapsed();
    launch.join().unwrap().unwrap();
    assert!(e.sup.is_launched(&lead.team_id));
    assert_eq!(e.s.get_meta(&format!("account_handoff:{}", lead.id)), None);
    assert!(longest * 2 < took, "the window waited {longest:?} of {took:?}");
}

#[test]
fn a_handover_folder_where_nothing_is_new_saves_nothing() {
    let mut e = Engine::new(Arc::new(|_| None));
    let folder = e.tmp.path().join("Notes-coord").join("handover");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("one.md"), "read before").unwrap();
    e.team("notes");
    let prefs = crate::prefs::Prefs { handover_on: true, handover_dir: folder.display().to_string(), ..Default::default() };
    prefs.save(&e.s).unwrap();
    let check = || {
        let before = e.s.local_changes().unwrap();
        e.sup.inner.lock().unwrap().handover_at = None;
        e.sup.maybe_check_handovers(&e.s);
        e.s.local_changes().unwrap() - before
    };
    assert!(check() > 0, "the first look must be remembered");
    assert_eq!(check(), 0);
    std::fs::write(folder.join("two.md"), "still being written").unwrap();
    assert_eq!(check(), 0, "a note that is not settled is not remembered yet");
}

#[test]
fn budgets_are_not_added_up_in_every_pass() {
    let mut e = Engine::new(Arc::new(|_| None));
    let lead = e.team("Budget");
    let now = now_ms();
    crate::org::upsert_budget(&e.s, &crate::org::OrgBudget {
        id: "all".into(), scope_type: "global".into(), scope_id: "all".into(), metric: "tokens_daily".into(),
        limit_val: 1000.0, used_val: 0.0, window_start: now - 60_000, window_end: now + 3_600_000, updated_at: now,
    }, "system").unwrap();
    let pass_after = |last: Option<Instant>| {
        e.s.record_turn_usage(&lead.team_id, "lead", "claude", "balanced", 2, "sonnet", "medium", 70, 30).unwrap();
        e.sup.inner.lock().unwrap().budget_at = last;
        e.sup.tick_at(now_ms()).unwrap();
        crate::org::list_budgets(&e.s).unwrap()[0].used_val
    };
    assert_eq!(pass_after(None), 100.0);
    assert_eq!(pass_after(Some(Instant::now())), 100.0, "added up again at once");
    assert_eq!(pass_after(None), 300.0);
}
