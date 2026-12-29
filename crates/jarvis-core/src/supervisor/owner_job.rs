//! A job that the owner starts in a team is the owner's own work until it ends. Without this only
//! the lead began, and what it handed on waited for the reserve as if Anton had thought of it.
use super::*;
use rusqlite::OptionalExtension;

/// No job is the owner's for longer than this without a new message, whatever is left to do.
const LONGEST_MS: i64 = 7 * 24 * 3_600_000;
/// A task that nobody had touched for this long when the owner wrote is older than the job.
const OLD_MS: i64 = 24 * 3_600_000;

fn key(team: &str) -> String {
    format!("owner_job:{team}")
}

/// The brief that Anton sent here as he took up the owner's answer.
fn brief_key(team: &str) -> String {
    format!("owner_job_brief:{team}")
}

/// Called as a turn starts. A message from the owner begins the job. It can end when the lead starts
/// on something that nobody in the team sent, such as planned work or a new brief from Anton.
pub(super) fn follow(s: &Store, m: &Member, inbox: &[Message]) -> Result<()> {
    if crate::assistant::is_direct(&m.team_id) { return Ok(()); }
    if let Some(asked) = inbox.iter().rfind(|x| x.from == USER) {
        s.set_meta(&key(&m.team_id), &asked.id)
    } else if !m.is_lead || covers(s, m, inbox)? {
        Ok(())
    } else if inbox.iter().any(|x| x.from == crate::delegation::REQUEST) {
        // A new brief is Anton's own idea, whatever the team has left to do.
        s.set_meta(&key(&m.team_id), "")
    } else { end(s, &m.team_id) }
}

/// The owner pressed an answer in one of Anton's own conversations that starts this team or thread.
/// Call it in the transaction that saves the answer, right after the owner's message.
pub(crate) fn press(s: &Store, team: &str, chat: &str) -> Result<()> {
    let asked: String = s.conn().query_row(
        "SELECT id FROM messages WHERE team_id=?1 AND sender=?2 ORDER BY rowid DESC LIMIT 1", [chat, USER], |r| r.get(0))?;
    s.set_meta(&key(team), &asked)
}

/// Anton sent `request` here from `chat`. It belongs to the job when he does so in the very turn that
/// takes up the owner's answer there, because nothing may have waited here when the owner pressed it.
pub(crate) fn sent(s: &Store, team: &str, chat: &str, request: &str) -> Result<()> {
    let Some(asked) = s.get_meta(&key(team)).filter(|id| !id.is_empty()) else { return Ok(()) };
    let Some(anton) = s.member_by_name(chat, crate::assistant::NAME)? else { return Ok(()) };
    let takes_it_up = s.runtime(&anton.id).status.is_busy() && s.conn().query_row("SELECT EXISTS(SELECT 1 FROM inbox i
            WHERE i.member_id=?1 AND i.message_id=?2 AND i.delivered_at IS NOT NULL
                AND NOT EXISTS(SELECT 1 FROM inbox n WHERE n.member_id=?1 AND n.delivered_at>i.delivered_at))",
        rusqlite::params![anton.id, asked], |r| r.get(0))?;
    if takes_it_up { s.set_meta(&brief_key(team), request)?; }
    Ok(())
}

fn approved_key(member: &str) -> String {
    format!("owner_approved:{member}")
}

/// The owner said yes to a command that no longer waits. The message that tells the agent so counts as
/// the owner's own: behind the reserve it could wait until the yes was too old to use.
pub(crate) fn approved(s: &Store, member: &str, message: &str) -> Result<()> {
    s.set_meta(&approved_key(member), message)
}

/// True for what the team hands on within the job. The job is the owner's message itself, read
/// from the conversation, so no agent can begin one by saying that the owner did. An answer that the
/// owner pressed elsewhere also covers what waited here then, and the brief that it led to.
pub(super) fn covers(s: &Store, m: &Member, inbox: &[Message]) -> Result<bool> {
    if s.get_meta(&approved_key(&m.id)).is_some_and(|id| inbox.iter().any(|x| x.id == id)) { return Ok(true); }
    let Some(asked) = s.get_meta(&key(&m.team_id)).filter(|id| !id.is_empty()) else { return Ok(false) };
    let Some((chat, at)) = s.conn().query_row("SELECT team_id,created_at FROM messages WHERE id=?1 AND sender=?2 AND created_at>?3",
            rusqlite::params![asked, USER, now_ms() - LONGEST_MS], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))).optional()?
        .filter(|(chat, _)| *chat == m.team_id || crate::assistant::is_direct(chat)) else { return Ok(false) };
    if chat != m.team_id {
        let brief = s.get_meta(&brief_key(&m.team_id));
        if inbox.iter().any(|x| x.created_at <= at || brief.as_ref() == Some(&x.id)) { return Ok(true); }
    }
    Ok(s.members(&m.team_id)?.iter().any(|member| inbox.iter().any(|x| x.from == member.name)))
}

/// Called when the lead reports or takes up something else. The job goes on while it has tasks
/// left: a lead that only said how it went made the developer and the reviewer wait again.
pub(crate) fn end(s: &Store, team: &str) -> Result<()> {
    let Some(asked) = s.get_meta(&key(team)).filter(|id| !id.is_empty()) else { return Ok(()) };
    let at: Option<i64> = s.conn().query_row("SELECT created_at FROM messages WHERE id=?1", [asked], |r| r.get(0)).optional()?;
    let left = match at {
        Some(at) => s.tasks(team)?.iter().any(|t| t.status != TaskStatus::Done && t.updated_at > at - OLD_MS),
        None => false,
    };
    if left { Ok(()) } else { s.set_meta(&key(team), "") }
}
