//! Match replies to the exact notification or message the phone sent.

use super::{agent, NTFY};
use crate::model::RunStatus;
use anyhow::{anyhow, Result};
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

/// Only retain identities at the open second. Older seconds are closed,
/// so replaying a cached page cannot repeat a command.
pub struct PhoneReplyCursor {
    second: i64,
    ids: HashSet<String>,
    legacy: HashMap<String, usize>,
    last_id: Option<String>,
}

impl PhoneReplyCursor {
    pub fn new(second: i64) -> Self {
        Self { second, ids: HashSet::new(), legacy: HashMap::new(), last_id: None }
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

    pub fn accept(&mut self, mut poll: PhonePoll) -> Vec<PhoneReply> {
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
            replies.push(parse_reply(text));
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
