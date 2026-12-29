//! The words of earlier messages, kept in memory while Anton runs. The scheduler waits for recall, so a turn
//! only reads messages that are new since the last one. Nothing is written to disk.
use super::text::{self, Vocab};
use crate::assistant::DISCORD;
use crate::delegation::{REQUEST, RESULT};
use crate::model::{EVERYONE, USER};
use crate::store::Store;
use anyhow::Result;
use rusqlite::{params, OptionalExtension};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

/// Messages kept per conversation, the newest.
const MAX_MESSAGES: usize = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Who {
    Owner,
    /// Written to the owner.
    Answer,
    /// A report from a project or a thread.
    Report,
    /// Work that came from somewhere else, such as Discord. What follows is not about the owner's last request.
    Elsewhere,
    /// Between agents.
    Other,
}

pub(super) struct Entry {
    row: i64,
    pub id: String,
    pub at: i64,
    pub who: Who,
    /// Never repeated: secrets, imported history and questions about the status right now.
    pub hidden: bool,
    /// An answer that Anton gave at once without a model.
    pub instant: bool,
    /// It came by itself at its time, so it answers nothing.
    pub reminder: bool,
    /// Never sent to an agent.
    pub unsent: bool,
    /// The text names a project that only some services may read.
    pub named: bool,
    /// The owner says what must not, may only or has to be done.
    pub limit: bool,
    /// Where a report comes from.
    pub origin: Option<super::recall::Origin>,
    pub words: Box<[u32]>,
    /// When the agent read it. An answer written before that is about something else.
    pub read_at: i64,
    /// Marks the owner's request and the quick answer to it.
    quick: Option<u64>,
}

#[derive(Default)]
struct Chat {
    entries: Vec<Entry>,
    /// The newest row seen.
    row: i64,
}

#[derive(Default)]
pub(super) struct Index {
    pub vocab: Vocab,
    /// By conversation and by the project member who reads it. None is Anton, who sees what the owner sees.
    chats: HashMap<(String, Option<String>), Chat>,
    /// The newest row in the database, and its message.
    last: Option<(i64, String)>,
    #[cfg(test)]
    after_growth_scan: Option<fn(&Store) -> Result<()>>,
    /// Messages read from the database so far.
    pub read: usize,
    /// Reports whose origin has been read.
    pub reports: std::sync::atomic::AtomicUsize,
}

static OPEN: LazyLock<Mutex<HashMap<PathBuf, Arc<Mutex<Index>>>>> = LazyLock::new(Default::default);

pub(super) fn of(s: &Store) -> Arc<Mutex<Index>> {
    // Every database in memory has the same name.
    if s.path() == Path::new(":memory:") { return Default::default(); }
    OPEN.lock().unwrap_or_else(|e| e.into_inner()).entry(s.path().to_owned()).or_default().clone()
}

fn mark(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    // Shown with a mark that the saved answer does not have.
    crate::quick::strip_marker(text).unwrap_or(text).trim().hash(&mut hasher);
    hasher.finish()
}

const READ_AT: &str = "(SELECT MIN(COALESCE(i.delivered_at,9223372036854775807)) FROM inbox i WHERE i.message_id=m.id)";

impl Index {
    pub fn knows(&self, team: &str, member: Option<&str>) -> bool {
        self.chats.contains_key(&(team.to_owned(), member.map(str::to_owned)))
    }

    /// Messages in one conversation, oldest first.
    pub fn entries(&self, team: &str, member: Option<&str>) -> &[Entry] {
        self.chats.get(&(team.to_owned(), member.map(str::to_owned))).map_or(&[], |c| &c.entries)
    }

    /// Reads what was added to the conversations that are known.
    // ponytail: an edited message keeps its old words here until Anton restarts. Its text is always read fresh.
    pub fn refresh(&mut self, s: &Store) -> Result<()> {
        // The last row must come from the same snapshot as the scan for changed chats.
        // Otherwise a concurrent commit can move the marker past an unseen message.
        if s.conn().is_autocommit() {
            s.read_snapshot(|view| self.refresh_in_snapshot(view))
        } else {
            self.refresh_in_snapshot(s)
        }
    }

    fn refresh_in_snapshot(&mut self, s: &Store) -> Result<()> {
        if let Some((row, id)) = &self.last {
            // SQLite gives a removed last row's number to the next one.
            let same = s.conn().query_row("SELECT id FROM messages WHERE rowid=?1", [row], |r| r.get::<_, String>(0)).optional()?;
            if same.as_ref() != Some(id) { self.chats.clear(); }
        }
        if !self.chats.is_empty() {
            let there: HashSet<String> = s.conn().prepare_cached("SELECT id FROM teams")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
            self.chats.retain(|(team, _), _| there.contains(team));
        }
        let since = self.last.as_ref().filter(|_| !self.chats.is_empty()).map_or(0, |l| l.0);
        let grown: HashSet<String> = if self.chats.is_empty() { HashSet::new() } else {
            s.conn().prepare_cached("SELECT DISTINCT team_id FROM messages WHERE rowid>?1")?.query_map([since], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
        };
        #[cfg(test)]
        if let Some(write) = self.after_growth_scan.take() { write(s)?; }
        let known: Vec<_> = self.chats.keys().filter(|(team, _)| grown.contains(team)).cloned().collect();
        for (team, member) in known { self.load(s, &team, member.as_deref())?; }
        for entry in self.chats.values_mut().flat_map(|c| &mut c.entries).filter(|e| e.read_at == i64::MAX) {
            entry.read_at = s.conn().prepare_cached(&format!("SELECT {READ_AT} FROM messages m WHERE m.id=?1"))?
                .query_row([&entry.id], |r| r.get::<_, Option<i64>>(0)).optional()?.flatten().unwrap_or(entry.at);
        }
        self.last = s.conn().query_row("SELECT rowid,id FROM messages ORDER BY rowid DESC LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
        Ok(())
    }

    /// Reads one conversation, or what is new in it. Returns how many messages that was.
    pub fn load(&mut self, s: &Store, team: &str, member: Option<&str>) -> Result<usize> {
        let since = self.chats.get(&(team.to_owned(), member.map(str::to_owned))).map_or(0, |c| c.row);
        let mut query = s.conn().prepare_cached(&format!(
            "SELECT m.rowid,m.id,m.sender,m.recipient,m.text,m.created_at,{READ_AT},(SELECT reply FROM quick_replies q WHERE q.message_id=m.id) FROM messages m
             WHERE m.team_id=?1 AND m.rowid>?2 AND (?3 IS NULL AND (m.recipient=?4 OR m.sender IN (?4,?5,?6,?7)) OR ?3 IS NOT NULL AND (m.sender=?3 OR m.recipient IN (?3,?8)))
             ORDER BY m.created_at DESC,m.rowid DESC LIMIT ?9"))?;
        let mut rows = query.query(params![team, since, member, USER, RESULT, DISCORD, REQUEST, EVERYONE, MAX_MESSAGES as i64])?;
        let mut added = Vec::new();
        while let Some(r) = rows.next()? {
            let m = crate::model::Message { id: r.get(1)?, team_id: team.to_owned(), from: r.get(2)?, to: r.get(3)?, text: r.get(4)?, created_at: r.get(5)? };
            let who = if m.from == USER { Who::Owner } else if m.from == RESULT { Who::Report } else if m.from == DISCORD || m.from == REQUEST { Who::Elsewhere }
                else if m.to == USER { Who::Answer } else { Who::Other };
            let origin = if who == Who::Report { self.reports.fetch_add(1, std::sync::atomic::Ordering::Relaxed); super::recall::origin(s, &m.text) } else { None };
            let instant = super::recall::status_reply(s, &m)?;
            let hidden = m.from == DISCORD || instant || crate::claude_import::is_history(&m) || who == Who::Owner && crate::level0::recognize(&m.text).is_some() || text::secret(&m.text);
            let quick = match who { Who::Owner => r.get::<_, Option<String>>(7)?.as_deref().map(mark), Who::Answer => Some(mark(&m.text)), _ => None };
            let read_at: Option<i64> = r.get(6)?;
            added.push(Entry {
                row: r.get(0)?, at: m.created_at, who, hidden, instant, reminder: crate::reminders::is_reminder(&m), unsent: read_at.is_none(), origin, named: crate::adaptive::names_restricted(&m.text), limit: who == Who::Owner && super::instruct::limits(&m.text), words: if hidden { Box::default() } else { self.vocab.read(&m.text) },
                read_at: read_at.unwrap_or(m.created_at), quick, id: m.id,
            });
        }
        let count = added.len();
        self.read += count;
        let chat = self.chats.entry((team.to_owned(), member.map(str::to_owned))).or_default();
        chat.row = added.iter().map(|e| e.row).fold(chat.row, i64::max);
        chat.entries.extend(added);
        chat.entries.sort_by_key(|e| (e.at, e.row));
        let extra = chat.entries.len().saturating_sub(MAX_MESSAGES);
        chat.entries.drain(..extra);
        Ok(count)
    }
}

#[test]
fn refresh_keeps_a_message_committed_after_the_growth_scan() -> Result<()> {
    use crate::assistant::{ensure, ID, NAME};

    let dir = tempfile::tempdir()?;
    let mut s = Store::open(&dir.path().join("index.db"))?;
    ensure(&mut s, dir.path())?;
    s.post_display_message(ID, USER, NAME, "First message")?;
    let mut index = Index::default();
    index.load(&s, ID, None)?;
    index.refresh(&s)?;

    // A separate WAL writer commits while the reader is refreshing a known chat.
    index.after_growth_scan = Some(|reader| {
        let writer = Store::open(reader.path())?;
        writer.post_display_message_as("during".into(), ID, USER, NAME, "Second message")?;
        Ok(())
    });
    index.refresh(&s)?;
    assert!(s.message("during")?.is_some());
    // The following refresh must also work inside the caller's transaction.
    s.read_snapshot(|view| index.refresh(view))?;
    assert_eq!(index.entries(ID, None).iter().filter(|e| e.id == "during").count(), 1);
    Ok(())
}

/// What an answer in a conversation is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum About {
    /// The request at this place in the list.
    Request(usize),
    /// Something that may not be repeated here, so the answer may not either.
    Withheld,
    /// Not known.
    Unknown,
}

/// One message, for following who answered what.
pub(super) struct Step {
    pub kind: Kind,
    pub at: i64,
    pub read_at: i64,
    /// May not be repeated to the reader.
    pub withheld: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind { Message, Answer, Aside }

/// Says for each message whether it may not be repeated, and for an answer also which message it was about: the
/// last one read before it. An answer is withheld when anything read since the previous answer is, because it may
/// be about that too. `handed_out` holds the times when the conversation gave work to a folder the reader may not
/// see. Everything said in such a turn is about the folder.
pub(super) fn follow(steps: &[Step], handed_out: &[i64]) -> Vec<(bool, Option<usize>)> {
    let mut out: Vec<(bool, Option<usize>)> = steps.iter().map(|s| (s.withheld, None)).collect();
    // `last` is what was read last, and whether an answer to it is withheld.
    let (mut waiting, mut last, mut since): (Vec<usize>, (bool, Vec<usize>), i64) = (Vec::new(), (false, Vec::new()), i64::MIN);
    for (i, step) in steps.iter().enumerate() {
        match step.kind {
            Kind::Aside => {}
            Kind::Message => waiting.push(i),
            Kind::Answer => {
                let (read, unread): (Vec<usize>, Vec<usize>) = waiting.iter().partition(|w| steps[**w].read_at <= step.at);
                waiting = unread;
                let from = read.iter().map(|w| steps[*w].read_at).min().unwrap_or(since);
                let handed = handed_out.iter().any(|at| (from..=step.at).contains(at));
                if !read.is_empty() { last = (read.iter().any(|w| steps[*w].withheld), read); }
                if handed {
                    last.0 = true;
                    for w in &last.1 { out[*w].0 = true; }
                }
                (out[i].0, out[i].1) = (step.withheld || last.0, last.1.last().copied());
                since = step.at;
            }
        }
    }
    // Not answered yet, or the answer never came.
    for w in waiting { out[w].0 |= handed_out.iter().any(|at| *at >= steps[w].read_at); }
    out
}

/// A question that Anton answered himself at once, and that answer. The agent saw neither, so what it says next is
/// not about them. `unsent` tells for a message from the owner that no agent got it.
pub(super) fn aside(count: usize, instant: impl Fn(usize) -> bool, unsent: impl Fn(usize) -> bool) -> Vec<bool> {
    (0..count).map(|i| instant(i) || i + 1 < count && instant(i + 1) && unsent(i)).collect()
}

/// Follows a conversation and says for each answer which request it belongs to. When that is not clear it says so.
/// A request is only marked when it may not be repeated. `withheld` tells that about one message by itself.
pub(super) fn answers(entries: &[Entry], withheld: impl Fn(&Entry) -> bool, handed_out: &[i64]) -> Vec<About> {
    let asked: HashMap<u64, usize> = entries.iter().enumerate().filter(|(_, e)| e.who == Who::Owner).filter_map(|(at, e)| Some((e.quick?, at))).collect();
    let quick = |e: &Entry| if e.who == Who::Answer { e.quick.and_then(|q| asked.get(&q)).copied() } else { None };
    let local = aside(entries.len(), |i| entries[i].instant, |i| entries[i].who == Who::Owner && entries[i].unsent);
    let steps: Vec<Step> = entries.iter().zip(local).map(|(e, local)| Step {
        kind: if e.who == Who::Other || local || quick(e).is_some() { Kind::Aside } else if e.who == Who::Answer { Kind::Answer } else { Kind::Message },
        at: e.at, read_at: e.read_at, withheld: withheld(e),
    }).collect();
    let found = follow(&steps, handed_out);
    entries.iter().zip(&found).map(|(e, (withheld, about))| {
        let about = quick(e).or(*about);
        if *withheld || quick(e).is_some_and(|at| found[at].0) { About::Withheld }
        else if let Some(at) = about.filter(|at| entries[*at].who == Who::Owner && !e.reminder) { About::Request(at) }
        else { About::Unknown }
    }).collect()
}
