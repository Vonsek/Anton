//! The answer an agent is writing right now. It lives in memory only. The finished message is what
//! is saved, and it takes over the same id, so a view swaps one for the other in place.
//! A turn that ends early leaves the text once, as a cut answer beside the messages.
use crate::lock::Mutex;
use crate::model::{new_id, now_ms, Message};
use crate::providers::AgentEvent;
use crate::store::Store;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// New text reaches the views this often, so a long answer is laid out a few times a second.
pub const STEP: Duration = Duration::from_millis(200);
/// How long a text stays here after it was saved. By then every view has read the saved one.
const SAVED: Duration = Duration::from_secs(30);
/// Cut answers kept per chat.
const KEEP: usize = 5;

/// A piece of an answer, as the service sends it.
#[derive(Debug, Clone, PartialEq)]
pub enum Partial {
    /// A new block of text begins.
    Begin,
    /// Something other than text to the owner begins: thinking, a tool call or a new request.
    Other,
    /// The agent thinks on. The thoughts themselves are not passed on.
    Thinking,
    Piece(String),
    /// Text in a numbered step. A new number begins a new block.
    Step { conversation: String, index: i64, text: String },
}

/// Claude Code with `--include-partial-messages`: the raw API events, wrapped.
pub(crate) fn claude(v: &Value) -> Option<Partial> {
    // A helper's text belongs to the agent that asked it.
    if !v["parent_tool_use_id"].is_null() {
        return None;
    }
    let event = &v["event"];
    match event["type"].as_str()? {
        "message_start" => Some(Partial::Other),
        "content_block_start" if event["content_block"]["type"] == "text" => Some(Partial::Begin),
        "content_block_start" => Some(Partial::Other),
        // Tool input and thinking have their own kinds of delta.
        "content_block_delta" if event["delta"]["type"] == "text_delta" => {
            Some(Partial::Piece(event["delta"]["text"].as_str()?.into()))
        }
        "content_block_delta" if event["delta"]["type"] == "thinking_delta" => Some(Partial::Thinking),
        _ => None,
    }
}

/// A line that was meant as one of Claude's stream events but cannot be read, such as the last one
/// before a crash or one with half an emoji. It is never an answer, and the whole text follows.
pub(crate) fn damaged(line: &str) -> bool {
    const START: &str = r#"{"type":"stream_event""#;
    line.starts_with(START) || line.len() > r#"{"type":""#.len() && START.starts_with(line)
}

/// Antigravity's `text_delta` on an `agent_response` step.
pub(crate) fn antigravity(step: &Value) -> Option<Partial> {
    if step["step_type"] != "agent_response" {
        return None;
    }
    Some(Partial::Step {
        conversation: step["conversation_id"].as_str().unwrap_or_default().into(),
        index: step["step_index"].as_i64().unwrap_or(-1),
        text: step["text_delta"].as_str()?.into(),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Writing,
    /// The same text is on its way into the chat as a message.
    Posted,
    Stopped,
    Interrupted,
}

/// What a view shows. The text is shared, never copied per frame.
#[derive(Debug, Clone)]
pub struct Row {
    pub message: Arc<Message>,
    pub state: State,
    /// The agent is writing this text now, not thinking or using a tool. When it last did.
    pub writing: Option<i64>,
}

struct Draft {
    /// As last shown. `text` can be newer.
    message: Arc<Message>,
    text: String,
    dirty: bool,
    shown: Option<Instant>,
    session: Option<String>,
    step: Option<i64>,
    /// The next piece begins a new block. Until then the previous text stays.
    fresh: bool,
    open: bool,
    writing: bool,
    muted: bool,
    last: i64,
    cancelled: Arc<AtomicBool>,
    state: State,
    saved: Option<Instant>,
}

impl Draft {
    fn push(&mut self, piece: &str) {
        self.open = true;
        self.writing = true;
        self.last = now_ms();
        // Spaces before the first word are not worth an empty message.
        if self.fresh && piece.trim().is_empty() {
            return;
        }
        if std::mem::take(&mut self.fresh) {
            self.text.clear();
        }
        self.text.push_str(piece);
        self.dirty = true;
    }

    fn event(&mut self, event: &AgentEvent) {
        match event {
            AgentEvent::Session(id) => {
                self.session.get_or_insert_with(|| id.clone());
            }
            AgentEvent::Partial(Partial::Begin) => (self.fresh, self.open) = (true, true),
            AgentEvent::Partial(Partial::Piece(text)) => self.push(text),
            AgentEvent::Partial(Partial::Step { conversation, index, text }) => {
                // A helper's conversation has an id of its own.
                if !conversation.is_empty() && self.session.as_ref().is_some_and(|own| own != conversation) {
                    return;
                }
                if self.step.replace(*index) != Some(*index) {
                    self.fresh = true;
                }
                self.push(text);
            }
            AgentEvent::Partial(Partial::Other | Partial::Thinking) | AgentEvent::Tool { .. } | AgentEvent::Thinking(_) => self.writing = false,
            // The whole block. A service can also send an error this way, so it must go on from
            // what is already written.
            AgentEvent::Text(whole) => {
                if self.open && !self.fresh && whole.trim_start().starts_with(self.text.trim()) {
                    self.text = whole.clone();
                    self.dirty = true;
                }
                self.open = false;
            }
            _ => {}
        }
    }

    fn state(&self) -> State {
        if self.state == State::Writing && self.cancelled.load(Ordering::SeqCst) { State::Stopped } else { self.state }
    }

    fn row(&mut self, now: Instant) -> Option<Row> {
        let state = self.state();
        let due = state != State::Writing || self.shown.is_none_or(|at| now.saturating_duration_since(at) >= STEP);
        if self.dirty && due {
            let old = &self.message;
            self.message = Arc::new(Message { text: self.text.trim().into(), created_at: self.last, ..Message::clone(old) });
            self.dirty = false;
            self.shown = Some(now);
        }
        (!self.message.text.is_empty()).then(|| Row {
            message: self.message.clone(),
            state,
            writing: (self.writing && state == State::Writing).then_some(self.last),
        })
    }
}

/// Every answer being written, shared by the turns and the views.
#[derive(Clone, Default)]
pub struct Drafts(Arc<Mutex<Vec<Draft>>>);

impl Drafts {
    /// `to` is who the answer goes to. Without one the turn is internal and shows nothing.
    pub fn begin(&self, team: &str, from: &str, to: Option<&str>, cancelled: &Arc<AtomicBool>) -> Writer {
        let id = new_id();
        let mut drafts = self.0.lock().unwrap();
        drafts.retain(|d| d.saved.is_none_or(|at| at.elapsed() < SAVED));
        if let Some(to) = to {
            drafts.push(Draft {
                message: Arc::new(Message {
                    id: id.clone(), team_id: team.into(), from: from.into(), to: to.into(), text: String::new(), created_at: 0,
                }),
                text: String::new(), dirty: false, shown: None, session: None, step: None,
                fresh: true, open: false, writing: false, muted: false, last: 0,
                cancelled: cancelled.clone(), state: State::Writing, saved: None,
            });
        }
        Writer { drafts: self.clone(), id }
    }

    pub fn view(&self, team: &str, now: Instant) -> Vec<Row> {
        self.0.lock().unwrap().iter_mut()
            .filter(|d| d.message.team_id == team && d.saved.is_none_or(|at| at.elapsed() < SAVED))
            .filter_map(|d| d.row(now)).collect()
    }
}

/// One turn's side of its answer. Dropped without an ending, the text goes away.
pub struct Writer {
    drafts: Drafts,
    id: String,
}

impl Writer {
    fn with<T>(&self, change: impl FnOnce(&mut Draft) -> T) -> Option<T> {
        self.drafts.0.lock().unwrap().iter_mut().find(|d| d.message.id == self.id).map(change)
    }

    pub fn event(&self, event: &AgentEvent) {
        self.with(|d| if !d.muted && !d.cancelled.load(Ordering::SeqCst) { d.event(event) });
    }

    /// The agent wrote to the owner itself, so what it says after that is not an answer.
    pub fn mute(&self) {
        self.with(|d| {
            d.text.clear();
            (d.muted, d.writing, d.dirty, d.shown) = (true, false, true, None);
        });
    }

    /// The finished answer. Save the message under the id this returns, and then call `answered`.
    pub fn posted(&self, text: &str) -> String {
        self.with(|d| {
            // Without partial text the message appears when it is saved, as it always has.
            if !d.text.trim().is_empty() {
                d.text = text.into();
                (d.dirty, d.state) = (true, State::Posted);
            }
        });
        self.id.clone()
    }

    /// The owner has a whole answer now, so what this agent did not finish before it goes away.
    pub fn answered(&self, store: &Store) {
        let whose = {
            let mut drafts = self.drafts.0.lock().unwrap();
            let Some(own) = drafts.iter_mut().find(|d| d.message.id == self.id) else { return };
            own.saved.get_or_insert_with(Instant::now);
            let own = own.message.clone();
            drafts.retain(|d| d.state != State::Interrupted || d.message.team_id != own.team_id || d.message.from != own.from);
            own
        };
        if let Err(e) = forget(store, &whose.team_id, &whose.from) { eprintln!("Could not remove an unfinished answer: {e:#}"); }
    }

    /// The turn ended before the answer was finished. Keeps the text once, with the reason.
    pub fn cut(&self, store: &Store, state: State) {
        let row = self.with(|d| {
            if d.text.trim().is_empty() || d.saved.is_some() { return None; }
            d.state = state;
            d.row(Instant::now())
        }).flatten();
        let Some(row) = row else { return };
        match save(store, &row) {
            Ok(()) => { self.with(|d| d.saved = Some(Instant::now())); }
            // It stays in memory until Anton closes.
            Err(e) => eprintln!("Could not keep the unfinished answer: {e:#}"),
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        // A panicking turn must not take the views with it.
        let Ok(mut drafts) = self.drafts.0.lock();
        drafts.retain(|d| d.message.id != self.id || d.state != State::Writing);
    }
}

/// Deleted together with the team, whose id is a part of the key.
fn key(team: &str) -> String {
    format!("cut_answers:{team}")
}

fn read(raw: Option<String>) -> Vec<(State, Message)> {
    raw.and_then(|raw| serde_json::from_str(&raw).ok()).unwrap_or_default()
}

fn save(store: &Store, row: &Row) -> Result<()> {
    let team = &row.message.team_id;
    store.retry_write(|| store.with_meta(&key(team), |raw| {
        // The team can be deleted while its last turn ends.
        if !matches!(store.workspace(team), Ok(Some(_))) { return (None, ()); }
        let mut rows = read(raw);
        rows.push((row.state, Message::clone(&row.message)));
        rows.drain(..rows.len().saturating_sub(KEEP));
        (serde_json::to_string(&rows).ok(), ())
    }))
}

/// Removes the agent's interrupted answers. One the owner stopped stays.
fn forget(store: &Store, team: &str, from: &str) -> Result<()> {
    let old = |(state, message): &(State, Message)| *state == State::Interrupted && message.from == from;
    if !read(store.get_meta(&key(team))).iter().any(old) { return Ok(()); }
    store.retry_write(|| store.with_meta(&key(team), |raw| {
        let mut rows = read(raw);
        rows.retain(|row| !old(row));
        (serde_json::to_string(&rows).ok(), ())
    }))
}

fn rows(raw: Option<String>) -> Vec<Row> {
    read(raw).into_iter().map(|(state, message)| Row { message: Arc::new(message), state, writing: None }).collect()
}

/// The chat's cut answers, oldest first.
pub fn saved(store: &Store, team: &str) -> Vec<Row> {
    rows(store.get_meta(&key(team)))
}

/// The cut answers of every chat that has any, by team.
pub fn all_saved(store: &Store) -> Result<HashMap<String, Vec<Row>>> {
    let start = key("");
    let mut query = store.conn().prepare_cached("SELECT key,value FROM meta WHERE key>=?1 AND key<?2")?;
    // ';' is the character after ':'.
    let found = query.query_map([start.as_str(), "cut_answers;"], |r| Ok((r.get::<_, String>(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(found.into_iter().map(|(key, raw)| (key[start.len()..].to_owned(), rows(Some(raw)))).collect())
}

#[cfg(test)]
mod tests;
