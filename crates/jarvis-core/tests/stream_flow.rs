//! An answer is visible while it is written, with the fake agent and temporary profiles.
//! The agent waits for files, so no test depends on how fast anything is.

use jarvis_core::assistant;
use jarvis_core::model::*;
use jarvis_core::org::list_runs_for_team;
use jarvis_core::providers::CliCommand;
use jarvis_core::store::Store;
use jarvis_core::stream::{self, Row, State};
use jarvis_core::supervisor::{LaunchOptions, Supervisor};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Env {
    dir: tempfile::TempDir,
    sup: Supervisor,
    team: String,
    agent: Member,
}

impl Drop for Env {
    fn drop(&mut self) {
        self.sup.stop_all_and_wait(Duration::from_secs(5));
    }
}

impl Env {
    /// Anton in the main chat. `script` is what he prints in his first turn.
    fn anton(provider: Provider, script: &[Value]) -> Env {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Store::open(&dir.path().join("jarvis.db")).unwrap();
        let team = assistant::ensure(&mut s, &dir.path().join("data")).unwrap();
        let mut agent = s.member_by_name(&team.id, assistant::NAME).unwrap().unwrap();
        agent.provider = provider;
        agent.account_id = None;
        s.update_member(&agent).unwrap();
        Env::start(dir, team, agent, script)
    }

    fn start(dir: tempfile::TempDir, team: Team, agent: Member, script: &[Value]) -> Env {
        let fake = PathBuf::from(env!("CARGO_BIN_EXE_jarvis-fake-agent"));
        let data = dir.path().join("data");
        let sup = Supervisor::new(dir.path().join("jarvis.db"), data.clone(), "unused-mcp".into(),
            Arc::new(move |_| Some(CliCommand::plain(fake.clone()))));
        sup.use_single_voice();
        let env = Env { sup, team: team.id.clone(), agent, dir };
        // Antigravity starts in a folder of its own.
        let start = if env.agent.provider == Provider::Antigravity {
            data.join("runtime").join(&team.id).join(&env.agent.name)
        } else { PathBuf::from(&team.project_path) };
        std::fs::create_dir_all(&start).unwrap();
        let lines: Vec<String> = script.iter().map(|line| {
            let mut line = line.clone();
            if line["fake"] == "wait" { line["file"] = json!(env.gate(line["file"].as_str().unwrap())); }
            line.to_string()
        }).collect();
        std::fs::write(start.join("stream.jsonl"), lines.join("\n")).unwrap();
        env.sup.launch(&team.id, LaunchOptions::default()).unwrap();
        env
    }

    fn store(&self) -> Store {
        Store::open(&self.dir.path().join("jarvis.db")).unwrap()
    }
    fn gate(&self, name: &str) -> PathBuf {
        self.dir.path().join(format!("gate-{name}"))
    }
    fn open(&self, name: &str) {
        std::fs::write(self.gate(name), "").unwrap();
    }
    fn ask(&self) {
        self.store().send_message(&self.team, USER, &self.agent.name, "How is it going?").unwrap();
        self.sup.tick_at(now_ms()).unwrap();
    }
    fn rows(&self) -> Vec<Row> {
        self.sup.drafts().view(&self.team, Instant::now())
    }
    fn until(&self, what: &str, done: impl Fn() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(20), "timed out waiting for {what}. Shown: {:?}", self.rows());
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn until_shown(&self, text: &str) -> Row {
        self.until(text, || self.rows().iter().any(|r| r.message.text == text));
        self.rows().pop().unwrap()
    }
    fn answers(&self) -> Vec<Message> {
        self.store().messages(&self.team, 50).unwrap().into_iter().filter(|m| m.from == self.agent.name).collect()
    }
    fn runs(&self) -> usize {
        list_runs_for_team(&self.store(), &self.team, 100).unwrap().len()
    }
}

fn session() -> Value {
    json!({"type":"system","subtype":"init","session_id":"s1"})
}
fn event(event: Value) -> Value {
    json!({"type":"stream_event","event":event,"session_id":"s1","parent_tool_use_id":null})
}
fn begin(kind: &str) -> Value {
    event(json!({"type":"content_block_start","index":0,"content_block":{"type":kind}}))
}
fn piece(text: &str) -> Value {
    event(json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":text}}))
}
fn block(content: Value) -> Value {
    json!({"type":"assistant","message":{"content":[content]}})
}
fn says(text: &str) -> Value {
    block(json!({"type":"text","text":text}))
}
fn uses(tool: &str, input: Value) -> Value {
    block(json!({"type":"tool_use","name":tool,"input":input}))
}
fn result(text: &str) -> Value {
    json!({"type":"result","is_error":false,"result":text,"usage":{"input_tokens":10,"output_tokens":5}})
}
fn refuses(text: &str) -> Value {
    json!({"type":"result","is_error":true,"result":text})
}
fn wait(gate: &str) -> Value {
    json!({"fake":"wait","file":gate})
}
fn exit(code: i32) -> Value {
    json!({"fake":"exit","code":code})
}

#[test]
fn an_answer_grows_and_becomes_the_message_without_writing_to_the_database() {
    let env = Env::anton(Provider::Claude, &[
        session(), begin("thinking"),
        event(json!({"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"secret"}})),
        wait("text"), begin("text"),
        // Half of the character arrives before the other half.
        json!({"fake":"split","line":piece("Åter")}), wait("more"),
        // Half an emoji cannot be read. The whole text follows.
        json!({"fake":"raw","text":"{\"type\":\"stream_event\",\"event\":{\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"\\ud83d\"}},\"parent_tool_use_id\":null}\n"}),
        piece(" klart"), wait("end"), says("Åter klart"), result("Åter klart"),
    ]);
    env.ask();
    let watcher = env.store();
    env.until("the session", || watcher.runtime(&env.agent.id).status == RunStatus::Working);
    assert!(env.rows().is_empty(), "thinking was shown as an answer");
    let before = watcher.data_version();
    env.open("text");
    let first = env.until_shown("Åter");
    assert_eq!(first.state, State::Writing);
    env.open("more");
    let grown = env.until_shown("Åter klart");
    assert_eq!(watcher.data_version(), before, "a piece of an answer was written to the database");
    assert!(env.answers().is_empty() && first.message.id == grown.message.id);
    env.open("end");
    env.until("the message", || !env.answers().is_empty());
    let answers = env.answers();
    assert_eq!((answers.len(), answers[0].text.as_str()), (1, "Åter klart"));
    assert_eq!(answers[0].id, grown.message.id, "the chat would show the answer twice");
    env.until("the end of the turn", || !env.sup.is_running(&env.agent.id));
    assert!(env.rows().iter().all(|r| r.state == State::Posted));
    assert!(stream::saved(&env.store(), &env.team).is_empty());
}

#[test]
fn text_and_tools_in_any_order_leave_only_the_last_text() {
    let env = Env::anton(Provider::Claude, &[
        session(), begin("text"), piece("I will look."), says("I will look."), begin("tool_use"),
        event(json!({"type":"content_block_delta","delta":{"type":"input_json_delta","partial_json":"{\"text\":\"secret"}})),
        uses("Read", json!({"file_path":"a.rs"})), wait("tool"),
        begin("text"), piece("It "), json!({"type":"user","message":{"content":[{"type":"tool_result","content":"secret"}]}}),
        piece("works."), wait("end"), says("It works."), result("It works."),
    ]);
    env.ask();
    env.until("the tool", || env.rows().iter().any(|r| r.message.text == "I will look." && r.writing.is_none()));
    env.open("tool");
    assert!(env.until_shown("It works.").writing.is_some());
    env.open("end");
    env.until("the message", || !env.answers().is_empty());
    assert_eq!(env.answers().iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["It works."]);
}

#[test]
fn antigravity_answers_grow_too() {
    let step = |state: &str, text: &str| json!({"event":"step_update","step_update":{"conversation_id":"c1",
        "step_index":3,"state":state,"step_type":"agent_response","text_delta":text}});
    let env = Env::anton(Provider::Antigravity, &[
        json!({"event":"init","conversation_id":"c1","init":{}}), step("ACTIVE", "All "), wait("more"),
        step("DONE", "good.\n"), wait("end"),
        json!({"event":"result","result":{"conversation_id":"c1","status":"SUCCESS","response":"All good.\n"}}),
    ]);
    env.ask();
    let row = env.until_shown("All");
    env.open("more");
    env.until_shown("All good.");
    env.open("end");
    env.until("the message", || !env.answers().is_empty());
    let answers = env.answers();
    assert_eq!((answers.len(), &answers[0].id, answers[0].text.as_str()), (1, &row.message.id, "All good."));
}

#[test]
fn a_stop_keeps_the_text_and_says_so_after_a_restart_too() {
    let env = Env::anton(Provider::Claude, &[session(), begin("text"), piece("Half an answer"), wait("never")]);
    env.ask();
    let id = env.until_shown("Half an answer").message.id.clone();
    env.sup.interrupt(&env.agent.id).unwrap();
    let row = env.rows().pop().expect("the text went away with the stop");
    assert_eq!((row.state, row.message.text.as_str()), (State::Stopped, "Half an answer"));
    env.until("the saved text", || !stream::saved(&env.store(), &env.team).is_empty());
    let saved = stream::saved(&env.store(), &env.team);
    assert_eq!((saved.len(), &saved[0].message.id, saved[0].state), (1, &id, State::Stopped));
    assert!(env.answers().is_empty(), "half an answer looks finished");
}

#[test]
fn a_restart_is_not_called_the_owners_stop() {
    let env = Env::anton(Provider::Claude, &[session(), begin("text"), piece("Half an answer"), wait("never")]);
    env.ask();
    env.until_shown("Half an answer");
    env.sup.stop_all_for_update(None).unwrap();
    env.until("the saved text", || !stream::saved(&env.store(), &env.team).is_empty());
    assert_eq!(stream::saved(&env.store(), &env.team)[0].state, State::Interrupted);
}

#[test]
fn a_limit_in_the_middle_moves_the_question_to_another_account_and_drops_the_half() {
    let limit = "You've hit your session limit";
    let env = Env::anton(Provider::Claude, &[
        session(), begin("text"), piece("Half an answer"), wait("limit"), says(limit), refuses(limit), exit(1),
    ]);
    env.store().add_account(&Account { id: "backup".into(), name: "backup".into(), provider: Provider::Claude,
        config_dir: String::new(), created_at: now_ms() }).unwrap();
    env.ask();
    env.until_shown("Half an answer");
    env.open("limit");
    env.until("the second account", || { env.sup.tick_at(now_ms()).unwrap(); !env.answers().is_empty() });
    let answers = env.answers();
    assert_eq!((answers.len(), env.runs()), (1, 2));
    assert!(answers[0].text.starts_with("echo: "), "{answers:?}");
    assert!(stream::saved(&env.store(), &env.team).is_empty());
    assert!(env.rows().iter().all(|r| r.message.text != "Half an answer"));
}

#[test]
fn a_crash_after_a_tool_marks_the_text_and_repeats_nothing() {
    let env = Env::anton(Provider::Claude, &[
        session(), uses("Write", json!({"file_path":"calendar"})), begin("text"), piece("I have"), wait("crash"),
        json!({"fake":"raw","text":"{\"type\":\"stream_event\",\"event\":{\"type\":\"content_bl"}), exit(1),
    ]);
    env.ask();
    env.until_shown("I have");
    env.open("crash");
    env.until("the error", || env.store().runtime(&env.agent.id).status == RunStatus::Error);
    env.until("the saved text", || !stream::saved(&env.store(), &env.team).is_empty());
    for _ in 0..5 { env.sup.tick_at(now_ms()).unwrap(); }
    assert_eq!(env.runs(), 1, "work that may be done was started again");
    let saved = stream::saved(&env.store(), &env.team);
    assert_eq!((saved[0].state, saved[0].message.text.as_str()), (State::Interrupted, "I have"));
    assert!(env.answers().is_empty());
}

#[test]
fn text_between_agents_and_after_a_sent_message_never_reaches_the_owner() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let mut s = Store::open(&dir.path().join("jarvis.db")).unwrap();
    let team = Team { id: new_id(), name: "alpha".into(), description: String::new(), project_path: project.display().to_string(),
        permission_mode: PermissionMode::Full, isolate_plugins: true, created_at: now_ms() };
    let lead = Member::new(&team.id, "lead", true);
    let dev = Member::new(&team.id, "dev", false);
    s.create_team(&team, &[lead.clone(), dev]).unwrap();
    let env = Env::start(dir, team, lead, &[session(), begin("text"), piece("Between us"), uses("Read", json!({"path":"x"})), wait("end")]);
    s.send_message(&env.team, "dev", "lead", "Done with #1").unwrap();
    env.sup.tick_at(now_ms()).unwrap();
    // The tool comes after the text, so the text has been read when this shows.
    env.until("the tool", || env.store().runtime(&env.agent.id).activity.contains('x'));
    assert!(env.rows().is_empty(), "internal text was shown: {:?}", env.rows());
    drop(env);

    let env = Env::anton(Provider::Claude, &[
        session(), begin("text"), piece("I will write to you."), wait("send"),
        uses("mcp__jarvis__send_message", json!({"to":"user","text":"Hello"})), begin("text"), piece("Sent."),
        uses("Read", json!({"path":"last"})), wait("end"),
    ]);
    env.ask();
    env.until_shown("I will write to you.");
    env.open("send");
    env.until("the last tool", || env.store().runtime(&env.agent.id).activity.contains("last"));
    assert!(env.rows().is_empty(), "{:?}", env.rows());
}
