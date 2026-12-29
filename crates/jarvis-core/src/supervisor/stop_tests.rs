//! A stop must win over the scheduler and over the turn that is ending. Database triggers
//! place the competing write at an exact point, so no test depends on timing.
use super::*;

pub(super) struct Fixture {
    pub(super) s: Store,
    pub(super) sup: Supervisor,
    pub(super) team: Team,
    pub(super) lead: Member,
    pub(super) _tmp: tempfile::TempDir,
}

impl Fixture {
    /// The agent is a real process that runs `script`.
    pub(super) fn new(script: &'static str) -> Self {
        Self::with(|_| CliCommand { program: "cmd".into(), prefix_args: vec!["/C".into(), format!("{script} & rem")] })
    }
    /// The same for a conversation with Anton. Its instructions are on the command line, and with them it is longer
    /// than the 8,191 characters that cmd takes. The real services are never started through cmd. PowerShell takes
    /// all that Windows allows, and gives cmd only the script.
    pub(super) fn with_long_instructions(script: &str) -> Self {
        assert!(!script.contains('\''), "it would end the text in PowerShell");
        Self::with(|dir| {
            let file = dir.join("agent.ps1");
            std::fs::write(&file, format!("cmd /C '{script}'\nexit $LASTEXITCODE\n")).unwrap();
            let mut args: Vec<String> = ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"].map(String::from).into();
            args.push(file.display().to_string());
            CliCommand { program: "powershell".into(), prefix_args: args }
        })
    }
    fn with(agent: impl FnOnce(&Path) -> CliCommand) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("jarvis.db");
        let mut s = Store::open(&db).unwrap();
        let team = Team { id: new_id(), name: "Stop fixture".into(), description: String::new(),
            project_path: tmp.path().display().to_string(), permission_mode: PermissionMode::Auto,
            isolate_plugins: true, created_at: now_ms() };
        let lead = Member::new(&team.id, "lead", true);
        s.create_team(&team, std::slice::from_ref(&lead)).unwrap();
        let agent = agent(tmp.path());
        let sup = Supervisor::new(db, tmp.path().join("data"), "unused".into(), Arc::new(move |_| Some(agent.clone())));
        sup.use_single_voice();
        sup.inner.lock().unwrap().launched.insert(team.id.clone());
        Self { s, sup, team, lead, _tmp: tmp }
    }
    pub(super) fn send(&mut self, text: &str) -> Message {
        self.s.send_message(&self.team.id, USER, "lead", text).unwrap()
    }
    pub(super) fn start(&self, trigger: TurnTrigger) -> StartResult {
        let inbox = self.s.pending_inbox(&self.lead.id).unwrap();
        let members = self.s.members(&self.team.id).unwrap();
        self.sup.start_turn_inner(&self.s, &self.team, &members, &self.lead, inbox, trigger, false).unwrap()
    }
    pub(super) fn runtime(&self) -> MemberRuntime {
        self.s.runtime(&self.lead.id)
    }
    /// Pauses the agent, as another thread's stop would, when `event` happens in the database.
    fn pause_on(&self, event: &str) {
        self.s.conn().execute_batch(&format!(
            "CREATE TRIGGER stop_lands {event} BEGIN
                UPDATE runtime SET status='paused', pid=NULL, updated_at={}; END;", now_ms() + 60_000,
        )).unwrap();
    }
    pub(super) fn runs(&self) -> Vec<crate::org::OrgRun> {
        crate::org::list_runs_for_team(&self.s, &self.team.id, 10).unwrap()
    }
    pub(super) fn wait_for_workers(&self) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while self.sup.inner.lock().unwrap().workers > 0 {
            assert!(Instant::now() < deadline, "a worker never ended");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.sup.stop_all_and_wait(Duration::from_secs(5));
    }
}

pub(super) const WAITS: &str = "ping -n 31 127.0.0.1 >nul";

#[cfg(windows)]
#[test]
fn a_command_that_outlived_its_agent_is_stopped_and_nobody_elses() {
    let mut agent = std::process::Command::new("cmd").args(["/C", "ping -n 31 127.0.0.1 & rem"])
        .stdout(Stdio::piped()).spawn().unwrap();
    let (_, born) = process_identity(agent.id()).unwrap();
    // The command's first line shows that it runs. Until then it can end together with its parent.
    let mut said = BufReader::new(agent.stdout.take().unwrap());
    let mut line = String::new();
    while line.trim().is_empty() {
        line.clear();
        assert!(said.read_line(&mut line).unwrap() > 0, "the command never started");
    }
    let (command, _) = winproc::parents().into_iter()
        .find(|p| p.1 == agent.id() && process_identity(p.0).is_some_and(|i| i.0 == "ping")).unwrap();
    // Only the agent ends, as when its command starts a moment too late to be seen.
    agent.kill().unwrap();
    agent.wait().unwrap();
    let (_, command_born) = process_identity(command).expect("the command ended with the agent");
    // Older than the process that has the number now: it belongs to an earlier one.
    end_tree(vec![(agent.id(), command_born + 1)]);
    assert!(process_identity(command).is_some(), "another process's command was stopped");
    end_tree(vec![(agent.id(), born)]);
    let deadline = Instant::now() + Duration::from_secs(20);
    while process_identity(command).is_some_and(|i| i.1 == command_born) {
        assert!(Instant::now() < deadline, "the agent's command went on");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// An agent, the shell that it has started and the command in the shell.
#[cfg(windows)]
fn agent_with_a_shell() -> (std::process::Child, [(u32, u64); 3]) {
    use std::os::windows::process::CommandExt;
    let mut agent = std::process::Command::new("cmd").raw_arg("/C cmd /C \"ping -n 31 127.0.0.1 & rem\" & rem")
        .stdout(Stdio::piped()).spawn().unwrap();
    let mut said = BufReader::new(agent.stdout.take().unwrap());
    let mut line = String::new();
    while line.trim().is_empty() {
        line.clear();
        assert!(said.read_line(&mut line).unwrap() > 0, "the command never started");
    }
    let all = winproc::parents();
    let child = |of: u32| all.iter().filter(|p| p.1 == of).find_map(|p| Some((p.0, process_identity(p.0).filter(|i| i.0 != "conhost")?.1))).unwrap();
    let own = (agent.id(), process_identity(agent.id()).unwrap().1);
    let shell = child(own.0);
    (agent, [own, shell, child(shell.0)])
}

/// taskkill can fail on a busy computer. The stopped agent then went on, and its next turn waited for it.
#[cfg(windows)]
#[test]
fn an_agent_and_its_commands_are_stopped_without_the_help_of_another_program() {
    let gone = |pid: u32, born: u64| {
        let start = Instant::now();
        while process_identity(pid).is_some_and(|i| i.1 == born) {
            if start.elapsed() > Duration::from_secs(10) { return false; }
            std::thread::sleep(Duration::from_millis(5));
        }
        true
    };
    for shell_ends_first in [false, true] {
        let (mut agent, [own, shell, command]) = agent_with_a_shell();
        TASKKILLS.set(0);
        if shell_ends_first {
            // As when jarvis-mcp ends together with its agent, between the listing and the end.
            let tree = whole_tree(own.0, own.1);
            for (pid, born) in [own, shell] {
                assert!(winproc::end(pid, born) && gone(pid, born));
            }
            assert_eq!(is_same(command.0, command.1), Some(true), "the command ended with its shell");
            end_tree(tree);
        } else {
            kill_tree(own.0);
        }
        for (what, (pid, born)) in [("agent", own), ("shell", shell), ("command", command)] {
            assert!(gone(pid, born), "the {what} went on, shell first: {shell_ends_first}");
        }
        assert_eq!(TASKKILLS.get(), 0);
        agent.wait().unwrap();
    }
    // Whoever has the number now is somebody else.
    let mut other = std::process::Command::new("ping").args(["-n", "31", "127.0.0.1"]).stdout(Stdio::null()).spawn().unwrap();
    let (_, born) = process_identity(other.id()).unwrap();
    end_process(other.id(), born + 1);
    assert!(other.try_wait().unwrap().is_none(), "a process with the number of an old one was stopped");
    end_process(other.id(), born);
    assert!(!other.wait().unwrap().success());
}

#[test]
fn the_slot_stays_taken_until_the_pause_is_saved() {
    let f = Fixture::new(WAITS);
    f.s.update_runtime(&f.lead.id, |r| r.status = RunStatus::Working).unwrap();
    let cancelled = Arc::new(AtomicBool::new(false));
    f.sup.inner.lock().unwrap().running.insert(f.lead.id.clone(),
        Running { team: f.lead.team_id.clone(), pid: None, token: 1, cancelled: cancelled.clone() });
    // The pause cannot be saved while this lock is held.
    f.s.conn().execute_batch("BEGIN IMMEDIATE").unwrap();
    let (sup, id) = (f.sup.clone(), f.lead.id.clone());
    let stop = std::thread::spawn(move || sup.interrupt(&id));
    while !cancelled.load(Ordering::SeqCst) {
        std::thread::yield_now();
    }
    let taken = f.sup.is_running(&f.lead.id);
    f.s.conn().execute_batch("COMMIT").unwrap();
    stop.join().unwrap().unwrap();
    assert!(taken, "a tick could start the agent again before the pause was saved");
    assert!(!f.sup.is_running(&f.lead.id));
    assert_eq!(f.runtime().status, RunStatus::Paused);
}

#[test]
fn a_stop_that_cannot_be_saved_still_ends_the_process() {
    let mut f = Fixture::new(WAITS);
    f.send("Work");
    assert!(matches!(f.start(TurnTrigger::Explicit), StartResult::Started));
    let pid = f.runtime().pid.unwrap();
    assert!(process_alive(pid));
    f.s.conn().execute_batch("CREATE TRIGGER no_pause BEFORE UPDATE ON runtime WHEN NEW.status='paused'
        BEGIN SELECT RAISE(ABORT, 'forced'); END;").unwrap();
    assert!(f.sup.interrupt(&f.lead.id).is_err());
    assert!(!process_alive(pid));
    assert!(!f.sup.is_running(&f.lead.id));
}

/// The agent is stopped at work, and the database refuses the pause.
fn with_unsaved_pause() -> Fixture {
    let mut f = Fixture::new(WAITS);
    f.send("Work");
    assert!(matches!(f.start(TurnTrigger::Explicit), StartResult::Started));
    f.s.conn().execute_batch("CREATE TRIGGER no_pause BEFORE UPDATE ON runtime WHEN NEW.status='paused'
        BEGIN SELECT RAISE(ABORT, 'forced'); END;").unwrap();
    assert!(f.sup.interrupt(&f.lead.id).is_err());
    f.wait_for_workers();
    f.sup.tick_at(now_ms()).unwrap();
    assert_eq!(f.runs().len(), 1, "the stopped agent started again");
    f
}

#[test]
fn an_agents_stop_that_was_not_saved_still_counts_and_is_saved_later() {
    for close in [false, true] {
        let f = with_unsaved_pause();
        f.s.conn().execute_batch("DROP TRIGGER no_pause").unwrap();
        if close { f.sup.stop_all() } else { f.sup.tick_at(now_ms()).unwrap() }
        // The owner has the button, with the work that was cut off.
        assert_eq!((f.runtime().status, f.s.held_inputs(&f.lead.id).unwrap().len()), (RunStatus::Paused, 1), "close {close}");
        assert!(f.sup.inner.lock().unwrap().unsaved_pauses.is_empty());
        f.sup.tick_at(now_ms()).unwrap();
        assert_eq!(f.runs().len(), 1);
    }
}

#[test]
fn a_message_after_a_stop_that_was_not_saved_still_wakes_the_agent() {
    let mut f = with_unsaved_pause();
    f.send("Do this instead");
    f.s.conn().execute_batch("DROP TRIGGER no_pause").unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while f.runs().len() < 2 {
        assert!(Instant::now() < deadline, "the message was not read: {:?}", f.runtime());
        f.sup.tick_at(now_ms()).unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn stopping_a_team_ends_its_agents_while_the_database_is_busy() {
    let f = Fixture::new(WAITS);
    f.sup.inner.lock().unwrap().running.insert(f.lead.id.clone(),
        Running { team: f.team.id.clone(), pid: Some(11), token: 1, cancelled: Arc::default() });
    f.s.conn().execute_batch("BEGIN IMMEDIATE").unwrap();
    let (sup, team) = (f.sup.clone(), f.team.id.clone());
    let (ended, pid) = std::sync::mpsc::channel();
    let stop = std::thread::spawn(move || sup.stop_with_terminator(&team, Stop::Owner, |pid| ended.send(pid).unwrap()));
    // The lock is still held. Without the order the sender is dropped when the stop gives up.
    let pid = pid.recv_timeout(Duration::from_secs(60));
    f.s.conn().execute_batch("COMMIT").unwrap();
    stop.join().unwrap().unwrap();
    assert_eq!(pid, Ok(11), "the agent worked on until the database was free");
    assert!(crate::delegation::is_owner_stopped(&f.s, &f.team.id));
}

#[test]
fn a_teams_agents_are_ended_at_the_same_time() {
    let f = Fixture::new(WAITS);
    for pid in 11..19 {
        f.sup.inner.lock().unwrap().running.insert(new_id(),
            Running { team: f.team.id.clone(), pid: Some(pid), token: 1, cancelled: Arc::default() });
    }
    let ending = AtomicU32::new(0);
    let start = Instant::now();
    f.sup.stop_with_terminator(&f.team.id, Stop::Close, |_| {
        ending.fetch_add(1, Ordering::SeqCst);
        // Each one takes until all are being ended.
        while ending.load(Ordering::SeqCst) < 8 && start.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(5));
        }
    }).unwrap();
    assert_eq!(ending.load(Ordering::SeqCst), 8);
    assert!(start.elapsed() < Duration::from_secs(20), "they were ended one after another");
}

#[test]
fn a_stop_that_was_not_saved_still_counts_and_is_saved_later() {
    let f = Fixture::new(WAITS);
    f.s.conn().execute_batch("CREATE TRIGGER no_stop BEFORE INSERT ON meta WHEN NEW.key LIKE 'owner_stopped:%'
        BEGIN SELECT RAISE(ABORT, 'forced'); END;").unwrap();
    assert!(f.sup.stop(&f.team.id).is_err());
    f.sup.launch_automatically(&f.team.id).unwrap();
    assert!(!f.sup.is_launched(&f.team.id), "the stopped team started by itself");
    f.s.conn().execute_batch("DROP TRIGGER no_stop").unwrap();
    f.sup.tick_at(now_ms()).unwrap();
    assert!(crate::delegation::is_owner_stopped(&f.s, &f.team.id));
    assert!(f.sup.inner.lock().unwrap().unsaved_stops.is_empty());
}

#[test]
fn one_agent_that_cannot_be_saved_does_not_leave_the_others_at_work() {
    let f = Fixture::new(WAITS);
    let dev = Member::new(&f.team.id, "dev", false);
    f.s.add_member(&dev).unwrap();
    for id in [&f.lead.id, &dev.id] {
        f.s.update_runtime(id, |r| r.status = RunStatus::Working).unwrap();
    }
    f.s.conn().execute_batch(&format!("CREATE TRIGGER no_lead BEFORE INSERT ON runtime WHEN NEW.member_id='{}'
        BEGIN SELECT RAISE(ABORT, 'forced'); END;", f.lead.id)).unwrap();
    assert!(f.sup.stop(&f.team.id).is_err());
    assert_eq!(f.s.runtime(&dev.id).status, RunStatus::Offline);
    f.s.conn().execute_batch("DROP TRIGGER no_lead").unwrap();
    f.sup.tick_at(now_ms()).unwrap();
    assert_eq!(f.runtime().status, RunStatus::Offline);
}

#[test]
fn a_tick_that_saw_the_agent_busy_does_not_undo_the_stop() {
    let mut f = Fixture::new(WAITS);
    f.send("Queued before the stop");
    f.s.update_runtime(&f.lead.id, |r| {
        r.status = RunStatus::Working;
        r.pid = Some(u32::MAX);
    }).unwrap();
    // The tick has read the busy row once it clears the PID of the ended process.
    f.pause_on("AFTER UPDATE ON runtime WHEN OLD.pid IS NOT NULL AND NEW.pid IS NULL");
    f.sup.tick_at(now_ms()).unwrap();
    assert_eq!(f.runtime().status, RunStatus::Paused);
    assert!(f.runs().is_empty(), "the queued message started a new turn");
}

#[test]
fn a_stop_before_the_slot_is_claimed_blocks_the_turn() {
    let mut f = Fixture::new(WAITS);
    f.send("Queued before the stop");
    f.s.update_runtime(&f.lead.id, |r| {
        r.status = RunStatus::Paused;
        r.updated_at = now_ms();
    }).unwrap();
    f.s.conn().execute("UPDATE runtime SET updated_at=updated_at+60000", []).unwrap();
    assert!(matches!(f.start(TurnTrigger::Inbox), StartResult::Deferred));
    assert!(matches!(f.start(TurnTrigger::LimitReset), StartResult::Deferred));
    assert!(f.runs().is_empty());
}

#[test]
fn a_turn_that_is_starting_does_not_overwrite_the_stop() {
    let mut f = Fixture::new(WAITS);
    let message = f.send("Queued before the stop");
    f.s.update_runtime(&f.lead.id, |r| r.status = RunStatus::Idle).unwrap();
    f.pause_on("AFTER INSERT ON org_runs");
    assert!(matches!(f.start(TurnTrigger::Inbox), StartResult::Deferred));
    let rt = f.runtime();
    assert_eq!((rt.status, rt.pid), (RunStatus::Paused, None));
    assert!(!f.sup.is_running(&f.lead.id));
    assert_eq!(f.s.pending_inbox(&f.lead.id).unwrap(), [message], "the message stays queued");
    assert_eq!(f.runs()[0].status, crate::org::RunLedgerStatus::Cancelled);
}

fn stop_while_the_turn_is_recorded(script: &'static str, recorded: crate::org::RunLedgerStatus) {
    let mut f = Fixture::new(script);
    f.send("Work");
    f.pause_on("AFTER UPDATE ON org_runs WHEN NEW.status IN ('completed','failed')");
    assert!(matches!(f.start(TurnTrigger::Explicit), StartResult::Started));
    f.wait_for_workers();
    assert_eq!(f.runs()[0].status, recorded);
    assert_eq!(f.runtime().status, RunStatus::Paused);
}

#[test]
fn a_finished_turn_does_not_overwrite_the_stop() {
    stop_while_the_turn_is_recorded("exit 0", crate::org::RunLedgerStatus::Completed);
}

#[test]
fn a_failed_turn_does_not_overwrite_the_stop() {
    stop_while_the_turn_is_recorded("exit 1", crate::org::RunLedgerStatus::Failed);
}

#[test]
fn a_message_sent_after_the_stop_starts_the_agent() {
    let mut f = Fixture::new(WAITS);
    f.send("Work");
    assert!(matches!(f.start(TurnTrigger::Explicit), StartResult::Started));
    f.sup.interrupt(&f.lead.id).unwrap();
    // The stop saved this time before it ended the process, so the watcher always writes later.
    f.wait_for_workers();
    let stopped_at = f.runtime().updated_at;
    let ended_at = f.runs()[0].ended_at.unwrap();
    assert!(stopped_at < ended_at, "the ending turn moved the time of the stop");
    let late = AgentEvent::Usage { input: 7, output: 3, cost_usd: 0.0 };
    f.sup.apply_event(&f.s, &f.team.id, &f.lead, "fixture", &late, &AtomicBool::new(true),
        &mut None, &mut None, &mut false, &mut 0, &mut 0, &mut 0.0).unwrap();
    assert_eq!((f.runtime().updated_at, f.runtime().input_tokens), (stopped_at, 7));
    f.send("Continue with this");
    f.sup.tick_at(now_ms()).unwrap();
    assert!(f.sup.is_running(&f.lead.id));
}

#[test]
fn a_stopped_turn_keeps_the_identity_of_its_replacement() {
    let mut f = Fixture::new(WAITS);
    f.send("Work");
    assert!(matches!(f.start(TurnTrigger::Explicit), StartResult::Started));
    let key = pid_born_key(&f.lead.id);
    // The replacement stores its identity as soon as the stopped turn's record closes.
    f.s.conn().execute_batch(&format!(
        "CREATE TRIGGER replaced AFTER UPDATE ON org_runs WHEN NEW.status='cancelled' BEGIN
            UPDATE meta SET value='1:2:replacement' WHERE key='{key}'; END;")).unwrap();
    f.sup.inner.lock().unwrap().running[&f.lead.id].cancelled.store(true, Ordering::SeqCst);
    kill_tree(f.runtime().pid.unwrap());
    f.wait_for_workers();
    assert_eq!(f.s.get_meta(&key).as_deref(), Some("1:2:replacement"));
}

/// A thread with a checkout of its own. Its folder for Anton's data comes last.
pub(super) fn thread(f: &mut Fixture) -> (Team, Member, PathBuf) {
    let (repo, data) = (f._tmp.path().join("projekt"), f._tmp.path().join("data"));
    std::fs::create_dir_all(&repo).unwrap();
    for args in [&["init", "-q"][..], &["-c", "user.name=A", "-c", "user.email=a@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "--allow-empty", "-m", "first"]] {
        crate::storage::git_text(&repo, args).unwrap();
    }
    let thread = crate::threads::create(&mut f.s, &data, "Tråd", repo.to_str()).unwrap();
    let me = f.s.members(&thread.id).unwrap().remove(0);
    f.sup.inner.lock().unwrap().launched.insert(thread.id.clone());
    (thread, me, data)
}

/// The team changes service while its agent is about to start. Nobody can see that before it has a run.
#[test]
fn an_agent_that_gets_another_service_during_its_start_begins_on_the_new_one() {
    let mut f = Fixture::new("exit 0");
    f.send("Draw the map");
    f.s.conn().execute_batch("CREATE TRIGGER moves BEFORE INSERT ON org_runs
        BEGIN UPDATE members SET provider='codex' WHERE is_lead=1; END;").unwrap();
    assert!(matches!(f.start(TurnTrigger::Explicit), StartResult::Deferred));
    assert_eq!(f.runs()[0].status, crate::org::RunLedgerStatus::Cancelled);
    assert!(!f.sup.is_running(&f.lead.id) && f.runtime().session_id.is_none());
    assert_eq!(f.s.pending_inbox(&f.lead.id).unwrap().len(), 1, "the message was used up");
    f.s.conn().execute_batch("DROP TRIGGER moves").unwrap();
    f.lead = f.s.member(&f.lead.id).unwrap();
    assert!(matches!(f.start(TurnTrigger::Explicit), StartResult::Started));
    f.wait_for_workers();
    assert_eq!(f.runs().iter().map(|run| run.provider.as_str()).collect::<HashSet<_>>(), HashSet::from(["claude", "codex"]));
}

#[test]
fn the_owner_is_told_once_about_a_start_that_hangs() {
    let mut f = Fixture::new(WAITS);
    let (thread, me, data) = thread(&mut f);
    f.sup.inner.lock().unwrap().running.insert(me.id.clone(),
        Running { team: thread.id.clone(), pid: None, token: 1, cancelled: Arc::default() });
    f.sup.start_pulse(&me.id);
    crate::assistant::ensure(&mut f.s, &data).unwrap();
    let told = |f: &Fixture| f.s.messages(crate::assistant::ID, 20).unwrap().iter().filter(|m| m.text.contains("har inte kommit igång")).count();
    for minute in 0..60 {
        f.sup.check_silence(&f.s, &thread, &me, false, now_ms() + minute * 60_000, || None).unwrap();
        assert_eq!(told(&f), usize::from(minute >= 20), "after {minute} minutes");
    }
}

/// The first thing that a service says can be a warning. The card still counts from the start.
#[test]
fn a_sign_of_life_does_not_start_the_clock_over() {
    let f = Fixture::new(WAITS);
    let heard_at = |status, stopped| {
        f.s.update_runtime_quietly(&f.lead.id, |r| (r.status, r.updated_at) = (status, 5)).unwrap();
        watchdog::heard(&f.s, &f.lead.id, &AtomicBool::new(stopped)).unwrap();
        f.runtime().updated_at
    };
    assert_eq!(heard_at(RunStatus::Starting, false), 5, "the clock of a start began again");
    assert!(heard_at(RunStatus::Working, false) > 5, "the service was not heard");
    assert_eq!(heard_at(RunStatus::Working, true), 5, "a stopped turn was heard");
}

/// The owner writes while a merge is being prepared. For a large project that takes longer than a
/// turn used to wait, and then the thread stopped with an error.
#[test]
fn a_message_during_a_merge_waits_until_it_is_done() {
    let mut f = Fixture::new(WAITS);
    let (thread, me, data) = thread(&mut f);
    // A merge has it from the moment it begins to prepare.
    let merge = workspace::lock(&data, &thread, &me).unwrap();
    f.s.send_message(&thread.id, USER, &me.name, "Fortsätt").unwrap();
    for _ in 0..2 {
        f.sup.tick_at(now_ms()).unwrap();
        assert!(!f.sup.is_running(&me.id), "a turn began during a merge");
    }
    let now = f.s.runtime(&me.id);
    assert_ne!(now.status, RunStatus::Error, "{:?}", now.last_error);
    assert_eq!(f.s.pending_inbox(&me.id).unwrap().len(), 1);
    drop(merge);
    f.sup.tick_at(now_ms()).unwrap();
    assert!(f.sup.is_running(&me.id), "{:?}", f.s.runtime(&me.id));
}

/// The thread rests, so its start needs the checkout first. The engine starts it after the merge.
#[test]
fn a_message_that_wakes_a_thread_during_a_merge_is_saved() {
    let mut f = Fixture::new(WAITS);
    let (thread, me, data) = thread(&mut f);
    f.sup.inner.lock().unwrap().launched.remove(&thread.id);
    let _merge = workspace::lock(&data, &thread, &me).unwrap();
    f.sup.deliver_personal(&mut f.s, &thread.id, "Fortsätt".into()).unwrap();
    assert_eq!(f.s.pending_inbox(&me.id).unwrap().len(), 1);
    assert_eq!(f.s.get_meta(&crate::delegation::start_key(&thread.id)), Some(thread.id), "nothing starts it later");
}

/// A merge or discard was cut off in the thread's checkout and cannot be repaired yet.
#[test]
fn a_thread_waits_for_a_half_made_change_and_then_goes_on() {
    let mut f = Fixture::new(WAITS);
    let (thread, me, data) = thread(&mut f);
    let change = data.join("worktrees").join(&thread.id).join(".change-1");
    std::fs::create_dir_all(&change).unwrap();
    std::fs::write(change.join("journal.json"), "{}").unwrap();
    f.s.send_message(&thread.id, USER, &me.name, "Fortsätt").unwrap();
    for _ in 0..2 {
        f.sup.tick_at(now_ms()).unwrap();
        assert!(!f.sup.is_running(&me.id), "a turn began in a half moved folder");
        f.wait_for_workers();
    }
    assert_eq!(f.s.pending_inbox(&me.id).unwrap().len(), 1);
    assert_ne!(f.s.runtime(&me.id).status, RunStatus::Error);
    let why = crate::threads::changes::note(&f.s, &thread.id).expect("the owner is not told");
    assert!(why.starts_with("Tråden kan inte arbeta förrän"), "{why}");
    let rt = f.s.runtime(&me.id);
    assert!(rt.activity == why && crate::threads::held(&rt), "Anton says that it starts in a moment: {rt:?}");

    std::fs::remove_dir_all(&change).unwrap();
    f.sup.tick_at(now_ms()).unwrap();
    assert!(f.sup.is_running(&me.id), "{:?}", f.s.runtime(&me.id));
    assert_eq!(crate::threads::changes::note(&f.s, &thread.id), None);
}

/// A team that works in the project itself could otherwise commit half of a merge.
#[test]
fn a_team_waits_until_a_cut_off_merge_in_its_project_is_repaired() {
    let mut f = Fixture::new(WAITS);
    let (thread, _, data) = thread(&mut f);
    let change = data.join("worktrees").join(&thread.id).join(".change-1");
    std::fs::create_dir_all(&change).unwrap();
    std::fs::write(change.join("journal.json"), "{}").unwrap();
    f.s.conn().execute("UPDATE teams SET project_path=?1 WHERE id=?2", [&thread.project_path, &f.team.id]).unwrap();
    f.send("Work");
    for _ in 0..3 {
        f.sup.tick_at(now_ms()).unwrap();
        assert!(!f.sup.is_running(&f.lead.id), "it works among half merged files");
        // The repair is tried, and it fails.
        f.wait_for_workers();
    }
    assert!(crate::threads::changes::waits(&f.s, &thread.id), "it was never tried");
    assert_ne!(f.runtime().status, RunStatus::Error);
    let said = || -> Vec<String> { f.s.logs_since(&f.team.id, 0, 50).unwrap().into_iter().map(|l| l.text).filter(|t| t.starts_with("Väntar tills en ändring i projektmappen")).collect() };
    assert_eq!(said().len(), 1, "the team does not say why it waits, or says it again and again");
    assert!(said()[0].ends_with("står orsaken i tråden \"Tråd\"."), "{:?}", said());
    crate::threads::set_archived(&f.s, &thread.id, true).unwrap();
    f.sup.tick().unwrap();
    f.wait_for_workers();
    assert!(said().len() == 2 && said()[1].ends_with("står orsaken i huvudchatten."), "nobody can open that thread: {:?}", said());
    crate::threads::changes::leave_as_it_is(&f.s, &data, &thread.id).unwrap();
    assert!(change.join("left.json").is_file());
    f.sup.tick_at(now_ms()).unwrap();
    assert!(f.sup.is_running(&f.lead.id), "{:?}", f.runtime());
}

/// A repair can take minutes. One that waited behind it would begin as soon as it had ended, and the owner
/// would never get to leave the change as it is.
#[test]
fn only_one_repair_at_a_time_waits_for_a_thread() {
    let mut f = Fixture::new(WAITS);
    let (thread, me, data) = thread(&mut f);
    let change = data.join("worktrees").join(&thread.id).join(".change-1");
    std::fs::create_dir_all(&change).unwrap();
    std::fs::write(change.join("journal.json"), "{}").unwrap();
    f.s.conn().execute("UPDATE teams SET project_path=?1 WHERE id=?2", [&thread.project_path, &f.team.id]).unwrap();
    let busy = workspace::lock(&data, &thread, &me).unwrap();
    f.send("Work");
    f.sup.tick().unwrap();
    assert!(f.sup.mended_lately(&thread.id), "the next tick starts another one");
    drop(busy);
    f.wait_for_workers();
    assert!(!f.sup.mended_lately(&thread.id), "it is never tried again");
}

/// The stop lands after the watcher has decided that the work goes on by itself.
fn stop_while_the_continuation_is_saved(f: &mut Fixture) {
    f.pause_on("AFTER INSERT ON meta WHEN NEW.key LIKE 'limit_held:%'");
    f.send("Work");
    assert!(matches!(f.start(TurnTrigger::Explicit), StartResult::Started));
}

fn assert_stays_stopped(f: &Fixture) {
    f.wait_for_workers();
    assert!(f.s.get_meta(&format!("limit_held:{}", f.lead.id)).is_some(), "the stop never met a continuation");
    for _ in 0..3 {
        f.sup.tick_at(now_ms()).unwrap();
    }
    assert_eq!((f.runtime().status, f.runs().len()), (RunStatus::Paused, 1), "the stopped work went on");
    assert!(limit_wait::cut_off(&f.s, &f.lead, &f.runtime()).unwrap().is_none());
}

#[test]
fn a_limit_in_the_middle_of_the_work_does_not_restart_a_stopped_agent() {
    let mut f = Fixture::new("type answer.jsonl & exit 1");
    std::fs::write(f._tmp.path().join("answer.jsonl"), concat!(
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Write","input":{"file_path":"a"}}]}}"#, "\n",
        r#"{"type":"result","is_error":true,"result":"You've hit your session limit"}"#, "\n")).unwrap();
    // With room on another account the work would move there at once.
    f.s.add_account(&Account { id: "backup".into(), name: "backup".into(), provider: Provider::Claude,
        config_dir: String::new(), created_at: now_ms() }).unwrap();
    stop_while_the_continuation_is_saved(&mut f);
    assert_stays_stopped(&f);
}

#[test]
fn a_limit_in_the_middle_of_the_work_says_when_it_goes_on() {
    let mut f = Fixture::new("type answer.jsonl & exit 1");
    let resets = chrono::Local::now() + chrono::Duration::hours(50);
    let limit = serde_json::json!({"type":"rate_limit_event","rate_limit_info":{"status":"rejected","resetsAt":resets.timestamp(),"rateLimitType":"seven_day","utilization":1}});
    std::fs::write(f._tmp.path().join("answer.jsonl"), [
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Write","input":{"file_path":"a"}}]}}"#, limit.to_string().as_str(),
        r#"{"type":"result","is_error":true,"result":"You've hit your weekly limit"}"#, ""].join("\n")).unwrap();
    f.send("Work");
    assert!(matches!(f.start(TurnTrigger::Explicit), StartResult::Started));
    f.wait_for_workers();
    let when = resets.format("%d/%m %H:%M");
    assert_eq!(humanize_error(&f.runtime().last_error.unwrap()),
        format!("Kvoten tog slut mitt i arbetet. Anton fortsätter av sig själv {when} och kontrollerar först vad som redan är gjort."));

    // The owner asks for another try, and Anton is started again before the quota is back.
    let waits = |f: &Fixture| {
        f.sup.tick().unwrap();
        assert_eq!((f.runtime().status, f.runtime().activity), (RunStatus::Idle, format!("{}: {when}", accounts::WAITING)));
        assert_eq!((f.s.pending_inbox(&f.lead.id).unwrap().len(), f.runs().len()), (1, 1));
        assert!(limit_wait::waits(&f.s, &f.lead.id).unwrap());
    };
    assert!(f.sup.try_resume_current(&f.lead.id, None).unwrap());
    waits(&f);
    f.sup.launch_automatically(&f.team.id).unwrap();
    assert_eq!(f.runtime().status, RunStatus::Idle, "{:?}", f.runtime().last_error);
    waits(&f);
}

#[test]
fn a_silent_service_does_not_restart_a_stopped_agent() {
    let mut f = Fixture::new(WAITS);
    stop_while_the_continuation_is_saved(&mut f);
    let now = now_ms();
    for minute in 0..=20 {
        f.sup.check_silence(&f.s, &f.team, &f.lead, false, now + minute * 60_000, || Some(HashSet::new())).unwrap();
    }
    assert_stays_stopped(&f);
}

/// The owner can be writing in a program that the agent opened for him.
#[cfg(windows)]
#[test]
fn a_silent_agent_with_a_window_is_stopped_after_a_notice() {
    let mut f = Fixture::new("ping -n 61 127.0.0.1 >nul");
    f.send("Open the editor");
    assert!(matches!(f.start(TurnTrigger::Inbox), StartResult::Started));
    let shell = f.runtime().pid.unwrap();
    static SEEN: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());
    let deadline = Instant::now() + Duration::from_secs(20);
    while SEEN.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "the editor never opened");
        SEEN.lock().unwrap().extend(winproc::parents().into_iter()
            .find(|p| p.1 == shell && process_identity(p.0).is_some_and(|i| i.0 == "ping")).map(|p| p.0));
        std::thread::sleep(Duration::from_millis(5));
    }
    let pulse = f.sup.inner.lock().unwrap().pulses.get(&f.lead.id).cloned().unwrap();
    let begun = now_ms();
    pulse.line(begun);
    let look = |minute: i64| {
        f.sup.check_silence(&f.s, &f.team, &f.lead, false, begun + minute * 60_000, || Some(SEEN.lock().unwrap().iter().copied().collect())).unwrap();
        let chat = recover::owner_chat(&f.s, &f.team).unwrap();
        let told: Vec<String> = f.s.messages(&chat, 20).unwrap().into_iter().map(|m| m.text).filter(|text| text.contains("Spara det du vill ha kvar i")).collect();
        (told, pulse.stopped())
    };
    for minute in 0..=22 {
        let (told, stopped) = look(minute);
        assert!(told.len() == usize::from(minute >= 20) && !stopped, "after {minute} minutes: {told:?}");
        assert!(told.iter().all(|text| text.contains("lead (Stop fixture)") && text.ends_with("stängs ping.")), "{told:?}");
    }
    // An answer ends that silence, and the next one is told about again.
    pulse.line(begun + 22 * 60_000);
    for minute in 23..=44 {
        let (told, stopped) = look(minute);
        assert!(told.len() == 1 + usize::from(minute >= 42) && !stopped, "after {minute} minutes: {told:?}");
    }
    // Another program can hold something else, and then he gets the time again.
    SEEN.lock().unwrap().push(shell);
    for minute in 45..=47 {
        let (told, stopped) = look(minute);
        assert!(told.len() == 3 && !stopped && told.iter().any(|text| text.ends_with("stängs cmd, ping.")), "after {minute} minutes: {told:?}");
    }
    assert!(f.sup.is_running(&f.lead.id));
    assert!(look(48).1);
    f.wait_for_workers();
    assert!(f.runtime().last_error.unwrap().contains(watchdog::NO_ANSWER));
}

#[test]
fn a_report_starts_a_failed_thread_again_but_not_a_stopped_one() {
    for (status, starts) in [(RunStatus::Error, true), (RunStatus::Paused, false)] {
        let mut f = Fixture::new(WAITS);
        let data = f._tmp.path().join("data");
        let thread = crate::threads::create(&mut f.s, &data, "Report", None).unwrap();
        let anton = f.s.member_by_name(&thread.id, crate::assistant::NAME).unwrap().unwrap();
        f.sup.inner.lock().unwrap().launched.insert(thread.id.clone());
        f.s.update_runtime(&anton.id, |r| r.status = status).unwrap();
        f.s.conn().execute("UPDATE runtime SET updated_at=updated_at-60000", []).unwrap();
        crate::threads::deliver(&f.s, &thread.id, "report-1", crate::delegation::RESULT, "The project is done").unwrap();
        (f.team, f.lead) = (thread, anton);
        let started = matches!(f.start(TurnTrigger::Inbox), StartResult::Started);
        assert_eq!(started, starts, "{status:?}");
    }
}

#[test]
fn a_removed_member_stops_working() {
    let f = Fixture::new(WAITS);
    let start = |name: &str| {
        let dev = Member::new(&f.team.id, name, false);
        f.s.add_member(&dev).unwrap();
        let note = f.s.post_display_message(&f.team.id, USER, name, "Work").unwrap();
        f.s.conn().execute("INSERT INTO inbox(message_id,member_id) VALUES(?1,?2)", [&note.id, &dev.id]).unwrap();
        let members = f.s.members(&f.team.id).unwrap();
        let inbox = f.s.pending_inbox(&dev.id).unwrap();
        assert!(matches!(f.sup.start_turn_inner(&f.s, &f.team, &members, &dev, inbox, TurnTrigger::Explicit, false).unwrap(), StartResult::Started));
        let pid = f.s.runtime(&dev.id).pid.unwrap();
        assert!(process_alive(pid));
        (dev, pid)
    };
    let (dev, pid) = start("dev");
    f.sup.remove_member(&dev.id).unwrap();
    assert!(!process_alive(pid), "a removed agent went on working");
    assert!(f.s.member(&dev.id).is_err());

    let (_, pid) = start("other");
    let list = crate::portable::parse_members_json(r#"[{"name":"new"}]"#).unwrap();
    f.sup.replace_members(&f.team.id, &list).unwrap();
    assert!(!process_alive(pid), "an agent that the import replaced went on working");

    // Something else can remove the record first. Stopping the team must still find the process.
    let (gone, pid) = start("gone");
    f.s.conn().execute("DELETE FROM members WHERE id=?1", [&gone.id]).unwrap();
    f.sup.stop(&f.team.id).unwrap();
    assert!(!process_alive(pid), "the stopped team still had an agent at work");
    f.wait_for_workers();
}
