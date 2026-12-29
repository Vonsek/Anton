use super::*;

#[test]
fn steps_never_carry_commands_searches_or_messages() {
    let secret = "sk-FIXTURE-SECRET";
    for (line, what, object) in [
        ("Read: R:\\work\\src\\main.rs", What::Read, Some("main.rs")),
        ("edit: src/a.rs, src/b.rs, src/c.rs", What::Edit, Some("a.rs +2")),
        ("Write: {\"content\":\"sk-FIXTURE-SECRET\"}", What::Edit, None),
        ("Read: C:/a/path/that/was/cut/sk-FIXTURE-SECRET…", What::Read, None),
        ("Grep: sk-FIXTURE-SECRET", What::Search, None),
        ("WebSearch: sk-FIXTURE-SECRET", What::Web, None),
        ("WebFetch: https://example.test/?key=sk-FIXTURE-SECRET", What::Page, None),
        ("Bash: curl -H 'Authorization: sk-FIXTURE-SECRET' https://example.test", What::Run, None),
        ("Bash: cat sk-FIXTURE-SECRET", What::Read, None),
        ("mcp__jarvis__send_message: sk-FIXTURE-SECRET", What::Message, None),
        ("mcp__jarvis__start_thread: sk-FIXTURE-SECRET", What::Thread, None),
        ("jarvis.start_thread: sk-FIXTURE-SECRET", What::Thread, None),
        ("jarvis_anton_private_context: [private]", What::Notes, None),
        ("mcp__jarvis__anton_note: [private]", What::Notes, None),
        ("jarvis.jarvis_health: {}", What::Status, None),
        ("Task: sk-FIXTURE-SECRET", What::Helper, None),
        ("mcp__browser__open_tab: sk-FIXTURE-SECRET", What::Other, Some("open_tab")),
        ("Läser sk-FIXTURE-SECRET nu", What::Other, None),
    ] {
        let (kind, name) = describe(line);
        assert_eq!((kind, name.as_deref()), (what, object), "{line}");
        assert!(!format!("{name:?}").contains(secret), "{line}");
        assert_eq!(kind.key(name.is_some()).contains("{object}"), name.is_some(), "{line}");
    }
}

#[test]
fn a_command_is_named_by_its_purpose() {
    for (text, what) in [
        ("cargo test -p app -- --nocapture", What::Test),
        ("cd R:/x && RUST_LOG=debug cargo +nightly nextest run", What::Test),
        ("bash -lc 'npm run test:unit'", What::Test),
        ("pwsh -Command 'python -m pytest -q'", What::Test),
        ("python scripts/test_catalog.py", What::Test),
        ("node --test suite.mjs", What::Test),
        ("cargo build --release", What::Build),
        ("cargo build && cargo test", What::Test),
        ("npx tsc --noEmit", What::Build),
        ("git status && ls", What::Git),
        ("cat notes.txt | grep word", What::Read),
        ("rg 'cargo test' docs", What::Search),
        ("cargo run", What::Run),
        ("echo test", What::Run),
        ("", What::Run),
    ] {
        assert_eq!(command(text), what, "{text}");
    }
}

#[test]
fn a_turn_is_read_from_its_start_and_knows_when_a_tool_is_running() {
    let store = Store::open_in_memory().unwrap();
    let log = |kind, text: &str| store.add_log("t", "Anton", kind, text).unwrap();
    let read = || latest(&store, "t", "Anton").unwrap();
    assert_eq!(read(), None);
    log(LogKind::Tool, "Read: before.rs");
    assert_eq!(read(), None, "rows without a turn are not a turn");
    log(LogKind::System, &format!("{STARTED}user"));
    log(LogKind::Tool, "Read: old.rs");
    log(LogKind::System, &format!("{STARTED}user"));
    let turn = read().unwrap();
    assert_eq!((turn.count, turn.current(turn.last)), (0, None), "the previous turn leaked in");
    log(LogKind::Thinking, "x");
    log(LogKind::Tool, "Read: a.rs");
    log(LogKind::Tool, "Read: b.rs");
    store.add_log("t", "someone", LogKind::Text, "another member").unwrap();
    log(LogKind::ToolResult, "done");
    let turn = read().unwrap();
    assert_eq!(turn.count, 2);
    assert_eq!(turn.steps.iter().filter_map(|s| s.object.as_deref()).collect::<Vec<_>>(), ["a.rs", "b.rs"]);
    assert!(turn.current(turn.last + 60_000).is_some(), "one of two parallel tools is still running");
    log(LogKind::ToolResult, "done");
    let turn = read().unwrap();
    assert!(turn.current(turn.last + 100).is_some(), "a quick tool must stay readable");
    assert_eq!(turn.current(turn.last + 60_000), None, "both tools returned");
    log(LogKind::Tool, "Bash: cargo test");
    log(LogKind::Text, "All green");
    let turn = read().unwrap();
    assert_eq!((turn.count, turn.current(turn.last)), (3, None));
    for n in 0..30 { log(LogKind::Tool, &format!("Read: {n}.rs")); }
    let turn = read().unwrap();
    assert_eq!((turn.count, turn.steps.len(), turn.more), (33, SHOWN, false));
    assert_eq!(turn.steps.last().unwrap().object.as_deref(), Some("29.rs"));
}

/// The mark on a step is only for the call that surely came back with the error.
#[test]
fn a_failed_step_is_marked_unless_calls_ran_at_the_same_time() {
    let store = Store::open_in_memory().unwrap();
    let log = |kind, text: &str| { store.add_log("t", "Anton", kind, text).unwrap(); };
    let failed = || latest(&store, "t", "Anton").unwrap().unwrap().steps.iter().map(|s| s.failed).collect::<Vec<_>>();
    log(LogKind::System, &format!("{STARTED}user"));
    log(LogKind::Tool, "Read: a.rs");
    log(LogKind::ToolResult, "text");
    log(LogKind::Tool, "Bash: cargo test");
    assert_eq!(failed(), [false, false], "a call that still runs has not failed");
    log(LogKind::Error, "2 tests failed");
    log(LogKind::Tool, "Edit: a.rs");
    log(LogKind::ToolResult, "ok");
    assert_eq!(failed(), [false, true, false]);
    log(LogKind::Tool, "Read: b.rs");
    log(LogKind::Tool, "Read: c.rs");
    log(LogKind::Error, "no such file");
    log(LogKind::ToolResult, "text");
    assert_eq!(failed(), [false, true, false, false, false], "nobody can tell which of the two failed");
    log(LogKind::Tool, "Read: d.rs");
    log(LogKind::Error, "no such file");
    assert_eq!(failed().last(), Some(&true), "steps after them are clear again");
    // A command that writes nothing leaves no result in the log.
    log(LogKind::Tool, "Bash: git add -A");
    log(LogKind::Text, "Now the last part.");
    log(LogKind::Error, "connection lost");
    assert_eq!(failed().last(), Some(&false), "the error came from the service, after the step was done");
}

#[test]
fn a_very_long_turn_is_read_in_bounded_time_and_says_so() {
    let store = Store::open_in_memory().unwrap();
    store.add_log("t", "Anton", LogKind::System, &format!("{STARTED}user")).unwrap();
    store.conn().execute(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<60000)
         INSERT INTO logs(team_id,member,kind,text,created_at) SELECT 't','Anton','tool','Read: '||i||'.rs',i FROM n", [],
    ).unwrap();
    let start = std::time::Instant::now();
    let turn = latest(&store, "t", "Anton").unwrap().unwrap();
    println!("latest turn of a 60000-row log: {:?}", start.elapsed());
    assert_eq!((turn.count, turn.more), (ROWS, true));
    // Someone who has not written for that long costs no more.
    assert_eq!(latest(&store, "t", "other").unwrap(), None);
}

#[test]
fn the_run_says_whether_a_turn_was_cut_off() {
    use crate::org::{finish_run, start_run, RunLedgerStatus, StartRun};
    let s = Store::open_in_memory().unwrap();
    let cut = |at| cut_off(&s, "team", "Anton", at).unwrap();
    assert!(!cut(i64::MAX), "an old turn without a run lost its mark");
    let mut at = 1_000;
    let mut run = |status: RunLedgerStatus| {
        let run = start_run(&s, StartRun {
            team_id: "team".into(), member: "Anton".into(), task_id: None, provider: "claude".into(), provider_session_id: None,
            reason: "message".into(), head_before: None, owner_identity: None,
        }).unwrap();
        at += 1_000;
        s.conn().execute("UPDATE org_runs SET started_at=?2 WHERE id=?1", params![run.id, at]).unwrap();
        assert!(cut(at), "a turn that nobody runs any more is not done");
        assert!(finish_run(&s, &run.id, status, None, None, None, "").unwrap());
        at
    };
    let done = run(RunLedgerStatus::Completed);
    assert!(!cut(done + 5));
    for status in [RunLedgerStatus::Cancelled, RunLedgerStatus::Indeterminate, RunLedgerStatus::Failed] {
        let ended = run(status);
        assert!(cut(ended + 5), "{status:?}");
        assert!(!cut(done + 5), "a later start took the mark from finished work");
    }
}
