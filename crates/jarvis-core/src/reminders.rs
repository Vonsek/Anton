//! One-time reminders. Anton's own loop delivers them, so none of them needs a model or holds a conversation.

use crate::assistant::{is_direct, ID, NAME};
use crate::model::{new_id, now_ms, Message, USER};
use crate::prefs::Prefs;
use crate::service_rules::Access;
use crate::store::Store;
use anyhow::{anyhow, bail, ensure, Result};
use chrono::{DateTime, Datelike, Days, Local, LocalResult, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::{json, Value};

const TEXT: usize = 500;
const MOST: i64 = 200;
const MINUTE: i64 = 60_000;
const DAY: i64 = 24 * 60 * MINUTE;
/// Delivered ones stay for a while, so that "remind me again in ten minutes" can be understood.
const KEEP: i64 = 7 * DAY;
/// Anton's loop can be this slow without anything being wrong.
const LATE: i64 = 2 * MINUTE;
const FORMS: &str = "Write `at` as \"08:00\", \"today 17:30\", \"tomorrow 08:00\", \"monday 08:00\" or \"2027-01-31 08:00\", in this computer's local time.";

/// A reminder answers nothing, so its message has an id of its own. Whoever looks for Anton's answer passes over it.
const MARK: &str = "reminder-";

pub fn is_reminder(message: &Message) -> bool {
    message.id.starts_with(MARK)
}

/// What `notify_owner` says has one too.
pub(crate) const NOTICE: &str = "notice-";

/// Sent to be noticed, so it is shown by itself, and the phone gets every word.
pub fn is_notice(message: &Message) -> bool {
    is_reminder(message) || message.id.starts_with(NOTICE)
}

pub(crate) fn handles(name: &str) -> bool {
    matches!(name, "remind_owner" | "reminders")
}

pub(crate) fn schemas() -> Vec<Value> {
    vec![
        json!({"name":"remind_owner","description":"Remind the owner once at a time, or set a timer. Anton delivers it in this conversation by himself, also while you work and after a restart. Never wait with sleep or a background command instead. Repeat the exact day and time from the result to the owner. Reminders that repeat, such as every Monday, are not possible yet: say so, and offer the next one.",
            "inputSchema":{"type":"object","properties":{
                "text":{"type":"string","description":"What to remind of, in the owner's language, such as \"Ta ut pizzan\"."},
                "in_minutes":{"type":"number","description":"For \"in 20 minutes\" and timers."},
                "at":{"type":"string","description":"For a time of day. \"08:00\" is the next time the clock shows that. Also \"today 17:30\", \"tomorrow 08:00\", \"monday 08:00\" and \"2027-01-31 08:00\". Local time."}},
                "required":["text"]}}),
        json!({"name":"reminders","description":"The owner's reminders: those that wait, and those delivered in the last week. `remove` takes one away. To move or repeat one, remove it if it still waits and set a new one.",
            "inputSchema":{"type":"object","properties":{"remove":{"type":"string","description":"The id of a reminder that waits."}}}}),
    ]
}

/// A time on the owner's clock. When the clocks go forward, a time that never comes is the same time an hour later.
fn on_clock<Z: TimeZone>(zone: &Z, day: NaiveDate, time: NaiveTime, now: &DateTime<Z>) -> Option<DateTime<Z>> {
    let wall: NaiveDateTime = day.and_time(time);
    match zone.from_local_datetime(&wall) {
        LocalResult::Single(at) => Some(at),
        // The hour that comes twice in autumn: the first one that is still ahead.
        LocalResult::Ambiguous(first, second) => Some(if first > *now { first } else { second }),
        LocalResult::None => zone.from_local_datetime(&(wall + chrono::Duration::hours(1))).earliest(),
    }
}

fn when<Z: TimeZone>(at: &str, now: &DateTime<Z>) -> Result<DateTime<Z>> {
    let at = at.trim().to_lowercase();
    // The form with a T between day and time is common in programs.
    let at = match at.split_once('t') {
        Some((day, time)) if day.starts_with(|c: char| c.is_ascii_digit()) => format!("{day} {time}"),
        _ => at,
    };
    let (day, time) = match at.rsplit_once(char::is_whitespace) { Some((day, time)) => (day.trim(), time), None => ("", at.as_str()) };
    let time = NaiveTime::parse_from_str(time, "%H:%M").or_else(|_| NaiveTime::parse_from_str(time, "%H:%M:%S")).map_err(|_| anyhow!(FORMS))?;
    let (zone, today) = (now.timezone(), now.date_naive());
    let on = |days: u64| today.checked_add_days(Days::new(days)).and_then(|day| on_clock(&zone, day, time, now));
    let found = match day {
        "" => on(0).filter(|t| t > now).or_else(|| on(1)),
        "today" => on(0),
        "tomorrow" => on(1),
        day => match day.parse::<chrono::Weekday>() {
            Ok(wanted) => {
                let ahead = (7 + wanted.num_days_from_monday() - today.weekday().num_days_from_monday()) % 7;
                on(ahead.into()).filter(|t| t > now).or_else(|| on(ahead as u64 + 7))
            }
            Err(_) => on_clock(&zone, NaiveDate::parse_from_str(day, "%Y-%m-%d").map_err(|_| anyhow!(FORMS))?, time, now),
        },
    };
    let found = found.ok_or_else(|| anyhow!(FORMS))?;
    ensure!(found > *now, "That time has passed. Nothing was set.");
    Ok(found)
}

fn local(ms: i64) -> Result<DateTime<Local>> {
    Local.timestamp_millis_opt(ms).single().ok_or_else(|| anyhow!("Invalid time"))
}

fn exact(ms: i64) -> Result<String> {
    Ok(local(ms)?.format("%A %Y-%m-%d %H:%M").to_string())
}

pub(crate) fn call(store: &Store, access: &Access, chat: &str, name: &str, args: &Value) -> Result<String> {
    call_at(store, access, chat, name, args, now_ms())
}

fn call_at(store: &Store, access: &Access, chat: &str, name: &str, args: &Value, now: i64) -> Result<String> {
    ensure!(is_direct(chat), "Only Anton's own conversations can remind the owner");
    if name == "reminders" {
        return match args["remove"].as_str().map(str::trim).filter(|id| !id.is_empty()) {
            Some(id) => {
                ensure!(known(store, access, chat, now)?.iter().any(|r| r.id == id && r.delivered.is_none()), "No reminder with that id waits.");
                let gone = store.retry_write(|| Ok(store.conn().execute("DELETE FROM reminders WHERE id=?1 AND delivered IS NULL", [id])?))?;
                ensure!(gone == 1, "No reminder with that id waits.");
                Ok("Removed.".into())
            }
            None => list(known(store, access, chat, now)?, now),
        };
    }
    let text = args["text"].as_str().unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
    ensure!(!text.is_empty() && text.chars().count() <= TEXT, "`text` is required, at most {TEXT} characters");
    let number = |v: &Value| v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()));
    let at = args["at"].as_str().map(str::trim).filter(|at| !at.is_empty());
    let minutes = number(&args["in_minutes"]);
    let due = match (minutes, at) {
        (Some(minutes), None) => {
            ensure!(minutes > 0.0 && minutes <= 366.0 * 24.0 * 60.0, "`in_minutes` is above 0 and at most a year. Use `at` for later.");
            now + (minutes * MINUTE as f64) as i64
        }
        (None, Some(at)) => when(at, &local(now)?).map_err(|e| anyhow!("{e:#} It is {} now.", exact(now).unwrap_or_default()))?.timestamp_millis(),
        _ => bail!("Give either `in_minutes` or `at`. {FORMS}"),
    };
    let earlier = store.retry_write(|| {
        let tx = Transaction::new_unchecked(store.conn(), TransactionBehavior::Immediate)?;
        // A turn that is tried again asks for the same thing once more. "In 20 minutes" is then later by the clock.
        let earlier: Option<i64> = tx.query_row("SELECT due FROM reminders WHERE delivered IS NULL AND team_id=?1 AND text=?2
                AND (ABS(due-?3)<?4 OR (?5 AND ABS((due-asked)-(?3-?6))<1000)) ORDER BY due LIMIT 1",
            params![chat, text, due, MINUTE, minutes.is_some(), now], |r| r.get(0)).optional()?;
        if earlier.is_some() { return Ok(earlier); }
        let waiting: i64 = tx.query_row("SELECT COUNT(*) FROM reminders WHERE delivered IS NULL", [], |r| r.get(0))?;
        ensure!(waiting < MOST, "{MOST} reminders wait already. Remove some first.");
        tx.execute("INSERT INTO reminders(id,team_id,text,asked,due) VALUES(?1,?2,?3,?4,?5)", params![new_id(), chat, text, now, due])?;
        tx.commit()?;
        Ok(None)
    })?;
    let prefs = Prefs::load(store);
    let phone = if prefs.phone_push && !prefs.phone_topic.trim().is_empty() { "The phone gets a notice too." } else { "Notices to the phone are off, so it shows only in Anton." };
    Ok(format!("{} for {}, local time. Tell the owner that exact day and time. {phone} If Anton is closed then, it comes when he starts again. It is {} now.",
        if earlier.is_some() { "The same reminder already waits, and no new one was set. To move it, remove it first. It is set" } else { "The reminder is set" },
        exact(earlier.unwrap_or(due))?, exact(now)?))
}

struct Reminder { id: String, chat: String, text: String, due: i64, delivered: Option<i64> }

/// What a conversation may see. A thread has its own. The main chat has all of them, except from
/// where the owner never lets its service work.
fn known(store: &Store, access: &Access, chat: &str, now: i64) -> Result<Vec<Reminder>> {
    let mut rows = store.conn().prepare("SELECT id,team_id,text,due,delivered FROM reminders
        WHERE (delivered IS NULL OR delivered>?1) AND (?2=?3 OR team_id=?2) ORDER BY delivered IS NOT NULL, due")?;
    let mut rows = rows.query_map(params![now - KEEP, chat, ID], |r| Ok(Reminder { id: r.get(0)?, chat: r.get(1)?, text: r.get(2)?, due: r.get(3)?, delivered: r.get(4)? }))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    rows.retain(|r| match store.team(&r.chat) { Ok(team) => access.check(&team), Err(_) => access.check_gone("") }.is_ok());
    Ok(rows)
}

fn list(rows: Vec<Reminder>, now: i64) -> Result<String> {
    let mut out = format!("It is {} now, local time.", exact(now)?);
    if rows.is_empty() { out.push_str(" No reminders."); }
    for Reminder { id, text, due, delivered, .. } in rows {
        out.push_str(&match delivered {
            None => format!("\n- {id} | waits for {} | {text}", exact(due)?),
            Some(at) => format!("\n- delivered {} | {text}", exact(at)?),
        });
    }
    Ok(out)
}

/// Shows what is due. One that came due while Anton was closed says when it should have come.
pub(crate) fn deliver(store: &Store, now: i64) -> Result<usize> {
    let due = "SELECT id,team_id,text,due FROM reminders WHERE delivered IS NULL AND due<=?1 ORDER BY due";
    let any: bool = store.conn().query_row(&format!("SELECT EXISTS({due})"), [now], |r| r.get(0))?;
    if !any { return Ok(0); }
    let swedish = Prefs::load(store).ui_language == "sv";
    store.retry_write(|| {
        let tx = Transaction::new_unchecked(store.conn(), TransactionBehavior::Immediate)?;
        let rows = tx.prepare(due)?.query_map([now], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (n, (id, chat, text, due)) in rows.iter().enumerate() {
            let mut text = format!("{} {text}", if swedish { "Påminnelse:" } else { "Reminder:" });
            if now - due > LATE {
                let at = local(*due)?;
                let at = at.format(if at.date_naive() == local(now)?.date_naive() { "%H:%M" } else { "%Y-%m-%d %H:%M" });
                text.push_str(&if swedish { format!("\n\nDen skulle ha kommit {at}.") } else { format!("\n\nIt was due {at}.") });
            }
            // A conversation that is gone or put away shows nothing, so the main one takes over.
            let chat = if store.team(chat).is_ok() && !crate::threads::archived(store, chat) { chat.as_str() } else { ID };
            // Not `post_display_message`: that would end the answer Anton is writing right now.
            store.insert_display_message(&Message {
                id: format!("{MARK}{}", new_id()), team_id: chat.into(), from: NAME.into(), to: USER.into(), text, created_at: now_ms() + n as i64,
            })?;
            tx.execute("UPDATE reminders SET delivered=?2 WHERE id=?1", params![id, now])?;
        }
        tx.execute("DELETE FROM reminders WHERE delivered<?1", [now - KEEP])?;
        tx.commit()?;
        Ok(rows.len())
    })
}

#[cfg(test)]
mod tests;
