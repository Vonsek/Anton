use super::*;
use crate::model::*;
use crate::providers::parse_line;
use serde_json::json;

fn piece(text: &str) -> AgentEvent {
    AgentEvent::Partial(Partial::Piece(text.into()))
}

fn tool() -> AgentEvent {
    AgentEvent::Tool { name: "Read".into(), detail: "a.rs".into() }
}

struct Turn { drafts: Drafts, writer: Writer, cancelled: Arc<AtomicBool>, clock: Instant }

impl Turn {
    fn new() -> Turn {
        let (drafts, cancelled) = (Drafts::default(), Arc::default());
        let writer = drafts.begin("t", "Anton", Some(USER), &cancelled);
        Turn { drafts, writer, cancelled, clock: Instant::now() }
    }
    fn feed(&self, events: &[AgentEvent]) {
        events.iter().for_each(|e| self.writer.event(e));
    }
    /// What the chat shows once the next update is due.
    fn row(&mut self) -> Option<Row> {
        self.clock += STEP;
        self.drafts.view("t", self.clock).pop()
    }
    fn text(&mut self) -> String {
        self.row().map(|r| r.message.text.clone()).unwrap_or_default()
    }
}

#[test]
fn claude_events_give_only_the_owners_text() {
    let read = |event: Value, parent: Value| parse_line(Provider::Claude,
        &json!({"type":"stream_event","event":event,"session_id":"s","parent_tool_use_id":parent}).to_string());
    let delta = |delta: Value| json!({"type":"content_block_delta","index":1,"delta":delta});
    let text = delta(json!({"type":"text_delta","text":"Hej å"}));
    assert_eq!(read(text.clone(), Value::Null), [piece("Hej å")]);
    assert!(read(text, json!("toolu_1")).is_empty(), "a helper's text reached the owner");
    for hidden in [
        json!({"type":"signature_delta","signature":"secret"}),
        json!({"type":"input_json_delta","partial_json":"{\"text\":\"secret"}),
    ] {
        assert!(read(delta(hidden.clone()), Value::Null).is_empty(), "{hidden}");
    }
    assert_eq!(read(delta(json!({"type":"thinking_delta","thinking":"secret"})), Value::Null), [AgentEvent::Partial(Partial::Thinking)]);
    let start = |kind: &str| read(json!({"type":"content_block_start","index":0,"content_block":{"type":kind,"text":""}}), Value::Null);
    assert_eq!(start("text"), [AgentEvent::Partial(Partial::Begin)]);
    for kind in ["thinking", "tool_use"] {
        assert_eq!(start(kind), [AgentEvent::Partial(Partial::Other)]);
    }
    assert!(read(json!({"type":"ping"}), Value::Null).is_empty());
}

#[test]
fn silent_thinking_is_a_sign_of_work() {
    let line = |parent: Value| json!({"type":"system","subtype":"thinking_tokens","estimated_tokens":1200,"parent_tool_use_id":parent}).to_string();
    assert_eq!(parse_line(Provider::Claude, &line(Value::Null)), [AgentEvent::Partial(Partial::Thinking)]);
    assert!(parse_line(Provider::Claude, &line(json!("toolu_1"))).is_empty(), "a helper's thoughts were taken as the agent's");
}

#[test]
fn a_helpers_whole_text_is_not_the_answer() {
    let line = |parent: Value| json!({"type":"assistant","parent_tool_use_id":parent,
        "message":{"content":[{"type":"text","text":"found it"}]}}).to_string();
    assert!(parse_line(Provider::Claude, &line(json!("toolu_1"))).is_empty());
    assert_eq!(parse_line(Provider::Claude, &line(Value::Null)), [AgentEvent::Text("found it".into())]);
}

#[test]
fn an_unreadable_piece_is_never_shown_as_text() {
    let half_emoji = r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"\ud83d"}}}"#;
    for line in [half_emoji, &half_emoji[..60], &half_emoji[..14]] {
        assert!(parse_line(Provider::Claude, line).is_empty(), "{line}");
    }
    // A cut tool call reaches the turn, which counts it as work that may have been done.
    let cut = r#"{"type":"assistant","message":{"content":[{"type":"tool_"#;
    assert_eq!(parse_line(Provider::Claude, cut), [AgentEvent::Warning(cut.into())]);
}

#[test]
fn antigravity_sends_text_in_numbered_steps() {
    let read = |step: Value| parse_line(Provider::Antigravity, &json!({"event":"step_update","step_update":step}).to_string());
    let part = |index: i64, state: &str, text: &str| json!({"conversation_id":"c1","step_index":index,"state":state,
        "step_type":"agent_response","text_delta":text});
    let mut turn = Turn::new();
    turn.feed(&[AgentEvent::Session("c1".into())]);
    turn.feed(&read(part(3, "ACTIVE", "I will look.")));
    assert_eq!(turn.text(), "I will look.");
    turn.feed(&read(json!({"step_index":4,"state":"ACTIVE","step_type":"tool","tool_name":"read_file","text_delta":"secret"})));
    assert_eq!(turn.text(), "I will look.");
    turn.feed(&read(part(6, "ACTIVE", "All ")));
    turn.feed(&read(json!({"conversation_id":"helper","step_index":1,"state":"DONE","step_type":"agent_response","text_delta":"secret"})));
    turn.feed(&read(part(6, "DONE", "good.")));
    assert_eq!(turn.text(), "All good.");
}

#[test]
fn codex_and_opencode_answers_still_arrive_whole() {
    let mut turn = Turn::new();
    for (provider, line) in [
        (Provider::Codex, r#"{"type":"item.completed","item":{"type":"agent_message","text":"Done"}}"#),
        (Provider::OpenCode, r#"{"type":"text","sessionID":"s","part":{"type":"text","text":"Done"}}"#),
    ] {
        turn.feed(&parse_line(provider, line));
        assert!(turn.row().is_none(), "{provider:?} showed text that was not sent in pieces");
    }
    turn.writer.posted("Done");
    assert!(turn.row().is_none());
}

#[test]
fn text_grows_and_a_new_block_takes_over_from_its_first_word() {
    let mut turn = Turn::new();
    turn.feed(&[AgentEvent::Partial(Partial::Begin), piece("\n"), piece("Let me ")]);
    assert_eq!(turn.text(), "Let me");
    turn.feed(&[piece("look.")]);
    let id = turn.row().unwrap().message.id.clone();
    turn.feed(&[AgentEvent::Text("Let me look.".into()), tool()]);
    let row = turn.row().unwrap();
    assert_eq!((row.message.text.as_str(), row.writing), ("Let me look.", None), "a tool runs, so nothing is being written");
    turn.feed(&[AgentEvent::Partial(Partial::Begin), piece(" \n")]);
    assert_eq!(turn.text(), "Let me look.", "the chat went blank between two texts");
    // The report of a tool can arrive in the middle of the text.
    turn.feed(&[piece("It "), AgentEvent::ToolResult { text: "ok".into(), is_error: false }, piece("works.")]);
    let row = turn.row().unwrap();
    assert_eq!(row.message.text, "It works.");
    assert!(row.writing.is_some());
    assert_eq!(row.message.id, id);
    assert_eq!(turn.writer.posted("It works."), id, "the final message would appear beside the growing one");
    assert_eq!(turn.row().unwrap().state, State::Posted);
}

#[test]
fn an_error_sent_as_an_answer_does_not_replace_the_text() {
    let mut turn = Turn::new();
    turn.feed(&[AgentEvent::Partial(Partial::Begin), piece("The first half")]);
    turn.feed(&[AgentEvent::Text("You've hit your session limit".into())]);
    assert_eq!(turn.text(), "The first half");
}

#[test]
fn views_get_a_few_new_texts_a_second_and_then_all_of_it() {
    let turn = Turn::new();
    let start = Instant::now();
    let mut shown: Vec<Arc<Message>> = vec![];
    for ms in 0..1_000 {
        turn.feed(&[piece("å")]);
        let row = turn.drafts.view("t", start + Duration::from_millis(ms)).pop().unwrap();
        if shown.last().is_none_or(|last| !Arc::ptr_eq(last, &row.message)) { shown.push(row.message); }
    }
    assert_eq!(shown.len(), 5);
    let last = turn.drafts.view("t", start + Duration::from_secs(2)).pop().unwrap();
    assert_eq!(last.message.text, "å".repeat(1_000), "the last pieces were never shown");
}

#[test]
fn internal_turns_and_answers_the_agent_sent_itself_stay_hidden() {
    let drafts = Drafts::default();
    let internal = drafts.begin("t", "lead", None, &Arc::default());
    internal.event(&piece("Between agents"));
    assert!(drafts.view("t", Instant::now()).is_empty());
    let mut turn = Turn::new();
    turn.feed(&[piece("I will tell you.")]);
    assert_eq!(turn.text(), "I will tell you.");
    turn.writer.mute();
    assert!(turn.drafts.view("t", turn.clock).is_empty(), "both texts were shown for a moment");
    turn.feed(&[AgentEvent::Partial(Partial::Begin), piece("Sent.")]);
    assert!(turn.row().is_none());
}

#[test]
fn a_stop_freezes_the_text_at_once_and_a_dropped_turn_leaves_nothing() {
    let mut turn = Turn::new();
    turn.feed(&[piece("Half ")]);
    turn.row();
    turn.feed(&[piece("an answer")]);
    turn.cancelled.store(true, Ordering::SeqCst);
    turn.feed(&[piece(" that went on")]);
    let row = turn.drafts.view("t", turn.clock).pop().unwrap();
    assert_eq!((row.message.text.as_str(), row.state, row.writing), ("Half an answer", State::Stopped, None));
    let drafts = turn.drafts.clone();
    drop(turn);
    assert!(drafts.view("t", Instant::now()).is_empty());
}

#[test]
fn a_whole_answer_takes_away_what_was_interrupted_before_it() {
    let mut store = Store::open_in_memory().unwrap();
    let team = Team { id: "t".into(), name: "t".into(), description: String::new(), project_path: String::new(),
        permission_mode: PermissionMode::Auto, isolate_plugins: true, created_at: 0 };
    store.create_team(&team, &[Member::new("t", "lead", true)]).unwrap();
    let drafts = Drafts::default();
    let half = |from: &str, text: &str, state: State| {
        let writer = drafts.begin("t", from, Some(USER), &Arc::default());
        writer.event(&piece(text));
        writer.cut(&store, state);
        // Closing and the end of the turn can both ask for it.
        writer.cut(&store, State::Stopped);
    };
    half("Anton", "Interrupted", State::Interrupted);
    half("Anton", "Stopped", State::Stopped);
    half("Bo", "Someone else's", State::Interrupted);
    let writer = drafts.begin("t", "Anton", Some(USER), &Arc::default());
    writer.event(&piece("All of it"));
    let texts = |rows: Vec<Row>| rows.iter().map(|r| r.message.text.clone()).collect::<Vec<_>>();
    writer.posted("All of it");
    assert!(drafts.0.lock().unwrap().last().unwrap().saved.is_none(), "it would go away although it was never saved");
    assert_eq!(saved(&store, "t").len(), 3);
    writer.answered(&store);
    assert_eq!(texts(saved(&store, "t")), ["Stopped", "Someone else's"]);
    assert_eq!(texts(drafts.view("t", Instant::now())), ["Stopped", "Someone else's", "All of it"]);
    assert!(drafts.0.lock().unwrap().last().unwrap().saved.is_some());
    let all = all_saved(&store).unwrap();
    assert_eq!((all.len(), texts(all["t"].clone())), (1, texts(saved(&store, "t"))));
}

#[test]
fn cut_answers_are_kept_with_their_reason_and_leave_with_the_team() {
    let mut store = Store::open_in_memory().unwrap();
    let team = Team { id: "t".into(), name: "t".into(), description: String::new(), project_path: String::new(),
        permission_mode: PermissionMode::Auto, isolate_plugins: true, created_at: 0 };
    store.create_team(&team, &[Member::new("t", "lead", true)]).unwrap();
    for n in 0..KEEP + 2 {
        let turn = Turn::new();
        turn.writer.cut(&store, State::Stopped);
        turn.feed(&[piece(&format!("Part {n}"))]);
        turn.writer.cut(&store, if n % 2 == 0 { State::Stopped } else { State::Interrupted });
    }
    let rows = saved(&store, "t");
    assert_eq!(rows.iter().map(|r| r.message.text.as_str()).collect::<Vec<_>>(), ["Part 2", "Part 3", "Part 4", "Part 5", "Part 6"]);
    assert_eq!((rows[0].state, rows[1].state), (State::Stopped, State::Interrupted));
    assert!(store.messages("t", 10).unwrap().is_empty(), "half an answer was saved as a message");
    store.delete_team("t").unwrap();
    let turn = Turn::new();
    turn.feed(&[piece("Late")]);
    turn.writer.cut(&store, State::Stopped);
    assert!(saved(&store, "t").is_empty());
}
