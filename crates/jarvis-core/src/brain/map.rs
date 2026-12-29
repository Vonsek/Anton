//! A read-only view of one chat. Only stored provenance connects a note to a
//! message. A lesson sent with a request is not evidence that the answer worked.
use super::{instruct, recall, taught, text};
use crate::assistant;
use crate::memory::private;
use crate::model::{Member, Message, EVERYONE, USER};
use crate::service_rules::Access;
use crate::store::Store;
use anyhow::{bail, Result};
use rusqlite::{params, OptionalExtension, Row};
use std::collections::{HashMap, HashSet};

mod related;
#[cfg(test)]
mod tests;

const MESSAGES: usize = 64;
pub const RECENT_NOTES: usize = 48;
const EXTRA_MATCHES: usize = 24;
const HISTORY_CANDIDATES: usize = 1_024;
const HISTORY_BYTES: usize = 4 * 1_024 * 1_024;
const SEARCH_CANDIDATES: i64 = 4_096;
const PREVIEW_CHARS: usize = 1_000;
const MAX_SOURCE_BYTES: usize = 32_768;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chat {
    pub team: String,
    /// None for Anton and his threads. A member's name or EVERYONE in a project.
    pub conversation: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Graph {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub id: String,
    pub kind: Kind,
    /// Original sender for chat messages only.
    pub from: Option<String>,
    pub text: String,
    pub at: i64,
    /// Raw message ID, including when that message predates the visible window.
    pub source: Option<String>,
    pub pinned: bool,
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum Kind { Message, Private, Shared, Rule, Correction, Worked, Failed }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edge {
    pub a: usize,
    pub b: usize,
    pub relation: Relation,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Relation { Source, Used, Feedback, Related(String) }

struct View {
    reader: Member,
    filter: &'static str,
    retired: HashSet<String>,
}

// Match TeamView::owner_message and chat::show_in_chat before applying a
// limit. Traffic on a busy group tab must not displace a quiet conversation.
fn view(s: &Store, chat: &Chat) -> Result<View> {
    let team = s.team(&chat.team)?;
    let (reader, filter) = match (assistant::is_direct(&team.id), chat.conversation.as_deref()) {
        (true, None) => {
            let Some(anton) = s.member_by_name(&team.id, assistant::NAME)?.filter(private::direct) else {
                bail!("Anton saknas i chatten");
            };
            (anton, "m.recipient='user' OR m.sender IN ('user','discord','@anton')")
        }
        (false, Some(EVERYONE)) => (s.lead(&team.id)?,
            "m.recipient='team' OR (m.sender<>'user' AND m.recipient<>'user')"),
        (false, Some(name)) => {
            let Some(member) = s.member_by_name(&team.id, name)?.filter(|m| m.name == name) else {
                bail!("Medlemmen saknas i chatten");
            };
            let tab = if member.is_lead {
                "m.recipient='user' OR (m.sender='user' AND m.recipient IN ('lead',?2))"
            } else {
                "(m.sender='user' AND m.recipient=?2) OR (m.sender=?2 AND m.recipient='user')"
            };
            (member, tab)
        }
        _ => bail!("Ogiltig chatt för det här projektet"),
    };
    Access::of(s, &reader).check(&team)?;
    // Neither retired table has a general index by source. Collect their
    // exclusions once per snapshot, including for all verdict lookups.
    let mut statement = s.conn().prepare_cached(
        "SELECT source_message_id FROM memories WHERE source_team_id=?1
           AND active=0 AND source_message_id IS NOT NULL
         UNION ALL
         SELECT n.source_message_id FROM anton_notes n CROSS JOIN messages m ON m.id=n.source_message_id
           WHERE m.team_id=?1 AND (NOT ?2 OR m.sender<>'user' OR m.recipient<>'Anton'
             OR (n.active=0 AND NOT EXISTS (
               SELECT 1 FROM anton_notes newer WHERE newer.supersedes=n.id
                   AND newer.source_message_id=n.source_message_id)))")?;
    let retired = statement.query_map(params![team.id, private::direct(&reader)], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(View { reader, filter, retired })
}

fn message(row: &Row) -> rusqlite::Result<Message> {
    Ok(Message {
        id: row.get(0)?, team_id: row.get(1)?, from: row.get(2)?,
        to: row.get(3)?, text: row.get(4)?, created_at: row.get(5)?,
    })
}

// Keep forgotten sources out of both the message window and older links.
const REMEMBERED: &str = "NOT EXISTS (
    SELECT 1 FROM owner_lesson_messages f WHERE f.message_id=m.id AND f.forgotten=1)";

fn visible(s: &Store, view: &View, m: &Message) -> bool {
    // Skip oversized sources altogether. Never run secret detection on an excerpt.
    m.text.len() <= MAX_SOURCE_BYTES && !view.retired.contains(&m.id)
        && !m.text.trim().is_empty() && recall::allowed(s, &view.reader, m)
        && !(m.from == USER && crate::level0::recognize(&m.text).is_some())
}

// Match the exact words typed into the map. A ranked excerpt can choose a
// different sentence, and a byte offset in lower-case text need not be a
// character boundary in the original (e.g. İ expands to two characters).
fn preview(line: &str, query: &str, older: bool) -> Option<String> {
    let mut start = 0;
    if !query.is_empty() {
        let lower = line.to_lowercase();
        if let Some(at) = lower.find(query) {
            let mut left = lower[..at].chars().count();
            let before = line.chars().take_while(|c| {
                let Some(rest) = left.checked_sub(c.to_lowercase().count()) else { return false };
                left = rest;
                true
            }).count();
            // Leave room for the hit in the list's short caption too.
            start = before.saturating_sub(18.min(PREVIEW_CHARS.saturating_sub(query.chars().count())));
        } else if older {
            return None;
        }
    }
    let mut chars = line.chars().skip(start);
    let mut result = String::new();
    if start > 0 { result.push('…'); }
    result.extend(chars.by_ref().take(PREVIEW_CHARS));
    if chars.next().is_some() { result.push('…'); }
    Some(result)
}

fn message_rows(view: &View) -> String {
    format!(
        "SELECT m.id,m.team_id,m.sender,m.recipient,m.text,m.created_at FROM messages m
         WHERE m.team_id=?1 AND ({}) AND {REMEMBERED} AND length(CAST(m.text AS BLOB))<={MAX_SOURCE_BYTES}", view.filter)
}

fn message_node(s: &Store, view: &View, m: Message, query: &str, older_matches: Option<&[Node]>) -> Option<Node> {
    let line = if m.to == USER && m.from != USER {
        crate::quick::strip_marker(&m.text).unwrap_or(&m.text)
    } else { &m.text };
    let line = crate::threads::links::plain(line);
    let body = preview(&line, query, older_matches.is_some())?;
    if !visible(s, view, &m) || text::words(&body).is_empty() { return None; }
    // A verbatim note already opens this exact old search result. A note
    // copied from a longer message still benefits from its context.
    if older_matches.is_some_and(|notes| notes.iter().any(|n| n.source.as_ref() == Some(&m.id) && n.text == line)) {
        return None;
    }
    Some(Node {
        id: format!("m:{}", m.id), kind: Kind::Message, from: Some(m.from), text: body,
        at: m.created_at, source: Some(m.id), pinned: false,
    })
}

fn messages(s: &Store, view: &View, graph: &mut Graph, query: &str) -> Result<HashSet<String>> {
    let reader = &view.reader;
    let mut statement = s.conn().prepare_cached(&format!(
        "{} ORDER BY m.created_at DESC,m.rowid DESC LIMIT ?3", message_rows(view)))?;
    let ordinary = MESSAGES * 4;
    let limit = if query.is_empty() { ordinary } else { HISTORY_CANDIDATES };
    let rows = statement.query_map(params![reader.team_id, reader.name, i64::try_from(limit)?], message)?;
    let mut requests = HashSet::new();
    let notes = graph.nodes.len();
    let (mut bytes, mut extra) = (0, 0);
    for (index, row) in rows.enumerate() {
        let m = row?;
        let older = graph.nodes.len() - notes >= MESSAGES || index >= ordinary;
        if older {
            bytes += m.text.len();
            if query.is_empty() || bytes > HISTORY_BYTES { break; }
        }
        let Some(node) = message_node(s, view, m, query, older.then_some(&graph.nodes[..notes])) else { continue };
        if let (Some(USER), Some(id)) = (node.from.as_deref(), &node.source) { requests.insert(id.clone()); }
        graph.nodes.push(node);
        if older {
            extra += 1;
            if extra == EXTRA_MATCHES { break; }
        } else if query.is_empty() && graph.nodes.len() - notes == MESSAGES { break; }
    }
    Ok(requests)
}

// A verdict stores the earlier question as its text. The owner's reaction
// alone cannot establish that the question belonged to this tab.
fn local_verdict(s: &Store, view: &View, reaction: &Message, about: &str, body: &str) -> Result<bool> {
    let Some((answer, question)) = recall::answered(s, reaction)? else { return Ok(false) };
    if about != answer || question.text.len() > MAX_SOURCE_BYTES { return Ok(false); }
    // Only the answer ID was saved. Deleting the real request can now put a
    // different one before it. Match the exact wording stored by taught::observe.
    let request = instruct::own_sentences(&question.text).join(" ");
    if crate::supervisor::one_line(&request, taught::MAX_CHARS) != body { return Ok(false); }
    let reader = &view.reader;
    let mut statement = s.conn().prepare_cached(&format!(
        "SELECT m.id,m.team_id,m.sender,m.recipient,m.text,m.created_at FROM messages m
         WHERE m.team_id=?1 AND ({}) AND {REMEMBERED} AND m.id IN (?3,?4)", view.filter))?;
    let args = params![reader.team_id, reader.name, answer, question.id];
    let mut count = 0;
    for row in statement.query_map(args, message)? {
        if !visible(s, view, &row?) { return Ok(false); }
        count += 1;
    }
    Ok(count == 2)
}

// Private notes must still be a passage from the owner's own line, as at
// write time. An edit does not change the stored message ID.
fn quoted(message: &str, body: &str) -> bool {
    message.lines().map(str::trim_start).any(|line| {
        !line.starts_with('>') && !line.starts_with("Bifogad fil:")
            && line.split_whitespace().collect::<Vec<_>>().join(" ").contains(body)
    })
}

/// Recheck the current owner text before attaching a private note to a
/// message. A receipt can still be valid for Undo after the text changes.
pub fn private_source(m: &Message, body: &str) -> bool {
    assistant::is_direct(&m.team_id) && m.from == USER && m.to == assistant::NAME
        && m.text.len() <= MAX_SOURCE_BYTES && body.chars().nth(PREVIEW_CHARS).is_none()
        && !body.trim().is_empty() && !text::secret(&m.text) && !text::secret(body)
        && quoted(&m.text, body)
}

// An edit can remove the original instruction. A stored repeat in the very
// same tab can still substantiate it. Never infer a source from text alone.
fn repeated_rule(s: &Store, view: &View, lesson: &str, body: &str) -> Result<Option<Message>> {
    let reader = &view.reader;
    let mut statement = s.conn().prepare_cached(&format!(
        "SELECT m.id,m.team_id,m.sender,m.recipient,m.text,m.created_at FROM owner_lesson_messages l
         JOIN messages m ON m.id=l.message_id WHERE l.lesson_id=?3 AND l.forgotten=0 AND m.team_id=?1
           AND m.sender='user' AND ({}) AND {REMEMBERED} AND length(CAST(m.text AS BLOB))<={MAX_SOURCE_BYTES}
         ORDER BY m.created_at DESC,m.rowid DESC LIMIT 64", view.filter))?;
    for row in statement.query_map(params![reader.team_id, reader.name, lesson], message)? {
        let m = row?;
        if visible(s, view, &m) && instruct::extract(&m.text).iter().any(|(_, said)| said == body) {
            return Ok(Some(m));
        }
    }
    Ok(None)
}

// Resolve the source independently of the recent window. Neither a shared
// folder nor the availability of a global rule makes it local to this chat.
fn notes(s: &Store, view: &View, graph: &mut Graph, query: &str) -> Result<HashMap<String, String>> {
    let mut feedback = HashMap::new();
    let reader = &view.reader;
    let scope = taught::scope(s, &reader.team_id)?;
    let mut statement = s.conn().prepare_cached(&format!(
        "WITH notes(node,kind,body,at,pinned,source,about) AS (
           SELECT 's:'||id,'shared',text,updated_at,pinned,source_message_id,NULL FROM memories
             WHERE active=1 AND source_team_id=?1 AND source_kind<>'imported'
           UNION ALL
           SELECT 'p:'||id,'private',text,updated_at,pinned,source_message_id,NULL FROM anton_notes
             WHERE ?3 AND active=1 AND source=?2
           UNION ALL
           SELECT 'l:'||id,kind,text,updated_at,0,source_message_id,about_message_id FROM owner_lessons
             WHERE active=1 AND scope=?4 AND ended IS NULL
         )
         SELECT m.id,m.team_id,m.sender,m.recipient,m.text,m.created_at,n.node,n.kind,n.body,n.at,n.pinned,n.about
         FROM notes n CROSS JOIN messages m ON m.id=n.source
         WHERE m.team_id=?1 AND ({}) AND {REMEMBERED} AND length(CAST(m.text AS BLOB))<={MAX_SOURCE_BYTES}
           AND (n.kind='shared' OR m.sender='user')
           AND (n.kind<>'private' OR m.recipient=?2)
         ORDER BY n.at DESC,n.node LIMIT ?5", view.filter))?;
    let ordinary = i64::try_from(RECENT_NOTES * 4)?;
    let limit = if query.is_empty() { ordinary } else { SEARCH_CANDIDATES };
    let mut rows = statement.query(params![reader.team_id, reader.name, private::direct(reader), scope, limit])?;
    let start = graph.nodes.len();
    let (mut scanned, mut extra) = (0, 0);
    while let Some(row) = rows.next()? {
        scanned += 1;
        let older = graph.nodes.len() - start >= RECENT_NOTES || scanned > ordinary;
        if older && query.is_empty() { break; }
        let body: String = row.get(8)?;
        // SQLite's built-in lower() only folds ASCII. Use the same comparison
        // as the live filter, including for Swedish place names.
        if older && !body.to_lowercase().contains(query) { continue; }
        let mut m = message(row)?;
        if body.chars().nth(PREVIEW_CHARS).is_some() || body.trim().is_empty()
            || recall::withheld(reader, &body) || !visible(s, view, &m) { continue; }
        let kind = match row.get::<_, String>(7)?.as_str() {
            "private" => Kind::Private,
            "shared" => Kind::Shared,
            "rule" => Kind::Rule,
            "correction" => Kind::Correction,
            "worked" => Kind::Worked,
            "failed" => Kind::Failed,
            _ => continue,
        };
        let id: String = row.get(6)?;
        match kind {
            Kind::Private if !private_source(&m, &body) => continue,
            Kind::Rule | Kind::Correction if !instruct::extract(&m.text).iter().any(|(_, said)| said == &body) => {
                let Some(lesson) = id.strip_prefix("l:") else { continue };
                let Some(repeat) = repeated_rule(s, view, lesson, &body)? else { continue };
                m = repeat;
            }
            Kind::Worked | Kind::Failed => {
                let Some(answer) = row.get::<_, Option<String>>(11)? else { continue };
                if instruct::reaction(&m.text) != Some(kind == Kind::Worked)
                    || !local_verdict(s, view, &m, &answer, &body)? { continue; }
                feedback.insert(id.clone(), answer);
            }
            _ => {}
        }
        graph.nodes.push(Node {
            id, kind, from: None, text: body, at: row.get(9)?, source: Some(m.id), pinned: row.get(10)?,
        });
        if older {
            extra += 1;
            if extra == EXTRA_MATCHES { break; }
        }
    }
    Ok(feedback)
}

/// The session records one nonempty selection. A selected passage may
/// predate the window, but it does not bring its own older requests back.
fn selection(s: &Store, view: &View, graph: &mut Graph, requests: &HashSet<String>, query: &str) -> Result<Vec<(String, String)>> {
    let reader = &view.reader;
    let mut links = Vec::new();
    if requests.is_empty() { return Ok(links); }
    let Some(record) = s.read_meta(&super::Given::key(reader))? else { return Ok(links) };
    // Older deduplication keys have no associated request.
    type Receipt = (Vec<String>, Vec<String>, serde::de::IgnoredAny);
    let Ok((inbox, selected, _)) = serde_json::from_str::<Receipt>(&record) else {
        eprintln!("Memory map: selection record could not be read");
        return Ok(links);
    };
    let mut seen = HashSet::new();
    let targets: Vec<_> = inbox.into_iter().filter(|q| requests.contains(q) && seen.insert(q.clone())).collect();
    if targets.is_empty() { return Ok(links); }
    let mut by_id = s.conn().prepare_cached(&format!("{} AND m.id=?3", message_rows(view)))?;
    let mut linked = HashSet::new();
    for id in selected.iter().filter_map(|key| recall::shown_message_id(key)).take(MESSAGES) {
        if !linked.insert(id) { continue; }
        if !graph.nodes.iter().any(|n| n.kind == Kind::Message && n.source.as_deref() == Some(id)) {
            let Some(m) = by_id.query_row(params![reader.team_id, reader.name, id], message).optional()? else { continue };
            let Some(node) = message_node(s, view, m, query, None) else { continue };
            graph.nodes.push(node);
        }
        for request in &targets {
            if request != id { links.push((id.to_owned(), request.clone())); }
        }
    }
    Ok(links)
}

fn evidence(s: &Store, reader: &Member, graph: &mut Graph, requests: &HashSet<String>,
    feedback: &HashMap<String, String>, selected: &[(String, String)]) -> Result<()>
{
    let mut messages = HashMap::new();
    for (i, node) in graph.nodes.iter().enumerate().filter(|(_, n)| n.kind == Kind::Message) {
        if let Some(id) = node.source.as_deref() { messages.insert(id, i); }
    }
    for (id, request) in selected {
        if let (Some(&a), Some(&b)) = (messages.get(id.as_str()), messages.get(request.as_str())) {
            graph.edges.push(Edge { a, b, relation: Relation::Used });
        }
    }
    // Probe the (lesson_id,message_id) key for visible questions only. A
    // long-lived rule can have thousands of uses elsewhere in the project.
    let questions = serde_json::to_string(requests)?;
    let mut uses = s.conn().prepare_cached(
        "SELECT message_id FROM owner_lesson_uses WHERE lesson_id=?1 AND team_id=?2
         AND message_id IN (SELECT value FROM json_each(?3)) ORDER BY message_id")?;
    let mut sources = s.conn().prepare_cached(
        "SELECT l.message_id,m.text FROM owner_lesson_messages l CROSS JOIN messages m ON m.id=l.message_id
         WHERE l.lesson_id=?1 AND l.forgotten=0 AND m.team_id=?2
         AND l.message_id IN (SELECT value FROM json_each(?3)) ORDER BY l.message_id")?;
    for (a, node) in graph.nodes.iter().enumerate().filter(|(_, n)| n.kind != Kind::Message) {
        if let Some(&b) = node.source.as_deref().and_then(|id| messages.get(id)) {
            graph.edges.push(Edge { a, b, relation: Relation::Source });
        }
        let Some(lesson) = node.id.strip_prefix("l:") else { continue };
        if let Some(&b) = feedback.get(&node.id).and_then(|id| messages.get(id.as_str())) {
            graph.edges.push(Edge { a, b, relation: Relation::Feedback });
        }
        if matches!(node.kind, Kind::Rule | Kind::Correction) {
            let mut rows = sources.query(params![lesson, reader.team_id, questions])?;
            while let Some(row) = rows.next()? {
                let id: String = row.get(0)?;
                if node.source.as_ref() == Some(&id) { continue; }
                let Some(&b) = messages.get(id.as_str()) else { continue };
                // Recheck the linked message after edits, using the same
                // comparison as taught::save_advice. Text alone never links.
                let said = instruct::extract(&row.get::<_, String>(1)?);
                if said.iter().any(|(_, line)| text::repeats(instruct::core(line), instruct::core(&node.text))) {
                    graph.edges.push(Edge { a, b, relation: Relation::Source });
                }
            }
        }
        for id in uses.query_map(params![lesson, reader.team_id, questions], |r| r.get::<_, String>(0))? {
            let id = id?;
            if node.source.as_ref() == Some(&id) { continue; }
            if let Some(&b) = messages.get(id.as_str()) {
                graph.edges.push(Edge { a, b, relation: Relation::Used });
            }
        }
    }
    Ok(())
}

/// Read inside the caller's Store::read_snapshot. This does not start a turn,
/// update the recall cache, or mark a lesson as used.
pub fn read(s: &Store, chat: &Chat) -> Result<Graph> {
    read_matching(s, chat, "")
}

/// Keep the live window while supplementing it with older matching notes and messages.
/// The caller still applies its local filters to the result.
pub fn read_matching(s: &Store, chat: &Chat, query: &str) -> Result<Graph> {
    let view = view(s, chat)?;
    let mut graph = Graph::default();
    let query = query.trim().to_lowercase();
    let feedback = notes(s, &view, &mut graph, &query)?;
    let requests = messages(s, &view, &mut graph, &query)?;
    let selected = selection(s, &view, &mut graph, &requests, &query)?;
    graph.nodes.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.id.cmp(&b.id)));
    evidence(s, &view.reader, &mut graph, &requests, &feedback, &selected)?;
    related::connect(&mut graph);
    Ok(graph)
}
