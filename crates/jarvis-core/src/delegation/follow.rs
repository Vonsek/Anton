//! Every request that Anton gives to a project gets an answer, also when the lead forgets to report.
//! The lead's last answer is used once the team is quiet. A request that nobody works on is shown to
//! the owner, who can ask again or end it.
use super::{can_auto_start, is_owner_stopped, result_id, start_key, REQUEST, RESULT};
use crate::assistant::{is_direct, NAME};
use crate::model::*;
use crate::store::Store;
use crate::threads;
use anyhow::{ensure, Result};
use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};

/// Nobody has worked on the request for this long.
pub const QUIET_MS: i64 = 3 * 3_600_000;
const NOTICE: &str = "unanswered-";
/// The same ceiling as a report from the lead.
const ANSWER: usize = 3000;

/// What has happened to one request so far. Kept until it is settled, also over a restart.
#[derive(Default, Serialize, Deserialize)]
struct Progress {
    /// The lead's latest answer that was not a reply to the owner.
    #[serde(default)]
    answer: String,
    #[serde(default)]
    reminded: bool,
    /// When the owner asked again.
    #[serde(default)]
    asked_at: i64,
    /// How many times the owner has been told.
    #[serde(default)]
    told: u32,
    /// The answer went back without a report, so a real report may still follow it.
    #[serde(default)]
    settled: bool,
}

struct Open {
    id: String,
    team: String,
    project: String,
    created_at: i64,
}

fn key(request: &str) -> String {
    format!("anton_follow:{request}")
}

fn progress(store: &Store, request: &str) -> Option<Progress> {
    store.get_meta(&key(request)).and_then(|raw| serde_json::from_str(&raw).ok())
}

fn save(store: &Store, request: &str, progress: &Progress) -> Result<()> {
    store.set_meta(&key(request), &serde_json::to_string(progress)?)
}

/// Requests without a result, oldest first. Briefs to Anton's own threads are followed in `threads`.
fn open(store: &Store, team: Option<&str>) -> Result<Vec<Open>> {
    // The index `messages_requests` is only used when the sender stands in the text, and the
    // plus keeps SQLite from reading all messages in order instead.
    let mut st = store.conn().prepare_cached(&format!(
        "SELECT m.id, m.team_id, t.name, m.created_at FROM messages m JOIN teams t ON t.id=m.team_id
         WHERE m.sender='{REQUEST}' AND (?1 IS NULL OR m.team_id=?1)
           AND NOT EXISTS(SELECT 1 FROM messages r WHERE r.id='result-'||m.id AND r.sender=?2)
         ORDER BY +m.rowid",
    ))?;
    let rows = st.query_map(params![team, RESULT], |r| {
        Ok(Open { id: r.get(0)?, team: r.get(1)?, project: r.get(2)?, created_at: r.get(3)? })
    })?;
    let all = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(all.into_iter().filter(|r| !is_direct(&r.team)).collect())
}

fn delivered(store: &Store, request: &str) -> Result<bool> {
    Ok(store.conn().query_row(
        "SELECT EXISTS(SELECT 1 FROM inbox WHERE message_id=?1 AND delivered_at IS NOT NULL)", [request], |r| r.get(0),
    )?)
}

/// The answer goes back as the result, and says that it is not a report.
fn settle(store: &Store, request: &Open, mut progress: Progress) -> Result<()> {
    let tx = Transaction::new_unchecked(store.conn(), TransactionBehavior::Immediate)?;
    let left = store.tasks(&request.team)?.iter().filter(|t| t.status != TaskStatus::Done).count();
    let mut body = format!(
        "Project: {}. Request: {}.\nThe lead did not report this itself. Nobody in the team is working on it now, \
         and {left} tasks on its board are not done. Check before you call it finished.\n{}\n\nThe lead's last answer:\n",
        request.project, request.id, super::board(store, &request.team, request.created_at)?
    );
    let answer: String = progress.answer.chars().take(ANSWER).collect();
    body.push_str(if answer.is_empty() { "(no written answer)" } else { &answer });
    let chat = threads::origin(store, &request.id)?;
    threads::deliver(store, &chat, &result_id(&request.id), RESULT, &body)?;
    progress.settled = true;
    progress.answer.clear();
    save(store, &request.id, &progress)?;
    tx.commit()?;
    Ok(())
}

/// The lead has finished a turn on `read`. `quiet` is true when nothing else happens in the team.
pub(crate) fn lead_finished(store: &Store, team: &str, read: &[String], reply: Option<&str>, quiet: bool) -> Result<()> {
    let requests = open(store, Some(team))?;
    if requests.is_empty() {
        return Ok(());
    }
    // An answer to the owner's own question is not an answer to Anton.
    let mut from_team = false;
    for id in read {
        let sender: Option<String> = store.conn()
            .query_row("SELECT sender FROM messages WHERE id=?1", [id], |r| r.get(0)).optional()?;
        from_team |= sender.is_some_and(|s| s != USER);
    }
    if !from_team {
        return Ok(());
    }
    let answer = reply.map(str::trim).unwrap_or_default();
    let own = requests.iter().any(|r| read.contains(&r.id));
    for request in requests {
        // The answer to one request says nothing about the others.
        if own && !read.contains(&request.id) {
            continue;
        }
        // Requests from before this was followed are left to `overdue`.
        let known = progress(store, &request.id);
        if known.is_none() && !read.contains(&request.id) {
            continue;
        }
        let mut progress = known.unwrap_or_default();
        if !answer.is_empty() {
            progress.answer = answer.chars().take(ANSWER).collect();
        }
        if quiet && !answer.is_empty() {
            settle(store, &request, progress)?;
        } else {
            save(store, &request.id, &progress)?;
        }
    }
    Ok(())
}

fn remind(store: &Store, request: &Open) -> Result<()> {
    let lead = store.lead(&request.team)?;
    let text = format!(
        "Request {} from Anton has no result yet, and nobody in the team is working. Send what is verified, \
         or what blocks it, with report_to_anton and request={}.", request.id, request.id
    );
    let note = store.post_display_message(&request.team, crate::monitor::ACTOR, &lead.name, &text)?;
    store.conn().execute("INSERT INTO inbox(message_id,member_id,delivered_at) VALUES(?1,?2,NULL)", params![note.id, lead.id])?;
    Ok(())
}

/// The whole team is quiet and the lead can work. Remind it once, then use its last answer.
pub(crate) fn team_is_quiet(store: &Store, team: &str) -> Result<()> {
    for request in open(store, Some(team))? {
        let Some(mut progress) = progress(store, &request.id) else { continue };
        if !delivered(store, &request.id)? {
            continue;
        }
        if progress.reminded {
            settle(store, &request, progress)?;
            continue;
        }
        progress.reminded = true;
        let tx = Transaction::new_unchecked(store.conn(), TransactionBehavior::Immediate)?;
        remind(store, &request)?;
        save(store, &request.id, &progress)?;
        tx.commit()?;
    }
    Ok(())
}

/// Tell the owner about requests that nobody has worked on for hours, whatever the reason is.
pub fn overdue(store: &Store, now: i64, busy: impl Fn(&str) -> Result<bool>) -> Result<()> {
    for request in open(store, None)? {
        let mut progress = progress(store, &request.id).unwrap_or_default();
        let worked: Option<i64> = store.conn().query_row(
            "SELECT MAX(COALESCE(ended_at,started_at)) FROM org_runs WHERE team_id=?1", [&request.team], |r| r.get(0),
        )?;
        let last = request.created_at.max(progress.asked_at).max(worked.unwrap_or(0));
        if now - last < QUIET_MS || is_owner_stopped(store, &request.team) || busy(&request.team)? {
            continue;
        }
        // Once, and once more after each time the owner asks again.
        if progress.told > 0 && progress.asked_at == 0 {
            continue;
        }
        progress.told += 1;
        progress.asked_at = 0;
        let hours = (now - last) / 3_600_000;
        let text = format!(
            "{} har inte svarat på ett uppdrag från mig, och ingen där har arbetat på {hours} timmar. \
             Vill du att jag frågar igen eller avslutar uppdraget?", request.project
        );
        let tx = Transaction::new_unchecked(store.conn(), TransactionBehavior::Immediate)?;
        store.insert_display_message(&Message {
            id: format!("{NOTICE}{}-{}", request.id, progress.told),
            team_id: threads::origin(store, &request.id)?,
            from: NAME.into(), to: USER.into(), text, created_at: now,
        })?;
        save(store, &request.id, &progress)?;
        tx.commit()?;
    }
    Ok(())
}

/// The request that a message in Anton's chat asks the owner about, while it still has no answer.
pub fn asked_about(store: &Store, message: &str) -> Result<Option<String>> {
    let Some((request, told)) = message.strip_prefix(NOTICE).and_then(|rest| rest.rsplit_once('-')) else { return Ok(None) };
    let waits = progress(store, request).is_some_and(|p| p.asked_at == 0 && !p.settled && p.told.to_string() == told);
    let open: bool = store.conn().query_row(
        "SELECT EXISTS(SELECT 1 FROM messages WHERE id=?1) AND NOT EXISTS(SELECT 1 FROM messages WHERE id=?2)",
        params![request, result_id(request)], |r| r.get(0),
    )?;
    Ok((waits && open).then(|| request.to_owned()))
}

fn find(store: &Store, request: &str) -> Result<Open> {
    let found = open(store, None)?.into_iter().find(|r| r.id == request);
    ensure!(found.is_some(), "Uppdraget har redan fått ett svar");
    Ok(found.unwrap())
}

/// Who should answer the request, while it still has no answer.
pub(crate) fn lead_of(store: &Store, request: &str) -> Result<Member> {
    store.lead(&find(store, request)?.team)
}

/// The owner wants an answer. This also starts a team that is not running.
pub(crate) fn ask_again(store: &Store, request: &str) -> Result<()> {
    let tx = Transaction::new_unchecked(store.conn(), TransactionBehavior::Immediate)?;
    let open = find(store, request)?;
    let mut progress = progress(store, request).unwrap_or_default();
    progress.reminded = true;
    progress.asked_at = now_ms();
    let lead = store.lead(&open.team)?;
    let held = store.held_inputs(&lead.id)?;
    if held.iter().any(|id| id == request) {
        // The turn was cut off. The request itself goes back, and the lead checks what was done.
        store.requeue(&lead.id, &held)?;
    } else if delivered(store, request)? {
        remind(store, &open)?;
    }
    save(store, request, &progress)?;
    if can_auto_start(store, &open.team)? {
        store.set_meta(&start_key(&open.team), &open.team)?;
    }
    tx.commit()?;
    Ok(())
}

/// The owner ends the request. Anton is told, so a thread that waited for it can go on.
pub fn end(store: &Store, request: &str) -> Result<()> {
    let tx = Transaction::new_unchecked(store.conn(), TransactionBehavior::Immediate)?;
    let open = find(store, request)?;
    let chat = threads::origin(store, request)?;
    let body = format!("Project: {}. Request: {request}.\nThe owner ended this request without a result. Do not send it again.", open.project);
    threads::deliver(store, &chat, &result_id(request), RESULT, &body)?;
    // Nobody begins it or goes on with it after this. A turn that runs now is left alone.
    for m in store.members(&open.team)? {
        tx.execute(
            "UPDATE inbox SET delivered_at=?3 WHERE member_id=?1 AND message_id=?2 AND delivered_at IS NULL",
            params![m.id, request, crate::model::now_ms()],
        )?;
        crate::supervisor::recover::drop_request(store, &m.id, request)?;
    }
    tx.commit()?;
    Ok(())
}

/// The id for a report from the lead. A request that was settled without one can get one real report.
pub(super) fn report_id(store: &Store, request: &str) -> String {
    if progress(store, request).is_some_and(|p| p.settled) { format!("report-{request}") } else { result_id(request) }
}

#[cfg(test)]
mod tests;
