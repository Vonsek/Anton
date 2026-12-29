//! A second look at short questions that the word search did not confidently answer.
//! Work only with already admitted, answered owner messages from the main conversation.
mod focus;
#[cfg(test)]
mod freshness;
#[cfg(test)]
mod profile;
#[cfg(test)]
mod reread;
use super::{allowed, exchange, exchanges, follow_up, index, shown_message_id, text, Found, Given, Item, Reader, Source};
use crate::assistant::{ID, NAME};
use crate::brain::{local_memory, semantic};
use crate::model::{Member, Message, Team, USER};
use crate::store::Store;
use anyhow::Result;
use rusqlite::{params, OptionalExtension};
use std::path::PathBuf;

pub(super) struct Check {
    folder: PathBuf,
    version: i64,
    query: String,
}

fn selected_folder(s: &Store) -> Option<PathBuf> {
    let setting = local_memory::load(s).ok()?;
    #[cfg(test)]
    if setting == local_memory::Setting::Unset {
        if let Some(injected) = reread::folder(s) { return Some(injected); }
    }
    let folder = setting.folder()?;
    crate::brain::semantic_files_present(&folder).then_some(folder)
}

pub(super) fn start(s: &Store, member: &Member, inbox: &[Message]) -> Option<Check> {
    let [m] = inbox else { return None };
    if member.team_id != ID || !crate::memory::private::direct(member)
        || m.team_id != ID || m.from != USER || m.to != NAME || m.text.len() > 320
        || !m.text.trim_end().ends_with('?') || text::words(&m.text).len() < 2 {
        return None;
    }
    // Take the version before reading permissions or the folder. An opt-out
    // during either lookup must invalidate this comparison before dispatch.
    let version = s.data_version();
    if version == 0 || !allowed(s, member, m) || !local_memory::advice_enabled(s).ok()? {
        return None;
    }
    let folder = selected_folder(s)?;
    Some(Check { folder, version, query: m.text.clone() })
}

fn standalone(item: &Item) -> bool {
    item.key.starts_with("m:") && item.then.is_empty() && item.lesson.is_none()
}

fn subject(topic: &str) -> Vec<text::Word> {
    // The form of the question is not evidence that the object is the same.
    // "How many" and "what colour" apply to many unrelated requests.
    let mut parts = topic.trim_start().splitn(3, char::is_whitespace);
    let first = parts.next().unwrap_or_default().to_lowercase();
    parts.next();
    match (first.as_str(), focus::Focus::of(topic)) {
        ("how" | "hur", Some(_)) | ("which" | "what" | "vilket" | "vilka" | "vilken",
            Some(focus::Focus::Colour | focus::Focus::Time | focus::Focus::Quantity | focus::Focus::Dimension)) =>
        {
            let specific = text::words(parts.next().unwrap_or_default());
            // Keep the original three-word check for short questions. The
            // question form alone must not disable the existing weak-hit veto.
            if specific.len() >= 3 { specific } else { text::words(topic) }
        }
        _ => text::words(topic),
    }
}

fn weak(item: &Item, asked: &[text::Word]) -> bool {
    if asked.len() < 3 { return false; }
    let mut context = text::words(&item.doc.main);
    context.extend(text::words(&item.doc.extra));
    text::share(asked, &context) < 0.4
}

/// A very similar question can still name a different order or day.
/// Never reconsider rules, tasks or follow-up chains.
pub(super) fn eligible(items: &[Item], topic: &str) -> bool {
    if items.is_empty() { return true; }
    let asked = subject(topic);
    let details = focus::Details::of(topic);
    items.iter().any(|item| standalone(item) && item.doc.main.len() <= 320
        && item.doc.main.trim_end().ends_with('?') && (weak(item, &asked) || details.conflicts(&item.doc.main)))
}

pub(super) struct Pair {
    request: String,
    answer: String,
}

/// Carry identifiers out of the index lock. This is the same view that
/// already filtered out forgotten messages, blocked sources and recent turns.
pub(super) fn questions(found: &[Found<'_>], given: &Given) -> Vec<Pair> {
    found.iter().rev().filter_map(|f| {
        let Source::Exchange { message, answers, chat, owner: true, .. } = &f.source else { return None };
        let [answer] = answers.as_slice() else { return None };
        if chat != ID || f.limit || given.iter().any(|key| shown_message_id(key) == Some(*message)) { return None; }
        Some(Pair { request: (*message).to_owned(), answer: (*answer).to_owned() })
    }).take(semantic::MAX_QUESTIONS).collect()
}

impl Check {
    /// A background write need not affect these sources. Rebuild the word
    /// selection once, after releasing the index lock and without inference.
    pub(super) fn revalidate(self, s: &Store, items: Vec<Item>,
        words: impl FnOnce(&Store) -> Result<Vec<Item>>) -> Result<Vec<Item>>
    {
        let version = s.data_version();
        if self.version == version { return Ok(items); }
        if version == 0 || !s.conn().is_autocommit() { return Ok(Vec::new()); }
        let mut fresh = s.read_snapshot(|view| {
            if !local_memory::advice_enabled(view)? {
                return Ok(Vec::new());
            }
            words(view)
        })?;
        if version != s.data_version() { fresh.clear(); }
        Ok(fresh)
    }

    pub(super) fn review(&self, s: &Store, reader: &Reader, team: &Team, questions: Vec<Pair>,
        given: &Given, out: &mut Vec<Item>) -> Result<()>
    {
        let result = self.compare(s, reader, team, questions, given, out);
        // Even the word hits were read before the wait. A concurrent commit
        // may have withdrawn a source, including when comparison timed out.
        if !out.is_empty() && self.version != s.data_version() { out.clear(); }
        result
    }

    fn compare(&self, s: &Store, reader: &Reader, team: &Team, questions: Vec<Pair>,
        given: &Given, out: &mut Vec<Item>) -> Result<()>
    {
        if questions.is_empty() || self.version != s.data_version() { return Ok(()); }
        let mut pairs = Vec::new();
        let mut texts = Vec::new();
        let mut source = s.conn().prepare_cached(
            "SELECT r.text, r.created_at FROM messages r JOIN messages a ON a.id=?2
             WHERE r.id=?1 AND r.team_id=?3 AND a.team_id=?3
               AND r.sender=?4 AND r.recipient=?5 AND a.sender=?5 AND a.recipient=?4
               AND length(CAST(r.text AS BLOB)) BETWEEN 1 AND 320
               AND length(CAST(a.text AS BLOB)) BETWEEN 1 AND 8192")?;
        for pair in questions {
            let m = source.query_row(params![pair.request, pair.answer, ID, USER, NAME], |r| Ok(Message {
                id: pair.request.clone(), team_id: ID.into(), from: USER.into(), to: NAME.into(),
                text: r.get(0)?, created_at: r.get(1)?,
            })).optional()?;
            let Some(m) = m else { continue };
            if !m.text.trim_end().ends_with('?') || !allowed(s, reader.member, &m) { continue; }
            texts.push(m.text);
            pairs.push(pair);
        }
        drop(source);
        if pairs.is_empty() { return Ok(()); }
        // Keep every candidate in the comparison. Discarding an incompatible
        // winner must not promote a less convincing runner-up.
        let details = focus::Details::of(&self.query);
        let conflicts: Vec<_> = texts.iter().map(|question| details.conflicts(question)).collect();
        let job = semantic::Request::new(s.path(), &self.query, texts);
        if self.version != s.data_version() { return Ok(()); }
        let scores = semantic::run(&self.folder, job).map_err(|why| anyhow::anyhow!("{why:?}"))?;
        if self.version != s.data_version() || scores.len() != pairs.len() { return Ok(()); }
        let winner = semantic::scored_winner(&scores);
        if !out.is_empty() {
            // Only consider a hit if that exact pair was admitted and scored.
            // A low similarity score on its own can only veto a weak word hit.
            let asked = subject(&self.query);
            let keep = |item: &Item| {
                if !standalone(item) { return true; }
                let Some(i) = pairs.iter().position(|p| shown_message_id(&item.key) == Some(p.request.as_str()))
                    else { return true };
                let Some(score) = scores[i] else { return true };
                let outmatched = winner.is_some_and(|best| !conflicts[best] && best != i);
                !(conflicts[i] || weak(item, &asked) && (score < 0.35 || outmatched))
            };
            if out.iter().any(&keep) {
                out.retain(keep);
                return Ok(());
            }
        }
        // Keep the original word hits available if reading the winner fails.
        let replacement = match winner {
            Some(best) if !conflicts[best] => current(s, reader, team, &pairs[best], given)?,
            _ => None,
        };
        out.clear();
        // Check the winning exchange only. A veto must not promote the runner-up.
        out.extend(replacement.filter(|item| !item.then.is_empty() || !super::entity::conflicts(&self.query, &item.doc)));
        Ok(())
    }
}

/// Read the winning exchange again through the normal permission and answer
/// checks. An embedding never supplies text and cannot confer access to it.
fn current(s: &Store, reader: &Reader, team: &Team, pair: &Pair, given: &Given) -> Result<Option<Item>> {
    let shared = index::of(s);
    let mut index = shared.lock().unwrap_or_else(|e| e.into_inner());
    index.refresh(s)?;
    // In-memory profiles deliberately receive a fresh, private index here.
    let viewer = super::viewer(reader.member);
    if !index.knows(&team.id, viewer) { index.load(s, &team.id, viewer)?; }
    let mut found = Vec::new();
    exchanges(s, reader, team, &index, &mut found);
    for (at, f) in found.iter().enumerate() {
        let Source::Exchange { message, answers, place, owner: true, .. } = &f.source else { continue };
        if *message != pair.request || answers.as_slice() != [pair.answer.as_str()] { continue; }
        let Some(mut item) = exchange(s, reader.member, message, answers, place, f.weight)? else { return Ok(None) };
        if item.doc.extra.trim().is_empty() { return Ok(None); }
        item.then = follow_up(s, reader.member, &found, at, &item, true)?;
        item.then.retain(|later| !given.contains(&later.key));
        return Ok(Some(item));
    }
    Ok(None)
}
