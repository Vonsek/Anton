//! Whole turns on rows as the services really print them, so that the test agent cannot hide a
//! difference between what we believe a service says and what it says.

use jarvis_core::model::*;
use jarvis_core::org::{get_run_brake, list_runs_for_team, RunLedgerStatus};
use jarvis_core::providers::CliCommand;
use jarvis_core::store::Store;
use jarvis_core::supervisor::{LaunchOptions, Supervisor};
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

/// One turn of a lead whose service prints `rows` and exits with `code`.
fn turn(provider: Provider, code: i32, rows: &str) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("jarvis.db");
    let project = dir.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("recorded.jsonl"), format!("{code}\n{rows}")).unwrap();
    let mut s = Store::open(&db).unwrap();
    let team = Team {
        id: new_id(), name: "alpha".into(), description: String::new(),
        project_path: project.display().to_string(), permission_mode: PermissionMode::Full,
        isolate_plugins: true, created_at: now_ms(),
    };
    let mut lead = Member::new(&team.id, "lead", true);
    lead.provider = provider;
    s.create_team(&team, &[lead.clone()]).unwrap();
    let fake = PathBuf::from(env!("CARGO_BIN_EXE_jarvis-fake-agent"));
    let sup = Supervisor::new(db, dir.path().join("data"), "unused-mcp".into(),
        Arc::new(move |_| Some(CliCommand::plain(fake.clone()))));
    sup.use_single_voice();
    sup.launch(&team.id, LaunchOptions { brief: Some("Check the report".into()), ..Default::default() }).unwrap();
    let env = Env { dir, sup, team: team.id, lead: lead.id };
    env.settle(1);
    env
}

impl Env {
    fn settle(&self, turns: i64) {
        let s = self.store();
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(20) {
            self.sup.tick_at(now_ms()).unwrap();
            let rt = s.runtime(&self.lead);
            if !self.sup.is_running(&self.lead) && (rt.turns >= turns || rt.status == RunStatus::Error) {
                return;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        panic!("the turn never settled");
    }

    /// The owner writes again, and the service goes on in the same session.
    fn again(&self, turns: i64, rows: &str) {
        std::fs::write(self.dir.path().join("project/recorded.jsonl"), format!("0\n{rows}")).unwrap();
        self.store().send_message(&self.team, "user", "lead", "Go on").unwrap();
        self.settle(turns);
    }

    fn store(&self) -> Store {
        Store::open(&self.dir.path().join("jarvis.db")).unwrap()
    }

    fn shown(&self) -> Vec<String> {
        self.store().messages(&self.team, 50).unwrap().into_iter()
            .filter(|m| m.from == "lead" && m.to == "user").map(|m| m.text).collect()
    }

    fn succeeded(&self, answer: &str) {
        let s = self.store();
        let rt = s.runtime(&self.lead);
        assert_eq!((rt.status, rt.turns, rt.last_error), (RunStatus::Idle, 1, None));
        assert_eq!(self.shown(), [answer]);
        assert_eq!(s.get_meta(&format!("interrupted:{}", self.lead)), None, "nothing waits for the owner");
        assert_eq!(get_run_brake(&s, &self.team).unwrap().failures, 0);
        let runs = list_runs_for_team(&s, &self.team, 10).unwrap();
        assert_eq!(runs.iter().map(|r| r.status).collect::<Vec<_>>(), [RunLedgerStatus::Completed]);
    }
}

const SWITCHED: &str = "This session was recorded with model `gpt-6.3` but is resuming with `gpt-6.3-astra`. \
    Consider switching back to `gpt-6.3` as it may affect Codex performance.";

fn codex(middle: &str, end: &str) -> String {
    format!(
        r#"{{"type":"thread.started","thread_id":"01a2"}}
{middle}
{{"type":"turn.started"}}
{{"type":"item.completed","item":{{"id":"item_1","type":"agent_message","text":"The report is checked."}}}}
{end}"#
    )
}

const DONE: &str = r#"{"type":"turn.completed","usage":{"input_tokens":100,"cached_input_tokens":0,"output_tokens":7}}"#;

#[test]
fn codex_warnings_and_lost_connections_do_not_fail_a_finished_turn() {
    let warning = format!(r#"{{"type":"item.completed","item":{{"id":"item_0","type":"error","message":"{SWITCHED}"}}}}"#);
    let reconnecting = r#"{"type":"error","message":"Reconnecting... 1/5 (stream disconnected before completion)"}"#;
    let env = turn(Provider::Codex, 0, &codex(&format!("{warning}\n{reconnecting}"), DONE));
    env.succeeded("The report is checked.");
    let logs = env.store().recent_logs(&env.team, 50).unwrap();
    assert!(logs.iter().any(|l| l.kind == LogKind::System && l.text == SWITCHED), "the warning can still be read");
}

#[test]
fn a_codex_turn_that_really_failed_is_still_an_error() {
    let failed = r#"{"type":"turn.failed","error":{"message":"stream disconnected before completion"}}"#;
    for (code, end) in [
        (1, failed),
        (0, failed),
        // Codex stopped without saying how the turn went.
        (0, r#"{"type":"error","message":"stream disconnected before completion"}"#),
    ] {
        let env = turn(Provider::Codex, code, &codex("", end));
        let rt = env.store().runtime(&env.lead);
        assert_eq!(rt.status, RunStatus::Error, "{code} {end}");
        assert!(rt.last_error.unwrap().contains("stream disconnected"));
        assert_eq!(env.shown(), [""; 0]);
    }
}

fn claude(rows: &str, end: &str) -> String {
    format!("{{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"01a2\"}}\n{rows}\n{end}")
}

const ANSWER: &str = r#"{"type":"result","is_error":false,"result":"The report is checked.","usage":{"input_tokens":100,"output_tokens":7}}"#;

#[test]
fn a_message_to_the_team_does_not_hide_the_answer_to_the_owner() {
    let tool = |to: &str| format!(
        r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","name":"mcp__jarvis__send_message","input":{{"to":"{to}","text":"Start"}}}}]}}}}"#);
    turn(Provider::Claude, 0, &claude(&tool("team"), ANSWER)).succeeded("The report is checked.");
    let env = turn(Provider::Claude, 0, &claude(&tool("user"), ANSWER));
    assert_eq!(env.shown(), [""; 0], "the owner got the same answer twice");
}

#[test]
fn a_note_from_the_program_is_neither_an_answer_nor_lost() {
    let note = "A new version is available";
    let env = turn(Provider::Claude, 0, &claude(note, &format!("{ANSWER}\n{note}")));
    env.succeeded("The report is checked.");
    let env = turn(Provider::Claude, 1, &claude("Something unknown went wrong", ""));
    let rt = env.store().runtime(&env.lead);
    assert_eq!(rt.status, RunStatus::Error);
    assert_eq!(rt.last_error.as_deref(), Some("Something unknown went wrong (Anton tries again by itself)"));
    assert_eq!(env.shown(), [""; 0]);
}

#[test]
fn a_tool_call_that_was_cut_off_is_checked_before_it_is_repeated() {
    let env = turn(Provider::Claude, 1, &claude(r#"{"type":"assistant","message":{"content":[{"type":"tool_"#, ""));
    let error = env.store().runtime(&env.lead).last_error.unwrap();
    assert!(error.starts_with("[interrupted] ") && !error.contains('{'), "{error}");
    // The program can also end as if all went well.
    let env = turn(Provider::Claude, 0, &claude(r#"{"type":"assistant","message":{"content":[{"type":"tool_"#, ""));
    let rt = env.store().runtime(&env.lead);
    assert_eq!(rt.status, RunStatus::Error, "half an answer was taken as a finished turn");
    // A tool that went well before that says nothing about the turn.
    let tool = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":false,"content":"ok"}]}}"#;
    let env = turn(Provider::Claude, 0, &claude(tool, r#"{"type":"assistant","message":{"content":[{"type":"tex"#));
    assert_eq!(env.store().runtime(&env.lead).status, RunStatus::Error, "the result of a tool was taken as a finished turn");
}

// How each service words the things that go wrong. Taken from real sessions, with the time zone
// replaced, except the rows marked "documented". Record again when a service changes version.
struct Row {
    provider: Provider,
    what: &'static str,
    rows: String,
    /// Part of what the owner reads. None when the turn succeeds.
    fails: Option<&'static str>,
}

fn refused(kind: &str, status: &str, text: &str) -> String {
    claude(
        &format!(r#"{{"type":"assistant","message":{{"content":[{{"type":"text","text":"{text}"}}]}},"error":"{kind}"}}"#),
        &format!(r#"{{"type":"result","subtype":"success","is_error":true,"api_error_status":{status},"result":"{text}","usage":{{"input_tokens":0,"output_tokens":0}}}}"#),
    )
}

fn failed(text: &str) -> String {
    format!(r#"{{"type":"thread.started","thread_id":"01a2"}}
{{"type":"turn.started"}}
{{"type":"turn.failed","error":{{"message":"{text}"}}}}"#)
}

fn opencode(rows: &str) -> String {
    format!(r#"{{"type":"step_start","sessionID":"ses_1","part":{{"type":"step-start"}}}}
{rows}"#)
}

fn recorded() -> Vec<Row> {
    let row = |provider, what, rows, fails| Row { provider, what, rows, fails };
    let quota = Some("Kvoten tog slut");
    vec![
        row(Provider::Claude, "limit reached", refused("rate_limit", "429", "You've hit your session limit · resets 2:40am (UTC)"), quota),
        row(Provider::Claude, "limit of one model", refused("rate_limit", "429", "You've hit your Fable limit · resets Dec 8, 10pm (UTC). Switch to another model to continue."), quota),
        row(Provider::Claude, "no credits left", refused("rate_limit", "429", "You're out of usage credits · resets 10:10pm (UTC)"), quota),
        row(Provider::Claude, "signed out", refused("authentication_failed", "401", "Failed to authenticate: OAuth token revoked. Log in again."), Some("Inte inloggad")),
        row(Provider::Claude, "connection lost", refused("server_error", "null", "API Error: Connection lost mid-response. The response above may be incomplete."), Some("Ingen kontakt")),
        // Documented.
        row(Provider::Claude, "overload", refused("server_error", "529", "API Error: 529 Overloaded"), Some("överbelastad")),
        row(Provider::Claude, "a retry that helped", claude(
            r#"{"type":"system","subtype":"api_retry","attempt":1,"max_retries":10,"retry_delay_ms":500,"error_status":529,"error":"overloaded","session_id":"01a2"}"#, ANSWER), None),
        row(Provider::Codex, "unknown model data", codex(
            r#"{"type":"item.completed","item":{"id":"item_0","type":"error","message":"Model metadata for `gpt-6.3` not found. Defaulting to fallback metadata; this can degrade performance and cause issues."}}"#, DONE), None),
        // Documented.
        row(Provider::Codex, "limit reached", failed("You've hit your usage limit. Try again later."), quota),
        row(Provider::Codex, "overload", failed("Selected model is at capacity. Please try a different model."), Some("överbelastad")),
        row(Provider::OpenCode, "answer", opencode(
            r#"{"type":"text","sessionID":"ses_1","part":{"type":"text","text":"The report is checked."}}
{"type":"step_finish","sessionID":"ses_1","part":{"type":"step-finish","reason":"stop","cost":0.01,"tokens":{"input":100,"output":7}}}"#), None),
        // Documented.
        row(Provider::OpenCode, "limit reached", opencode(
            r#"{"type":"error","sessionID":"ses_1","error":{"name":"APIError","data":{"message":"Too Many Requests","statusCode":429,"isRetryable":true}}}"#), quota),
        row(Provider::Antigravity, "answer", r#"{"event":"init","conversation_id":"c1","init":{"model":"gemini-4-neon-high"}}
{"event":"step_update","step_update":{"step_index":4,"state":"DONE","step_type":"agent_response","usage":{"input_tokens":10,"output_tokens":3,"thinking_tokens":2}}}
{"event":"result","result":{"conversation_id":"c1","status":"SUCCESS","response":"The report is checked.\n"}}"#.into(), None),
        // Documented.
        row(Provider::Antigravity, "limit reached", r#"{"event":"init","conversation_id":"c1","init":{"model":"gemini-4-neon-high"}}
{"event":"result","result":{"conversation_id":"c1","status":"ERROR","error":"RESOURCE_EXHAUSTED: You have exhausted your capacity on this model."}}"#.into(), quota),
    ]
}

#[test]
fn what_the_services_really_say_ends_the_turn_the_right_way() {
    let all = recorded();
    // Each turn has its own program and folder. A few at a time keeps the test short.
    for some in all.chunks(5) {
        std::thread::scope(|scope| {
            for row in some {
                scope.spawn(move || {
                    let name = format!("{:?}, {}", row.provider, row.what);
                    let env = turn(row.provider, i32::from(row.fails.is_some()), &row.rows);
                    let Some(said) = row.fails else { return env.succeeded("The report is checked.") };
                    let s = env.store();
                    let why = s.runtime(&env.lead).last_error.unwrap_or_default();
                    let told = jarvis_core::supervisor::humanize_error(&why);
                    assert!(told.contains(said), "{name}: {told} ({why})");
                    assert_eq!(env.shown(), [""; 0], "{name}: the refusal was shown as an answer");
                    let runs = list_runs_for_team(&s, &env.team, 10).unwrap();
                    assert!(!runs.is_empty() && runs.iter().all(|r| r.status == RunLedgerStatus::Failed), "{name}: {runs:?}");
                });
            }
        });
    }
}

#[test]
fn several_turns_in_one_session_count_each_token_once() {
    let done = |input: i64, output: i64| codex("", &format!(
        r#"{{"type":"turn.completed","usage":{{"input_tokens":{input},"cached_input_tokens":0,"output_tokens":{output}}}}}"#));
    let env = turn(Provider::Codex, 0, &done(1000, 50));
    env.again(2, &done(2500, 80));
    env.again(3, &done(2600, 90));
    let rt = env.store().runtime(&env.lead);
    assert_eq!((rt.turns, rt.input_tokens, rt.output_tokens), (3, 2600, 90), "Codex reports the whole session");

    let answer = ANSWER.replace("100", "40");
    let env = turn(Provider::Claude, 0, &claude("", ANSWER));
    env.again(2, &claude("", &answer));
    let rt = env.store().runtime(&env.lead);
    assert_eq!((rt.turns, rt.input_tokens, rt.output_tokens), (2, 140, 14), "Claude reports each turn");
}
