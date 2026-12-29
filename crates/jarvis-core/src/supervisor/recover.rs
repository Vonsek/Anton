//! An agent that stopped with an error goes on by itself when the error can pass. Otherwise the
//! owner is told once, and a team member's work goes to somebody else.
//!
//! Limits, and the first silence, go on in `limit_wait`. Every other error comes here, so there is
//! one place that decides whether a failed agent may start again.
use super::*;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

/// How long an agent waits after its first, second, ... failure in a row.
const WAITS: [i64; 5] = [2_000, 30_000, 3 * 60_000, 15 * 60_000, 60 * 60_000];
/// Between two agents that start again, so a returning network does not start all of them at once.
const SPACING_MS: i64 = 5_000;
/// More than one pass of the scheduler takes. A failure further ahead was noted before the clock was set back.
const CLOCK_MS: i64 = 60_000;
/// An agent that stopped because the disk was full waits for this much free space.
const ROOM_GB: f64 = 2.0;
/// Added to the stored error of an agent that goes on by itself.
pub(super) const AGAIN: &str = " (Anton tries again by itself)";
/// The error of a turn that was running when Anton stopped.
pub(super) const CUT_OFF: &str = "[interrupted] En tidigare körning avbröts.";

/// What an agent that the owner stopped shows.
pub(super) const STOPPED: &str = "Stoppad av dig";

/// (language, Swedish text) to the owner's language. The desktop app has the catalog.
pub static TRANSLATE: OnceLock<fn(&str, &str) -> String> = OnceLock::new();

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Cause {
    Overload,
    Network,
    /// The program ended without saying why.
    Crash,
    /// An unknown error before any work was done.
    Unknown,
    Context,
    /// The saved conversation cannot be opened.
    Session,
    SignIn,
    Program,
    Permission,
    Disk,
    Model,
    /// Anton's own rule or budget. The text says what to change.
    Rule,
    /// Something was done, and what it was or why it stopped is not known.
    Unclear,
    /// Anton ended during the turn.
    CutOff,
}

impl Cause {
    /// The same for every agent on the service, so another member would stop too.
    fn shared(self) -> bool {
        use Cause::*;
        matches!(self, Overload | Network | SignIn | Program | Disk | Model | Rule)
    }
}

/// What the owner has heard: the conversation, the service, the cause and, for a rule, which one.
pub(super) type Problem = (String, Provider, Cause, String);

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Facts {
    /// The turn had begun to work.
    pub(super) partial: bool,
    /// Part of the output is lost, or the service went silent for a second time.
    pub(super) unclear: bool,
    /// The program ended with a failure and reported no error of its own.
    pub(super) crashed: bool,
    pub(super) resumed: bool,
}

/// Saved as "<time of the failure>:<this>", so waiting survives a restart of Anton.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Record {
    cause: Cause,
    /// Failures in a row.
    n: usize,
    /// The agent goes on by itself.
    again: bool,
    /// A new conversation has been tried.
    fresh: bool,
    told: bool,
    moved: bool,
    /// The owner has heard that the agent waits for room on the disk.
    #[serde(default)]
    wait_told: bool,
}

fn key(member: &str) -> String {
    format!("anton_retry:{member}")
}

fn load(s: &Store, member: &str) -> Option<(i64, Record)> {
    let raw = s.get_meta(&key(member))?;
    let (at, record) = raw.split_once(':')?;
    Some((at.parse().ok()?, serde_json::from_str(record).ok()?))
}

fn save(s: &Store, member: &str, at: i64, record: &Record) -> Result<()> {
    s.set_meta(&key(member), &format!("{at}:{}", serde_json::to_string(record)?))
}

/// A turn that went on after it was cut off was cut off as well. It may be what ends Anton, so
/// only the owner starts it again, also when something waits behind it.
pub(super) fn cut_off_twice(s: &Store, member: &str) -> bool {
    load(s, member).is_some_and(|(_, r)| r.cause == Cause::CutOff && !r.again)
}

/// The agent works again, or the owner has taken over.
pub(super) fn forget(s: &Store, member: &str) -> Result<()> {
    s.retry_write(|| {
        s.conn().execute("DELETE FROM meta WHERE key=?1", [key(member)])?;
        Ok(())
    })
}

fn stop_key(member: &str) -> String {
    format!("stopped_after:{member}")
}

/// Remembers the last message in the team before the owner's stop. The order of the messages tells what is
/// older, since the clock can have been corrected. `at` is when he clicked, and what he wrote after that is newer.
pub(super) fn mark_stop(s: &Store, member: &str, at: i64) -> Result<()> {
    s.conn().execute(
        "INSERT OR REPLACE INTO meta(key,value) SELECT ?1,(SELECT COALESCE(MAX(x.rowid),0) FROM messages x
         WHERE x.team_id=m.team_id AND NOT (x.created_at>?3 AND x.created_at<=?4)) FROM members m WHERE m.id=?2",
        rusqlite::params![stop_key(member), member, at, now_ms()])?;
    Ok(())
}

/// The owner wants the stopped work after all, so what waited behind it counts again.
pub(super) fn forget_stop(s: &Store, member: &str) -> Result<()> {
    s.conn().execute("DELETE FROM meta WHERE key=?1", [stop_key(member)])?;
    Ok(())
}

fn stopped_after(s: &Store, m: &Member) -> Option<i64> {
    if m.is_lead { return None; }
    s.get_meta(&stop_key(&m.id))?.parse().ok()
}

/// The message is older than the owner's stop of this agent, and he has not asked it to go on.
pub(crate) fn is_before_stop(s: &Store, m: &Member, message: &str) -> Result<bool> {
    let Some(last) = stopped_after(s, m) else { return Ok(false) };
    Ok(s.conn().prepare_cached("SELECT 1 FROM messages WHERE id=?1 AND rowid<=?2")?.exists(rusqlite::params![message, last])?)
}

/// What this agent was asked for before the owner stopped it, when newer orders wait as well.
pub(super) fn before_stop(s: &Store, m: &Member, inbox: &[Message]) -> Result<HashSet<String>> {
    let mut older = HashSet::new();
    for x in inbox {
        if is_before_stop(s, m, &x.id)? { older.insert(x.id.clone()); }
    }
    if older.len() == inbox.len() { older.clear(); }
    Ok(older)
}

/// Each sentence by itself. The mark in "1.7" does not end one.
fn sentences(text: &str) -> Vec<String> {
    let (mut all, mut ended) = (vec![String::new()], false);
    for c in text.chars() {
        if c == '\n' || ended && c.is_whitespace() { all.push(String::new()); }
        ended = matches!(c, '?' | '!' | '.');
        all.last_mut().unwrap().push(c);
    }
    all.iter().map(|part| part.trim().to_owned()).filter(|part| part.contains(char::is_alphanumeric)).collect()
}

/// "Can you draw the coast?" and "When the map is ready, draw the coast." look like questions, but are orders.
fn is_request(text: &str) -> bool {
    let text = text.to_lowercase();
    let text = ["hej anton", "hej", "anton"].iter().find_map(|name| text.strip_prefix(name)).unwrap_or(&text).trim_start_matches([',', '!', ' ']);
    let later = ["när ", "så fort ", "when ", "as soon as "].iter().any(|word| text.starts_with(word));
    if later && text.contains(',') && !text.ends_with('?') { return true; }
    let Some(rest) = ["kan du ", "kan ni ", "vill du ", "can you ", "could you "].iter().find_map(|ask| text.strip_prefix(ask)) else { return false };
    !["säga ", "berätta ", "visa ", "kolla ", "se ", "tell ", "say ", "show ", "check ", "see ",
        "ge ", "bli ", "svara ", "give ", "be "].iter().any(|word| rest.starts_with(word))
}

/// The owner has written to the lead since he stopped this agent, the lead has read that and passed on
/// new orders, and they have now come to this agent, from the lead or from a colleague who works on
/// them. The lead cannot end a pause for the others, so this does, as a start with a brief does. What
/// Anton or the lead writes by itself never counts, and neither does a question that Anton answers
/// himself or an order that the owner left for the night. An agent that he stopped by itself stays,
/// and so does one that waits for an account.
pub(super) fn ends_with_new_orders(s: &Store, m: &Member, rt: &MemberRuntime) -> Result<bool> {
    if rt.status != RunStatus::Paused || rt.activity != STOPPED { return Ok(false); }
    let Some(own) = stopped_after(s, m) else { return Ok(false) };
    // He can have stopped the others again since, and that calls off what they were told in between. One
    // that he stopped by itself says nothing about the rest.
    let last: Option<i64> = s.conn().prepare_cached(
        "SELECT MAX(CAST(x.value AS INTEGER)) FROM members c JOIN meta x ON x.key='stopped_after:'||c.id
         WHERE c.team_id=?1 AND NOT EXISTS(SELECT 1 FROM meta a WHERE a.key='agent_state:'||c.id AND a.value='stopped_by_owner')",
    )?.query_row([&m.team_id], |r| r.get(0))?;
    let last = own.max(last.unwrap_or(own));
    let passed_on: Vec<(String, String)> = s.conn().prepare_cached(
        "SELECT x.text,l.name FROM messages x JOIN members l ON l.team_id=x.team_id AND l.is_lead=1
         JOIN inbox i ON i.message_id=x.id AND i.member_id=l.id
         WHERE x.team_id=?1 AND x.sender=?2 AND x.rowid>?3 AND EXISTS(
           SELECT 1 FROM messages p JOIN inbox r ON r.message_id=p.id
           JOIN messages w ON w.team_id=p.team_id AND w.rowid>=p.rowid
           JOIN members c ON c.team_id=w.team_id AND c.name=w.sender
           JOIN inbox o ON o.message_id=w.id AND o.member_id=?4 AND o.delivered_at IS NULL
           WHERE p.team_id=x.team_id AND p.sender=l.name AND p.rowid>x.rowid AND p.created_at>=i.delivered_at)",
    )?.query_map(rusqlite::params![m.team_id, USER, last, m.id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    // "How is it going? Draw the coast instead." is an order too.
    let asks = |text: &str, lead: &str| sentences(text).iter().all(|text| crate::quick::is_ping_or_greeting(text)
        || crate::level0::recognize(text).is_some()
        || !is_request(text) && crate::quick::is_quick_question(USER, lead, lead, text) && crate::quick::is_status_question(text));
    if !passed_on.iter().any(|(text, lead)| !text.starts_with(crate::workday::ORDER) && !asks(text, lead)) { return Ok(false); }
    s.write(|| {
        let now = s.runtime(&m.id);
        // A stop in the meantime wins.
        if (now.status, now.updated_at) != (rt.status, rt.updated_at) { return Ok(false); }
        if !s.held_inputs(&m.id)?.is_empty() {
            s.add_log(&m.team_id, &m.name, LogKind::System, "Släppte arbetet som du stoppade, eftersom ledaren har gett nya order efter ditt meddelande")?;
        }
        drop_held(s, &m.id)?;
        s.update_runtime(&m.id, |r| (r.status, r.activity, r.last_error) = (RunStatus::Idle, "Redo".into(), None))?;
        Ok(true)
    })
}

/// The work that was cut off is over, so nothing goes on with it, now or after a restart.
pub(crate) fn drop_held(s: &Store, member: &str) -> Result<()> {
    s.conn().execute(
        "DELETE FROM meta WHERE key IN ('interrupted:'||?1,'anton_retry:'||?1,'limit_held:'||?1)", [member],
    )?;
    Ok(())
}

/// The owner ended one of the messages that a turn was cut off with. The rest can still go on.
pub(crate) fn drop_request(s: &Store, member: &str, request: &str) -> Result<()> {
    let mut held = s.held_inputs(member)?;
    if !held.iter().any(|id| id == request) {
        return Ok(());
    }
    held.retain(|id| id != request);
    if !held.is_empty() {
        limit_wait::narrow(s, member, &held)?;
        return s.set_meta(&format!("interrupted:{member}"), &serde_json::to_string(&held)?);
    }
    drop_held(s, member)?;
    s.update_runtime(member, |r| if r.status == RunStatus::Error {
        (r.status, r.last_error) = (RunStatus::Idle, None);
    })?;
    Ok(())
}

/// A private interruption needs the owner's attention even when newer input
/// prevents the original request from being dismissed.
pub fn is_private_interruption(team_id: &str, rt: &MemberRuntime) -> bool {
    crate::assistant::is_direct(team_id) && rt.status == RunStatus::Error
        && rt.last_error.as_deref().is_some_and(|why| why == CUT_OFF || why.strip_prefix(INTERRUPTED) == Some(leftovers::STOPPED))
}

/// The single owner message behind a private retry card. A new message can arrive
/// without changing the error's timestamp, so a matching runtime alone is not enough.
pub fn dismissible_request(s: &Store, member_id: &str) -> Result<Option<Message>> {
    let rt = s.runtime(member_id);
    // A disk stop also needs review in its chat, but only a lost turn can be dismissed.
    if rt.status != RunStatus::Error || rt.last_error.as_deref() != Some(CUT_OFF) || rt.pid.is_some() {
        return Ok(None);
    }
    let m = s.member(member_id)?;
    if !crate::assistant::is_direct(&m.team_id) || m.name != crate::assistant::NAME
        || crate::threads::has_brief(s, &m.team_id)? || crate::delegation::is_owner_stopped(s, &m.team_id)
        || crate::control::state(s, member_id)? != "active" || update::goes_on(s, &m)
        || !waits_for_owner(s, &m)? || s.running_turn(member_id)?.is_some() || !s.pending_inbox(member_id)?.is_empty()
    {
        return Ok(None);
    }
    let held = s.held_inputs(member_id)?;
    let [id] = held.as_slice() else { return Ok(None) };
    Ok(s.message(id)?.filter(|x| x.team_id == m.team_id && x.from == USER && x.to == m.name))
}

/// The agent stopped with an error and goes on by itself.
pub(crate) fn waits(s: &Store, member: &str) -> Result<bool> {
    Ok(load(s, member).is_some_and(|(_, r)| r.again) && has_work(s, member)?)
}

/// The next attempt starts a new conversation because the saved one could not be opened.
pub(super) fn could_not_open(s: &Store, member: &str) -> bool {
    load(s, member).is_some_and(|(_, r)| r.cause == Cause::Session)
}

/// Anton was closed, crashed or lost the thread that read the turn, so its end was never saved.
/// The turn may have acted, so it is not started again as if it were new. In a project it goes on
/// once by itself, because the owner cannot judge what an agent was told to do. In his own chats
/// he is asked. The next turn gets its messages through the guarded prompt, together with what
/// else waits or is on its way (`more`). True when there was such a turn and nothing else starts
/// the team.
pub(super) fn keep_lost_turn(s: &Store, m: &Member, more: bool) -> Result<bool> {
    let Some(ids) = s.running_turn(&m.id)? else { return Ok(false) };
    if s.running_turn_is_old(&m.id)? {
        s.drop_running_turn(&m.id)?;
        return Ok(false);
    }
    if update::goes_on(s, m) {
        // Queued before the scheduler can give the agent anything else. The note comes later.
        s.write(|| {
            queue_again(s, &m.id, &ids)?;
            // It can have been a retry. The update does not make it wait for the next one.
            forget(s, &m.id)
        })?;
        return Ok(false);
    }
    cut_off(s, m, &ids, more)?;
    Ok(true)
}

/// Some services get their prompt as an argument, so the messages are held before the program
/// exists. When Anton ended just then, there is no turn and no error to show for them. An update
/// has its own rule for that, and what an older failure held has a record. True when there were
/// such messages.
pub(super) fn keep_lost_start(s: &Store, m: &Member) -> Result<bool> {
    let ids = s.held_inputs(&m.id)?;
    if ids.is_empty() || s.running_turn(&m.id)?.is_some() || s.runtime(&m.id).status.halted() || !s.pending_inbox(&m.id)?.is_empty()
        || load(s, &m.id).is_some() || limit_wait::waits(s, &m.id)?
        || crate::delegation::is_owner_stopped(s, &m.team_id) || update::goes_on(s, m) {
        return Ok(false);
    }
    cut_off(s, m, &ids, false)?;
    Ok(true)
}

fn cut_off(s: &Store, m: &Member, ids: &[String], more: bool) -> Result<()> {
    s.write(|| {
        let own_chat = crate::assistant::is_direct(&m.team_id);
        if more || own_chat && !s.pending_inbox(&m.id)?.is_empty() {
            return queue_again(s, &m.id, ids);
        }
        s.fail_turn(&m.id, ids, CUT_OFF, true)?;
        // In a chat it can have been a retry, and the next one is still allowed.
        let again = if own_chat { waits(s, &m.id)? } else { note(s, &m.id, CUT_OFF, Facts::default(), now_ms())?.again };
        if again {
            s.update_runtime_quietly(&m.id, |rt| rt.last_error = Some(format!("{CUT_OFF}{AGAIN}")))?;
        }
        Ok(())
    })
}

/// The next turn gets these messages through the guarded prompt, together with what else waits.
pub(super) fn queue_again(s: &Store, member: &str, ids: &[String]) -> Result<()> {
    hold(s, member, ids)?;
    s.requeue(member, ids)
}

/// Keeps what a turn was given until the owner goes on with it, or sends something new.
pub(super) fn hold(s: &Store, member: &str, ids: &[String]) -> Result<()> {
    s.set_meta(&format!("interrupted:{member}"), &serde_json::to_string(ids)?)?;
    s.end_running_turn(member, ids)
}

/// The agent stands still, and new work from others does not start it either.
pub(crate) fn waits_for_owner(s: &Store, m: &Member) -> Result<bool> {
    let rt = s.runtime(&m.id);
    Ok(match rt.status {
        RunStatus::Paused => true,
        RunStatus::Error => !(stopped_by_budget(&rt) || waits(s, &m.id)? || limit_wait::waits(s, &m.id)?
            || accounts::continues_by_itself(s, m, &rt)),
        _ => false,
    })
}

/// The agent stands still with work that was cut off, by an error or by the owner's Stop. Its
/// team has to run before the owner can see that and go on with it.
pub(crate) fn stands(s: &Store, member: &str) -> Result<bool> {
    Ok(s.runtime(member).status.halted() && !s.held_inputs(member)?.is_empty())
}

/// The agent would have read what waits by itself, for example when there is quota again. An update
/// is not counted, because it takes back its own teams.
pub(super) fn reads_on(s: &Store, m: &Member) -> Result<bool> {
    let rt = s.runtime(&m.id);
    Ok((!rt.status.halted() || stopped_by_budget(&rt))
        && !s.get_meta(RELAUNCH_KEY).is_some_and(|plan| plan.contains(&m.team_id))
        && crate::control::state(s, &m.id)? == "active"
        && !s.pending_inbox(&m.id)?.is_empty())
}

/// The owner's Stop came when there was nothing to stop, or just after the answer. The pause stands,
/// and there is nothing to go on with.
pub fn nothing_left(s: &Store, rt: &MemberRuntime) -> bool {
    rt.status == RunStatus::Paused && rt.activity == STOPPED && !has_work(s, &rt.member_id).unwrap_or(true)
}

pub(super) fn has_work(s: &Store, member: &str) -> Result<bool> {
    Ok(!s.held_inputs(member)?.is_empty() || !s.pending_inbox(member)?.is_empty())
}

/// The messages of the turn that was cut off, in their old place among the new ones.
pub(super) fn add_held(inbox: &mut Vec<Message>, held: Option<&[Message]>) {
    for message in held.unwrap_or_default() {
        if !inbox.iter().any(|x| x.id == message.id) {
            inbox.push(message.clone());
        }
    }
    inbox.sort_by_key(|x| x.created_at);
}

/// The team starts. True when the member still waits to go on by itself.
pub(super) fn relaunched(s: &Store, member: &str, by_owner: bool) -> Result<bool> {
    let Some((at, mut r)) = load(s, member) else { return Ok(false) };
    if by_owner {
        if !r.again || s.held_inputs(member)?.is_empty() {
            forget(s, member)?;
            return Ok(false);
        }
        // The owner does not want to wait, but the guarded prompt still needs the cut-off request.
        save(s, member, 0, &r)?;
    } else if r.again && !has_work(s, member)? {
        forget(s, member)?;
        return Ok(false);
    } else if !r.again {
        // A new start is a new chance. What the owner has heard is not repeated.
        (r.n, r.fresh) = (0, false);
        save(s, member, at, &r)?;
    }
    Ok(r.again)
}

fn cause_of(why: &str, facts: Facts) -> Cause {
    let l = why.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| l.contains(w));
    let code = |codes: &[&str]| l.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| codes.contains(&w));
    // A program that ended without a reason only leaves the last line of its log. Words that can be
    // about anything say nothing there.
    let said = !facts.crashed;
    if why.starts_with(CUT_OFF) {
        Cause::CutOff
    } else if facts.unclear {
        Cause::Unclear
    } else if accounts::passes(why) {
        // `accounts` follows the limits of a subscription. This one belongs to a key.
        Cause::Overload
    } else if accounts::needs_owner(why) || has(&["månadsbudgeten", "qa-a1 använder"]) {
        Cause::Rule
    } else if is_context_overflow(why) {
        Cause::Context
    } else if is_unsupported_model_error(why) || has(&["issue with the selected model", "model not found", "unknown model", "invalid model", "no such model"]) {
        Cause::Model
    } else if has(&["no conversation found", "conversation not found", "session not found", "thread not found", "no rollout found"]) {
        Cause::Session
    } else if accounts::is_sign_in_error(why) || said && code(&["401"]) || has(&["not logged in", "not signed in", "login required", "run /login", "unauthorized", "authentication", "invalid api key",
        "token has expired", "token_expired", "token revoked", "token has been revoked", "has been disabled"]) {
        Cause::SignIn
    } else if has(&["inte installerat", "program not found", "kunde inte starta"]) && has(&["inte installerat", "not found", "(os error 2)", "(os error 3)"]) {
        Cause::Program
    } else if has(&["no space left", "not enough space", "disk is full", "disk full", "enospc", "(os error 112)"]) {
        Cause::Disk
    } else if has(&["permission denied", "access is denied", "åtkomst nekad", "(os error 5)", "eacces", "eperm"]) {
        Cause::Permission
    } else if said && code(&["502", "503", "504"]) || code(&["529"]) || has(&["overloaded", "at capacity", "server_error", "internal server error", "service unavailable", "bad gateway", "api error: 5"]) {
        Cause::Overload
    } else if has(&["econnrefused", "econnreset", "enotfound", "etimedout", "getaddrinfo", "connection re", "connection error", "connection closed",
        "error sending request", "stream disconnected", "unable to connect", "failed to connect", "socket hang up", "fetch failed", "could not resolve",
        "timed out"]) || said && has(&["network", "dns", "timeout"]) {
        Cause::Network
    } else if facts.crashed {
        Cause::Crash
    } else if facts.partial {
        Cause::Unclear
    } else {
        Cause::Unknown
    }
}

/// Decides what happens after a failure, and stores it.
fn note(s: &Store, member: &str, why: &str, facts: Facts, now: i64) -> Result<Record> {
    let before = load(s, member).map(|(_, r)| r);
    let cause = cause_of(why, facts);
    let n = before.as_ref().map_or(0, |r| r.n) + 1;
    let tried_fresh = before.as_ref().is_some_and(|r| r.fresh);
    let new_talk = !tried_fresh && match cause {
        Cause::Context => facts.resumed || facts.partial,
        Cause::Session => true,
        _ => false,
    };
    let tries = match cause {
        Cause::Overload | Cause::Network | Cause::Disk => WAITS.len(),
        Cause::Crash | Cause::Unknown => 3,
        // Not twice in a row, but it may follow another error.
        Cause::CutOff if before.as_ref().is_none_or(|r| r.cause != Cause::CutOff) => WAITS.len(),
        _ if new_talk => WAITS.len(),
        _ => 0,
    };
    let known = before.filter(|r| r.cause == cause);
    let record = Record {
        cause, n, again: n <= tries, fresh: tried_fresh || new_talk,
        told: known.as_ref().is_some_and(|r| r.told), moved: known.as_ref().is_some_and(|r| r.moved),
        wait_told: known.is_some_and(|r| r.wait_told),
    };
    save(s, member, now, &record)?;
    Ok(record)
}

/// Takes the permission to start again, right before the start. None when somebody stopped the
/// agent meanwhile. Otherwise the reason for the run ledger.
pub(super) fn claim(s: &Store, m: &Member, held: &[String]) -> Result<Option<String>> {
    let tx = rusqlite::Transaction::new_unchecked(s.conn(), rusqlite::TransactionBehavior::Immediate)?;
    let Some((_, r)) = load(s, &m.id).filter(|(_, r)| r.again) else { return Ok(None) };
    if s.runtime(&m.id).status != RunStatus::Error || !crate::delegation::can_auto_start(s, &m.team_id)?
        || crate::control::state(s, &m.id)? != "active" {
        return Ok(None);
    }
    s.requeue(&m.id, held)?;
    tx.commit()?;
    Ok(Some(format!("retry:{}", format!("{:?}", r.cause).to_lowercase())))
}

/// A stored error in plain Swedish when it belongs to this module.
pub(super) fn plain(raw: &str) -> Option<String> {
    if let Some(why) = raw.strip_suffix(AGAIN) {
        let (check, why) = match why.strip_prefix(INTERRUPTED) {
            Some(why) => (" och kontrollerar först vad som redan är gjort", why),
            None => ("", why),
        };
        let reason = match cause_of(why, Facts::default()) {
            _ if raw.starts_with(CUT_OFF) => "Arbetet avbröts.".into(),
            Cause::Overload if !accounts::passes(why) => "Tjänsten är överbelastad.".into(),
            _ => humanize_error(why),
        };
        return Some(format!("Anton försöker igen av sig själv{check}. Orsak: {reason}"));
    }
    Some(match cause_of(raw, Facts { crashed: raw.starts_with("Avslutades med kod"), ..Default::default() }) {
        Cause::Crash => "Programmet avslutades oväntat.",
        Cause::Context => "Konversationen blev för lång för modellen. Starta en ny konversation.",
        Cause::Session => "Den sparade konversationen gick inte att öppna.",
        Cause::Program => "Hittar inte programmet. Installera det under Inställningar, Tjänster.",
        Cause::Permission => "Windows nekade åtkomst till en fil eller mapp. Kontrollera att Anton får använda den.",
        Cause::Disk => "Disken är full. Frigör utrymme.",
        Cause::Network => "Ingen kontakt med tjänsten. Kolla nätverket.",
        Cause::Model => "Kontot kan inte använda modellen. Välj en annan modell för agenten.",
        _ => return None,
    }.into())
}

/// The conversation where the owner hears about a team's agents.
pub(super) fn owner_chat(s: &Store, team: &Team) -> Result<String> {
    let chat = if crate::assistant::is_direct(&team.id) { team.id.clone() } else { crate::threads::origin_of_team(s, &team.id)? };
    Ok(if s.workspace(&chat)?.is_some() { chat } else { team.id.clone() })
}

/// A sentence in the owner's language, with its parts filled in. Names and errors can contain braces,
/// so each part is filled in on its own.
pub(super) fn in_owners_language(s: &Store, text: &str, parts: &[(&str, &str)]) -> String {
    let text = TRANSLATE.get().map_or_else(|| text.to_owned(), |tr| tr(&crate::prefs::Prefs::load(s).ui_language, text));
    text.split_inclusive('}').map(|part| {
        let filled = part.strip_suffix('}').and_then(|part| part.rsplit_once('{'))
            .and_then(|(before, name)| parts.iter().find(|(part, _)| *part == name).map(|(_, value)| format!("{before}{value}")));
        filled.unwrap_or_else(|| part.to_owned())
    }).collect()
}

/// The agent waits for its next attempt, so nobody has to act.
pub fn goes_on_by_itself(error: &str) -> bool {
    error.ends_with(AGAIN)
}

impl Supervisor {
    /// End only this pending retry. The transcript and any work already performed remain.
    pub fn dismiss_interrupted(&self, member_id: &str, updated_at: i64, request_id: &str) -> Result<bool> {
        let s = self.store()?;
        s.write(|| {
            if self.is_running(member_id) || self.ends_late(member_id) || s.runtime(member_id).updated_at != updated_at
                || !dismissible_request(&s, member_id)?.is_some_and(|request| request.id == request_id)
            {
                return Ok(false);
            }
            drop_request(&s, member_id, request_id)?;
            Ok(true)
        })
    }

    /// Called for every failure that `limit_wait` and `accounts` do not follow. True when the agent
    /// goes on by itself. None when it could not be noted, so the caller has to tell about it.
    pub(super) fn note_failure(&self, s: &Store, m: &Member, why: &str, facts: Facts) -> Option<bool> {
        let record = match note(s, &m.id, why, facts, now_ms()) {
            Ok(record) => record,
            Err(e) => {
                eprintln!("Could not plan how {} goes on: {e:#}", m.name);
                return None;
            }
        };
        if record.again && matches!(record.cause, Cause::Context | Cause::Session) {
            self.inner.lock().unwrap().fresh_handoffs.insert(m.id.clone());
            // The history from Anton's own records is there after a restart too.
            if let Err(e) = accounts::leave_session(s, &m.id) {
                eprintln!("Could not leave the old conversation of {}: {e:#}", m.name);
            }
        }
        Some(record.again)
    }

    /// For a member that stands still with an error. Some when it may start again now, with the
    /// messages of the turn that was cut off.
    pub(super) fn after_failure(&self, s: &Store, team: &Team, m: &Member, rt: &MemberRuntime, now: i64) -> Result<Option<Vec<Message>>> {
        if rt.status != RunStatus::Error {
            return Ok(None);
        }
        let Some((at, mut record)) = load(s, &m.id) else { return Ok(None) };
        if !record.again {
            self.give_up(s, team, m, rt, record)?;
            return Ok(None);
        }
        let mut wait = WAITS[record.n.clamp(1, WAITS.len()) - 1];
        if let Some(disk) = (record.cause == Cause::Disk).then(|| self.full_disk(s, team, m)).flatten() {
            // Only the owner can make room, so the wait may not be silent. One message is enough.
            if !record.wait_told {
                self.tell(s, team, m, rt.last_error.as_deref().unwrap_or_default(), record.cause, Some(&disk))?;
                record.wait_told = true;
                self.keep(s, m, &record)?;
            }
            // A small disk may never have that much room, so it is tried a few times anyway. The
            // last try is saved for when there is room.
            if record.n >= WAITS.len() {
                return Ok(None);
            }
            wait = WAITS[WAITS.len() - 1];
        }
        let last = self.inner.lock().unwrap().recovered_at;
        // A failure in the future means that the clock was set back, or that it is newer than this pass.
        if (-CLOCK_MS..wait).contains(&(now - at)) || (0..SPACING_MS).contains(&(now - last)) || !crate::delegation::can_auto_start(s, &team.id)? {
            return Ok(None);
        }
        s.held_inputs(&m.id)?.iter().filter_map(|id| s.message(id).transpose()).collect::<Result<_>>().map(Some)
    }

    /// The first disk without room that the agent writes to. The project, Anton's own data and the
    /// files that the programs keep can be on different ones.
    fn full_disk(&self, s: &Store, team: &Team, m: &Member) -> Option<String> {
        #[cfg(test)]
        if let Some(gb) = self.inner.lock().unwrap().free_gb {
            return (gb < ROOM_GB).then(|| "D:".into());
        }
        let account = m.account_id.as_ref()
            .and_then(|id| s.accounts().ok()?.into_iter().find(|a| &a.id == id)).map(|a| PathBuf::from(a.config_dir));
        [PathBuf::from(&team.project_path), self.data_dir.clone(), std::env::temp_dir()].into_iter()
            .chain(dirs::home_dir()).chain(account)
            .find(|dir| crate::resources::sample_drive_free_gb(&dir.to_string_lossy()).is_some_and(|gb| gb < ROOM_GB))
            .and_then(|dir| dir.components().next().map(|drive| drive.as_os_str().to_string_lossy().into_owned()))
    }

    fn give_up(&self, s: &Store, team: &Team, m: &Member, rt: &MemberRuntime, mut record: Record) -> Result<()> {
        let raw = rt.last_error.as_deref().unwrap_or_default();
        let why = raw.strip_prefix(INTERRUPTED).unwrap_or(raw);
        let direct = crate::assistant::is_direct(&team.id);
        if !record.told {
            // The main chat tells the owner about a thread that it gave work, once per brief.
            if !crate::threads::failed(s, &team.id, why)? {
                self.tell(s, team, m, raw, record.cause, None)?;
            }
            record.told = true;
            self.keep(s, m, &record)?;
        }
        if !record.moved && !direct && !m.is_lead && crate::delegation::can_auto_start(s, &team.id)? {
            crate::monitor::stuck::hand_over(s, team, m, record.cause.shared(), why, &|id| self.is_running(id))?;
            record.moved = true;
            self.keep(s, m, &record)?;
        }
        Ok(())
    }

    /// Only while the failure is still the latest one.
    fn keep(&self, s: &Store, m: &Member, record: &Record) -> Result<()> {
        match load(s, &m.id) {
            Some((at, now)) if now.n == record.n && now.again == record.again => save(s, &m.id, at, record),
            _ => Ok(()),
        }
    }

    /// `full` is the disk that the agent waits for. Without one it has given up.
    fn tell(&self, s: &Store, team: &Team, m: &Member, raw: &str, cause: Cause, full: Option<&str>) -> Result<()> {
        let direct = crate::assistant::is_direct(&team.id);
        let chat = owner_chat(s, team)?;
        let words = |text: &str| in_owners_language(s, text, &[]);
        let mut reason: String = match cause {
            Cause::Crash => "Programmet avslutades oväntat.".into(),
            Cause::Unclear | Cause::CutOff => humanize_error(raw),
            _ => humanize_error(raw.strip_prefix(INTERRUPTED).unwrap_or(raw)),
        };
        if !reason.ends_with(['.', '!', '?', '…']) {
            reason.push('.');
        }
        // Ten agents without a sign-in are one problem for the owner. Two rules are two, and so are
        // an agent that waits and one that has given up.
        let which = if cause == Cause::Rule { reason.clone() } else { full.unwrap_or_default().to_owned() };
        let problem = (chat.clone(), m.provider, cause, which);
        if self.inner.lock().unwrap().told.contains(&problem) {
            return Ok(());
        }
        let text = if full.is_some() {
            "Disken {disk} är nästan full, så arbetet här väntar. Frigör utrymme så att minst {gb} GB är ledigt. Sedan fortsätter Anton av sig själv."
        } else if direct {
            "Arbetet här har stannat och kan inte fortsätta av sig själv. {reason} Välj {button} när felet är löst."
        } else {
            "{name} i {project} har stannat och kan inte fortsätta av sig själv. {reason} Välj {button} när felet är löst."
        };
        let (why, button) = (words(&reason), words("Försök igen"));
        let mut filled = in_owners_language(s, text, &[("name", &m.name), ("project", &team.name), ("reason", &why), ("button", &button),
            ("disk", full.unwrap_or_default()), ("gb", &ROOM_GB.to_string())]);
        if full.is_none() && cause.shared() && !direct {
            // The others that stop for this do not send a message each.
            filled.push(' ');
            filled.push_str(&in_owners_language(s, "Andra agenter kan ha stannat av samma fel. Välj {button} på dem också.", &[("button", &button)]));
        }
        s.post_display_message(&chat, crate::assistant::NAME, USER, &filled)?;
        if cause.shared() {
            self.inner.lock().unwrap().told.insert(problem);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_known_failure_is_sorted_by_who_can_fix_it() {
        use Cause::*;
        let crashed = Facts { crashed: true, ..Default::default() };
        for (why, cause) in [
            ("model overloaded", Overload),
            ("API Error: 529 {\"type\":\"overloaded_error\"}", Overload),
            ("API Error: 500 Internal server error", Overload),
            ("getaddrinfo ENOTFOUND api.anthropic.com", Network),
            ("API Error: Connection error.", Network),
            ("stream disconnected before completion: error sending request for url", Network),
            ("Request timed out", Network),
            ("No conversation found with session ID: 0f1e", Session),
            ("prompt is too long: 210000 tokens > 200000 maximum", Context),
            ("The 'x' model is not supported when using Codex with a ChatGPT account.", Model),
            ("There's an issue with the selected model (x). It may not exist or you may not have access to it.", Model),
            ("Not logged in · Please run /login", SignIn),
            ("API Error: 401 {\"type\":\"authentication_error\"}", SignIn),
            ("Claude är inte installerat", Program),
            ("Kunde inte starta C:\\claude.exe: program not found", Program),
            ("Kunde inte starta C:\\claude.exe: Access is denied. (os error 5)", Permission),
            ("There is not enough space on the disk. (os error 112)", Disk),
            ("database or disk is full", Disk),
            ("Månadsbudgeten på $20 är slut. Höj den under Inställningar › Budget.", Rule),
            ("QA-A1 använder bara DeepSeek Flash, Gemini Neon eller Codex.", Rule),
            ("Something nobody has seen", Unknown),
        ] {
            assert_eq!(cause_of(why, Facts::default()), cause, "{why}");
            if cause != Unknown {
                assert_eq!(cause_of(why, crashed), cause, "a crash hid the reason: {why}");
            }
        }
        for line in ["network module loaded", "timeout=30", "retry 504 of 900", "dns cache is empty"] {
            assert_eq!(cause_of(line, crashed), Crash, "a log line chose the cause: {line}");
        }
        assert_eq!(cause_of("Avslutades med kod 3", crashed), Crash);
        assert_eq!(cause_of("rate limit reached", Facts::default()), Overload);
        assert_eq!(cause_of(accounts::PAID_MODEL, Facts::default()), Rule);
        assert_eq!(cause_of("Something nobody has seen", Facts { partial: true, ..Default::default() }), Unclear);
        assert_eq!(cause_of("model overloaded", Facts { unclear: true, ..Default::default() }), Unclear);
        assert_eq!(cause_of(CUT_OFF, Facts::default()), CutOff);
    }

    #[test]
    fn the_wait_grows_and_ends_and_mixed_errors_share_one_count() {
        let s = Store::open_in_memory().unwrap();
        assert!(WAITS.windows(2).all(|w| w[1] >= 3 * w[0]));
        for n in 1..=WAITS.len() + 1 {
            let r = note(&s, "m", if n % 2 == 0 { "model overloaded" } else { "network down" }, Facts::default(), 0).unwrap();
            assert_eq!((r.n, r.again), (n, n <= WAITS.len()));
        }
        forget(&s, "m").unwrap();
        for n in 1..=4 {
            assert_eq!(note(&s, "m", "Something new", Facts::default(), 0).unwrap().again, n <= 3);
        }
        forget(&s, "m").unwrap();
        for (why, again) in [("network down", true), (CUT_OFF, true), (CUT_OFF, false)] {
            assert_eq!(note(&s, "m", why, Facts::default(), 0).unwrap().again, again, "{why}");
        }
    }

    #[test]
    fn a_new_conversation_is_tried_once_in_a_row() {
        let s = Store::open_in_memory().unwrap();
        let talk = Facts { resumed: true, ..Default::default() };
        assert!(!note(&s, "fresh", "prompt is too long", Facts::default(), 0).unwrap().again, "one message is too long by itself");
        assert!(note(&s, "m", "No conversation found", talk, 0).unwrap().again);
        assert!(!note(&s, "m", "prompt is too long", talk, 0).unwrap().again);
    }

    #[test]
    fn a_marker_from_an_older_version_starts_nothing() {
        let s = Store::open_in_memory().unwrap();
        s.set_meta("anton_retry:m", "1700000000000:0123456789abcdef").unwrap();
        assert!(!waits(&s, "m").unwrap() && load(&s, "m").is_none());
    }

    #[test]
    fn nothing_waits_without_the_work_it_would_go_on_with() {
        let s = Store::open_in_memory().unwrap();
        note(&s, "m", "model overloaded", Facts::default(), 5).unwrap();
        s.set_meta("interrupted:m", "[\"request\"]").unwrap();
        assert!(waits(&s, "m").unwrap());
        assert!(relaunched(&s, "m", false).unwrap());
        // Anton closed while the retry ran, and the retry had already taken the request.
        s.conn().execute("DELETE FROM meta WHERE key='interrupted:m'", []).unwrap();
        assert!(!waits(&s, "m").unwrap());
        assert!(!relaunched(&s, "m", false).unwrap());
        assert!(load(&s, "m").is_none());
    }

    #[test]
    fn the_owner_reads_what_happens_next() {
        let shown = |raw: &str| humanize_error(raw);
        assert_eq!(shown(&format!("model overloaded{AGAIN}")), "Anton försöker igen av sig själv. Orsak: Tjänsten är överbelastad.");
        assert_eq!(shown(&format!("{INTERRUPTED}network down{AGAIN}")),
            "Anton försöker igen av sig själv och kontrollerar först vad som redan är gjort. Orsak: Ingen kontakt med tjänsten. Kolla nätverket.");
        assert_eq!(shown(&format!("{CUT_OFF}{AGAIN}")),
            "Anton försöker igen av sig själv och kontrollerar först vad som redan är gjort. Orsak: Arbetet avbröts.");
        assert_eq!(shown("Avslutades med kod 3"), "Programmet avslutades oväntat.");
        for why in ["Connection error.", "getaddrinfo ENOTFOUND api.anthropic.com", "stream disconnected before completion"] {
            assert_eq!(shown(why), "Ingen kontakt med tjänsten. Kolla nätverket.");
        }
        assert_eq!(shown("Something nobody has seen"), "Something nobody has seen");
    }
}
