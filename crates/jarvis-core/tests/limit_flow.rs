//! What an agent does when its subscription refuses, with the fake agent and temporary profiles.

use jarvis_core::model::*;
use jarvis_core::org::list_runs_for_team;
use jarvis_core::providers::CliCommand;
use jarvis_core::store::Store;
use jarvis_core::supervisor::{LaunchOptions, Supervisor};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Env {
    dir: tempfile::TempDir,
    sup: Supervisor,
    team: String,
    lead: String,
}

impl Drop for Env {
    fn drop(&mut self) {
        self.sup.stop_all_and_wait(Duration::from_secs(5));
    }
}

impl Env {
    /// A launched team whose lead prints `script` in its first turn and answers normally after it.
    fn new(accounts: &[&str], script: &[Value]) -> Env {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jarvis.db");
        let project = dir.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        let lines: Vec<String> = script.iter().map(Value::to_string).collect();
        std::fs::write(project.join("scripted.jsonl"), lines.join("\n")).unwrap();
        let mut s = Store::open(&db).unwrap();
        let team = Team {
            id: new_id(), name: "alpha".into(), description: String::new(),
            project_path: project.display().to_string(), permission_mode: PermissionMode::Full,
            isolate_plugins: true, created_at: now_ms(),
        };
        let mut lead = Member::new(&team.id, "lead", true);
        lead.model = "scripted".into();
        s.create_team(&team, &[lead.clone()]).unwrap();
        for id in accounts {
            s.add_account(&Account {
                id: id.to_string(), name: id.to_string(), provider: Provider::Claude,
                config_dir: String::new(), created_at: now_ms(),
            }).unwrap();
        }
        let fake = PathBuf::from(env!("CARGO_BIN_EXE_jarvis-fake-agent"));
        let sup = Supervisor::new(db, dir.path().join("data"), "unused-mcp".into(),
            Arc::new(move |_| Some(CliCommand::plain(fake.clone()))));
        sup.use_single_voice();
        sup.launch(&team.id, LaunchOptions { brief: Some("Add one calendar entry".into()), ..Default::default() }).unwrap();
        Env { dir, sup, team: team.id, lead: lead.id }
    }

    fn store(&self) -> Store {
        Store::open(&self.dir.path().join("jarvis.db")).unwrap()
    }

    fn runs(&self) -> usize {
        list_runs_for_team(&self.store(), &self.team, 100).unwrap().len()
    }

    /// Runs the scheduler until the lead has finished a turn or stands still with an error.
    fn settle(&self) -> MemberRuntime {
        let s = self.store();
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(20) {
            self.sup.tick_at(now_ms()).unwrap();
            let rt = s.runtime(&self.lead);
            if !self.sup.is_running(&self.lead) && (rt.turns > 0 || rt.status == RunStatus::Error) {
                return rt;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        panic!("the lead never settled");
    }
}

fn says(text: &str) -> Value {
    json!({"type":"assistant","message":{"content":[{"type":"text","text":text}]}})
}

fn refuses(text: &str) -> Value {
    json!({"type":"result","is_error":true,"result":text})
}

fn limit_event(status: &str) -> Value {
    json!({"type":"rate_limit_event","rate_limit_info":{"unifiedWindows":{
        "five_hour":{"status":status,"utilization":1.0,"resetsAt":now_ms() / 1000 + 3_600}}}})
}

#[test]
fn claudes_own_limit_texts_move_the_work_to_the_next_account() {
    let session = "You've hit your session limit · resets 3pm";
    let extra = "You're out of extra usage · resets 6pm";
    for script in [
        vec![refuses(session)],
        // Claude also shows the refusal as if it were an answer.
        vec![says(extra), refuses(extra)],
        vec![limit_event("rejected"), refuses("Something new that nobody has seen")],
    ] {
        let env = Env::new(&["backup"], &script);
        let rt = env.settle();
        assert_eq!(rt.turns, 1, "stopped: {:?} for {script:?}", rt.last_error);
        assert_eq!(env.store().member(&env.lead).unwrap().account_id.as_deref(), Some("backup"));
        assert_eq!(env.runs(), 2);
    }
}

#[test]
fn an_unknown_error_or_a_real_answer_is_not_repeated_on_another_account() {
    for script in [
        vec![limit_event("allowed"), refuses("Something new that nobody has seen")],
        vec![says("I changed the calendar."), refuses("An unknown error")],
    ] {
        let env = Env::new(&["backup"], &script);
        assert_eq!(env.settle().status, RunStatus::Error);
        assert_eq!(env.store().member(&env.lead).unwrap().account_id, None);
        assert_eq!(env.runs(), 1);
    }
}

fn uses_tool() -> Value {
    json!({"type":"assistant","message":{"content":[{"type":"tool_use","name":"Write","input":{"file_path":"calendar"}}]}})
}

impl Env {
    /// Lets the refused window reset, a moment after the refusal.
    fn reset(&self) {
        use jarvis_core::quota;
        let s = self.store();
        let mut q = quota::load(&s, Provider::Claude, None).expect("the limit was not saved");
        q.windows.iter_mut().for_each(|w| w.resets_at_ms = Some(now_ms() + 1));
        quota::save(&s, &q);
        std::thread::sleep(Duration::from_millis(5));
    }

    fn tick_for(&self, ms: u64) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(ms) {
            self.sup.tick_at(now_ms()).unwrap();
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn answers(&self) -> Vec<String> {
        self.store().messages(&self.team, 20).unwrap().into_iter().filter(|m| m.to == USER).map(|m| m.text).collect()
    }
}

const SESSION: &str = "You've hit your session limit · resets 3pm";

#[test]
fn a_limit_in_the_middle_of_the_work_continues_on_another_account() {
    let env = Env::new(&["backup"], &[uses_tool(), refuses(SESSION)]);
    let rt = env.settle();
    assert_eq!(rt.turns, 1, "stopped: {:?}", rt.last_error);
    assert_eq!(env.runs(), 2);
    assert_eq!(env.store().member(&env.lead).unwrap().account_id.as_deref(), Some("backup"));
    let answers = env.answers();
    assert!(answers.len() == 1 && answers[0].contains("[checked-resume]"), "the work was replayed without a check: {answers:?}");
}

#[test]
fn an_expired_sign_in_in_the_middle_of_the_work_continues_on_another_account() {
    let env = Env::new(&["backup"], &[uses_tool(), refuses("OAuth token has expired. Please run /login")]);
    let rt = env.settle();
    assert_eq!((rt.turns, env.runs()), (1, 2), "stopped: {:?}", rt.last_error);
    let answers = env.answers();
    assert!(answers.len() == 1 && answers[0].contains("[checked-resume]"), "{answers:?}");
}

#[test]
fn a_limit_in_the_middle_of_the_work_continues_after_the_reset() {
    for restart in [false, true] {
        let env = Env::new(&[], &[uses_tool(), limit_event("rejected"), refuses(SESSION)]);
        let rt = env.settle();
        assert_eq!(rt.status, RunStatus::Error);
        let shown = jarvis_core::supervisor::humanize_error(rt.last_error.as_deref().unwrap());
        assert!(shown.contains("fortsätter av sig själv"), "{shown}");
        if restart {
            // Anton closes and opens again. That is not a stop by the owner.
            env.sup.stop_all();
            env.sup.recover().unwrap();
            env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
        }
        env.tick_for(300);
        assert_eq!(env.runs(), 1, "tried again before the reset");
        env.reset();
        let start = Instant::now();
        while env.store().runtime(&env.lead).turns == 0 {
            assert!(start.elapsed() < Duration::from_secs(20), "the work never went on, restart {restart}");
            env.tick_for(30);
        }
        env.tick_for(200);
        assert_eq!(env.runs(), 2);
        assert!(env.answers()[0].contains("[checked-resume]"));
    }
}

#[test]
fn a_message_during_the_wait_for_a_limit_does_not_drop_the_cut_off_work() {
    for (from, restart) in [("tester", false), (USER, false), ("tester", true), (USER, true)] {
        let env = Env::new(&[], &[uses_tool(), limit_event("rejected"), refuses(SESSION)]);
        env.settle();
        env.store().send_message(&env.team, from, "lead", "Also check the date").unwrap();
        if restart {
            env.sup.stop_all();
            env.sup.recover().unwrap();
            assert!(env.store().get_meta(&jarvis_core::delegation::start_key(&env.team)).is_some(), "the team would not start with Anton");
            env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
        }
        env.tick_for(200);
        assert_eq!(env.runs(), 1, "tried again before the reset");
        std::fs::write(env.dir.path().join("project/prompts.txt"), "").unwrap();
        env.reset();
        let start = Instant::now();
        while env.store().runtime(&env.lead).turns == 0 {
            assert!(start.elapsed() < Duration::from_secs(20), "the work never went on: {from}, restart {restart}");
            env.tick_for(30);
        }
        env.tick_for(200);
        let prompt = std::fs::read_to_string(env.dir.path().join("project/prompts.txt")).unwrap();
        for part in ["[Interrupted work]", "Add one calendar entry", "Also check the date"] {
            assert!(prompt.contains(part), "{from}, restart {restart}: no {part} in {prompt}");
        }
        assert_eq!(env.runs(), 2);
    }
}

#[test]
fn the_owners_stop_wins_over_the_reset() {
    for whole_team in [false, true] {
        let env = Env::new(&[], &[uses_tool(), limit_event("rejected"), refuses(SESSION)]);
        env.settle();
        if whole_team {
            env.sup.stop(&env.team).unwrap();
            env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
        } else {
            env.sup.owner_stop(&env.lead).unwrap();
        }
        env.reset();
        env.tick_for(400);
        assert_eq!(env.runs(), 1, "stopped work went on, whole team {whole_team}");
    }
}

#[test]
fn an_unknown_error_in_the_middle_of_the_work_waits_for_the_owner() {
    let env = Env::new(&["backup"], &[uses_tool(), refuses("An unknown error")]);
    assert_eq!(env.settle().status, RunStatus::Error);
    env.tick_for(200);
    assert_eq!(env.runs(), 1);
    assert_eq!(env.store().member(&env.lead).unwrap().account_id, None);
}

impl Env {
    /// Waits until the agent's own line is read, then lets `minutes` pass on the scheduler's clock.
    fn silent_for(&self, minutes: i64) {
        let start = Instant::now();
        while !self.store().logs_since(&self.team, 0, 100).unwrap().iter().any(|l| matches!(l.kind, LogKind::Tool | LogKind::Text)) {
            assert!(start.elapsed() < Duration::from_secs(20), "the agent never started");
            self.tick_for(30);
        }
        let now = now_ms();
        for m in 0..=minutes {
            self.sup.tick_at(now + m * 60_000).unwrap();
        }
    }
}

#[test]
fn a_silent_service_is_stopped_once_and_the_work_goes_on() {
    let env = Env::new(&[], &[says("I will look."), json!({"type":"stay_silent"})]);
    env.silent_for(18);
    assert!(env.sup.is_running(&env.lead), "stopped too early");
    env.silent_for(21);
    let start = Instant::now();
    while env.store().runtime(&env.lead).turns == 0 {
        assert!(start.elapsed() < Duration::from_secs(20), "the agent is still held: {:?}", env.store().runtime(&env.lead));
        env.tick_for(30);
    }
    assert_eq!(env.runs(), 2);
    assert!(env.answers().iter().any(|a| a.contains("[checked-resume]")));
}

#[test]
fn a_silent_tool_is_reported_and_keeps_running() {
    let env = Env::new(&[], &[uses_tool(), json!({"type":"stay_silent"})]);
    jarvis_core::assistant::ensure(&mut env.store(), env.dir.path()).unwrap();
    env.silent_for(45);
    env.tick_for(200);
    assert!(env.sup.is_running(&env.lead), "a long build was stopped");
    let told = env.store().messages("anton-direct", 20).unwrap();
    assert_eq!(told.iter().filter(|m| m.to == USER && m.text.contains("tyst i 20 minuter")).count(), 1, "{told:?}");
}

#[test]
fn one_broken_team_does_not_stop_the_others() {
    let env = Env::new(&[], &[]);
    env.settle();
    let mut s = env.store();
    // The order of the teams is random. Eight broken ones make it all but certain that one is first.
    let mut broken = Vec::new();
    for n in 0..8 {
        let mut team = s.team(&env.team).unwrap();
        (team.id, team.name) = (new_id(), format!("broken {n}"));
        s.create_team(&team, &[Member::new(&team.id, "lead", true)]).unwrap();
        env.sup.launch(&team.id, LaunchOptions::default()).unwrap();
        s.send_message(&team.id, USER, "lead", "Hello").unwrap();
        broken.push(team.id);
    }
    let db = rusqlite::Connection::open(s.path()).unwrap();
    for id in &broken {
        db.execute("UPDATE messages SET created_at='damaged' WHERE team_id=?1", [id]).unwrap();
    }
    let before = env.store().runtime(&env.lead).turns;
    s.send_message(&env.team, USER, "lead", "Hello again").unwrap();
    let start = Instant::now();
    while env.store().runtime(&env.lead).turns == before {
        assert!(start.elapsed() < Duration::from_secs(20), "the healthy team was never reached");
        let _ = env.sup.tick_at(now_ms());
        std::thread::sleep(Duration::from_millis(30));
    }
    let logs = env.store().logs_since(&broken[0], 0, 100).unwrap();
    assert_eq!(logs.iter().filter(|l| l.kind == LogKind::Error).count(), 1, "reported once: {logs:?}");
}

impl Env {
    fn turn(&self, text: &str) {
        let before = self.store().runtime(&self.lead).turns;
        self.store().send_message(&self.team, USER, "lead", text).unwrap();
        let start = Instant::now();
        while self.store().runtime(&self.lead).turns == before {
            assert!(start.elapsed() < Duration::from_secs(20), "no turn: {:?}", self.store().runtime(&self.lead));
            self.tick_for(30);
        }
    }
}

#[test]
fn a_continued_session_hears_changed_instructions_once() {
    use jarvis_core::prefs::Prefs;
    for provider in [Provider::Claude, Provider::Codex] {
        let env = Env::new(&[], &[]);
        std::fs::remove_file(env.dir.path().join("project/scripted.jsonl")).ok();
        env.sup.stop(&env.team).unwrap();
        let s = env.store();
        let mut lead = s.member(&env.lead).unwrap();
        lead.provider = provider;
        s.update_member(&lead).unwrap();
        s.update_runtime(&env.lead, |r| r.session_id = None).unwrap();
        env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
        let file = env.dir.path().join("project/prompts.txt");
        std::fs::write(&file, "").unwrap();
        env.turn("One");
        let mut prefs = Prefs::load(&s);
        prefs.house_rules = "Always answer in rhyme.".into();
        prefs.save(&s).unwrap();
        env.turn("Two");
        env.turn("Three");
        let text = std::fs::read_to_string(&file).unwrap();
        let prompts: Vec<&str> = text.split("<<end>>").filter(|p| !p.trim().is_empty()).collect();
        let heard = |text: &str| prompts.iter().find(|p| p.contains(text)).unwrap().matches("Always answer in rhyme.").count();
        assert_eq!((heard("Two"), heard("Three")), (1, 0), "{provider:?}: {text}");
    }
}

#[test]
fn very_long_house_rules_do_not_stop_the_agent() {
    use jarvis_core::prefs::Prefs;
    let env = Env::new(&[], &[]);
    let s = env.store();
    let mut prefs = Prefs::load(&s);
    prefs.house_rules = "Be kind. ".repeat(4500);
    prefs.save(&s).unwrap();
    std::fs::remove_file(env.dir.path().join("project/scripted.jsonl")).ok();
    env.turn("Hello");
    let given = std::fs::read_dir(env.dir.path().join("data/runtime").join(&env.team).join("lead")).unwrap().map(|file| file.unwrap().path())
        .find(|file| file.file_name().unwrap().to_string_lossy().starts_with("system-prompt-")).unwrap();
    assert!(std::fs::read_to_string(given).unwrap().contains(prefs.house_rules.trim()));
}

#[test]
fn a_waiting_update_holds_new_work_but_not_the_owner() {
    let env = Env::new(&[], &[]);
    std::fs::remove_file(env.dir.path().join("project/scripted.jsonl")).ok();
    env.turn("Hello");
    let before = env.runs();
    env.sup.set_draining(true);
    env.store().send_message(&env.team, "jarvis", "lead", "A report").unwrap();
    env.tick_for(300);
    assert_eq!(env.runs(), before, "new work started while the update waited");
    env.sup.set_draining(false);
    env.tick_for(1500);
    assert_eq!(env.runs(), before + 1, "the waiting message was lost");
    env.sup.set_draining(true);
    env.turn("The owner writes");
    assert_eq!(env.runs(), before + 2);
}

#[test]
fn a_second_silence_or_an_unknown_error_after_it_waits_for_the_owner() {
    for next in [json!({"type":"stay_silent"}), refuses("An unknown error")] {
        let silent = [says("I will look."), json!({"type":"stay_silent"})];
        let env = Env::new(&[], &silent);
        env.silent_for(0);
        let script = env.dir.path().join("project/scripted.jsonl");
        std::fs::write(&script, format!("{}\n{next}", says("I will look."))).unwrap();
        env.silent_for(21);
        let start = Instant::now();
        while script.exists() || env.store().logs_since(&env.team, 0, 100).unwrap().iter().filter(|l| l.kind == LogKind::Text).count() < 2 {
            assert!(start.elapsed() < Duration::from_secs(20), "the first silence was not followed by a new attempt");
            env.tick_for(30);
        }
        env.silent_for(21);
        while env.sup.is_running(&env.lead) {
            assert!(start.elapsed() < Duration::from_secs(40), "the second silence was not stopped");
            env.tick_for(30);
        }
        env.tick_for(400);
        assert_eq!((env.runs(), env.store().runtime(&env.lead).status), (2, RunStatus::Error), "it went on after {next}");
    }
}

/// Claude goes on past the plan with extra usage that is billed afterwards.
fn extra_usage(used: f64, reset: Option<i64>) -> Value {
    json!({"type":"rate_limit_event","rate_limit_info":{"status":"allowed","rateLimitType":"five_hour","overageStatus":"allowed","isUsingOverage":true,
        "resetsAt":reset,"unifiedWindows":{"five_hour":{"status":"allowed","utilization":used,"resetsAt":reset}}}})
}

fn in_an_hour() -> Option<i64> {
    Some(now_ms() / 1000 + 3_600)
}

fn silence() -> Value {
    json!({"type":"stay_silent"})
}

#[test]
fn a_turn_that_starts_to_cost_extra_stops_at_once_and_goes_on_elsewhere() {
    let env = Env::new(&["backup"], &[uses_tool(), extra_usage(1.0, in_an_hour()), silence()]);
    let rt = env.settle();
    assert_eq!((rt.turns, env.runs()), (1, 2), "stopped: {:?}", rt.last_error);
    assert_eq!(env.store().member(&env.lead).unwrap().account_id.as_deref(), Some("backup"));
    let answers = env.answers();
    assert!(answers.len() == 1 && answers[0].contains("[checked-resume]"), "the work was replayed without a check: {answers:?}");
}

#[test]
fn a_turn_that_starts_to_cost_extra_goes_on_after_the_reset() {
    let env = Env::new(&[], &[uses_tool(), extra_usage(1.0, in_an_hour()), silence()]);
    assert_eq!(env.settle().status, RunStatus::Error);
    env.tick_for(300);
    assert_eq!(env.runs(), 1, "tried again before the reset");
    env.reset();
    let start = Instant::now();
    while env.store().runtime(&env.lead).turns == 0 {
        assert!(start.elapsed() < Duration::from_secs(20), "the work never went on");
        env.tick_for(30);
    }
    env.tick_for(200);
    assert_eq!(env.runs(), 2);
    assert!(env.answers()[0].contains("[checked-resume]"));
}

#[test]
fn an_answer_that_was_already_complete_is_kept_and_not_repeated() {
    let env = Env::new(&["backup"], &[extra_usage(1.0, in_an_hour()), says("Done"), json!({"type":"result","is_error":false,"result":"Done"}), silence()]);
    assert_eq!(env.settle().turns, 1);
    env.tick_for(300);
    assert_eq!((env.runs(), env.answers()), (1, vec!["Done".to_owned()]));
}

#[test]
fn a_turn_may_cost_extra_when_the_owner_allows_bills() {
    use jarvis_core::service_rules::{set_mode, Mode, Scope, Service};
    let env = Env::new(&["backup"], &[uses_tool(), extra_usage(1.0, in_an_hour()), silence()]);
    set_mode(&env.store(), &Scope::All, Service::OtherApi, Some(Mode::Automatic)).unwrap();
    env.silent_for(0);
    env.tick_for(700);
    assert!(env.sup.is_running(&env.lead), "stopped work that the owner allowed");
}

#[test]
fn a_model_that_always_costs_extra_waits_until_the_owner_changes_something() {
    use jarvis_core::{quota, service_rules::{set_mode, Mode, Scope, Service}};
    for change in ["model", "rule"] {
        let env = Env::new(&[], &[uses_tool(), extra_usage(0.2, None), silence()]);
        assert_eq!(env.settle().status, RunStatus::Error);
        let s = env.store();
        // Hours pass, and newer readings say that the plan has room.
        let mut q = quota::load(&s, Provider::Claude, None).unwrap();
        q.checked_at_ms -= 5 * 3_600_000;
        quota::save(&s, &q);
        env.tick_for(300);
        assert_eq!(env.runs(), 1, "the paid model was tried again");
        if change == "model" {
            let mut lead = s.member(&env.lead).unwrap();
            lead.model = "echo".into();
            s.update_member(&lead).unwrap();
        } else {
            set_mode(&s, &Scope::All, Service::OtherApi, Some(Mode::Automatic)).unwrap();
        }
        let start = Instant::now();
        while s.runtime(&env.lead).turns == 0 {
            assert!(start.elapsed() < Duration::from_secs(20), "the work never went on after a new {change}");
            env.tick_for(30);
        }
        assert_eq!(env.runs(), 2);
    }
}

#[test]
fn the_same_work_is_not_stopped_before_paid_usage_for_ever() {
    use jarvis_core::{quota, service_rules::{set_mode, Mode, Scope, Service}};
    let script = [uses_tool(), extra_usage(1.0, in_an_hour()), silence()];
    let env = Env::new(&[], &script);
    let lines = script.iter().map(Value::to_string).collect::<Vec<_>>().join("\n");
    // Every reading says that there is room again, and every turn would cost extra.
    for run in 1..=3 {
        let start = Instant::now();
        while env.runs() < run || env.sup.is_running(&env.lead) || env.store().runtime(&env.lead).status != RunStatus::Error {
            assert!(start.elapsed() < Duration::from_secs(20), "run {run} never stopped");
            env.tick_for(30);
        }
        std::fs::write(env.dir.path().join("project/scripted.jsonl"), &lines).unwrap();
        let s = env.store();
        let mut q = quota::load(&s, Provider::Claude, None).unwrap();
        q.windows.clear();
        quota::save(&s, &q);
    }
    env.tick_for(500);
    assert_eq!(env.runs(), 3, "the owner's own chat kept paying a little");
    let s = env.store();
    let why = jarvis_core::supervisor::humanize_error(&s.runtime(&env.lead).last_error.unwrap());
    assert!(why.contains("stoppats flera gånger"), "{why}");
    // The owner changes something, and the work goes on.
    std::fs::remove_file(env.dir.path().join("project/scripted.jsonl")).unwrap();
    set_mode(&s, &Scope::All, Service::OtherApi, Some(Mode::Automatic)).unwrap();
    assert_eq!(env.settle_after_error().turns, 1);
}

impl Env {
    fn settle_after_error(&self) -> MemberRuntime {
        let start = Instant::now();
        while self.store().runtime(&self.lead).turns == 0 {
            assert!(start.elapsed() < Duration::from_secs(20), "the work never went on");
            self.tick_for(30);
        }
        self.store().runtime(&self.lead)
    }
}
