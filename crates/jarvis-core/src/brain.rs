//! What Anton brings to a turn besides the message itself: earlier work on the same subject, what the
//! owner has taught him, and a summary when a conversation continues in a new session.
//!
//! Memory is read locally. The optional sentence encoder also runs locally. Each part
//! is bounded. A failure leaves the turn without that part and never stops it.
//!
//! Who may read what: the main chat reads the owner's conversations and the projects its service is allowed to
//! see. A thread in a project folder reads that folder, and a project member that project only, never the owner's
//! conversations with Anton.
use crate::model::{Member, Message};
use crate::store::Store;
use anyhow::Result;

pub mod continuity;
mod index;
mod instruct;
#[cfg(all(feature = "semantic-memory", target_os = "windows", target_arch = "x86_64"))]
pub mod local_memory;
pub mod map;
mod recall;
#[cfg(all(feature = "semantic-memory", target_os = "windows", target_arch = "x86_64"))]
mod semantic;
pub mod taught;
pub(crate) mod text;

#[cfg(all(feature = "semantic-memory", target_os = "windows", target_arch = "x86_64"))]
pub(crate) use semantic::local_model_path;
#[cfg(all(feature = "semantic-memory", target_os = "windows", target_arch = "x86_64"))]
pub use semantic::{semantic_files_present, verify_semantic_model};
#[cfg(all(feature = "voice-memory-tests", windows, target_arch = "x86_64"))]
pub use semantic::test_encoder;

pub(crate) use crate::assistant::is_direct as direct;
pub(crate) use recall::{limits, readable, search, search_schema, withheld, SEARCH};

pub(crate) struct Turn<'a> {
    pub inbox: &'a [Message],
    /// The provider session continues, so its earlier messages are already known.
    pub resuming: bool,
    /// Text from another part of Anton that already explains why the session is new.
    pub handoff: Option<&'a str>,
    /// The owner's switch for what Anton has learned. It covers lessons, earlier work and summaries.
    pub learned: bool,
}

/// Text to put before the message. Learns from the message first, so a correction counts at once.
pub(crate) fn before_message(s: &Store, member: &Member, turn: Turn) -> String {
    fn part<T: Default>(member: &Member, name: &str, result: Result<T>) -> T {
        result.unwrap_or_else(|error| {
            eprintln!("Memory for {}, {name}: {error:#}", member.name);
            T::default()
        })
    }
    if !turn.learned { return String::new(); }
    let since = turn.resuming.then(|| last_turn(s, member));
    let mut parts = Vec::new();
    if !turn.resuming && !turn.handoff.is_some_and(|h| h.contains(continuity::OPENING)) {
        let ids: Vec<String> = turn.inbox.iter().map(|m| m.id.clone()).collect();
        parts.push(part(member, "summary", continuity::summary(s, member, &ids)));
    }
    // Judge the last answer and learn first, so a correction counts at once.
    part(member, "corrections", taught::observe(s, member, turn.inbox));
    let topic: String = turn.inbox.iter().map(|m| format!("{}\n", m.text)).collect::<String>().chars().take(4_000).collect();
    let (rules, mut sent) = part(member, "rules", taught::rules(s, member, since, &topic));
    parts.push(rules);
    let mut given = Given::read(s, member, &turn);
    // A change to Anton never takes in text from outside it, not even as earlier work.
    let builds_anton = s.team(&member.team_id).map_or(true, |team| crate::selfbuild::is_builders(&team));
    let earlier = if builds_anton { Default::default() } else { part(member, "recall", recall::section(s, member, turn.inbox, turn.resuming, &given.earlier)) };
    parts.push(earlier.text);
    given.now = earlier.shown;
    part(member, "what was shown", given.save(s, member, turn.resuming));
    sent.extend(earlier.lessons.into_iter().map(|id| (id, true)));
    part(member, "lesson use", taught::used(s, member, turn.inbox, &sent));
    parts.retain(|p| !p.trim().is_empty());
    parts.join("\n\n")
}

/// What this provider session has been given, so nothing is repeated. A retried turn may not have reached the
/// service the first time, so it gets the same again.
struct Given {
    inbox: Vec<String>,
    earlier: recall::Given,
    now: Vec<String>,
}

impl Given {
    const KEEP: usize = 500;

    fn key(member: &Member) -> String {
        format!("recall_shown:{}", member.id)
    }

    fn read(s: &Store, member: &Member, turn: &Turn) -> Given {
        let inbox: Vec<String> = turn.inbox.iter().map(|m| m.id.clone()).collect();
        let saved = s.get_meta(&Given::key(member)).filter(|_| turn.resuming).unwrap_or_default();
        let (before, last, earlier): (Vec<String>, Vec<String>, Vec<String>) = serde_json::from_str(&saved).unwrap_or_default();
        let retried = before.iter().any(|id| inbox.contains(id));
        Given { inbox, earlier: earlier.into_iter().chain(last.into_iter().filter(|_| !retried)).collect(), now: Vec::new() }
    }

    fn save(self, s: &Store, member: &Member, resuming: bool) -> Result<()> {
        if self.now.is_empty() && (resuming || s.get_meta(&Given::key(member)).is_none()) { return Ok(()); }
        // ponytail: past this many passages in one session an old one may be shown again.
        let earlier: Vec<_> = self.earlier.into_iter().take(Given::KEEP).collect();
        s.retry_write(|| s.set_meta(&Given::key(member), &serde_json::to_string(&(&self.inbox, &self.now, &earlier))?))
    }
}

/// When this member's last finished turn started. Lessons changed after that are new to its session.
fn last_turn(s: &Store, member: &Member) -> i64 {
    s.conn().query_row("SELECT COALESCE(MAX(started_at),0) FROM org_runs WHERE team_id=?1 AND member=?2 AND status='completed'",
        [&member.team_id, &member.name], |r| r.get(0)).unwrap_or(0)
}

#[cfg(test)]
mod eval;
