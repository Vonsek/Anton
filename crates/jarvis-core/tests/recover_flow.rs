//! How an agent goes on after an error, with the fake agent, temporary profiles and a clock that the
//! tests move. Limits are covered in `limit_flow`.

use jarvis_core::model::*;
use jarvis_core::org::{list_runs_for_team, OrgRun};
use jarvis_core::providers::CliCommand;
use jarvis_core::store::Store;
use jarvis_core::supervisor::{humanize_error, LaunchOptions, Supervisor};
use jarvis_core::{assistant, monitor, threads};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const SEC: i64 = 1_000;
const MIN: i64 = 60 * SEC;
const HOUR: i64 = 60 * MIN;

struct Env {
    dir: tempfile::TempDir,
    sup: Supervisor,
    installed: Arc<AtomicBool>,
    team: String,
    lead: String,
}

impl Drop for Env {
    fn drop(&mut self) {
        self.sup.stop_all_and_wait(Duration::from_secs(5));
    }
}

fn supervisor(dir: &Path, installed: &Arc<AtomicBool>) -> Supervisor {
    let (fake, installed) = (PathBuf::from(env!("CARGO_BIN_EXE_jarvis-fake-agent")), installed.clone());
    let sup = Supervisor::new(dir.join("jarvis.db"), dir.join("data"), "unused-mcp".into(),
        Arc::new(move |_| installed.load(Ordering::SeqCst).then(|| CliCommand::plain(fake.clone()))));
    sup.use_single_voice();
    sup
}

fn add_team(s: &mut Store, name: &str, project: &Path, members: &[Member]) -> String {
    let id = members[0].team_id.clone();
    s.create_team(&Team {
        id: id.clone(), name: name.into(), description: String::new(), project_path: project.display().to_string(),
        permission_mode: PermissionMode::Full, isolate_plugins: true, created_at: now_ms(),
    }, members).unwrap();
    id
}

fn member(team: &str, name: &str, model: &str) -> Member {
    let mut m = Member::new(team, name, name == "lead");
    m.model = model.into();
    m
}

fn started(o: Option<&str>) -> LaunchOptions {
    LaunchOptions { brief: o.map(Into::into), ..Default::default() }
}

impl Env {
    /// A lead and the named workers. An agent prints the script once and fails, then works as usual.
    fn new(workers: &[&str]) -> Env {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        let mut s = Store::open(&dir.path().join("jarvis.db")).unwrap();
        let id = new_id();
        let members: Vec<Member> = std::iter::once(&"lead").chain(workers).map(|n| member(&id, n, "scripted")).collect();
        let team = add_team(&mut s, "alpha", &project, &members);
        let installed = Arc::new(AtomicBool::new(true));
        let sup = supervisor(dir.path(), &installed);
        Env { sup, installed, team, lead: members[0].id.clone(), dir }
    }

    /// The lead gets an order and fails at once with `script`.
    fn failed(script: &[Value]) -> Env {
        let env = Env::new(&[]);
        env.script(script);
        env.sup.launch(&env.team, started(Some("Add one calendar entry"))).unwrap();
        env.settle(&env.lead);
        env
    }

    fn script(&self, lines: &[Value]) {
        let lines: Vec<String> = lines.iter().map(Value::to_string).collect();
        std::fs::write(self.dir.path().join("project/scripted.jsonl"), lines.join("\n")).unwrap();
    }

    fn store(&self) -> Store {
        Store::open(&self.dir.path().join("jarvis.db")).unwrap()
    }

    fn runs(&self) -> Vec<OrgRun> {
        list_runs_for_team(&self.store(), &self.team, 100).unwrap()
    }

    /// Runs the scheduler until the agent has failed.
    fn settle(&self, id: &str) {
        self.wait("failure", |s| s.runtime(id).status == RunStatus::Error && !self.sup.is_running(id));
    }

    fn wait(&self, what: &str, done: impl Fn(&Store) -> bool) {
        let (s, start) = (self.store(), Instant::now());
        self.sup.tick_at(now_ms()).unwrap();
        while !done(&s) {
            assert!(start.elapsed() < Duration::from_secs(20), "timed out: {what}: {:?}", s.runtime(&self.lead));
            std::thread::sleep(Duration::from_millis(20));
            // Agents that already run need no tick, and the clock must not start another one.
            if !self.sup.is_running(&self.lead) {
                self.sup.tick_at(now_ms()).unwrap();
            }
        }
    }

    /// The scheduler looks once, `ms` after now, and every agent it starts finishes.
    fn later(&self, ms: i64) {
        self.sup.tick_at(now_ms() + ms).unwrap();
        self.finish();
    }

    fn finish(&self) {
        let (s, start) = (self.store(), Instant::now());
        for team in s.teams().unwrap() {
            for m in s.members(&team.id).unwrap() {
                while self.sup.is_running(&m.id) {
                    assert!(start.elapsed() < Duration::from_secs(20), "{} never finished", m.name);
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
    }

    fn rt(&self) -> MemberRuntime {
        self.store().runtime(&self.lead)
    }

    fn told(&self, chat: &str) -> Vec<String> {
        self.store().messages(chat, 100).unwrap().into_iter()
            .filter(|m| m.to == USER && m.from == assistant::NAME).map(|m| m.text).collect()
    }

    fn answers(&self) -> Vec<String> {
        self.store().messages(&self.team, 100).unwrap().into_iter()
            .filter(|m| m.to == USER && m.from == "lead").map(|m| m.text).collect()
    }

    /// Anton closes and opens again.
    fn reopen(&mut self) {
        self.sup.stop_all_and_wait(Duration::from_secs(5));
        self.sup = supervisor(self.dir.path(), &self.installed);
        self.sup.recover().unwrap();
    }
}

fn uses_tool() -> Value {
    json!({"type":"assistant","message":{"content":[{"type":"tool_use","name":"Write","input":{"file_path":"calendar"}}]}})
}

fn refuses(text: &str) -> Value {
    json!({"type":"result","is_error":true,"result":text})
}

#[test]
fn an_error_that_passes_is_retried_after_a_growing_wait() {
    let env = Env::failed(&[refuses("getaddrinfo ENOTFOUND api.anthropic.com")]);
    assert!(humanize_error(&env.rt().last_error.unwrap()).starts_with("Anton försöker igen av sig själv. Orsak: "));
    env.later(0);
    assert_eq!(env.runs().len(), 1, "no wait after the first failure");
    env.script(&[refuses("getaddrinfo ENOTFOUND api.anthropic.com")]);
    env.later(3 * SEC);
    assert_eq!(env.runs().len(), 2);
    assert_eq!(env.rt().status, RunStatus::Error);
    env.later(20 * SEC);
    assert_eq!(env.runs().len(), 2, "the wait did not grow");
    env.later(31 * SEC);
    assert_eq!((env.runs().len(), env.rt().turns), (3, 1), "{:?}", env.rt().last_error);
    assert_eq!(env.runs().iter().filter(|r| r.reason == "retry:network").count(), 2);
    assert_eq!(env.answers().len(), 1);
    assert!(env.told(&env.team).is_empty(), "the owner was told about an error that passed");
    assert_eq!(env.store().get_meta(&format!("anton_retry:{}", env.lead)), None);
}

#[test]
fn a_clock_that_is_set_back_does_not_delay_the_retry() {
    let env = Env::failed(&[refuses("getaddrinfo ENOTFOUND api.anthropic.com")]);
    let (s, key) = (env.store(), format!("anton_retry:{}", env.lead));
    let raw = s.get_meta(&key).unwrap();
    let (at, record) = raw.split_once(':').unwrap();
    s.set_meta(&key, &format!("{}:{record}", at.parse::<i64>().unwrap() + 3 * HOUR)).unwrap();
    env.later(3 * SEC);
    assert_eq!((env.runs().len(), env.rt().turns), (2, 1));
}

#[test]
fn work_that_had_begun_goes_on_through_the_guarded_prompt() {
    for script in [
        // The program crashed without a word.
        vec![uses_tool()],
        vec![uses_tool(), refuses("API Error: 529 overloaded_error")],
        vec![uses_tool(), refuses("API Error: Connection error.")],
    ] {
        let env = Env::failed(&script);
        assert!(env.store().pending_inbox(&env.lead).unwrap().is_empty(), "begun work was queued as if new");
        // A report that arrives during the wait must not push the cut-off work aside.
        env.store().send_message(&env.team, "tester", "lead", "A report").unwrap();
        env.later(3 * SEC);
        assert_eq!((env.runs().len(), env.rt().turns), (2, 1), "{script:?}: {:?}", env.rt().last_error);
        let prompt = env.answers();
        assert!(prompt.len() == 1 && prompt[0].contains("[checked-resume]"), "repeated without a check: {prompt:?}");
    }
}

#[test]
fn a_new_message_during_the_wait_does_not_drop_the_promised_work() {
    let env = Env::failed(&[uses_tool(), refuses("model overloaded")]);
    env.store().send_message(&env.team, USER, "lead", "Also check the date").unwrap();
    env.later(0);
    assert_eq!((env.runs().len(), env.rt().turns), (2, 1));
    let answers = env.answers();
    assert!(answers.len() == 1 && answers[0].contains("[checked-resume]"), "the cut-off work was dropped: {answers:?}");
    assert!(env.store().pending_inbox(&env.lead).unwrap().is_empty());
}

#[test]
fn a_turn_that_succeeded_is_not_repeated_when_its_program_ends_badly() {
    let env = Env::new(&[]);
    let done = json!({"type":"result","is_error":false,"result":"The entry is added."});
    std::fs::write(env.dir.path().join("project/recorded.jsonl"), format!("3\n{}\n{done}", uses_tool())).unwrap();
    env.sup.launch(&env.team, started(Some("Add one calendar entry"))).unwrap();
    env.later(0);
    std::fs::remove_file(env.dir.path().join("project/recorded.jsonl")).ok();
    for wait in [3 * SEC, HOUR] {
        env.later(wait);
    }
    assert_eq!((env.runs().len(), env.rt().turns, env.rt().status), (1, 1, RunStatus::Idle), "{:?}", env.rt().last_error);
    assert_eq!(env.answers(), ["The entry is added."]);
}

#[test]
fn work_after_a_result_is_not_covered_by_that_result() {
    let env = Env::new(&[]);
    let done = json!({"type":"result","is_error":false,"result":"The entry is added."});
    std::fs::write(env.dir.path().join("project/recorded.jsonl"), format!("3\n{done}\n{}", uses_tool())).unwrap();
    env.sup.launch(&env.team, started(Some("Add one calendar entry"))).unwrap();
    env.settle(&env.lead);
    assert_eq!((env.runs().len(), env.rt().turns), (1, 0), "the cut-off part counted as done");
    env.later(3 * SEC);
    assert_eq!((env.runs().len(), env.rt().turns), (2, 1));
    assert!(env.answers().iter().any(|a| a.contains("[checked-resume]")), "{:?}", env.answers());
}

#[test]
fn a_retry_waits_for_the_budget_and_an_update_also_after_the_owners_message() {
    use jarvis_core::org::{upsert_budget, OrgBudget};
    let env = Env::failed(&[refuses("model overloaded")]);
    let now = now_ms();
    let mut budget = OrgBudget {
        id: "retry".into(), scope_type: "team".into(), scope_id: env.team.clone(), metric: "tokens_daily".into(),
        limit_val: 100.0, used_val: 100.0, window_start: now - 10_000, window_end: now + HOUR, updated_at: now,
    };
    upsert_budget(&env.store(), &budget, "system").unwrap();
    env.later(3 * SEC);
    assert_eq!(env.runs().len(), 1, "the retry went past the budget");
    budget.limit_val = 1e9;
    upsert_budget(&env.store(), &budget, "system").unwrap();
    env.sup.set_draining(true);
    env.later(3 * SEC);
    assert_eq!(env.runs().len(), 1, "the retry started while an update waited");
    env.sup.set_draining(false);
    env.later(3 * SEC);
    assert_eq!((env.runs().len(), env.rt().turns), (2, 1));
}

#[test]
fn a_crash_before_any_work_and_an_unknown_error_are_tried_again() {
    for script in [vec![], vec![refuses("Something nobody has seen")]] {
        let env = Env::failed(&script);
        env.later(3 * SEC);
        assert_eq!((env.runs().len(), env.rt().turns), (2, 1), "{script:?}");
    }
}

#[test]
fn an_error_only_the_owner_can_fix_is_told_once_and_never_retried() {
    for (why, words) in [
        ("Not logged in · Please run /login", "Inte inloggad."),
        ("Error: Permission denied (os error 5)", "Windows nekade åtkomst"),
        ("There's an issue with the selected model (x).", "Kontot kan inte använda modellen."),
    ] {
        for begun in [false, true] {
            let script = if begun { vec![uses_tool(), refuses(why)] } else { vec![refuses(why)] };
            let env = Env::failed(&script);
            for wait in [0, 3 * SEC, 40 * SEC, 20 * MIN, 3 * HOUR, 48 * HOUR] {
                env.later(wait);
            }
            assert_eq!(env.runs().len(), 1, "{why} was retried");
            let told = env.told(&env.team);
            assert_eq!(told.len(), 1, "{told:?}");
            assert!(told[0].contains(words) && told[0].contains("lead i alpha") && told[0].contains("Försök igen"), "{told:?}");
            assert_eq!(env.store().lead(&env.team).unwrap().model, "scripted");
        }
    }
}

#[test]
fn a_missing_program_is_told_once_and_starts_again_with_the_owners_click() {
    let env = Env::new(&[]);
    env.sup.launch(&env.team, started(None)).unwrap();
    env.installed.store(false, Ordering::SeqCst);
    env.store().send_message(&env.team, USER, "lead", "Hello").unwrap();
    for wait in [0, 0, 3 * SEC, HOUR] {
        env.later(wait);
    }
    let told = env.told(&env.team);
    assert!(told.len() == 1 && told[0].contains("Hittar inte programmet."), "{told:?}");
    assert_eq!(env.rt().status, RunStatus::Error);
    env.installed.store(true, Ordering::SeqCst);
    env.later(HOUR);
    assert!(env.runs().is_empty(), "it was retried without the owner");
    env.sup.resume(&env.lead).unwrap();
    env.later(0);
    assert_eq!(env.rt().turns, 1);
}

#[test]
fn the_owner_is_told_once_when_the_retries_are_used_up() {
    let env = Env::failed(&[refuses("Connection error.")]);
    for n in 0..8 {
        env.script(&[refuses("Connection error.")]);
        assert!(env.told(&env.team).is_empty() || env.runs().len() == 6);
        env.later((2 + n) * HOUR);
    }
    assert_eq!(env.runs().len(), 6);
    let told = env.told(&env.team);
    assert!(told.len() == 1 && told[0].contains("Ingen kontakt med tjänsten."), "{told:?}");
    // The owner's click starts over with new attempts.
    env.sup.resume(&env.lead).unwrap();
    env.later(0);
    assert_eq!((env.runs().len(), env.rt().status), (7, RunStatus::Error));
    env.later(3 * SEC);
    assert_eq!((env.runs().len(), env.rt().turns), (8, 1));
}

#[test]
fn unknown_damage_after_begun_work_waits_for_the_owner() {
    let env = Env::failed(&[uses_tool(), refuses("Something nobody has seen")]);
    for wait in [0, 3 * SEC, HOUR] {
        env.later(wait);
    }
    assert_eq!(env.runs().len(), 1);
    assert!(env.told(&env.team)[0].contains("Delar kan redan vara utförda."), "{:?}", env.told(&env.team));
}

#[test]
fn a_stop_or_pause_during_the_wait_wins() {
    for begun in [false, true] {
        let script = if begun { vec![uses_tool(), refuses("model overloaded")] } else { vec![refuses("model overloaded")] };
        let env = Env::failed(&script);
        env.sup.owner_stop(&env.lead).unwrap();
        env.later(3 * SEC);
        env.later(3 * HOUR);
        assert_eq!((env.runs().len(), env.rt().status), (1, RunStatus::Paused), "a stopped agent went on");
        assert!(env.told(&env.team).is_empty());

        let env = Env::failed(&script);
        env.sup.stop(&env.team).unwrap();
        env.later(3 * HOUR);
        assert_eq!((env.runs().len(), env.rt().status), (1, RunStatus::Offline), "a stopped team went on");
        assert_eq!(env.store().get_meta(&format!("anton_retry:{}", env.lead)), None);

        let env = Env::failed(&script);
        monitor::set_anton_paused(&env.store(), true).unwrap();
        env.later(3 * HOUR);
        assert_eq!(env.runs().len(), 1, "the pause did not hold");
        monitor::set_anton_paused(&env.store(), false).unwrap();
        env.later(3 * SEC);
        assert_eq!((env.runs().len(), env.rt().turns), (2, 1), "it never went on after the pause");
    }
}

#[test]
fn waiting_survives_a_restart_of_anton() {
    for begun in [false, true] {
        let overloaded = refuses("model overloaded");
        let script = if begun { vec![uses_tool(), overloaded.clone()] } else { vec![overloaded.clone()] };
        let mut env = Env::failed(&script);
        env.script(&script);
        env.later(3 * SEC);
        assert_eq!(env.runs().len(), 2);
        assistant::ensure(&mut env.store(), &env.dir.path().join("data")).unwrap();
        env.reopen();
        // The main chat starts with the app, and the project follows because an agent waits in it.
        env.sup.launch_automatically(assistant::ID).unwrap();
        env.wait("the start of the project with the waiting agent", |_| env.sup.is_launched(&env.team));
        env.later(20 * SEC);
        assert_eq!((env.runs().len(), env.rt().status), (2, RunStatus::Error), "a restart cut the wait short");
        assert!(humanize_error(&env.rt().last_error.unwrap()).starts_with("Anton försöker igen"));
        env.later(31 * SEC);
        assert_eq!((env.runs().len(), env.rt().turns), (3, 1), "begun {begun}");
        assert_eq!(env.answers()[0].contains("[checked-resume]"), begun);
    }
}

/// A turn has begun on everything that is queued, and Anton crashes before anything else happens.
fn began(env: &Env, member: &str) {
    let s = env.store();
    let ids: Vec<String> = s.pending_inbox(member).unwrap().into_iter().map(|m| m.id).collect();
    assert!(s.commit_turn_start(member, &ids, u32::MAX, "Works", None).unwrap());
}

#[test]
fn work_in_a_project_that_ran_when_anton_closed_or_crashed_goes_on_by_itself_once() {
    for crash in [false, true] {
        let mut env = Env::new(&[]);
        if crash {
            env.store().send_message(&env.team, USER, "lead", "Add one calendar entry").unwrap();
            began(&env, &env.lead);
        } else {
            env.script(&[json!({"type":"stay_silent"})]);
            env.sup.launch(&env.team, started(Some("Add one calendar entry"))).unwrap();
            env.wait("the turn", |s| s.runtime(&env.lead).pid.is_some());
        }
        env.reopen();
        std::fs::remove_file(env.dir.path().join("project/scripted.jsonl")).ok();
        env.sup.launch_automatically(&env.team).unwrap();
        assert!(humanize_error(&env.rt().last_error.unwrap()).starts_with("Anton försöker igen av sig själv och kontrollerar"));
        for wait in [3 * SEC, HOUR] {
            env.later(wait);
        }
        assert_eq!((env.runs().len(), env.rt().turns), (usize::from(!crash) + 1, 1), "crash {crash}");
        assert!(env.answers()[0].contains("[checked-resume]"), "{:?}", env.answers());
        assert!(env.told(&env.team).is_empty());
    }
}

/// The work itself may be what ends Anton, so it does not start with him again and again.
#[test]
fn work_in_a_project_that_is_cut_off_twice_waits_for_the_owner_and_the_lead_hears_about_a_worker() {
    for name in ["lead", "dev"] {
        let mut env = Env::new(&["dev"]);
        let mut s = env.store();
        let id = s.member_by_name(&env.team, name).unwrap().unwrap().id;
        if name == "dev" {
            // The lead reads nothing here, so that its messages can be seen.
            s.update_runtime(&env.lead, |r| r.status = RunStatus::Paused).unwrap();
        }
        s.send_message(&env.team, "tester", name, "Add one calendar entry").unwrap();
        began(&env, &id);
        env.reopen();
        env.sup.launch_automatically(&env.team).unwrap();
        env.script(&[json!({"type":"stay_silent"})]);
        env.sup.tick_at(now_ms() + 3 * SEC).unwrap();
        until(&env, "the turn", |s| s.runtime(&id).pid.is_some());
        s.send_message(&env.team, "tester", name, "Also check the date").unwrap();
        env.reopen();
        env.sup.launch_automatically(&env.team).unwrap();
        for wait in [0, 3 * SEC, HOUR] {
            env.later(wait);
        }
        let rt = s.runtime(&id);
        assert_eq!((env.runs().len(), rt.status), (1, RunStatus::Error), "{name}");
        assert!(humanize_error(&rt.last_error.unwrap()).starts_with("Arbetet avbröts."), "{name}");
        let told = env.told(&env.team);
        assert!(told.len() == 1 && told[0].contains("Arbetet avbröts."), "{name}: {told:?}");
        let to_lead = s.pending_inbox(&env.lead).unwrap().iter().filter(|m| m.text.contains("dev stopped with an error")).count();
        assert_eq!(to_lead, usize::from(name == "dev"));
        std::fs::write(env.dir.path().join("project/prompts.txt"), "").unwrap();
        std::fs::remove_file(env.dir.path().join("project/scripted.jsonl")).ok();
        env.sup.resume(&id).unwrap();
        env.later(0);
        let prompt = prompts(&env);
        assert!(["[Interrupted work]", "Add one calendar entry", "Also check the date"].iter().all(|part| prompt.contains(part)), "{prompt}");
        assert_eq!((env.runs().len(), s.runtime(&id).turns), (2, 1), "{name}");
    }
}

/// Only this close or crash starts projects. Otherwise each start of Anton would bring back all of
/// them where somebody once stopped.
#[test]
fn a_project_with_old_failed_work_does_not_start_with_anton() {
    for cut_off in [false, true] {
        let mut env = Env::failed(&[uses_tool(), refuses("Something nobody has seen")]);
        assistant::ensure(&mut env.store(), &env.dir.path().join("data")).unwrap();
        env.later(0);
        if cut_off {
            env.sup.resume(&env.lead).unwrap();
            began(&env, &env.lead);
        }
        env.reopen();
        env.sup.launch_automatically(assistant::ID).unwrap();
        let start = jarvis_core::delegation::start_key(&env.team);
        assert_eq!(env.store().get_meta(&start).is_some_and(|team| team == env.team), cut_off);
        if cut_off {
            until(&env, "the start of the project", |_| env.sup.is_launched(&env.team));
        } else {
            // It stands as before, with its button, when the owner starts the project.
            env.sup.launch(&env.team, started(None)).unwrap();
            env.later(HOUR);
            assert_eq!((env.runs().len(), env.rt().status), (1, RunStatus::Error));
        }
    }
}

#[test]
fn work_that_was_cut_off_goes_on_together_with_what_waited_behind_it() {
    for by_owner in [false, true] {
        let mut env = Env::new(&[]);
        env.store().send_message(&env.team, USER, "lead", "Add one calendar entry").unwrap();
        began(&env, &env.lead);
        std::fs::write(env.dir.path().join("project/prompts.txt"), "").unwrap();
        if by_owner {
            env.sup.launch(&env.team, started(Some("Also check the date"))).unwrap();
        } else {
            env.store().send_message(&env.team, "tester", "lead", "Also check the date").unwrap();
            env.reopen();
            env.sup.launch_automatically(&env.team).unwrap();
        }
        env.later(3 * SEC);
        assert_eq!((env.runs().len(), env.rt().turns), (1, 1), "by the owner {by_owner}: {:?}", env.rt());
        let prompt = std::fs::read_to_string(env.dir.path().join("project/prompts.txt")).unwrap();
        assert!(["[Interrupted work]", "Add one calendar entry", "Also check the date"].iter().all(|part| prompt.contains(part)), "{prompt}");
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum End {
    Closed,
    /// The close gives up waiting, so the turn's own thread has not ended yet.
    TimeLimit,
    /// Nothing at all is written after the start of the turn.
    Killed,
    Update,
}

/// What the app does when it starts, in the same order.
fn app_starts(env: &Env) {
    let s = env.store();
    env.sup.launch_automatically(assistant::ID).unwrap();
    let problems = env.sup.relaunch_after_update(true);
    assert!(problems.is_empty(), "{problems:?}");
    for thread in threads::resume(&s, |id| env.sup.has_started(id)).unwrap() {
        env.sup.launch_automatically(&thread).unwrap();
    }
}

/// What everybody does and the runs that are open, for a test that has waited too long.
fn everyone(s: &Store) -> String {
    s.workspaces().unwrap().iter().map(|t| {
        let open = list_runs_for_team(s, &t.id, 100).unwrap().iter().filter(|run| run.ended_at.is_none()).count();
        let members = s.members(&t.id).unwrap().iter().map(|m| format!("\n  {}: {:?}", m.name, s.runtime(&m.id))).collect::<String>();
        format!("\n{}, {open} open runs{members}", t.name)
    }).collect()
}

fn until(env: &Env, what: &str, done: impl Fn(&Store) -> bool) {
    let (s, start) = (env.store(), Instant::now());
    while !done(&s) {
        assert!(start.elapsed() < Duration::from_secs(20), "timed out: {what}{}", everyone(&s));
        env.sup.tick_at(now_ms()).unwrap();
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn an_answer_cut_off_by_the_end_of_anton_goes_on_or_can_be_tried_again_in_every_kind_of_chat() {
    for place in ["main chat", "thread", "project"] {
        for end in [End::Closed, End::TimeLimit, End::Killed, End::Update] {
            cut_off_by_the_end(place, end);
        }
    }
}

fn cut_off_by_the_end(place: &str, end: End) {
    let what = format!("{place}, {end:?}");
    let mut env = Env::new(&[]);
    let data = env.dir.path().join("data");
    let mut s = env.store();
    assistant::ensure(&mut s, &data).unwrap();
    let project = env.dir.path().join("project");
    let chat = match place {
        "main chat" => assistant::ID.to_owned(),
        "thread" => threads::create(&mut s, &data, "Calendar", Some(project.to_str().unwrap())).unwrap().id,
        _ => env.team.clone(),
    };
    let agent = s.members(&chat).unwrap().remove(0);
    let set_model = |s: &Store, model: &str| {
        let mut me = s.member(&agent.id).unwrap();
        (me.provider, me.model, me.account_id) = (Provider::Claude, model.into(), None);
        s.update_member(&me).unwrap();
    };
    set_model(&s, "slow");
    let runs = |s: &Store| list_runs_for_team(s, &chat, 100).unwrap().len();
    if end == End::Killed {
        let id = s.send_message(&chat, USER, &agent.name, "Add one calendar entry").unwrap().id;
        assert!(s.commit_turn_start(&agent.id, &[id], u32::MAX, "Works", None).unwrap());
    } else {
        env.sup.launch(assistant::ID, started(None)).unwrap();
        env.sup.launch(&chat, started(None)).unwrap();
        s.send_message(&chat, USER, &agent.name, "Add one calendar entry").unwrap();
        until(&env, &what, |s| env.sup.is_running(&agent.id) && s.runtime(&agent.id).pid.is_some());
    }
    // It was waiting for a yes when Anton ended.
    s.create_permission(&chat, &agent.name, "Bash", "{}").unwrap();
    s.update_runtime(&agent.id, |r| r.status = RunStatus::NeedsApproval).unwrap();
    match end {
        End::Closed => env.sup.shutdown(Duration::from_secs(5)),
        End::TimeLimit => env.sup.shutdown(Duration::ZERO),
        End::Killed => {}
        End::Update => {
            env.sup.stop_all_for_update(None).unwrap();
            env.sup.shutdown(Duration::from_secs(5));
        }
    }
    let before = runs(&s);
    // This fake checks the original request and the instruction to verify state and
    // never repeat an uncertain action. The scripted fake only checks the heading.
    set_model(&s, "check-continuation");
    env.sup = supervisor(env.dir.path(), &env.installed);
    env.sup.recover().unwrap();
    assert!(s.pending_permissions(None).unwrap().is_empty(), "{what}: it still asks for a yes that nobody waits for");
    app_starts(&env);
    if end != End::Update && place != "project" {
        until(&env, &what, |_| env.sup.is_launched(&chat));
        for wait in [0, HOUR] {
            env.sup.tick_at(now_ms() + wait).unwrap();
        }
        let rt = s.runtime(&agent.id);
        assert_eq!((runs(&s), rt.status), (before, RunStatus::Error), "{what}");
        assert!(humanize_error(rt.last_error.as_deref().unwrap()).starts_with("Arbetet avbröts."), "{what}: {rt:?}");
        // A stale card cannot resume the work. Only one device can accept the current one.
        let click = |at| env.sup.try_resume_current(&agent.id, Some((rt.status, at))).unwrap();
        assert!(!click(rt.updated_at - 1), "{what}: accepted a stale retry");
        assert!(s.pending_inbox(&agent.id).unwrap().is_empty(), "{what}: queued without confirmation");
        assert!(click(rt.updated_at), "{what}");
        assert!(!click(rt.updated_at), "{what}: accepted the same retry twice");
        assert_eq!(s.pending_inbox(&agent.id).unwrap().len(), 1, "{what}");
    }
    // Projects and updates continue automatically. All paths must deliver one guarded turn.
    until(&env, &what, |s| s.runtime(&agent.id).turns == 1 && !env.sup.is_running(&agent.id));
    env.sup.tick_at(now_ms() + HOUR).unwrap();
    assert_eq!((runs(&s), s.runtime(&agent.id).status), (before + 1, RunStatus::Idle), "{what}");
    assert_eq!(s.read_meta(&format!("interrupted:{}", agent.id)).unwrap(), None, "{what}");
    assert!(s.pending_inbox(&agent.id).unwrap().is_empty(), "{what}: another turn was queued");
    let said = s.messages(&chat, 100).unwrap().into_iter()
        .filter(|m| m.from == agent.name && m.text.starts_with("echo:")).map(|m| m.text).collect::<Vec<_>>();
    assert!(said.len() == 1 && said[0].contains("[checked-resume]"), "{what}: {said:?}");
}

#[test]
fn pending_pair_after_a_crash_delivers_each_unstarted_request_once() {
    restart_pair(false);
}

#[test]
fn pending_pair_after_a_crash_leaves_the_started_request_for_the_owner() {
    restart_pair(true);
}

fn restart_pair(archive_started: bool) {
    struct Job {
        me: Member,
        request: Message,
        receipt: PathBuf,
    }

    let mut env = Env::new(&[]);
    let mut s = env.store();
    let data = env.dir.path().join("data");
    // The test drives the scheduler. Both owner messages commit before its first tick.
    let [photos, archive] = ["photos", "archive"].map(|name| {
        let project = env.dir.path().join(name);
        std::fs::create_dir(&project).unwrap();
        let chat = threads::create(&mut s, &data, name, Some(project.to_str().unwrap())).unwrap().id;
        let mut me = s.member_by_name(&chat, assistant::NAME).unwrap().unwrap();
        assert!(!me.worktree);
        (me.provider, me.model, me.account_id) = (Provider::Claude, "receipt".into(), None);
        assistant::configure(&s, &me).unwrap();
        let text = format!("dispatch the fixture for {name}");
        assert_eq!(assistant::send_to(&mut s, &env.sup, &data, &chat, &text, &[]).unwrap(), None);
        let [request]: [Message; 1] = s.pending_inbox(&me.id).unwrap().try_into().unwrap();
        assert_eq!(request.from, USER);
        assert_eq!(request.text, text);
        assert_eq!(s.read_meta(&format!("interrupted:{}", me.id)).unwrap(), None);
        assert_eq!(s.read_meta(&format!("running_turn:{}", me.id)).unwrap(), None);
        assert!(list_runs_for_team(&s, &chat, 100).unwrap().is_empty());
        let receipt = project.join("fixture-receipts");
        assert!(!receipt.try_exists().unwrap());
        Job { me, request, receipt }
    });
    assert_ne!(photos.me.team_id, archive.me.team_id);
    assert_ne!(photos.request.id, archive.request.id);
    if archive_started {
        // As in End::Killed, persist delivery without a worker or an answer. Its effects are unknown.
        let ids = std::slice::from_ref(&archive.request.id);
        assert!(s.commit_turn_start(&archive.me.id, ids, u32::MAX, "Works", None).unwrap());
        assert!(s.pending_inbox(&archive.me.id).unwrap().is_empty());
    }

    for restart in 1..=2 {
        // No shutdown, update, follow-up message or owner click.
        env.sup = supervisor(env.dir.path(), &env.installed);
        env.sup.recover().unwrap();
        assert_eq!(s.read_meta("relaunch_after_update").unwrap(), None);
        app_starts(&env);
        let jobs = [(&photos, false), (&archive, archive_started)];
        if restart == 1 {
            until(&env, "the unstarted work", |s| jobs.iter().all(|(job, held)| {
                (*held || s.runtime(&job.me.id).turns >= 1) && !env.sup.is_running(&job.me.id)
            }));
        }
        for wait in [0, HOUR] {
            env.sup.tick_at(now_ms() + wait).unwrap();
        }
        for (job, held) in jobs {
            let (chat, id) = (&job.me.team_id, &job.me.id);
            let what = format!("restart {restart}, {}", job.request.text);
            assert!(!env.sup.is_running(id), "{what}");
            assert!(s.pending_inbox(id).unwrap().is_empty(), "{what}");
            assert_eq!(s.read_meta(&format!("running_turn:{id}")).unwrap(), None, "{what}");
            let sent = s.messages(chat, 100).unwrap().into_iter()
                .filter(|m| m.from == USER).map(|m| m.id).collect::<Vec<_>>();
            assert_eq!(sent, [job.request.id.clone()], "{what}");
            let runs = list_runs_for_team(&s, chat, 100).unwrap();
            let answers = env.told(chat);
            if held {
                assert!(env.sup.is_launched(chat), "{what}: the owner needs the retry card");
                let retry = jarvis_core::supervisor::recover::dismissible_request(&s, id).unwrap();
                assert_eq!(retry.map(|m| m.id), Some(job.request.id.clone()), "{what}");
                assert!(runs.is_empty() && answers.is_empty(), "{what}");
                assert!(!job.receipt.try_exists().unwrap(), "{what}");
            } else {
                assert_eq!(runs.len(), 1, "{what}");
                assert_eq!(runs[0].status, jarvis_core::org::RunLedgerStatus::Completed, "{what}");
                assert_eq!(s.read_meta(&format!("interrupted:{id}")).unwrap(), None, "{what}");
                assert_eq!(answers.len(), 1, "{what}");
                assert!(answers[0].contains(&job.request.text), "{what}: {answers:?}");
                assert_eq!(std::fs::read_to_string(&job.receipt).unwrap(), "ran\n", "{what}");
            }
        }
    }
}

/// The scheduler runs while the teams start again, so a turn can begin before the update's note.
#[test]
fn a_turn_that_begins_during_the_restart_after_an_update_loses_and_repeats_nothing() {
    let mut env = Env::new(&[]);
    let mut s = env.store();
    let mut lead = s.member(&env.lead).unwrap();
    lead.model = "slow".into();
    s.update_member(&lead).unwrap();
    env.sup.launch(&env.team, started(Some("Add one calendar entry"))).unwrap();
    env.wait("the turn", |s| s.runtime(&env.lead).pid.is_some());
    s.send_message(&env.team, USER, "lead", "Also check the date").unwrap();
    env.sup.stop_all_for_update(None).unwrap();
    env.sup.shutdown(Duration::from_secs(5));
    lead.model = "scripted".into();
    s.update_member(&lead).unwrap();
    std::fs::write(env.dir.path().join("project/prompts.txt"), "").unwrap();
    env.sup = supervisor(env.dir.path(), &env.installed);
    env.sup.recover().unwrap();
    env.sup.launch_automatically(&env.team).unwrap();
    let answered = |n: i64| until(&env, "an answer", |s| s.runtime(&env.lead).turns == n && !env.sup.is_running(&env.lead));
    answered(1);
    let first = prompts(&env);
    assert!(["[Interrupted work]", "Add one calendar entry", "Also check the date"].iter().all(|part| first.contains(part)), "{first}");
    assert!(env.sup.relaunch_after_update(true).is_empty());
    let waiting: Vec<String> = s.pending_inbox(&env.lead).unwrap().into_iter().map(|m| m.from).collect();
    assert_eq!(waiting, ["jarvis"], "an answered message was given out again");
    answered(2);
    assert_eq!((env.runs().len(), env.rt().status), (3, RunStatus::Idle));
}

/// A thread of the owner's that works in the project folder.
fn thread(env: &Env) -> (String, Member) {
    let (mut s, data) = (env.store(), env.dir.path().join("data"));
    assistant::ensure(&mut s, &data).unwrap();
    let project = env.dir.path().join("project");
    let id = threads::create(&mut s, &data, "Calendar", Some(project.to_str().unwrap())).unwrap().id;
    let mut me = s.member_by_name(&id, assistant::NAME).unwrap().unwrap();
    (me.provider, me.model, me.account_id) = (Provider::Claude, "scripted".into(), None);
    assistant::configure(&mut s, &me).unwrap();
    (id, me)
}

/// The owner writes again instead of pressing the button, before or after his chat runs.
#[test]
fn a_new_message_after_a_cut_off_answer_brings_the_cut_off_message_along() {
    for launched in [false, true] {
        let mut env = Env::new(&[]);
        let (chat, me) = thread(&env);
        let mut s = env.store();
        let cut_off = s.send_message(&chat, USER, &me.name, "Add one calendar entry").unwrap().id;
        assert!(s.commit_turn_start(&me.id, &[cut_off], u32::MAX, "Works", None).unwrap());
        std::fs::write(env.dir.path().join("project/prompts.txt"), "").unwrap();
        env.reopen();
        assert_eq!(s.runtime(&me.id).status, RunStatus::Error);
        if launched {
            env.sup.launch_automatically(&chat).unwrap();
        }
        // Later than the error also when the clock is coarse.
        std::thread::sleep(Duration::from_millis(20));
        s.send_message(&chat, USER, &me.name, "Also check the date").unwrap();
        if !launched {
            env.sup.launch_automatically(&chat).unwrap();
        }
        until(&env, "the answer", |s| s.runtime(&me.id).turns == 1 && !env.sup.is_running(&me.id));
        env.sup.tick_at(now_ms() + HOUR).unwrap();
        let prompt = prompts(&env);
        assert!(["[Interrupted work]", "Add one calendar entry", "Also check the date"].iter().all(|part| prompt.contains(part)),
            "launched {launched}: {prompt}");
        assert_eq!((list_runs_for_team(&s, &chat, 100).unwrap().len(), s.runtime(&me.id).status), (1, RunStatus::Idle));
    }
}

/// "Försök igen" does not help while he is signed out, so the text has to say that.
#[test]
fn a_restart_keeps_the_reason_why_an_agent_stands_still() {
    let mut env = Env::new(&[]);
    let (chat, me) = thread(&env);
    let mut s = env.store();
    env.sup.launch(&chat, started(None)).unwrap();
    env.script(&[uses_tool(), refuses("Not logged in")]);
    s.send_message(&chat, USER, &me.name, "Add one calendar entry").unwrap();
    until(&env, "the failure", |s| s.runtime(&me.id).status == RunStatus::Error && !env.sup.is_running(&me.id));
    let why = s.runtime(&me.id).last_error;
    assert!(why.as_deref().unwrap().contains("Not logged in"), "{why:?}");
    env.reopen();
    assert_eq!(threads::resume(&s, |id| env.sup.has_started(id)).unwrap(), [chat.clone()]);
    env.sup.launch_automatically(&chat).unwrap();
    let rt = s.runtime(&me.id);
    assert_eq!((rt.status, rt.last_error), (RunStatus::Error, why));
}

#[test]
fn a_retry_that_an_update_cut_off_goes_on_at_once() {
    let mut env = Env::failed(&[uses_tool(), refuses("model overloaded")]);
    env.script(&[json!({"type":"stay_silent"})]);
    env.sup.tick_at(now_ms() + 3 * SEC).unwrap();
    until(&env, "the retry", |s| s.runtime(&env.lead).pid.is_some());
    env.sup.stop_all_for_update(None).unwrap();
    env.sup.shutdown(Duration::from_secs(5));
    env.sup = supervisor(env.dir.path(), &env.installed);
    env.sup.recover().unwrap();
    assert!(env.sup.relaunch_after_update(true).is_empty());
    let rt = env.rt();
    assert_eq!((rt.status, rt.last_error), (RunStatus::Idle, None));
}

/// The owner stops the first turn. With `queued`, a second message waits behind it.
fn stopped(queued: bool) -> Env {
    let env = Env::new(&[]);
    let s = env.store();
    let model = |name: &str| {
        let mut lead = s.member(&env.lead).unwrap();
        lead.model = name.into();
        s.update_member(&lead).unwrap();
    };
    model("slow");
    env.sup.launch(&env.team, started(Some("Add one calendar entry"))).unwrap();
    // Without its name the next turn begins a new conversation, and is told what the old one was about.
    env.wait("the turn", |s| { let rt = s.runtime(&env.lead); rt.pid.is_some() && rt.session_id.is_some() });
    if queued {
        env.store().send_message(&env.team, USER, "lead", "Also check the date").unwrap();
    }
    env.sup.owner_stop(&env.lead).unwrap();
    env.sup.owner_stop(&env.lead).unwrap();
    // Until then a new turn waits, and the tests look only once.
    let start = Instant::now();
    while env.runs().iter().any(|run| run.ended_at.is_none()) {
        assert!(start.elapsed() < Duration::from_secs(20), "the stopped run never closed");
        std::thread::sleep(Duration::from_millis(10));
    }
    model("scripted");
    std::fs::write(env.dir.path().join("project/prompts.txt"), "").unwrap();
    env.later(0);
    env.later(HOUR);
    let rt = env.rt();
    assert_eq!((env.runs().len(), rt.status, rt.last_error), (1, RunStatus::Paused, None), "a Stop is not an error");
    env
}

fn prompts(env: &Env) -> String {
    std::fs::read_to_string(env.dir.path().join("project/prompts.txt")).unwrap()
}

#[test]
fn continue_goes_on_with_the_work_that_the_owner_stopped() {
    for (queued, restart) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut env = stopped(queued);
        if restart {
            env.reopen();
            env.sup.launch_automatically(&env.team).unwrap();
            env.later(HOUR);
            assert_eq!((env.runs().len(), env.rt().status), (1, RunStatus::Paused), "a restart ended the pause");
        }
        env.sup.resume(&env.lead).unwrap();
        env.sup.resume(&env.lead).unwrap();
        env.later(0);
        env.later(HOUR);
        assert_eq!((env.runs().len(), env.rt().status), (2, RunStatus::Idle), "queued {queued}, restart {restart}");
        assert!(env.answers()[0].contains("[checked-resume]"), "{:?}", env.answers());
        let prompt = prompts(&env);
        assert!(prompt.contains("Add one calendar entry"), "{prompt}");
        assert_eq!(prompt.contains("Also check the date"), queued, "{prompt}");
    }
}

/// The project does not run after the restart, and only the click starts it.
#[test]
fn continue_after_a_restart_also_starts_the_project() {
    for allowed in [false, true] {
        let mut env = stopped(false);
        let mut s = env.store();
        assistant::ensure(&mut s, &env.dir.path().join("data")).unwrap();
        env.reopen();
        env.sup.launch_automatically(assistant::ID).unwrap();
        env.later(0);
        assert!(!env.sup.is_launched(&env.team));
        let rt = env.rt();
        if allowed {
            assert!(env.sup.try_resume_current(&env.lead, Some((rt.status, rt.updated_at))).unwrap());
            until(&env, "the answer", |s| s.runtime(&env.lead).turns == 1 && !env.sup.is_running(&env.lead));
            assert_eq!(env.runs().len(), 2);
            assert!(env.answers()[0].contains("[checked-resume]"), "{:?}", env.answers());
        } else {
            jarvis_core::delegation::set_owner_stopped(&s, &env.team, true).unwrap();
            let why = env.sup.try_resume_current(&env.lead, Some((rt.status, rt.updated_at))).unwrap_err();
            assert_eq!(why.to_string(), "Teamet är stoppat");
            // The card is still there for a later click.
            assert_eq!((env.rt().status, env.rt().updated_at), (rt.status, rt.updated_at));
            assert!(s.pending_inbox(&env.lead).unwrap().is_empty());
        }
    }
}

/// Nothing else starts these chats: automation is paused, or their own start failed.
#[test]
fn try_again_also_starts_a_chat_of_the_owners() {
    for place in ["main chat", "thread"] {
        let mut env = Env::new(&[]);
        let (mut chat, mut me) = thread(&env);
        let mut s = env.store();
        if place == "main chat" {
            chat = assistant::ID.into();
            me = s.member_by_name(&chat, assistant::NAME).unwrap().unwrap();
            (me.provider, me.model, me.account_id) = (Provider::Claude, "scripted".into(), None);
            assistant::configure(&mut s, &me).unwrap();
        }
        let id = s.send_message(&chat, USER, &me.name, "Add one calendar entry").unwrap().id;
        assert!(s.commit_turn_start(&me.id, &[id], u32::MAX, "Works", None).unwrap());
        monitor::set_anton_paused(&s, true).unwrap();
        env.reopen();
        env.sup.launch_automatically(&chat).unwrap();
        assert!(!env.sup.is_launched(&chat), "{place}");
        let rt = s.runtime(&me.id);
        assert_eq!(rt.status, RunStatus::Error);
        let click = || env.sup.try_resume_current(&me.id, Some((rt.status, rt.updated_at)));
        env.installed.store(false, Ordering::SeqCst);
        let why = click().unwrap_err().to_string();
        assert!(why.contains("inte installerat"), "{place}: {why}");
        assert_eq!(s.runtime(&me.id), rt, "{place}: the card went away");
        env.installed.store(true, Ordering::SeqCst);
        assert!(click().unwrap(), "{place}");
        until(&env, place, |s| s.runtime(&me.id).turns == 1 && !env.sup.is_running(&me.id));
        assert!(!click().unwrap(), "{place}: a second click");
        env.sup.tick_at(now_ms() + HOUR).unwrap();
        assert_eq!(list_runs_for_team(&s, &chat, 100).unwrap().len(), 1, "{place}");
    }
}

#[test]
fn a_new_message_after_the_stop_replaces_the_stopped_work() {
    let env = stopped(false);
    env.store().send_message(&env.team, USER, "lead", "Only tell me the date").unwrap();
    env.later(0);
    // Nothing is left for a late click.
    env.sup.resume(&env.lead).unwrap();
    env.later(HOUR);
    assert_eq!(env.runs().len(), 2);
    let prompt = prompts(&env);
    assert!(prompt.contains("Only tell me the date") && !prompt.contains("[Interrupted work]"), "{prompt}");
}

#[test]
fn a_new_message_replaces_the_stopped_work_also_when_its_turn_cannot_start() {
    let env = stopped(false);
    env.installed.store(false, Ordering::SeqCst);
    env.store().send_message(&env.team, USER, "lead", "Only tell me the date").unwrap();
    env.later(0);
    assert_eq!((env.runs().len(), env.rt().status), (1, RunStatus::Error));
    env.installed.store(true, Ordering::SeqCst);
    env.sup.resume(&env.lead).unwrap();
    env.later(0);
    env.later(HOUR);
    let prompt = prompts(&env);
    assert!(prompt.contains("Only tell me the date") && !prompt.contains("Add one calendar entry"), "{prompt}");
}

/// The subscription is used up until `resets_in` ms from now.
fn used_up(env: &Env, resets_in: i64) {
    use jarvis_core::quota::{self, AccountQuota, QuotaWindow};
    quota::save(&env.store(), &AccountQuota {
        provider: Provider::Claude, account_id: None, plan: None, note: None, checked_at_ms: now_ms(),
        windows: vec![QuotaWindow {
            label: "5-timmarsgräns".into(), remaining_pct: Some(0), status: "rejected".into(),
            resets_at_ms: Some(now_ms() + resets_in),
        }],
    });
}

#[test]
fn a_restart_during_a_wait_for_quota_does_not_bring_replaced_work_back() {
    let mut env = stopped(false);
    used_up(&env, HOUR);
    env.store().send_message(&env.team, USER, "lead", "Only tell me the date").unwrap();
    env.later(0);
    let rt = env.rt();
    assert_eq!((env.runs().len(), rt.status), (1, RunStatus::Idle));
    assert!(rt.activity.starts_with("Väntar på ny kvot"), "{rt:?}");
    env.reopen();
    env.sup.launch_automatically(&env.team).unwrap();
    used_up(&env, 1);
    until(&env, "the answer", |s| s.runtime(&env.lead).turns == 1 && !env.sup.is_running(&env.lead));
    let prompt = prompts(&env);
    assert!(prompt.contains("Only tell me the date") && !prompt.contains("Add one calendar entry"), "{prompt}");
}

/// A project that waits for quota with a request that nobody has begun.
fn waits_for_quota() -> Env {
    let env = Env::new(&[]);
    let mut s = env.store();
    assistant::ensure(&mut s, &env.dir.path().join("data")).unwrap();
    env.sup.launch(assistant::ID, started(None)).unwrap();
    env.sup.launch(&env.team, started(None)).unwrap();
    used_up(&env, HOUR);
    s.send_message(&env.team, "tester", "lead", "Add one calendar entry").unwrap();
    env.later(0);
    let rt = env.rt();
    assert!(rt.activity.starts_with("Väntar på ny kvot"), "{rt:?}");
    assert_eq!((env.runs().len(), rt.status), (0, RunStatus::Idle));
    env
}

fn asks_for_a_start(env: &Env) -> bool {
    env.store().get_meta(&jarvis_core::delegation::start_key(&env.team)).is_some_and(|team| team == env.team)
}

#[test]
fn a_project_that_waits_for_quota_goes_on_after_a_restart_and_a_crash() {
    for crash in [false, true] {
        let mut env = waits_for_quota();
        if crash {
            env.sup = supervisor(env.dir.path(), &env.installed);
            env.sup.recover().unwrap();
        } else {
            env.reopen();
        }
        app_starts(&env);
        until(&env, "the start of the project", |_| env.sup.is_launched(&env.team));
        env.later(0);
        assert_eq!(env.runs().len(), 0, "crash {crash}: it did not wait for the quota");
        used_up(&env, 1);
        until(&env, "the answer", |s| s.runtime(&env.lead).turns == 1 && !env.sup.is_running(&env.lead));
        env.later(HOUR);
        assert_eq!(env.runs().len(), 1, "crash {crash}");
    }
}

#[test]
fn unread_work_starts_no_project_that_did_not_run_or_that_the_owner_stopped() {
    let mut env = Env::new(&[]);
    env.store().send_message(&env.team, "tester", "lead", "Add one calendar entry").unwrap();
    env.reopen();
    assert!(!asks_for_a_start(&env), "it has never run");
    let mut env = waits_for_quota();
    env.sup.stop(&env.team).unwrap();
    env.reopen();
    assert!(!asks_for_a_start(&env), "the owner stopped it");
    // He hears why his restart failed, and it is not tried again without what he chose for it.
    let env = waits_for_quota();
    env.installed.store(false, Ordering::SeqCst);
    assert!(env.sup.relaunch(&env.team, started(None)).is_err());
    assert!(!asks_for_a_start(&env), "a failed restart goes on by itself");
    // The update has its own plan for the teams that ran.
    let env = waits_for_quota();
    env.sup.stop_all_for_update(None).unwrap();
    assert!(!asks_for_a_start(&env), "two starts after an update");
}

#[test]
fn only_continue_brings_stopped_work_back() {
    let fresh = || LaunchOptions { fresh_sessions: true, ..Default::default() };
    // The whole team is called off, or the owner starts over.
    for start_over in [false, true] {
        let env = stopped(false);
        if start_over {
            env.sup.relaunch(&env.team, fresh()).unwrap();
        } else {
            env.sup.stop(&env.team).unwrap();
            env.sup.launch(&env.team, started(None)).unwrap();
        }
        env.sup.resume(&env.lead).unwrap();
        env.later(HOUR);
        assert_eq!((env.runs().len(), env.rt().status), (1, RunStatus::Idle), "start over {start_over}");
    }
    // An ordinary new start keeps the pause and its button.
    let env = stopped(false);
    env.sup.relaunch(&env.team, started(None)).unwrap();
    env.later(HOUR);
    assert_eq!((env.runs().len(), env.rt().status), (1, RunStatus::Paused));
    env.sup.resume(&env.lead).unwrap();
    env.later(0);
    assert_eq!((env.runs().len(), env.rt().turns), (2, 1));
}

/// How many messages the agent was working on when it was stopped.
fn held(s: &Store, member: &str) -> usize {
    s.get_meta(&format!("interrupted:{member}")).map_or(0, |ids| serde_json::from_str::<Vec<String>>(&ids).unwrap().len())
}

/// It is the same for an agent that had stopped with an error.
#[test]
fn a_team_that_the_owner_stops_does_not_come_back_with_failed_work() {
    let mut env = Env::failed(&[uses_tool(), refuses("Something nobody has seen")]);
    assert_eq!(held(&env.store(), &env.lead), 1);
    env.sup.stop(&env.team).unwrap();
    assert_eq!(held(&env.store(), &env.lead), 0);
    env.reopen();
    env.sup.launch(&env.team, started(None)).unwrap();
    env.later(HOUR);
    assert_eq!((env.runs().len(), env.rt().status), (1, RunStatus::Idle), "the card came back");
}

#[test]
fn new_orders_from_the_owner_free_the_workers_that_were_stopped() {
    for order in [None, Some("Build the map instead")] {
        let env = Env::new(&["dev"]);
        let mut s = env.store();
        let dev = s.member_by_name(&env.team, "dev").unwrap().unwrap().id;
        for (name, id) in [("lead", &env.lead), ("dev", &dev)] {
            s.send_message(&env.team, USER, name, "Draw the old map").unwrap();
            began(&env, id);
            env.sup.interrupt(id).unwrap();
        }
        assert_eq!(held(&s, &dev), 1);
        env.sup.launch(&env.team, started(order)).unwrap();
        s.send_message(&env.team, "lead", "dev", "Draw the coast").unwrap();
        env.later(0);
        env.later(HOUR);
        let (status, turns, held) = (s.runtime(&dev).status, s.runtime(&dev).turns, held(&s, &dev));
        if order.is_some() {
            assert_eq!((status, turns, held), (RunStatus::Idle, 1, 0), "the worker took no orders");
        } else {
            assert_eq!((status, turns, held), (RunStatus::Paused, 0, 1), "an ordinary start ended the pause");
        }
    }
}

/// A team that runs, and the owner has stopped its work as the phone does it. The team stays on, and dev
/// holds what it was doing. It also has an order that it never came to.
fn stopped_team() -> (Env, String, String) {
    let env = Env::new(&["dev", "tester"]);
    let mut s = env.store();
    let id = |name: &str| env.store().member_by_name(&env.team, name).unwrap().unwrap().id;
    let (dev, tester) = (id("dev"), id("tester"));
    env.sup.launch(&env.team, started(None)).unwrap();
    for (name, id) in [("lead", &env.lead), ("dev", &dev)] {
        s.send_message(&env.team, USER, name, "Draw the old map").unwrap();
        began(&env, id);
    }
    s.send_message(&env.team, "lead", "dev", "Then colour the old map").unwrap();
    env.sup.interrupt(&env.lead).unwrap();
    env.sup.interrupt(&dev).unwrap();
    // This one he has stopped by itself, until he says otherwise.
    env.sup.owner_stop(&tester).unwrap();
    env.later(0);
    assert!(env.sup.is_launched(&env.team));
    is_stopped(&env, &dev, "it began by itself");
    (env, dev, tester)
}

/// The one who reviews was stopped too, and is asked by whoever got the new orders.
#[test]
fn a_colleague_who_works_on_the_new_orders_frees_a_stopped_agent_as_well() {
    let env = Env::new(&["dev", "reviewer"]);
    let mut s = env.store();
    let id = |name: &str| env.store().member_by_name(&env.team, name).unwrap().unwrap().id;
    let (dev, reviewer) = (id("dev"), id("reviewer"));
    env.sup.launch(&env.team, started(None)).unwrap();
    for (name, id) in [("dev", &dev), ("reviewer", &reviewer)] {
        s.send_message(&env.team, "lead", name, "Draw the old map").unwrap();
        began(&env, id);
        env.sup.interrupt(id).unwrap();
    }
    s.send_message(&env.team, USER, "lead", "Draw the coast instead").unwrap();
    env.later(0);
    std::thread::sleep(Duration::from_millis(5));
    s.send_message(&env.team, "lead", "dev", "Draw the coast").unwrap();
    env.later(0);
    env.later(HOUR);
    assert_eq!((s.runtime(&dev).status, s.runtime(&dev).turns), (RunStatus::Idle, 1));
    is_stopped(&env, &reviewer, "nobody has written to it");
    s.send_message(&env.team, "dev", "reviewer", "Review the coast").unwrap();
    env.later(0);
    env.later(HOUR);
    assert_eq!((s.runtime(&reviewer).status, s.runtime(&reviewer).turns, held(&s, &reviewer)), (RunStatus::Idle, 1, 0));
}

/// The orders in between are called off too, also for one that still stood still from the first stop.
#[test]
fn a_second_stop_calls_off_what_the_lead_passed_on_before_it() {
    let env = Env::new(&["dev", "reviewer", "tester"]);
    let mut s = env.store();
    let id = |name: &str| env.store().member_by_name(&env.team, name).unwrap().unwrap().id;
    let (dev, reviewer, tester) = (id("dev"), id("reviewer"), id("tester"));
    env.sup.launch(&env.team, started(None)).unwrap();
    for (name, id) in [("dev", &dev), ("reviewer", &reviewer)] {
        s.send_message(&env.team, "lead", name, "Draw the old map").unwrap();
        began(&env, id);
        env.sup.interrupt(id).unwrap();
    }
    s.send_message(&env.team, USER, "lead", "Draw the coast instead").unwrap();
    env.later(0);
    std::thread::sleep(Duration::from_millis(5));
    s.send_message(&env.team, "lead", "dev", "Draw the coast").unwrap();
    env.later(0);
    env.later(HOUR);
    assert_eq!((s.runtime(&dev).status, s.runtime(&dev).turns), (RunStatus::Idle, 1));
    env.sup.interrupt(&dev).unwrap();
    // It was idle, so the stop did not reach it.
    s.send_message(&env.team, "tester", "reviewer", "Review the coast").unwrap();
    env.later(0);
    env.later(HOUR);
    is_stopped(&env, &reviewer, "it took orders from before the second stop");
    // He goes on with something else. Now one that he stops by itself does not hold the others up.
    s.send_message(&env.team, USER, "lead", "Draw the harbour").unwrap();
    env.later(HOUR);
    std::thread::sleep(Duration::from_millis(5));
    s.send_message(&env.team, "lead", "tester", "Draw the harbour").unwrap();
    env.sup.owner_stop(&tester).unwrap();
    s.send_message(&env.team, "lead", "reviewer", "Review the harbour").unwrap();
    env.later(HOUR);
    env.later(2 * HOUR);
    assert_eq!((s.runtime(&reviewer).status, s.runtime(&reviewer).turns, held(&s, &reviewer)), (RunStatus::Idle, 1, 0));
}

/// Cancel on one agent, and then new orders for the whole team.
#[test]
fn an_agent_that_the_owner_stopped_by_itself_keeps_its_work_when_the_team_starts_with_new_orders() {
    let env = Env::new(&["dev"]);
    let mut s = env.store();
    let dev = s.member_by_name(&env.team, "dev").unwrap().unwrap().id;
    s.send_message(&env.team, "lead", "dev", "Draw the old map").unwrap();
    began(&env, &dev);
    env.sup.owner_stop(&dev).unwrap();
    env.sup.launch(&env.team, started(Some("Draw the coast"))).unwrap();
    env.later(0);
    env.later(HOUR);
    is_stopped(&env, &dev, "the start took its work");
    env.sup.resume(&dev).unwrap();
    env.later(0);
    env.later(HOUR);
    assert_eq!((s.runtime(&dev).status, s.runtime(&dev).turns, held(&s, &dev)), (RunStatus::Idle, 1, 0));
}

fn is_stopped(env: &Env, member: &str, why: &str) {
    let (s, rt) = (env.store(), env.store().runtime(member));
    assert_eq!((rt.status, rt.activity.as_str(), rt.turns, held(&s, member)), (RunStatus::Paused, "Stoppad av dig", 0, 1), "{why}");
}

fn dropped(env: &Env) -> usize {
    env.store().logs_since(&env.team, 0, 500).unwrap().iter().filter(|l| l.member == "dev" && l.text.starts_with("Släppte arbetet som du stoppade")).count()
}

#[test]
fn orders_that_the_lead_passes_on_from_the_owner_free_the_stopped_workers_of_a_running_team() {
    for (from, text, free) in [
        (USER, "Draw the coast instead", true), (USER, "Hur går det? Rita kusten i stället.", true), ("@anton", "Draw the coast instead", false), ("jarvis", "Draw the coast instead", false),
        (USER, "Är kartan klar?", false), (USER, "Hej Anton! Är kartan klar?", false), (USER, "Är version 1.7 klar?", false),
        (USER, "Hej Anton, är kartan klar", false), (USER, "Kan du rita klart kusten?", true), (USER, "Kan ni bli klara i dag?", false), (USER, "När kartan är klar, rita kusten.", true), (USER, "Nattuppdrag\nDraw the harbour", false),
    ] {
        let (env, dev, tester) = stopped_team();
        let mut s = env.store();
        s.send_message(&env.team, from, "lead", text).unwrap();
        // The lead has not read it, so this is its own idea.
        s.send_message(&env.team, "lead", "dev", "Draw the river").unwrap();
        std::thread::sleep(Duration::from_millis(5));
        env.later(0);
        env.later(HOUR);
        assert!(s.pending_inbox(&env.lead).unwrap().is_empty() || from != USER, "{text}: the lead has not read it");
        is_stopped(&env, &dev, &format!("{from}, {text}: nobody has passed anything on"));
        s.send_message(&env.team, "tester", "dev", "Draw a tree").unwrap();
        env.later(0);
        is_stopped(&env, &dev, &format!("{from}, {text}: a colleague"));

        std::fs::write(env.dir.path().join("project/prompts.txt"), "").unwrap();
        s.send_message(&env.team, "lead", "dev", "Draw the coast").unwrap();
        s.send_message(&env.team, "lead", "tester", "Check the coast").unwrap();
        env.later(0);
        env.later(HOUR);
        assert_eq!((s.runtime(&tester).status, s.runtime(&tester).turns), (RunStatus::Paused, 0), "{from}, {text}");
        if !free {
            is_stopped(&env, &dev, &format!("{from}, {text}"));
            assert_eq!(dropped(&env), 0);
            continue;
        }
        assert_eq!((s.runtime(&dev).status, s.runtime(&dev).turns, held(&s, &dev), dropped(&env)), (RunStatus::Idle, 1, 0, 1));
        // It can tell which orders are from before the stop.
        let prompt = prompts(&env);
        let after = |order: &str| prompt.split_once(order).unwrap_or_else(|| panic!("no {order}: {prompt}")).1.trim_start().starts_with("[Written before the owner stopped you.");
        assert_eq!(["Then colour the old map", "Draw the river", "Draw a tree", "Draw the coast"].map(after), [true, false, false, false], "{prompt}");
        assert!(!prompt.contains("[Interrupted work]") && !prompt.contains("Not answered yet"), "{prompt}");

        // A stop after the orders stands, also when the clock was ahead before it.
        rusqlite::Connection::open(env.dir.path().join("jarvis.db")).unwrap().execute("UPDATE messages SET created_at=created_at+?1", [HOUR]).unwrap();
        env.sup.interrupt(&dev).unwrap();
        s.send_message(&env.team, "lead", "dev", "Draw the harbour").unwrap();
        env.later(HOUR);
        assert_eq!((s.runtime(&dev).status, s.runtime(&dev).turns), (RunStatus::Paused, 1));
        // Continue is a yes to all of it.
        std::fs::write(env.dir.path().join("project/prompts.txt"), "").unwrap();
        env.sup.resume(&dev).unwrap();
        env.later(HOUR);
        assert!(prompts(&env).contains("Draw the harbour") && !prompts(&env).contains("[Written before"), "{}", prompts(&env));
    }
}

#[test]
fn a_saved_answer_asks_for_nothing_after_a_restart() {
    let mut env = Env::new(&[]);
    env.sup.launch(&env.team, started(Some("Add one calendar entry"))).unwrap();
    env.later(0);
    assert_eq!(env.answers().len(), 1);
    env.reopen();
    env.sup.launch_automatically(&env.team).unwrap();
    env.later(0);
    let rt = env.rt();
    assert_eq!((env.runs().len(), rt.status, rt.last_error), (1, RunStatus::Idle, None));
}

#[test]
fn a_restart_does_not_repeat_what_the_owner_has_heard() {
    let signed_out = [refuses("Not logged in")];
    let mut env = Env::failed(&signed_out);
    env.later(0);
    assert_eq!(env.told(&env.team).len(), 1);
    env.reopen();
    env.script(&signed_out);
    env.sup.launch_automatically(&env.team).unwrap();
    env.later(0);
    env.later(0);
    assert_eq!((env.runs().len(), env.told(&env.team).len()), (2, 1));
}

#[test]
fn ten_agents_that_fail_together_start_one_at_a_time_and_are_one_message() {
    let env = Env::new(&[]);
    let mut s = env.store();
    assistant::ensure(&mut s, &env.dir.path().join("data")).unwrap();
    let project = |n: usize| env.dir.path().join(format!("project-{n}"));
    let all_fail_with = |why: &str| for n in 0..10 {
        std::fs::write(project(n).join("scripted.jsonl"), refuses(why).to_string()).unwrap();
    };
    let leads: Vec<Member> = (0..10).map(|n| {
        std::fs::create_dir_all(project(n)).unwrap();
        let lead = member(&new_id(), "lead", "scripted");
        add_team(&mut s, &format!("team {n}"), &project(n), std::slice::from_ref(&lead));
        env.sup.launch(&lead.team_id, started(Some("Hello"))).unwrap();
        lead
    }).collect();
    all_fail_with("getaddrinfo ENOTFOUND api.anthropic.com");
    env.later(0);
    let runs = || leads.iter().map(|m| list_runs_for_team(&s, &m.team_id, 100).unwrap().len()).sum::<usize>();
    assert_eq!(runs(), 10);
    // The network is back. Everyone may start again, but not at the same moment.
    let start = now_ms() + HOUR;
    for second in 0..60 {
        env.sup.tick_at(start + second * SEC).unwrap();
        env.finish();
        assert_eq!(runs(), 10 + (1 + second as usize / 5).min(10), "after {second} s");
    }
    assert!(leads.iter().all(|m| s.runtime(&m.id).turns == 1));
    assert!(env.told(assistant::ID).is_empty());
    // Nobody can sign in. That is one problem, however many agents it stops.
    all_fail_with("Not logged in");
    for m in &leads {
        env.store().send_message(&m.team_id, USER, "lead", "Go on").unwrap();
    }
    for wait in [0, 0, 2 * HOUR] {
        env.later(wait);
    }
    assert_eq!(runs(), 30);
    let told = env.told(assistant::ID);
    assert!(told.len() == 1 && told[0].contains("Andra agenter kan ha stannat av samma fel."), "{told:?}");
}

#[test]
fn the_owners_click_brings_back_the_work_also_when_something_else_has_arrived() {
    let env = Env::failed(&[uses_tool(), refuses("Something nobody has seen")]);
    env.store().send_message(&env.team, "tester", "lead", "A report").unwrap();
    env.later(HOUR);
    assert_eq!(env.runs().len(), 1);
    std::fs::write(env.dir.path().join("project/prompts.txt"), "").unwrap();
    env.sup.resume(&env.lead).unwrap();
    env.later(0);
    let prompt = std::fs::read_to_string(env.dir.path().join("project/prompts.txt")).unwrap();
    assert!(["[Interrupted work]", "Add one calendar entry", "A report"].iter().all(|part| prompt.contains(part)), "{prompt}");
}

#[test]
fn a_billed_key_gets_a_few_tries_after_begun_work_and_a_bad_one_none() {
    use jarvis_core::service_rules::{set_mode, Mode, Scope, Service};
    for (why, runs, words) in [("You've hit your session limit", 6, "Kvoten tog slut."), ("authentication_error: invalid x-api-key", 1, "Inte inloggad.")] {
        let env = Env::new(&[]);
        let s = env.store();
        s.put_secret("ANTHROPIC_API_KEY", &jarvis_core::secrets::seal("fixture").unwrap(), "masked", true, "test").unwrap();
        set_mode(&s, &Scope::All, Service::OtherApi, Some(Mode::Automatic)).unwrap();
        let script = [uses_tool(), refuses(why)];
        env.script(&script);
        env.sup.launch(&env.team, started(Some("Add one calendar entry"))).unwrap();
        env.settle(&env.lead);
        for n in 0..8 {
            env.script(&script);
            env.later((2 + n) * HOUR);
        }
        assert_eq!(env.runs().len(), runs, "{why}: {:?}", env.rt().last_error);
        let told = env.told(&env.team);
        assert!(told.len() == 1 && told[0].contains(words), "{told:?}");
        let shown = humanize_error(&env.rt().last_error.unwrap());
        assert!(!shown.contains("av sig själv"), "it promises to go on: {shown}");
    }
}

#[test]
fn a_lost_or_full_conversation_goes_on_in_a_new_one() {
    for script in [
        vec![refuses("No conversation found with session ID: old")],
        vec![uses_tool(), refuses("prompt is too long")],
    ] {
        let env = Env::new(&[]);
        env.sup.launch(&env.team, started(None)).unwrap();
        env.store().update_runtime(&env.lead, |r| r.session_id = Some("old".into())).unwrap();
        env.script(&script);
        std::fs::write(env.dir.path().join("project/prompts.txt"), "").unwrap();
        env.store().send_message(&env.team, USER, "lead", "Add one calendar entry").unwrap();
        env.settle(&env.lead);
        env.later(3 * SEC);
        assert_eq!((env.runs().len(), env.rt().turns), (2, 1), "{script:?}: {:?}", env.rt().last_error);
        assert_eq!(env.rt().session_id.as_deref(), Some("fake-session"), "the old conversation was opened again");
        let prompts = std::fs::read_to_string(env.dir.path().join("project/prompts.txt")).unwrap();
        assert!(prompts.split("<<end>>").nth(1).unwrap().contains("[System handoff:"), "{prompts}");
    }
}

#[test]
fn a_passing_error_does_not_choose_a_stronger_model() {
    let env = Env::failed(&[refuses("model overloaded")]);
    env.later(3 * SEC);
    let s = env.store();
    let levels: Vec<String> = s.logs_since(&env.team, 0, 200).unwrap().into_iter()
        .filter(|l| l.kind == LogKind::System && l.text.contains(": nivå ")).map(|l| l.text).collect();
    assert!(levels.len() == 2 && levels[0] == levels[1], "{levels:?}");
}

/// A worker with a started task fails in a way that nobody can retry.
fn worker_fails(env: &Env, name: &str, why: &str) -> Task {
    let s = env.store();
    let mut task = s.create_task(&env.team, "Write the export", "", Some(name), "lead").unwrap();
    task.status = TaskStatus::InProgress;
    s.update_task(&task).unwrap();
    fails(env, name, why);
    task
}

fn fails(env: &Env, name: &str, why: &str) {
    let s = env.store();
    let id = s.member_by_name(&env.team, name).unwrap().unwrap().id;
    env.script(&[uses_tool(), refuses(why)]);
    if s.pending_inbox(&id).unwrap().is_empty() {
        env.store().send_message(&env.team, "lead", name, "Go on").unwrap();
    }
    env.later(0);
    assert_eq!(s.runtime(&id).status, RunStatus::Error);
}

#[test]
fn a_task_nobody_can_resume_moves_once_and_then_goes_to_the_lead() {
    let env = Env::new(&["dev", "spare", "third"]);
    env.store().set_meta(&format!("anton_managed:{}", env.team), "1").unwrap();
    env.sup.launch(&env.team, started(None)).unwrap();
    let s = env.store();
    // The lead reads nothing here, so that its messages can be counted.
    s.update_runtime(&env.lead, |r| r.status = RunStatus::Paused).unwrap();
    let lead_mail = || s.pending_inbox(&env.lead).unwrap().into_iter().map(|m| m.text).collect::<Vec<_>>();
    let task = worker_fails(&env, "dev", "Something nobody has seen");
    let owner = || s.task(&task.id).unwrap().assignee.unwrap();
    // The next worker gets it and fails too, in the same pass or the one after.
    env.script(&[uses_tool(), refuses("Something nobody has seen")]);
    env.later(0);
    assert_eq!(owner(), "spare");
    assert!(lead_mail()[0].contains(&format!("#{} now belongs to spare", task.number)), "{:?}", lead_mail());
    let moved: Vec<Value> = jarvis_core::org::events_for_team(&s, &env.team, 200).unwrap().iter()
        .filter(|e| e.event_type == "monitor.task_reassigned").map(|e| serde_json::from_str(&e.payload_json).unwrap()).collect();
    assert_eq!((moved.len(), &moved[0]["verified"]), (1, &json!(false)), "a new name on the board is not proof of work");
    env.later(0);
    let spare = s.member_by_name(&env.team, "spare").unwrap().unwrap();
    assert_eq!(s.runtime(&spare.id).status, RunStatus::Error);
    for _ in 0..3 {
        env.later(3 * HOUR);
    }
    assert_eq!(owner(), "spare", "the task was passed around");
    let mail = lead_mail();
    assert_eq!(mail.len(), 2, "{mail:?}");
    assert!(mail[1].contains(&format!("#{} needs a new owner", task.number)), "{mail:?}");
    assert_eq!(env.told(&env.team).len(), 2);
}

#[test]
fn a_member_that_comes_back_does_not_continue_a_moved_task() {
    for new_order in [false, true] {
        comes_back(new_order);
    }
}

fn comes_back(new_order: bool) {
    let env = Env::new(&["dev", "spare"]);
    env.sup.launch(&env.team, started(None)).unwrap();
    let s = env.store();
    s.set_meta(&format!("anton_managed:{}", env.team), "1").unwrap();
    s.update_runtime(&env.lead, |r| r.status = RunStatus::Paused).unwrap();
    let task = worker_fails(&env, "dev", "Something nobody has seen");
    env.later(0);
    assert_eq!(s.task(&task.id).unwrap().assignee.as_deref(), Some("spare"));
    std::fs::write(env.dir.path().join("project/prompts.txt"), "").unwrap();
    let dev = s.member_by_name(&env.team, "dev").unwrap().unwrap();
    if new_order {
        env.store().send_message(&env.team, USER, "dev", "How is it going?").unwrap();
    } else {
        env.sup.resume(&dev.id).unwrap();
    }
    env.later(0);
    let prompts = std::fs::read_to_string(env.dir.path().join("project/prompts.txt")).unwrap();
    let sign = if new_order { "How is it going?" } else { "[Interrupted work]" };
    let guarded = prompts.split("<<end>>").find(|p| p.contains(sign)).expect("the cut-off work was dropped");
    assert!(guarded.contains(&format!("#{} now belongs to spare. Do not continue it.", task.number)), "{guarded}");
}

#[test]
fn work_is_only_moved_where_the_owner_lets_anton_move_it() {
    for (managed, hours, busy) in [(false, 2, false), (true, 0, false), (true, 2, true)] {
        let env = Env::new(&["dev", "spare"]);
        env.sup.launch(&env.team, started(None)).unwrap();
        let s = env.store();
        if managed {
            s.set_meta(&format!("anton_managed:{}", env.team), "1").unwrap();
        }
        let mut prefs = jarvis_core::prefs::Prefs::load(&s);
        prefs.stuck_task_hours = hours;
        prefs.save(&s).unwrap();
        s.update_runtime(&env.lead, |r| r.status = RunStatus::Paused).unwrap();
        let mut task = s.create_task(&env.team, "Write the export", "", Some("dev"), "lead").unwrap();
        task.status = TaskStatus::InProgress;
        s.update_task(&task).unwrap();
        if busy {
            // The lead has already let the other member work on it.
            s.claim_task(&task.id, "spare", HOUR).unwrap();
        }
        fails(&env, "dev", "Something nobody has seen");
        env.later(0);
        let now = s.task(&task.id).unwrap();
        assert_eq!(now.assignee.as_deref(), Some("dev"), "managed {managed}, {hours} h, busy {busy}");
        assert_eq!(now.checkout_by.as_deref(), busy.then_some("spare"));
        let mail = s.pending_inbox(&env.lead).unwrap();
        assert_eq!((mail.len(), mail[0].text.contains("needs a new owner")), (1, !busy), "{mail:?}");
    }
}

#[test]
fn a_problem_every_member_shares_goes_straight_to_the_lead() {
    let env = Env::new(&["dev", "spare"]);
    env.sup.launch(&env.team, started(None)).unwrap();
    let s = env.store();
    s.update_runtime(&env.lead, |r| r.status = RunStatus::Paused).unwrap();
    let task = worker_fails(&env, "dev", "Not logged in");
    monitor::set_anton_paused(&s, true).unwrap();
    env.later(0);
    assert_eq!(env.told(&env.team).len(), 1, "the owner is told during a pause too");
    assert!(s.pending_inbox(&env.lead).unwrap().is_empty(), "work was handed over during a pause");
    monitor::set_anton_paused(&s, false).unwrap();
    env.later(0);
    env.later(HOUR);
    assert_eq!(s.task(&task.id).unwrap().assignee.as_deref(), Some("dev"));
    let mail = s.pending_inbox(&env.lead).unwrap();
    assert!(mail.len() == 1 && mail[0].text.contains("needs a new owner"), "{mail:?}");
}

#[test]
fn a_thread_goes_on_after_a_restart_and_tells_the_owner_in_the_thread() {
    let mut env = Env::new(&[]);
    let data = env.dir.path().join("data");
    let mut s = env.store();
    let (thread, me) = thread(&env);
    env.script(&[uses_tool(), refuses("model overloaded")]);
    assistant::send_to(&mut s, &env.sup, &data, &thread, "Add one calendar entry", &[]).unwrap();
    env.sup.tick_at(now_ms()).unwrap();
    let settled = |env: &Env| {
        let start = Instant::now();
        while env.sup.is_running(&me.id) {
            assert!(start.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    settled(&env);
    assert_eq!(s.runtime(&me.id).status, RunStatus::Error);
    env.reopen();
    assert_eq!(threads::resume(&s, |id| env.sup.has_started(id)).unwrap(), [thread.clone()], "the app does not start the waiting thread");
    env.sup.launch_automatically(&thread).unwrap();
    env.script(&[refuses("Not logged in")]);
    env.sup.tick_at(now_ms() + 3 * SEC).unwrap();
    settled(&env);
    env.sup.tick_at(now_ms()).unwrap();
    let told = env.told(&thread);
    assert!(told.len() == 1 && told[0].starts_with("Arbetet här har stannat") && told[0].contains("Inte inloggad."), "{told:?}");
}
