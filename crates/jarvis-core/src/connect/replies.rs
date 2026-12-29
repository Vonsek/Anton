//! Match replies to the exact notification or message the phone sent.

use super::{agent, NTFY};
use crate::model::RunStatus;
use crate::store::Store;
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// Only a cursor may produce a query value for the next poll.
pub struct PhoneSince(String);

#[derive(Debug, PartialEq)]
pub(super) struct Stamp {
    second: i64,
    id: Option<String>,
}

pub struct PhonePoll {
    rows: Vec<(Stamp, String)>,
}

impl PhonePoll {
    pub fn parse(text: &str) -> Self {
        Self { rows: parse_ntfy(text) }
    }
}

pub fn phone_replies(topic: &str, since: PhoneSince) -> Result<PhonePoll> {
    if topic.trim().is_empty() {
        return Ok(PhonePoll { rows: Vec::new() });
    }
    let url = format!("{NTFY}/{topic}-svar/json?poll=1&since={}", since.0);
    // Transport errors may contain the private topic URL.
    let response = agent().get(&url).call().map_err(|error| match error {
        ureq::Error::Status(code, _) => anyhow!("Phone replies unavailable (HTTP {code})."),
        _ => anyhow!("Could not reach the phone reply service."),
    })?;
    let text = response.into_string().map_err(|_| anyhow!("Could not read the phone replies."))?;
    Ok(PhonePoll::parse(&text))
}

pub(super) fn parse_ntfy(text: &str) -> Vec<(Stamp, String)> {
    text.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|v| v["event"] == "message")
        .filter_map(|v| {
            let second = v["time"].as_i64()?;
            let id = v["id"].as_str().filter(|id| !id.trim().is_empty()).map(str::to_owned);
            let text = v["message"].as_str()?.trim();
            (!text.is_empty()).then(|| (Stamp { second, id }, text.to_owned()))
        })
        .collect()
}

/// The place where the next start goes on reading.
const SAVED: &str = "phone_cursor";
/// The longest way back at a start, in seconds. The service keeps messages for as long.
const REACH: i64 = 12 * 3600;

/// Only retain identities at the open second. Older seconds are closed,
/// so replaying a cached page cannot repeat a command.
#[derive(Clone, Serialize, Deserialize)]
pub struct PhoneReplyCursor {
    topic: String,
    /// Counts the replies, so that an older place never replaces a newer one.
    taken: u64,
    /// A button that was pressed before this start must not decide anything now.
    #[serde(skip)]
    buttons_from: i64,
    second: i64,
    ids: HashSet<String>,
    legacy: HashMap<String, usize>,
    last_id: Option<String>,
}

impl PhoneReplyCursor {
    pub fn new(second: i64) -> Self {
        Self {
            topic: String::new(), taken: 0, buttons_from: second,
            second, ids: HashSet::new(), legacy: HashMap::new(), last_id: None,
        }
    }

    /// A channel that is read from now on, also if it was read before.
    pub fn begin(s: &Store, topic: &str, now: i64) -> Self {
        let taken = Self::saved(s).map_or(0, |saved| saved.taken + 1);
        Self { topic: topic.to_owned(), taken, ..Self::new(now) }
    }

    /// Goes on where the last start of Anton stopped, so that nothing the owner wrote meanwhile is
    /// missed and nothing is taken twice.
    pub fn open(s: &Store, topic: &str, now: i64) -> Self {
        let Some(saved) = Self::saved(s).filter(|saved| saved.topic == topic) else { return Self::begin(s, topic, now) };
        let earliest = now - REACH;
        let place = if saved.second < earliest { Self { topic: saved.topic, taken: saved.taken, ..Self::new(earliest) } } else { saved };
        Self { buttons_from: now, ..place }
    }

    fn saved(s: &Store) -> Option<Self> {
        serde_json::from_str(&s.get_meta(SAVED)?).ok()
    }

    fn is_saved(&self, s: &Store) -> bool {
        Self::saved(s).is_some_and(|saved| saved.topic == self.topic && saved.taken >= self.taken)
    }

    /// Saves the place when nothing that he wrote is on its way. The first place counts too, or the
    /// next start would begin from its own time. Never waits for the database.
    pub fn keep(&self, s: &Store) -> Result<()> {
        if self.is_saved(s) { return Ok(()); }
        s.try_write_now(|| self.save(s)).map(drop)
    }

    /// Part of the write that keeps what the owner wrote.
    pub(crate) fn save(&self, s: &Store) -> Result<()> {
        if self.is_saved(s) { return Ok(()); }
        s.set_meta(SAVED, &serde_json::to_string(self)?)
    }

    pub fn since(&self) -> PhoneSince {
        // Prefer a server message ID. For older payloads, deliberately overlap
        // the boundary instead of asking for the next whole second.
        if self.legacy.is_empty() {
            if let Some(id) = self.last_id.as_ref().filter(|id| {
                id.len() == 12 && id.bytes().all(|b| b.is_ascii_alphanumeric())
                    && id.bytes().any(|b| b.is_ascii_alphabetic())
            }) {
                return PhoneSince(id.clone());
            }
        }
        PhoneSince(self.second.saturating_sub(1).max(0).to_string())
    }

    /// What is new, each with the place right after it.
    pub fn take(&mut self, mut poll: PhonePoll) -> Vec<(PhoneReply, PhoneReplyCursor)> {
        // Drain each poll in chronological order, preserving ties in wire order.
        poll.rows.sort_by_key(|(stamp, _)| stamp.second);
        let mut counts = HashMap::<&str, usize>::new();
        let mut replies = Vec::new();
        for (stamp, text) in &poll.rows {
            if stamp.second < self.second {
                continue;
            }
            if stamp.second > self.second {
                self.second = stamp.second;
                self.ids.clear();
                self.legacy.clear();
                self.last_id = None;
                counts.clear();
            }
            if let Some(id) = &stamp.id {
                if !self.ids.insert(id.clone()) {
                    continue;
                }
                self.last_id = Some(id.clone());
            } else {
                // In a legacy replay with no IDs, the only observable evidence
                // of a second identical message is one more copy in the poll.
                let count = counts.entry(text.as_str()).or_default();
                *count += 1;
                if self.legacy.get(text).is_some_and(|seen| *seen >= *count) {
                    continue;
                }
                self.legacy.insert(text.clone(), *count);
            }
            self.taken += 1;
            let reply = parse_reply(text);
            if stamp.second >= self.buttons_from || matches!(reply, PhoneReply::Say(_)) {
                replies.push((reply, self.clone()));
            }
        }
        replies
    }
}

#[derive(Debug, PartialEq)]
pub struct PhoneRetry {
    pub member: String,
    pub status: RunStatus,
    pub updated_at: i64,
}

impl PhoneRetry {
    pub fn button(member: &str, paused: bool, updated_at: i64) -> String {
        let status = if paused { RunStatus::Paused } else { RunStatus::Error };
        format!("retry:{}:{updated_at}:{member}", status.as_str())
    }

    fn parse(payload: &str) -> Option<Self> {
        let mut fields = payload.splitn(3, ':');
        let status = RunStatus::parse(fields.next()?);
        let updated_at = fields.next()?.parse::<i64>().ok()?;
        let member = fields.next()?.trim();
        if !matches!(status, RunStatus::Error | RunStatus::Paused)
            || updated_at <= 0 || member.is_empty() || member.chars().any(char::is_control)
        {
            return None;
        }
        Some(Self { member: member.to_owned(), status, updated_at })
    }
}

/// What a reply from the phone means.
#[derive(Debug, PartialEq)]
pub enum PhoneReply {
    Allow(String),
    Deny(String),
    Retry(PhoneRetry),
    /// An older notification cannot identify which interruption it refers to.
    ExpiredRetry,
    Say(String),
}

pub fn parse_reply(text: &str) -> PhoneReply {
    let t = text.trim();
    if let Some(id) = t.strip_prefix("allow:") {
        PhoneReply::Allow(id.trim().to_owned())
    } else if let Some(id) = t.strip_prefix("deny:") {
        PhoneReply::Deny(id.trim().to_owned())
    } else if let Some(body) = t.strip_prefix("retry:") {
        PhoneRetry::parse(body).map_or(PhoneReply::ExpiredRetry, PhoneReply::Retry)
    } else {
        PhoneReply::Say(t.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl PhoneReplyCursor {
        fn accept(&mut self, poll: PhonePoll) -> Vec<PhoneReply> {
            self.take(poll).into_iter().map(|(reply, _)| reply).collect()
        }
    }

    #[test]
    fn what_he_wrote_while_anton_was_closed_is_read_once_and_old_buttons_do_nothing() {
        let s = Store::open_in_memory().unwrap();
        let page = |rows: &[(&str, i64, &str)]| PhonePoll {
            rows: rows.iter().map(|(id, second, text)| (Stamp { second: *second, id: Some(id.to_string()) }, text.to_string())).collect(),
        };
        let say = |text: &str| PhoneReply::Say(text.into());
        let mut cursor = PhoneReplyCursor::open(&s, "home", 100_000);
        assert!(cursor.accept(page(&[("a", 99_999, "before the first time")])).is_empty());
        cursor.keep(&s).unwrap();
        let (_, place) = cursor.take(page(&[("b", 100_010, "one")])).pop().unwrap();
        place.save(&s).unwrap();

        let rows = [("b", 100_010, "one"), ("c", 100_010, "two"), ("d", 100_500, "allow:old"), ("e", 100_600, "three"), ("f", 101_000, "deny:new")];
        let mut cursor = PhoneReplyCursor::open(&s, "home", 101_000);
        let taken = cursor.take(page(&rows));
        assert_eq!(taken.iter().map(|(reply, _)| reply).collect::<Vec<_>>(),
            [&say("two"), &say("three"), &PhoneReply::Deny("new".into())]);
        // The second one was saved first.
        taken[1].1.save(&s).unwrap();
        taken[0].1.save(&s).unwrap();
        assert!(PhoneReplyCursor::open(&s, "home", 101_001).accept(page(&rows[..4])).is_empty(), "taken twice");

        // Closed for thirteen hours.
        let late = 101_000 + 13 * 3600;
        let rows = [("g", 102_000, "too old"), ("h", 101_000 + 2 * 3600, "in time")];
        assert_eq!(PhoneReplyCursor::open(&s, "home", late).accept(page(&rows)), [say("in time")]);
        assert!(PhoneReplyCursor::open(&s, "another channel", late).accept(page(&rows)).is_empty());

        // He turned the phone off and on again, and wants nothing from the time between.
        PhoneReplyCursor::begin(&s, "home", late).keep(&s).unwrap();
        assert!(PhoneReplyCursor::open(&s, "home", late + 1).accept(page(&rows)).is_empty());
    }

    #[test]
    fn phone_replies_keep_ties_and_reject_replayed_events_across_polls() {
        let mut cursor = PhoneReplyCursor::new(100);
        let first = PhonePoll::parse(
            r#"{"event":"message","id":"a00000000001","time":100,"message":"again"}
{"event":"message","id":"b00000000002","time":100,"message":"again"}
{"event":"message","id":"a00000000001","time":100,"message":"again"}"#,
        );
        assert_eq!(cursor.accept(first), [PhoneReply::Say("again".into()), PhoneReply::Say("again".into())]);
        assert_eq!(cursor.since().0, "b00000000002");
        let later = r#"{"event":"message","id":"b00000000002","time":100,"message":"again"}
{"event":"message","id":"c00000000003","time":100,"message":"allow:token"}"#;
        assert_eq!(cursor.accept(PhonePoll::parse(later)), [PhoneReply::Allow("token".into())]);
        assert!(cursor.accept(PhonePoll::parse(later)).is_empty());
        assert_eq!(cursor.since().0, "c00000000003");
    }

    #[test]
    fn phone_replies_skip_old_pages_and_keep_only_the_open_second() {
        let mut cursor = PhoneReplyCursor::new(100);
        let page = r#"{"event":"message","id":"later","time":103,"message":"deny:b"}
{"event":"message","id":"old","time":99,"message":"allow:ignored"}
{"event":"message","id":"earlier","time":101,"message":"allow:a"}"#;
        assert_eq!(cursor.accept(PhonePoll::parse(page)),
            [PhoneReply::Allow("a".into()), PhoneReply::Deny("b".into())]);
        assert_eq!(cursor.ids.len(), 1);
        assert!(cursor.accept(PhonePoll::parse(page)).is_empty());
    }

    #[test]
    fn phone_replies_support_legacy_polls_without_message_ids() {
        let mut cursor = PhoneReplyCursor::new(12);
        let row = r#"{"event":"message","time":12,"message":"repeat"}"#;
        let extras = r#"{"event":"open","id":"ignored"}
invalid
{"event":"message","time":12,"message":" "}
{"event":"message","id":"","time":12,"message":"different"}"#;
        assert_eq!(cursor.accept(PhonePoll::parse(row)), [PhoneReply::Say("repeat".into())]);
        assert_eq!(cursor.since().0, "11");
        let page = format!("{row}\n{extras}\n{row}");
        assert_eq!(cursor.accept(PhonePoll::parse(&page)), [
            PhoneReply::Say("different".into()), PhoneReply::Say("repeat".into()),
        ]);
        assert!(cursor.accept(PhonePoll::parse(&page)).is_empty());
        assert!(cursor.accept(PhonePoll::parse(row)).is_empty());
        let next = r#"{"event":"message","time":13,"message":"repeat"}"#;
        assert_eq!(cursor.accept(PhonePoll::parse(next)), [PhoneReply::Say("repeat".into())]);
    }

    #[test]
    fn phone_replies_bind_the_retry_to_status_member_and_millisecond() {
        for (paused, status) in [(true, RunStatus::Paused), (false, RunStatus::Error)] {
            let at = 1_776_000_000_123;
            assert_eq!(parse_reply(&PhoneRetry::button("worker:1", paused, at)),
                PhoneReply::Retry(PhoneRetry {
                    member: "worker:1".to_owned(), status, updated_at: at,
                }));
        }
        assert_eq!(parse_reply("retry:worker"), PhoneReply::ExpiredRetry);
    }
}
