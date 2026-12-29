//! Anton's long-term memory: short notes about the owner, his projects, rules and taste that
//! every agent in every team gets, across sessions. Every note keeps its source and can be
//! searched with SQLite FTS5; the owner can ask why, correct, pin or forget it.

use crate::model::{new_id, now_ms, Member};
use crate::store::Store;
use anyhow::{bail, Result};
use chrono::TimeZone;
use rusqlite::{params, Connection, OptionalExtension, Row};
use sha2::{Digest, Sha256};

pub mod owner;
pub mod private;
mod scope;
pub use scope::{forget_as_agent, UNCONFIRMED};

const LEGACY_KEY: &str = "memory";
const MIGRATED_KEY: &str = "memories_migrated_v1";
const MAX_NOTE_CHARS: usize = 400;
/// What agents get at most, so the memory never crowds out the work.
pub const PROMPT_BUDGET: usize = 6000;
/// The share older notes may use when they match the current work.
const MATCH_BUDGET: usize = PROMPT_BUDGET / 4;
const MATCH_HEADING: &str = "Older notes that match this work. If they conflict with a note above, follow the one above.\n";

const COLS: &str =
    "id,text,source_who,source_kind,source_team_id,source_message_id,created_at,updated_at,corrected_by,corrected_at,pinned,active";
const COLS_M: &str =
    "m.id,m.text,m.source_who,m.source_kind,m.source_team_id,m.source_message_id,m.created_at,m.updated_at,m.corrected_by,m.corrected_at,m.pinned,m.active";

/// One remembered fact and where it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Memory {
    pub id: String,
    pub text: String,
    /// Who said it: an agent name, `user`, or `imported` for migrated legacy notes.
    pub source_who: String,
    /// `agent`, `owner` or `imported`.
    pub source_kind: String,
    pub source_team_id: Option<String>,
    pub source_message_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub corrected_by: Option<String>,
    pub corrected_at: Option<i64>,
    pub pinned: bool,
    pub active: bool,
}

/// Where a new memory comes from.
#[derive(Debug, Clone, Default)]
pub struct Source {
    pub who: String,
    pub kind: String,
    pub team_id: Option<String>,
    pub message_id: Option<String>,
}

fn memory_from_row(r: &Row) -> rusqlite::Result<Memory> {
    Ok(Memory {
        id: r.get(0)?,
        text: r.get(1)?,
        source_who: r.get(2)?,
        source_kind: r.get(3)?,
        source_team_id: r.get(4)?,
        source_message_id: r.get(5)?,
        created_at: r.get(6)?,
        updated_at: r.get(7)?,
        corrected_by: r.get(8)?,
        corrected_at: r.get(9)?,
        pinned: r.get::<_, i64>(10)? != 0,
        active: r.get::<_, i64>(11)? != 0,
    })
}

fn day(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

fn bullet(m: &Memory) -> String {
    format!("- {} ({}, {})", m.text, day(m.created_at), m.source_who)
}

/// Parses the old bullet shape `- note (YYYY-MM-DD, who)`. Only lines that start with the
/// old "- " bullet prefix may carry metadata; anything else is kept verbatim.
fn parse_bullet(line: &str) -> Option<(String, String, i64)> {
    let s = line.trim().strip_prefix("- ")?;
    if !s.ends_with(')') {
        return None;
    }
    let open = s.rfind(" (")?;
    let inner = &s[open + 2..s.len() - 1];
    let (date, who) = inner.split_once(", ")?;
    let d = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
    let created = d
        .and_hms_opt(0, 0, 0)
        .and_then(|dt| chrono::Local.from_local_datetime(&dt).single())
        .map(|dt| dt.timestamp_millis())
        .unwrap_or_else(now_ms);
    let note = s[..open].trim().to_string();
    if note.is_empty() {
        return None;
    }
    Some((note, who.trim().to_string(), created))
}

fn load_active(conn: &Connection) -> Result<Vec<Memory>> {
    let mut st = conn.prepare(&format!("SELECT {COLS} FROM memories WHERE active=1 ORDER BY created_at, rowid"))?;
    let rows = st.query_map([], memory_from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn insert_memory(conn: &Connection, text: &str, source: &Source, created_at: i64) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO memories(id,text,source_who,source_kind,source_team_id,source_message_id,created_at,updated_at,pinned,active,project_only)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?7,0,1,?8)",
        params![
            new_id(),
            text,
            if source.who.trim().is_empty() { "unknown" } else { source.who.trim() },
            if source.kind.trim().is_empty() { "agent" } else { source.kind.trim() },
            source.team_id,
            source.message_id,
            created_at,
            // Only the main chat and its threads write for everyone. Notes from Claude can belong to a folder.
            source.team_id.as_deref().is_some_and(|t| t.starts_with("project:")) ||
            source.kind == "agent" && source.team_id.as_deref().is_some_and(|t| !crate::assistant::is_direct(t)),
        ],
    )?;
    Ok(())
}

fn meta_value(s: &Store, key: &str) -> Result<Option<String>> {
    Ok(s.conn()
        .query_row("SELECT value FROM meta WHERE key=?1", [key], |r| r.get(0))
        .optional()?)
}

/// One-time import of the old plain-text `meta.memory` notes. The legacy value is kept as a
/// backup and each note becomes a row with source kind `imported`.
pub(crate) fn migrate_if_needed(s: &Store) -> Result<()> {
    private::migrate(s)?;
    crate::brain::taught::migrate(s)?;
    if meta_value(s, MIGRATED_KEY)?.is_some() {
        return Ok(());
    }
    let tx = rusqlite::Transaction::new_unchecked(s.conn(), rusqlite::TransactionBehavior::Immediate)?;
    // Read the legacy text inside the transaction and fail if it cannot be read, so a failed
    // read can never mark the migration as done with no notes imported.
    let legacy: String = tx
        .query_row("SELECT value FROM meta WHERE key=?1", [LEGACY_KEY], |r| r.get(0))
        .optional()?
        .unwrap_or_default();
    let existing: i64 = tx.query_row("SELECT COUNT(*) FROM memories", [], |r| r.get(0))?;
    if existing == 0 && !legacy.trim().is_empty() {
        let now = now_ms();
        for raw in legacy.lines() {
            let line = raw.trim();
            if line.is_empty() {
                continue;
            }
            let (note, who, created) = match parse_bullet(line) {
                Some((note, who, created)) => (note, who, created),
                None => (
                    line.strip_prefix("- ").map(str::trim).unwrap_or(line).to_string(),
                    "imported".to_string(),
                    now,
                ),
            };
            if note.is_empty() {
                continue;
            }
            let source = Source { who, kind: "imported".into(), team_id: None, message_id: None };
            insert_memory(&tx, &note, &source, created)?;
        }
    }
    tx.execute(
        "INSERT INTO meta(key,value) VALUES(?1,'1') ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        [MIGRATED_KEY],
    )?;
    tx.commit()?;
    Ok(())
}

/// All active notes as the old bullet text, oldest first (for the prompt and compatibility).
pub fn get(s: &Store) -> String {
    load_active(s.conn())
        .unwrap_or_default()
        .iter()
        .map(bullet)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Replaces the active notes from plain bullet text (legacy entry point). Removed notes are
/// soft-forgotten, not deleted.
pub fn set(s: &Store, text: &str) -> Result<()> {
    let now = now_ms();
    let mut wanted: Vec<(String, String, String, i64)> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let (note, who, kind, created) = match parse_bullet(line) {
            Some((note, who, created)) => (note, who, "owner".to_string(), created),
            None => (
                line.strip_prefix("- ").map(str::trim).unwrap_or(line).to_string(),
                "user".to_string(),
                "owner".to_string(),
                now,
            ),
        };
        if note.is_empty() || wanted.iter().any(|(t, _, _, _)| t.eq_ignore_ascii_case(&note)) {
            continue;
        }
        wanted.push((note, who, kind, created));
    }
    s.retry_write(|| {
        let tx = rusqlite::Transaction::new_unchecked(s.conn(), rusqlite::TransactionBehavior::Immediate)?;
        let active = load_active(&tx)?;
        for m in &active {
            if !wanted.iter().any(|(t, _, _, _)| t.eq_ignore_ascii_case(&m.text)) {
                tx.execute(
                    "UPDATE memories SET active=0, updated_at=?2 WHERE id=?1",
                    params![m.id, now_ms()],
                )?;
            }
        }
        for (note, who, kind, created) in &wanted {
            if active.iter().any(|m| m.text.eq_ignore_ascii_case(note)) {
                continue;
            }
            let source = Source { who: who.clone(), kind: kind.clone(), team_id: None, message_id: None };
            insert_memory(&tx, note, &source, *created)?;
        }
        tx.commit()?;
        Ok(())
    })
}

/// Adds one note with its source. Exact or contained repeats among active notes are skipped. A
/// note that is too long is refused, because one that is cut can say something else.
pub fn remember_from(s: &Store, note: &str, source: Source) -> Result<bool> {
    let note = note.split_whitespace().collect::<Vec<_>>().join(" ");
    if note.is_empty() {
        return Ok(false);
    }
    let count = note.chars().count();
    if count > MAX_NOTE_CHARS {
        bail!("Nothing was saved. The note has {count} characters and can have at most {MAX_NOTE_CHARS}. Make it shorter or save it as several notes.");
    }
    let needle = note.to_lowercase();
    s.retry_write(|| {
        let tx = rusqlite::Transaction::new_unchecked(s.conn(), rusqlite::TransactionBehavior::Immediate)?;
        // The owner has now said it. The unconfirmed note must not stand in the way.
        if source.kind != UNCONFIRMED && source.team_id.as_deref().is_some_and(crate::assistant::is_direct) {
            tx.execute("UPDATE memories SET active=0, updated_at=?2 WHERE active=1 AND source_kind=?3 AND text=?1",
                params![note, now_ms(), UNCONFIRMED])?;
        }
        // A note that only another project can see is no reason to refuse this one.
        let active = scope::visible(&tx, source.team_id.as_deref())?;
        if active.iter().any(|m| m.text.to_lowercase().contains(&needle)) {
            return Ok(false);
        }
        insert_memory(&tx, &note, &source, now_ms())?;
        tx.commit()?;
        Ok(true)
    })
}

/// The text without `old` where that is whole sentences or items. "Deploy on Fridays" stays in "Deploy on Fridays is forbidden".
fn without(text: &str, old: &str) -> String {
    let is_mark = |word: &str| matches!(word, "-" | "*" | "+" | "\u{2022}")
        || word.strip_suffix(['.', ')']).is_some_and(|n| !n.is_empty() && n.len() <= 3 && n.bytes().all(|b| b.is_ascii_digit()));
    // The lines were put together, so only a mark with a new sentence after it is surely an item.
    let begins = |text: &str| {
        let mut words = text.split_whitespace();
        words.next().is_some_and(is_mark) && words.next().is_some_and(|w| w.starts_with(|c: char| !c.is_lowercase()))
    };
    let ended = |text: &str| text.trim_end().ends_with(['.', '!', '?', ':', ';']);
    let (mut out, mut rest) = (String::new(), text);
    while let Some(at) = rest.find(old) {
        let after = &rest[at + old.len()..];
        out.push_str(&rest[..at]);
        let starts = out.trim().is_empty() || out.ends_with(char::is_whitespace) && (ended(&out) || begins(old));
        let ends = after.trim().is_empty() || after.starts_with(char::is_whitespace) && (ended(old) || begins(after));
        out.push_str(if starts && ends { " " } else { old });
        rest = after;
    }
    out + rest
}

/// Saves the notes of one file and retires what an earlier version of it said. A note the owner has corrected
/// or pinned stays, and a note he has forgotten does not come back. The text a note was corrected from is not kept, so it
/// stays away until its paragraph in the file changes. Returns how many notes are new.
pub(crate) fn replace_file(s: &Store, file: &str, texts: &[String], source: &Source) -> Result<usize> {
    let hash = |text: &str| format!("{:x}", Sha256::digest(text.as_bytes()))[..16].to_owned();
    let origin = |text: &str| format!("claude:{}:{}", hash(file), hash(text));
    let said = |text: &str| text.split_once(": ").map_or(text, |(_, said)| said).trim().to_owned();
    s.retry_write(|| {
        let tx = rusqlite::Transaction::new_unchecked(s.conn(), rusqlite::TransactionBehavior::Immediate)?;
        let forgotten: Vec<(String, String)> = tx.prepare(
            "SELECT source_message_id,text FROM memories WHERE active=0 AND source_team_id IS ?1 AND source_message_id GLOB ?2")?
            .query_map(params![source.team_id, format!("claude:{}:*", hash(file))], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        let mut known: std::collections::HashSet<String> = forgotten.iter().map(|(from, _)| from.clone()).collect();
        // The file can say more in the same paragraph now. Only what is new comes in.
        // ponytail: a forgotten paragraph that was also reworded or cut elsewhere counts as new.
        let forgotten: Vec<String> = forgotten.iter().map(|(_, text)| said(text)).filter(|t| t.chars().count() >= 12).collect();
        let texts: Vec<String> = texts.iter().filter_map(|text| {
            let kept = forgotten.iter().fold(text.clone(), |text, old| without(&text, old));
            if kept == *text { return Some(kept); }
            (!said(&kept).is_empty()).then(|| kept.split_whitespace().collect::<Vec<_>>().join(" "))
        }).collect();
        let wanted: std::collections::HashSet<String> = texts.iter().map(|t| origin(t)).collect();
        for old in load_active(&tx)?.into_iter().filter(|m| m.source_team_id == source.team_id) {
            let Some(from) = old.source_message_id.filter(|id| id.starts_with(&format!("claude:{}:", hash(file)))) else { continue };
            if old.corrected_by.is_none() && !old.pinned && !wanted.contains(&from) {
                // Without its origin, so that it is not taken for one the owner has forgotten.
                tx.execute("UPDATE memories SET active=0, source_message_id=NULL, updated_at=?2 WHERE id=?1", params![old.id, now_ms()])?;
            } else {
                known.insert(from);
            }
        }
        let active: Vec<String> = scope::visible(&tx, source.team_id.as_deref().or(Some(crate::assistant::ID)))?
            .iter().map(|m| m.text.to_lowercase()).collect();
        let mut new = 0;
        for text in &texts {
            if !known.insert(origin(text)) || active.iter().any(|a| a.contains(&text.to_lowercase())) { continue; }
            insert_memory(&tx, text, &Source { message_id: Some(origin(text)), ..source.clone() }, now_ms())?;
            new += 1;
        }
        tx.commit()?;
        Ok(new)
    })
}

/// Agent shorthand: the caller is an agent.
pub fn remember(s: &Store, note: &str, who: &str) -> Result<bool> {
    remember_from(
        s,
        note,
        Source { who: who.to_string(), kind: "agent".into(), team_id: None, message_id: None },
    )
}

/// Soft-forgets every active note containing `needle` (case-insensitive). Returns how many.
pub fn forget(s: &Store, needle: &str) -> Result<usize> {
    let needle = needle.trim().to_lowercase();
    if needle.is_empty() {
        return Ok(0);
    }
    s.retry_write(|| {
        // A correction must not race the match. A failed batch must not
        // leave some of the owner's notes missing on the next attempt.
        let tx = rusqlite::Transaction::new_unchecked(s.conn(), rusqlite::TransactionBehavior::Immediate)?;
        let active = load_active(&tx)?;
        let now = now_ms();
        let mut removed = 0;
        for note in active.iter().filter(|m| m.text.to_lowercase().contains(&needle)) {
            removed += tx.execute(
                "UPDATE memories SET active=0, updated_at=?2 WHERE id=?1 AND active=1",
                params![note.id, now],
            )?;
        }
        tx.commit()?;
        Ok(removed)
    })
}

/// Forgets one note by id (the owner's Glöm button).
pub fn forget_id(s: &Store, id: &str) -> Result<bool> {
    s.retry_write(|| {
        let n = s.conn().execute(
            "UPDATE memories SET active=0, updated_at=?2 WHERE id=?1 AND active=1",
            params![id, now_ms()],
        )?;
        Ok(n > 0)
    })
}

/// All active notes, pinned first then newest first (for the settings list).
pub fn all(s: &Store) -> Result<Vec<Memory>> {
    let mut st = s.conn().prepare(&format!(
        "SELECT {COLS} FROM memories WHERE active=1 ORDER BY pinned DESC, created_at DESC, rowid DESC"
    ))?;
    let rows = st.query_map([], memory_from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Turns free text into a safe FTS5 query: every word is quoted and prefix-matched, so
/// punctuation or FTS operators in the owner's search never break the query.
fn fts_query(query: &str) -> Option<String> {
    let terms: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|t| !t.is_empty())
        .map(|t| format!("\"{}\"*", t.replace('"', "\"\"")))
        .collect();
    if terms.is_empty() {
        None
    } else {
        Some(terms.join(" AND "))
    }
}

/// Full-text search over active notes with FTS5, best match first.
pub fn search(s: &Store, query: &str) -> Result<Vec<Memory>> {
    let Some(q) = fts_query(query.trim()) else { return all(s) };
    let mut st = s.conn().prepare(&format!(
        "SELECT {COLS_M} FROM memories_fts JOIN memories m ON m.rowid = memories_fts.rowid
         WHERE memories_fts MATCH ?1 AND m.active=1
         ORDER BY m.pinned DESC, bm25(memories_fts), m.created_at DESC, m.rowid DESC"
    ))?;
    let rows = st.query_map([q], memory_from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Why a fact is remembered: notes matching `needle` or exactly the id, with full source.
pub fn why(s: &Store, needle: &str) -> Result<Vec<Memory>> {
    let needle = needle.trim().to_lowercase();
    let all = all(s)?;
    if needle.is_empty() {
        return Ok(all);
    }
    Ok(all
        .into_iter()
        .filter(|m| m.id == needle || m.text.to_lowercase().contains(&needle))
        .collect())
}

/// Corrects a note's text and records who corrected it and when. FTS index follows by trigger.
pub fn correct(s: &Store, id: &str, new_text: &str, who: &str) -> Result<bool> {
    let text = new_text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        bail!("Minnet behöver en text");
    }
    if text.chars().count() > MAX_NOTE_CHARS {
        bail!("Use at most {MAX_NOTE_CHARS} characters.");
    }
    let who = if who.trim().is_empty() { "user" } else { who.trim() };
    s.retry_write(|| {
        let now = now_ms();
        let n = s.conn().execute(
            "UPDATE memories SET text=?2, updated_at=?3, corrected_by=?4, corrected_at=?3 WHERE id=?1 AND active=1",
            params![id, text, now, who],
        )?;
        Ok(n > 0)
    })
}

/// Pins or unpins a note. Pins have first claim on the prompt budget.
pub fn pin(s: &Store, id: &str, pinned: bool) -> Result<bool> {
    s.retry_write(|| {
        let n = s.conn().execute(
            "UPDATE memories SET pinned=?2, updated_at=?3 WHERE id=?1 AND active=1",
            params![id, pinned as i64, now_ms()],
        )?;
        Ok(n > 0)
    })
}

/// Choose the newest pins first, then the newest remaining notes. Charge the
/// rendered date, source and newline to the same character budget as the text.
/// Older notes about the same subject as `topic` are added after them.
fn prompt_notes(s: &Store, team: Option<&str>, topic: &str) -> String {
    let mut rows = scope::visible(s.conn(), team).unwrap_or_default();
    // Keep creation order as a stable tiebreaker for equal edit timestamps.
    rows.sort_by_key(|m| (m.pinned, scope::trusted(m), m.corrected_at.unwrap_or(m.created_at), m.corrected_at.is_some()));
    let (recent, shown) = newest_notes(&rows, PROMPT_BUDGET);
    if shown.len() == rows.len() || topic.is_empty() {
        return scope::grouped(&rows, &recent);
    }
    // Pins keep their first claim, so matches only use what pins leave over.
    let pinned: usize = rows.iter().filter(|m| m.pinned).map(|m| bullet(m).chars().count() + 1).sum();
    let mut left = MATCH_BUDGET.min(PROMPT_BUDGET.saturating_sub(pinned)).saturating_sub(MATCH_HEADING.len());
    let mut matches = String::new();
    for note in matching(&rows, topic).into_iter().filter(|m| !shown.contains(&m.id.as_str())) {
        let line = bullet(note);
        let cost = line.chars().count() + 1;
        if cost <= left {
            matches.push_str(&line);
            matches.push('\n');
            left -= cost;
        }
    }
    if matches.is_empty() {
        return scope::grouped(&rows, &recent);
    }
    let used = MATCH_HEADING.len() + matches.chars().count();
    scope::grouped(&rows, &format!("{}{MATCH_HEADING}{matches}", newest_notes(&rows, PROMPT_BUDGET - used).0))
}

/// Older notes about the work, best first. A note that a newer match made wrong is left out.
fn matching<'a>(rows: &'a [Memory], topic: &str) -> Vec<&'a Memory> {
    use crate::brain::text::{rank, supersedes, Doc};
    let docs: Vec<Doc> = rows.iter().map(|m| Doc { main: m.text.clone(), extra: String::new() }).collect();
    let hits: Vec<usize> = rank(topic, &docs).into_iter().map(|hit| hit.doc).collect();
    // Later rows are newer or closer to the owner's own words, so an agent never replaces what he wrote.
    hits.iter().filter(|old| !hits.iter().any(|new| new > *old && supersedes(&rows[*new].text, &rows[**old].text)))
        .map(|at| &rows[*at]).collect()
}

fn newest_notes(rows: &[Memory], budget: usize) -> (String, Vec<&str>) {
    let mut remaining = budget;
    let mut notes = String::new();
    let mut shown = Vec::new();
    for note in rows.iter().rev() {
        let line = bullet(note);
        let cost = line.chars().count() + 1;
        if cost > PROMPT_BUDGET {
            // Legacy imports have no length limit. One impossible line must
            // not suppress every other note, or truncate the saved original.
            continue;
        }
        if cost > remaining {
            // Keep a contiguous recent history instead of reviving old,
            // potentially superseded notes just because they are shorter.
            break;
        }
        notes.push_str(&line);
        notes.push('\n');
        remaining -= cost;
        shown.push(note.id.as_str());
    }
    (notes, shown)
}

/// Every saved note, as one agent that sees all projects would get them.
pub fn prompt_section(s: &Store, topic: &str) -> String {
    section(prompt_notes(s, None, topic))
}

/// Shared memory and the project's own notes, for the agents of one project.
pub fn prompt_for_team(s: &Store, team: &str, topic: &str) -> String {
    section(prompt_notes(s, Some(team), topic))
}

fn section(notes: String) -> String {
    if notes.is_empty() {
        return String::new();
    }
    format!(
        "\n# Anton memory (what the owner wants, across all teams)\nFollow these. Add a lasting fact or preference you learn with `remember`; remove a wrong one with `forget`.\n{notes}"
    )
}

/// Direct chat must not invite automatic publication of personal preferences.
pub fn prompt_for_direct(s: &Store, chat: &str, topic: &str) -> String {
    format!(
        "\n# Shared memory (all teams)\nUse `remember` and `forget` only when the owner explicitly requests a change across all teams. A newer decision wins over a note here. When one is outdated, say so in half a sentence and that you can correct it.\n{}",
        prompt_notes(s, Some(chat), topic)
    )
}

pub(crate) fn shown_key(member: &str) -> String {
    format!("memory_shown:{member}")
}

/// A continued session keeps the system prompt it began with, on every service. Gives an agent the
/// notes that session has not seen, tells which of the earlier ones still apply when one is gone,
/// and returns the record to save under `shown_key` once the turn has started. The record holds
/// digests, so the text of a forgotten note is gone.
pub(crate) fn for_session(s: &Store, m: &Member, resuming: bool, topic: &str) -> (String, Option<String>) {
    let mark = |line: &str| format!("{:x}", Sha256::digest(line.as_bytes()))[..16].to_owned();
    // Without the notes nothing can be said about them. The next turn tries again.
    let Ok(rows) = scope::visible(s.conn(), Some(&m.team_id)) else { return Default::default() };
    // ponytail: grows by 17 bytes per note in a session. Cap it if sessions live for years.
    let mut seen = if resuming { s.get_meta(&shown_key(&m.id)).unwrap_or_default() } else { String::new() };
    let mut removed = String::new();
    let active: Vec<(String, String)> = rows.iter().map(bullet)
        .map(|note| (mark(note.lines().next().unwrap_or_default()), note)).collect();
    if seen.split_whitespace().any(|old| !active.iter().any(|(mark, _)| mark == old)) {
        let (mut left, mut kept, mut lines) = (PROMPT_BUDGET, String::new(), String::new());
        for (mark, note) in active.iter().rev().filter(|(mark, _)| seen.contains(mark.as_str())) {
            // The rest is told again as new when it concerns the request.
            let Some(rest) = left.checked_sub(note.chars().count() + 1) else { continue };
            left = rest;
            kept.push_str(&format!("{mark} "));
            lines.push_str(&format!("{note}\n"));
        }
        seen = kept;
        let lines = scope::grouped(&rows, &lines);
        removed = format!("[Shared memory has changed]\nNotes from earlier in this session were removed or corrected. Stop using them. Of the earlier notes, only these still apply:\n{}[End of notes that still apply]\n",
            if lines.is_empty() { "(none)\n" } else { lines.as_str() });
    }
    let (mut news, mut heading) = (String::new(), String::new());
    for line in prompt_notes(s, Some(&m.team_id), topic).lines() {
        if !line.starts_with("- ") {
            // Notes from agents keep the words that say what they are.
            if line == scope::AGENT_HEADING.trim_end() {
                heading.clear();
            }
            heading.push_str(line);
            heading.push('\n');
            continue;
        }
        let digest = mark(line);
        if seen.contains(&digest) {
            continue;
        }
        seen.push_str(&digest);
        seen.push(' ');
        news.push_str(&std::mem::take(&mut heading));
        news.push_str(line);
        news.push('\n');
    }
    if !resuming {
        return (String::new(), Some(seen));
    }
    if !news.is_empty() {
        news = format!("[Shared memory not shown earlier in this session]\nSaved background, not a new request. A corrected note replaces its earlier version.\n{news}[End shared memory]\n");
    }
    (removed + &news, Some(seen))
}

/// Quick check used by the owner UI: is there any saved memory at all?
pub fn is_empty(s: &Store) -> bool {
    s.conn()
        .query_row("SELECT 1 FROM memories WHERE active=1 LIMIT 1", [], |r| r.get::<_, i64>(0))
        .optional()
        .ok()
        .flatten()
        .is_none()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Provider;

    #[test]
    fn remembers_forgets_and_fits_the_prompt() {
        let s = Store::open_in_memory().unwrap();
        assert_eq!(prompt_section(&s, ""), "");
        assert!(remember(&s, "Svara alltid på svenska", "lead").unwrap());
        assert!(!remember(&s, "Svara alltid på svenska", "dev").unwrap(), "no duplicates");
        remember(&s, "Bygg bara på K:", "lead").unwrap();
        assert!(prompt_section(&s, "").contains("Bygg bara på K:"));
        assert_eq!(forget(&s, "svenska").unwrap(), 1);
        assert!(!get(&s).contains("svenska"));
        for i in 0..400 {
            remember(&s, &format!("note number {i} with some padding text to fill the budget"), "x").unwrap();
        }
        let p = prompt_section(&s, "");
        assert!(p.len() < PROMPT_BUDGET + 400);
        assert!(p.contains("note number 399"), "newest kept");
    }

    #[test]
    fn search_uses_fts5_with_prefix_and_safe_query_text() {
        let s = Store::open_in_memory().unwrap();
        remember(&s, "Svara alltid på svenska", "lead").unwrap();
        remember(&s, "Katten heter Mimmi", "dev").unwrap();
        let hit = search(&s, "mimmi").unwrap();
        assert_eq!(hit.len(), 1, "case-insensitive word match: {hit:?}");
        assert!(hit[0].text.contains("Mimmi"));
        let prefix = search(&s, "svensk").unwrap();
        assert_eq!(prefix.len(), 1, "prefix match finds svenska: {prefix:?}");
        let diacritic = search(&s, "pa").unwrap();
        assert!(diacritic.iter().any(|m| m.text.contains("på")), "pa finds på: {diacritic:?}");
        // Quotes and FTS operators in the search box must not error.
        for q in ["\"", "\"OR (", "svenska AND", "NEAR(", "*"] {
            let _ = search(&s, q).unwrap();
        }
    }

    #[test]
    fn remember_keeps_source_and_why_shows_it() {
        let s = Store::open_in_memory().unwrap();
        let src = Source {
            who: "lead".into(),
            kind: "agent".into(),
            team_id: Some("team-9".into()),
            message_id: Some("msg-77".into()),
        };
        assert!(remember_from(&s, "Bygg bara på K:", src).unwrap());
        let found = why(&s, "bygg").unwrap();
        assert_eq!(found.len(), 1);
        let m = &found[0];
        assert_eq!(m.source_who, "lead");
        assert_eq!(m.source_team_id.as_deref(), Some("team-9"));
        assert_eq!(m.source_message_id.as_deref(), Some("msg-77"));
        assert!(m.created_at > 0);
        assert_eq!(m.source_kind, "agent");
        assert!(why(&s, &m.id).unwrap().len() == 1, "why accepts the id too");
    }

    #[test]
    fn concurrent_remember_of_the_same_fact_inserts_it_once() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("jarvis.db");
        let _ = Store::open(&db).unwrap();
        for i in 0..10 {
            let note = format!("samma sak nummer {i}");
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
            let handles: Vec<_> = (0..2)
                .map(|_| {
                    let db = db.clone();
                    let note = note.clone();
                    let barrier = barrier.clone();
                    std::thread::spawn(move || {
                        let s = Store::open(&db).unwrap();
                        barrier.wait();
                        remember(&s, &note, "dev").unwrap()
                    })
                })
                .collect();
            let results: Vec<bool> = handles.into_iter().map(|h| h.join().unwrap()).collect();
            assert_eq!(results.iter().filter(|x| **x).count(), 1, "exactly one writer inserts {note}: {results:?}");
        }
        let s = Store::open(&db).unwrap();
        assert_eq!(all(&s).unwrap().len(), 10);
    }

    #[test]
    fn set_rolls_back_everything_when_a_write_fails() {
        let s = Store::open_in_memory().unwrap();
        remember(&s, "Gammal regel", "lead").unwrap();
        s.conn()
            .execute_batch(
                "CREATE TRIGGER fail_mem BEFORE INSERT ON memories WHEN new.text LIKE 'BOOM%'
                 BEGIN SELECT RAISE(ABORT, 'boom'); END;",
            )
            .unwrap();
        let r = set(&s, "- Ny regel\nBOOM spräng");
        assert!(r.is_err(), "the failing insert must fail the whole save");
        let notes = all(&s).unwrap();
        assert!(notes.iter().any(|m| m.text == "Gammal regel"), "old note must stay: {notes:?}");
        assert!(!notes.iter().any(|m| m.text.contains("Ny regel")), "earlier insert must be rolled back: {notes:?}");
    }

    #[test]
    fn correct_updates_text_and_reindexes_fts() {
        let s = Store::open_in_memory().unwrap();
        remember(&s, "Svara alltid på svenska", "lead").unwrap();
        let m = why(&s, "svenska").unwrap().remove(0);
        assert!(correct(&s, &m.id, "Svara alltid på engelska", "user").unwrap());
        assert!(search(&s, "svenska").unwrap().is_empty(), "old text must leave the FTS index");
        let hit = search(&s, "engelska").unwrap();
        assert_eq!(hit.len(), 1);
        assert_eq!(hit[0].text, "Svara alltid på engelska");
        assert_eq!(hit[0].corrected_by.as_deref(), Some("user"));
        assert!(hit[0].corrected_at.is_some());
        assert!(!correct(&s, &m.id, "   ", "user").is_ok(), "empty correction is rejected");
    }

    #[test]
    fn a_note_that_is_too_long_is_refused_and_never_cut() {
        let s = Store::open_in_memory().unwrap();
        let longest = "ö".repeat(MAX_NOTE_CHARS);
        assert!(remember(&s, &format!("  {longest}\n"), "lead").unwrap());
        let why = remember(&s, &format!("{} but never on Fridays", "x".repeat(MAX_NOTE_CHARS)), "lead").unwrap_err().to_string();
        assert!(why.contains("Nothing was saved") && why.contains("421"), "{why}");
        assert_eq!(all(&s).unwrap().into_iter().map(|m| m.text).collect::<Vec<_>>(), [longest]);
    }

    #[test]
    fn overlong_owner_correction_keeps_the_last_saved_text() {
        let s = Store::open_in_memory().unwrap();
        remember(&s, "Original note", "lead").unwrap();
        let id = all(&s).unwrap()[0].id.clone();
        let permitted = "ö".repeat(MAX_NOTE_CHARS);
        assert!(correct(&s, &id, &permitted, "user").unwrap());
        let before = all(&s).unwrap();
        assert_eq!(before[0].text, permitted);
        let too_long = "x".repeat(MAX_NOTE_CHARS + 1);
        let result = correct(&s, &id, &too_long, "user");
        assert!(result.is_err(), "saving a truncated correction was reported as {result:?}");
        assert_eq!(all(&s).unwrap(), before, "the owner must be able to retry without losing the previous correction");
    }

    #[test]
    fn bulk_forget_rolls_back_after_a_later_note_fails() {
        let s = Store::open_in_memory().unwrap();
        remember(&s, "Trip to Oslo", "lead").unwrap();
        remember(&s, "Trip to Berlin", "dev").unwrap();
        remember(&s, "Keep this rule", "lead").unwrap();
        let first = why(&s, "Oslo").unwrap().remove(0);
        pin(&s, &first.id, true).unwrap();
        correct(&s, &first.id, "Trip to Stockholm", "user").unwrap();
        let before = all(&s).unwrap();
        s.conn().execute_batch(
            "CREATE TRIGGER reject_second_forget BEFORE UPDATE OF active ON memories
             WHEN NEW.active=0 AND EXISTS (SELECT 1 FROM memories WHERE active=0)
             BEGIN SELECT RAISE(ABORT, 'second forget rejected'); END;"
        ).unwrap();

        let failure = forget(&s, "trip").unwrap_err();
        assert!(failure.to_string().contains("second forget rejected"));
        assert_eq!(all(&s).unwrap(), before, "a rejected request must keep all notes and their sources");
        assert_eq!(search(&s, "trip").unwrap().len(), 2);
        assert!(prompt_section(&s, "").contains("Trip to Stockholm"));

        s.conn().execute_batch("DROP TRIGGER reject_second_forget").unwrap();
        assert_eq!(forget(&s, "TRIP").unwrap(), 2);
        assert_eq!(forget(&s, "trip").unwrap(), 0);
        assert!(search(&s, "trip").unwrap().is_empty());
        assert!(why(&s, &first.id).unwrap().is_empty());
        let prompt = prompt_section(&s, "");
        assert!(!prompt.contains("Trip to"));
        assert!(prompt.contains("Keep this rule"));
    }

    #[test]
    fn forget_hides_without_deleting_the_row() {
        let s = Store::open_in_memory().unwrap();
        remember(&s, "Katten heter Mimmi", "dev").unwrap();
        let m = why(&s, "mimmi").unwrap().remove(0);
        assert!(forget_id(&s, &m.id).unwrap());
        assert!(all(&s).unwrap().is_empty());
        assert!(search(&s, "mimmi").unwrap().is_empty(), "forgotten notes are not searchable");
        let total: i64 = s.conn().query_row("SELECT COUNT(*) FROM memories", [], |r| r.get(0)).unwrap();
        assert_eq!(total, 1, "the note stays in the table for history");
        assert!(!forget_id(&s, &m.id).unwrap(), "already forgotten");
    }

    #[test]
    fn recent_owner_correction_survives_a_full_prompt() {
        let s = Store::open_in_memory().unwrap();
        remember(&s, "Gamla språkvalet", "lead").unwrap();
        let id = all(&s).unwrap()[0].id.clone();
        for i in 0..90 {
            remember(&s, &format!("note {i} {}", "x".repeat(90)), "lead").unwrap();
        }
        assert!(correct(&s, &id, "Svara på svenska även vid kodgranskning", "user").unwrap());
        let prompt=prompt_section(&s, "");
        assert!(prompt.contains("Svara på svenska även vid kodgranskning"));
        assert!(!prompt.contains("Gamla språkvalet"));
        assert!(prompt.contains("note 89 "));
    }

    #[test]
    fn a_continued_session_gets_each_note_once_and_again_after_a_correction() {
        let s = Store::open_in_memory().unwrap();
        let mut me = Member::new(crate::assistant::ID, crate::assistant::NAME, false);
        remember(&s, "Bygg bara på K:", "user").unwrap();
        for provider in [Provider::Claude, Provider::Codex, Provider::OpenCode, Provider::Antigravity] {
            me.provider = provider;
            let turn = |resuming| {
                let (text, shown) = for_session(&s, &me, resuming, "");
                s.set_meta(&shown_key(&me.id), &shown.unwrap()).unwrap();
                text
            };
            assert_eq!(turn(false), "", "a new session has the notes in its system prompt");
            assert_eq!(turn(true), "");
            let id = why(&s, "Bygg").unwrap().remove(0).id;
            correct(&s, &id, &format!("Bygg bara på Z: med {}", provider.as_str()), "user").unwrap();
            assert!(turn(true).contains(&format!("med {}", provider.as_str())));
            assert_eq!(turn(true), "", "not repeated");
            assert!(!s.get_meta(&shown_key(&me.id)).unwrap().contains("Bygg"));
        }
    }

    #[test]
    fn a_continued_session_is_told_when_a_note_is_gone() {
        let s = Store::open_in_memory().unwrap();
        for team in [crate::assistant::ID, "project"] {
            let me = Member::new(team, "lead", true);
            let turn = |resuming| {
                let (text, shown) = for_session(&s, &me, resuming, "");
                s.set_meta(&shown_key(&me.id), &shown.unwrap()).unwrap();
                text
            };
            for note in ["Bygg bara på K:", "Svara på svenska"] {
                remember(&s, note, "user").unwrap();
            }
            assert_eq!(turn(false), "");
            remember(&s, "Katten heter Mimmi", "user").unwrap();
            let news = turn(true);
            assert!(news.contains("Mimmi") && !news.contains("Svara") && !news.contains("removed"), "{news}");
            forget(&s, "Bygg").unwrap();
            let gone = turn(true);
            assert!(gone.contains("were removed") && gone.contains("Svara på svenska") && gone.contains("Mimmi"), "{gone}");
            assert!(!gone.contains("Bygg") && !gone.contains("not shown earlier"), "{gone}");
            assert_eq!(turn(true), "", "told once");
            for note in ["Svara", "Mimmi"] {
                forget(&s, note).unwrap();
            }
            assert!(turn(true).contains("(none)"));
            assert_eq!(turn(true), "");
        }
    }

    #[test]
    fn direct_context_reserves_shared_writes_for_explicit_owner_requests() {
        let s = Store::open_in_memory().unwrap();
        let rule = "Use `remember` and `forget` only when the owner explicitly requests a change across all teams.";
        assert!(prompt_for_direct(&s, crate::assistant::ID, "").contains(rule), "the rule must apply even before the first note");
        remember(&s, "All teams use this setting", "lead").unwrap();
        let shared = prompt_section(&s, "");
        let direct = prompt_for_direct(&s, crate::assistant::ID, "");
        assert!(shared.contains("Add a lasting fact"));
        assert!(shared.contains("All teams use this setting"));
        assert!(direct.contains("All teams use this setting"));
        assert!(direct.contains(rule));
        assert!(!direct.contains("Add a lasting fact"));
    }

    #[test]
    fn oversized_legacy_line_cannot_hide_a_short_owner_correction() {
        let s = Store::open_in_memory().unwrap();
        remember(&s, "Old language", "lead").unwrap();
        let id = all(&s).unwrap()[0].id.clone();
        assert!(correct(&s, &id, "Prefer Swedish", "user").unwrap());
        let corrected = all(&s).unwrap()[0].corrected_at.unwrap();
        let source = Source { who: "imported".into(), kind: "imported".into(), ..Source::default() };
        let oversized = "x".repeat(PROMPT_BUDGET + 10);
        insert_memory(s.conn(), &oversized, &source, corrected + 1).unwrap();
        let prompt = prompt_section(&s, "");
        assert!(prompt.contains("Prefer Swedish"), "a note that fits must still reach the prompt");
        assert!(!prompt.contains("Old language"));
        assert!(!prompt.contains(&oversized));
        assert!(all(&s).unwrap().iter().any(|m| m.text == oversized), "keep the imported text intact");
    }

    #[test]
    fn existing_pins_cannot_overflow_the_prompt_budget() {
        let s = Store::open_in_memory().unwrap();
        let source = Source { who: "user".into(), kind: "owner".into(), ..Source::default() };
        for i in 0..30 {
            insert_memory(s.conn(), &format!("Pinned-{i} {}", "ö".repeat(300)), &source, i).unwrap();
        }
        s.conn().execute("UPDATE memories SET pinned=1", []).unwrap();
        let before = all(&s).unwrap();
        let prompt = prompt_section(&s, "");
        let chars = prompt.lines().filter(|l| l.starts_with("- ")).map(|l| l.chars().count() + 1).sum::<usize>();
        println!("Memory prompt, 30 pinned notes: {chars} characters of notes");
        assert!(chars <= PROMPT_BUDGET, "pinned notes consumed {chars} characters");
        assert!(prompt.contains("Pinned-29 "), "keep the latest pinned note");
        assert_eq!(all(&s).unwrap(), before, "the prompt budget never alters saved notes");
    }

    #[test]
    fn prompt_budget_counts_characters_in_every_language() {
        let s = Store::open_in_memory().unwrap();
        for i in 0..17 {
            remember(&s, &format!("Note-{i} {}", "ö".repeat(280)), "lead").unwrap();
        }
        let prompt = prompt_section(&s, "");
        let count = prompt.lines().filter(|l| l.starts_with("- ")).count();
        println!("Memory prompt, 17 non-ASCII notes within budget: {count} included");
        assert_eq!(count, 17, "non-ASCII notes count once per character");
    }

    #[test]
    fn pinned_note_survives_the_prompt_budget() {
        let s = Store::open_in_memory().unwrap();
        remember(&s, "Gammal regel som måste följas", "lead").unwrap();
        let old = why(&s, "gammal").unwrap().remove(0);
        assert!(pin(&s, &old.id, true).unwrap());
        for i in 0..400 {
            remember(&s, &format!("note number {i} with some padding text to fill the budget"), "x").unwrap();
        }
        let p = prompt_section(&s, "");
        assert!(p.contains("Gammal regel som måste följas"), "pinned old note is kept: {p}");
        assert!(p.contains("note number 399"), "newest unpinned note is kept too");
        assert!(all(&s).unwrap()[0].pinned, "pinned sorts first in the list");
        assert!(pin(&s, &old.id, false).unwrap());
        let p2 = prompt_section(&s, "");
        assert!(!p2.contains("Gammal regel som måste följas"), "unpinned old note falls out of the budget");
    }

    #[test]
    fn an_old_note_returns_when_the_work_is_about_it() {
        let s = Store::open_in_memory().unwrap();
        remember(&s, "Fakturor exporteras som semikolonseparerad CSV", "lead").unwrap();
        remember(&s, "The cat is called Mimmi", "lead").unwrap();
        let small = prompt_section(&s, "Bygg om exporten av fakturor");
        assert_eq!(small, prompt_section(&s, ""), "nothing changes while every note fits");
        remember(&s, "Pinned rule", "lead").unwrap();
        let rule = why(&s, "pinned rule").unwrap().remove(0);
        pin(&s, &rule.id, true).unwrap();
        for i in 0..400 {
            remember(&s, &format!("note number {i} with some padding text about project work"), "x").unwrap();
        }
        assert!(!prompt_section(&s, "").contains("Fakturor"));
        let p = prompt_section(&s, "Bygg om exporten av FAKTUROR with project padding text");
        assert!(p.contains("Fakturor exporteras"), "{p}");
        assert!(prompt_section(&s, "Vad gäller fakturan?").contains("Fakturor exporteras"), "another word ending");
        assert!(!p.contains("Mimmi"), "an unrelated old note took space");
        assert!(p.contains("Pinned rule") && p.contains("note number 399"));
        assert!(p.find("note number 399") < p.find("Older notes that match") && p.find("Older notes that match") < p.find("Fakturor"));
        let used: usize = p.lines().filter(|l| l.starts_with("- ")).map(|l| l.chars().count() + 1).sum();
        assert!(used <= PROMPT_BUDGET, "{used}");
        assert!(!prompt_section(&s, "note number padding project").contains("Older notes"), "common words are not a match");
        assert!(!prompt_section(&s, "\"OR ( NEAR* ''").contains("Older notes"));
    }

    #[test]
    fn matching_notes_never_push_out_a_pinned_rule() {
        let s = Store::open_in_memory().unwrap();
        remember(&s, "Fakturor exporteras som CSV", "lead").unwrap();
        let source = Source { who: "user".into(), kind: "owner".into(), ..Source::default() };
        for i in 0..19 {
            insert_memory(s.conn(), &format!("Pinned-{i} {}", "x".repeat(275)), &source, i).unwrap();
        }
        s.conn().execute("UPDATE memories SET pinned=1 WHERE text LIKE 'Pinned-%'", []).unwrap();
        for i in 0..5 { remember(&s, &format!("later {i} {}", "y".repeat(300)), "x").unwrap(); }
        let p = prompt_section(&s, "fakturor");
        assert_eq!(p.matches("Pinned-").count(), prompt_section(&s, "").matches("Pinned-").count());
    }

    #[test]
    fn freeform_lines_are_preserved_verbatim() {
        let s = Store::open_in_memory().unwrap();
        set(&s, "Avtal (2025-01-01, Stockholm)\n- En vanlig rad").unwrap();
        let notes = all(&s).unwrap();
        let texts: Vec<&str> = notes.iter().map(|m| m.text.as_str()).collect();
        assert!(texts.contains(&"Avtal (2025-01-01, Stockholm)"), "freeform line must stay whole: {texts:?}");
        assert!(texts.contains(&"En vanlig rad"), "bullet marker is not content: {texts:?}");
        assert!(!texts.contains(&"Avtal"), "must not parse Stockholm as author: {texts:?}");
        assert!(notes.iter().all(|m| m.source_who == "user"), "no invented author");
    }

    #[test]
    fn legacy_memory_is_imported_without_deleting_anything() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("jarvis.db");
        let legacy = "- Svara alltid på svenska (2026-01-02, lead)\n- Bygg bara på K:\nAvtal (2025-01-01, Stockholm)";
        {
            let s = Store::open(&db).unwrap();
            s.set_meta(LEGACY_KEY, legacy).unwrap();
            // Simulate a database from before stage 5: the migration flag is absent.
            s.conn().execute("DELETE FROM meta WHERE key=?1", [MIGRATED_KEY]).unwrap();
        }
        let s = Store::open(&db).unwrap();
        let notes = all(&s).unwrap();
        assert_eq!(notes.len(), 3, "every legacy note came across");
        let svenska = notes.iter().find(|m| m.text == "Svara alltid på svenska").expect("note text");
        assert_eq!(svenska.source_kind, "imported");
        assert_eq!(svenska.source_who, "lead");
        let other = notes.iter().find(|m| m.text == "Bygg bara på K:").expect("plain bullet without metadata");
        assert_eq!(other.source_kind, "imported");
        let prompt = prompt_section(&s, "");
        assert!(prompt.contains("- Bygg bara på K: ("), "prompt shows the real note text: {prompt}");
        assert!(!prompt.contains("- - "), "no doubled bullet markers: {prompt}");
        let avtal = notes.iter().find(|m| m.text == "Avtal (2025-01-01, Stockholm)").expect("freeform note kept verbatim");
        assert_eq!(avtal.source_kind, "imported");
        assert_eq!(avtal.source_who, "imported", "Stockholm must not be parsed as an author");
        assert!(!notes.iter().any(|m| m.text == "Avtal"));
        assert_eq!(s.get_meta(LEGACY_KEY).as_deref(), Some(legacy), "legacy backup is untouched");
        assert!(search(&s, "svenska").unwrap().len() == 1, "imported notes are searchable");
        drop(s);
        // Re-opening must not import them twice.
        let s2 = Store::open(&db).unwrap();
        assert_eq!(all(&s2).unwrap().len(), 3);
    }

    #[test]
    fn memory_actions_do_not_touch_other_settings() {
        let s = Store::open_in_memory().unwrap();
        s.set_meta("house_rules", "Ändra aldrig mina regler").unwrap();
        s.set_meta("prefs", "{\"budget_limit_usd\":3}").unwrap();
        remember(&s, "En sak att minnas", "lead").unwrap();
        let m = why(&s, "sak").unwrap().remove(0);
        pin(&s, &m.id, true).unwrap();
        correct(&s, &m.id, "En rättad sak", "user").unwrap();
        forget(&s, "rättad").unwrap();
        assert_eq!(s.get_meta("house_rules").as_deref(), Some("Ändra aldrig mina regler"));
        assert_eq!(s.get_meta("prefs").as_deref(), Some("{\"budget_limit_usd\":3}"));
    }
}
