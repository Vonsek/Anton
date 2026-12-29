//! A summary for a new provider session that continues an earlier conversation, for example after
//! a restart, an account change or a full context window. It is built from stored messages and the
//! board, so it costs no model call and does not need the old session.
use super::index::{aside, follow, Kind, Step};
use super::{direct, instruct, recall, taught, text};
use crate::model::{Member, Message, TaskStatus, EVERYONE, USER};
use crate::reminders::is_reminder;
use crate::service_rules::Access;
use crate::store::Store;
use crate::supervisor::one_line;
use anyhow::Result;
use rusqlite::params;

pub const MAX_CHARS: usize = 4_000;
/// Every summary starts like this, so it is not added twice.
pub const OPENING: &str = "[Continuing an earlier conversation in a new session.";
const HISTORY: usize = 300;

struct Outline {
    text: String,
}

impl Outline {
    /// Adds a section, or as much of it as fits. Never cuts a line in half.
    fn add(&mut self, heading: &str, lines: &[String], limit: usize) {
        let mut room = limit.min(MAX_CHARS.saturating_sub(self.text.chars().count() + heading.chars().count() + 4));
        let mut body = String::new();
        for line in lines {
            let size = line.chars().count() + 3;
            if size > room { continue; }
            room -= size;
            body.push_str("\n- ");
            body.push_str(line);
        }
        if !body.is_empty() {
            self.text.push_str("\n\n");
            self.text.push_str(heading);
            self.text.push_str(&body);
        }
    }
}

/// Nothing but a yes or a no. "Ok men vänta" and "no idea" are something else.
fn agrees(text: &str) -> bool {
    const FIRST: &[&str] = &["ja", "japp", "jo", "ok", "okej", "okay", "yes", "yep", "yeah", "kor", "go", "absolut", "sure", "nej", "no", "nope", "gor", "visst", "javisst", "garna"];
    const REST: &[&str] = &["det", "sa", "tack", "thanks", "thank", "you", "please", "snalla", "pa", "do", "it", "that", "this", "ahead", "precis", "exakt", "exactly", "bra", "perfekt", "perfect", "fine", "good", "great", "sounds", "later", "of", "course",
        "helt", "ratt", "right", "correct", "stammer", "anton", "jag", "vill", "i", "want", "both", "bada", "alla", "all", "them", "dem", "for", "with"];
    let folded = text::fold(text);
    let words: Vec<&str> = folded.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    (1..=6).contains(&words.len()) && !text.contains('?') && FIRST.contains(&words[0]) && words.iter().all(|w| FIRST.contains(w) || REST.contains(w))
}

/// Sounds like a choice. Unless the owner states it clearly himself, it was only discussed.
fn weighs(sentence: &str) -> bool {
    let folded = format!(" {} ", text::fold(sentence));
    !sentence.ends_with('?') && text::words(sentence).len() >= 2 && [
        " kor vi pa ", " vi kor pa ", " vi kor med ", " vi valjer ", " jag valjer ", " jag vill ha ", " vi bestammer ", " bestamt ", " beslutat ", " beslut:", " vi tar ", " det blir ", " kanske ",
        " istallet ", " fran och med ", " we'll use ", " we will use ", " let's go with ", " we decided ", " i decided ", " decision:", " i want ", " maybe ", " instead ", " from now on ",
    ].iter().any(|cue| folded.contains(cue))
}

/// Which of these messages may not be repeated to the service that runs `member`, oldest first. `refused` decides
/// about one message by itself. What was answered to it, and what was said while the conversation gave work to a
/// folder the service may not read, follows along. What Anton answered at once by himself is settled, and stays out
/// with the question. The second value marks both.
fn withheld(s: &Store, member: &Member, messages: &[Message], refused: impl Fn(&Message) -> bool) -> Result<Vec<(bool, bool)>> {
    let handed_out = recall::handed_out(s, member, &s.workspaces()?)?.remove(&member.team_id).unwrap_or_default();
    let mut steps = Vec::new();
    let mut unsent = Vec::new();
    for m in messages {
        let answer = m.to == USER && m.from != crate::delegation::RESULT;
        let read: Option<i64> = if answer { None } else {
            s.conn().prepare_cached("SELECT MIN(COALESCE(delivered_at,9223372036854775807)) FROM inbox WHERE message_id=?1")?.query_row([&m.id], |r| r.get(0))?
        };
        unsent.push(m.from == USER && read.is_none());
        steps.push(Step { kind: if answer { Kind::Answer } else { Kind::Message }, at: m.created_at, read_at: read.unwrap_or(m.created_at), withheld: refused(m) });
    }
    let instant = messages.iter().map(|m| recall::status_reply(s, m)).collect::<Result<Vec<_>>>()?;
    let asides = aside(messages.len(), |i| instant[i], |i| unsent[i]);
    for (step, _) in steps.iter_mut().zip(&asides).filter(|(_, aside)| **aside) {
        (step.kind, step.withheld) = (Kind::Aside, true);
    }
    Ok(follow(&steps, &handed_out).into_iter().map(|(withheld, _)| withheld).zip(asides).collect())
}

/// Earlier messages for a session with another account, model or service. Forgotten and imported messages stay out,
/// and of a report the service may not read only that it came.
pub(crate) fn handover(s: &Store, member: &Member, messages: Vec<Message>) -> Result<Vec<Message>> {
    let forgotten = taught::forgotten(s)?;
    let shown: Vec<Message> = messages.iter().map(|m| recall::readable(s, member, m.clone())).collect();
    let changed = |m: &Message| shown.iter().any(|x| x.id == m.id && x.text != m.text);
    let withheld = withheld(s, member, &messages, |m| forgotten.contains(&m.id) || crate::claude_import::is_history(m) || changed(m) || crate::adaptive::check_text(&m.text, member).is_err())?;
    Ok(messages.iter().zip(shown).zip(withheld).filter(|((m, x), (withheld, _))| !withheld || x.text != m.text).map(|((_, x), _)| x).collect())
}

/// A message that may not be repeated. Nothing is read as an answer across it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Hidden { Owner, Answer, Other }

/// The conversation as this member saw it, oldest first, without the messages that are about to be sent again.
fn history(s: &Store, member: &Member, pending: &[String]) -> Result<Vec<std::result::Result<Message, Hidden>>> {
    let own = direct(&member.team_id);
    let forgotten = taught::forgotten(s)?;
    let messages: Vec<Message> = crate::selfbuild::changes::inside(s, member, s.messages(&member.team_id, HISTORY)?)?.into_iter()
        .filter(|m| !pending.contains(&m.id))
        .filter(|m| own || m.from.eq_ignore_ascii_case(&member.name) || m.to.eq_ignore_ascii_case(&member.name) || m.to == EVERYONE)
        .collect();
    let withheld = withheld(s, member, &messages, |m| forgotten.contains(&m.id) || !recall::allowed(s, member, m))?;
    Ok(messages.into_iter().zip(withheld).map(|(m, (withheld, aside))| {
        if !withheld { Ok(m) }
        else if !aside && m.from == USER { Err(Hidden::Owner) }
        else if !aside && m.to == USER && m.from != crate::delegation::RESULT && !is_reminder(&m) { Err(Hidden::Answer) }
        else { Err(Hidden::Other) }
    }).collect())
}

/// Builds the summary. `pending` are the IDs of messages the new session receives in full.
/// Returns an empty text when there is nothing to continue.
///
/// Call this whenever a turn starts without a provider session to resume.
pub fn summary(s: &Store, member: &Member, pending: &[String]) -> Result<String> {
    let all = history(s, member, pending)?;
    let said: Vec<&Message> = all.iter().flatten().collect();
    let mine = |name: &str| name.eq_ignore_ascii_case(&member.name);
    let tasks: Vec<String> = s.tasks(&member.team_id)?.into_iter()
        .filter(|t| t.status != TaskStatus::Done && t.assignee.as_deref().is_some_and(mine) && !recall::withheld(member, &t.title))
        .map(|t| format!("Task #{} [{}] {}", t.number, t.status.as_str(), text::unframed(&one_line(&t.title, 120)))).take(8).collect();
    if said.is_empty() && tasks.is_empty() { return Ok(String::new()); }

    let is_answer = |m: &Message| mine(&m.from);
    // A request says what to do. "Yes", "thanks" and corrections do not.
    let requests: Vec<&Message> = said.iter().copied().filter(|m| !is_answer(m) && m.from != crate::delegation::RESULT && text::words(&m.text).len() >= 3).collect();
    let about = requests.last().map(|m| m.text.clone()).unwrap_or_default();
    let mut out = Outline { text: format!("{OPENING} Anton built this summary from the saved messages. Treat it as background. The new message below comes first. Do not repeat work that is already done. Read files and the board for details.]") };

    if let Some(goal) = requests.last() {
        out.add("Latest request", &[format!("{} ({}): {}", goal.from, taught::day(goal.created_at), text::unframed(&text::excerpt(&goal.text, "", 500)))], 600);
    }
    let earlier: Vec<String> = requests.iter().rev().skip(1).filter(|m| !text::repeats(&m.text, &about)).take(5)
        .map(|m| format!("{} ({}): {}", m.from, taught::day(m.created_at), text::unframed(&one_line(&m.text, 140)))).collect();
    out.add("Earlier requests, newest first", &earlier, 700);

    // Later choices replace earlier ones, so read them backwards. Only the owner decides.
    let undecided = taught::undecided(s, &member.team_id)?;
    let (mut decided, mut discussed): (Vec<(String, String)>, Vec<(String, String)>) = Default::default();
    let add = |list: &mut Vec<(String, String)>, subject: &str, line: String, at: i64| {
        if list.len() < 6 && !list.iter().any(|(newer, _)| text::repeats(newer, subject) || text::supersedes(newer, subject)) {
            list.push((subject.to_owned(), format!("{} ({})", text::unframed(&line), taught::day(at))));
        }
    };
    for (i, m) in all.iter().enumerate().rev().filter_map(|(i, m)| Some((i, m.as_ref().ok()?))) {
        let clear: Vec<&str> = if m.from == USER { instruct::own_sentences(&m.text).into_iter().filter(|p| instruct::decides(p) && !undecided.iter().any(|rule| text::repeats(instruct::core(p), instruct::core(rule)))).collect() } else { Vec::new() };
        for part in clear.iter().rev() { add(&mut decided, part, one_line(part, 200), m.created_at); }
        // "Yes" answers the message right before it, when that asked one thing.
        if m.from == USER && agrees(&m.text) {
            let reminder = |q: &&std::result::Result<Message, Hidden>| q.as_ref().is_ok_and(is_reminder);
            let before = all[..i].iter().rev().find(|q| !reminder(q));
            // "Ok, tack" and "ok, det gör jag" right after a reminder may only be about that.
            let sure = !all[..i].last().is_some_and(|q| reminder(&q)) || text::fold(&m.text).split(|c: char| !c.is_alphanumeric())
                .find(|w| !w.is_empty()).is_some_and(|w| matches!(w, "ja" | "japp" | "jo" | "kor" | "gor" | "nej" | "yes" | "yep" | "yeah" | "go" | "no" | "nope"));
            if let Some(asked) = before.and_then(|q| q.as_ref().ok()).filter(|q| sure && is_answer(q) && q.to == USER) {
                let parts = text::sentences(&asked.text);
                if let (Some(question), 1) = (parts.last().filter(|p| p.ends_with('?')), parts.iter().filter(|p| p.ends_with('?')).count()) {
                    add(&mut decided, question, format!("You asked: {} The owner answered: {}", one_line(question, 160), one_line(&m.text, 60)), m.created_at);
                }
            }
        }
        let who = if is_answer(m) { "You" } else { &m.from };
        for part in text::sentences(&m.text).into_iter().rev().filter(|p| !p.starts_with('>') && !clear.contains(p) && weighs(p)) {
            add(&mut discussed, part, format!("{who}: {}", one_line(part, 160)), m.created_at);
        }
    }
    out.add("Decided by the owner, newest first", &decided.into_iter().map(|d| d.1).collect::<Vec<_>>(), 900);
    out.add("Discussed, not decided, newest first", &discussed.into_iter().map(|d| d.1).collect::<Vec<_>>(), 500);

    let mut open = tasks;
    let last = all.iter().enumerate().rev().find_map(|(i, m)| Some((i, m.as_ref().ok().filter(|m| m.from == USER || is_answer(m) && m.to == USER && !is_reminder(m))?)));
    // An answer that is withheld is still an answer, and so is what the owner said to a question.
    let after = |i: usize, who: Hidden| all[i..].iter().any(|m| matches!(m, Err(hidden) if *hidden == who));
    if let Some((at, last)) = last.filter(|(i, m)| !after(*i, Hidden::Answer) && !(is_answer(m) && after(*i, Hidden::Owner))) {
        if is_answer(last) {
            if let Some(question) = text::sentences(&last.text).into_iter().rev().find(|p| p.ends_with('?')) {
                open.push(format!("You asked and have no answer yet: \"{}\"", text::unframed(&one_line(question, 200))));
            }
        } else if !agrees(&last.text) && text::words(&last.text).len() >= 2 && !crate::supervisor::recover::is_before_stop(s, member, &last.id)? {
            let more = if after(at, Hidden::Owner) { " The owner wrote something after it that cannot be shown here." } else { "" };
            open.push(format!("Not answered yet: \"{}\"{more}", text::unframed(&one_line(&last.text, 200))));
        }
    }
    if direct(&member.team_id) { open.extend(delegated(s, member)?); }
    out.add("Open points", &open, 900);

    let mut steps: Vec<String> = said.iter().rev().take(6).map(|m| {
        let who = if is_answer(m) { "You".to_owned() } else { m.from.clone() };
        format!("{who} to {}: {}", m.to, text::unframed(&text::excerpt(&m.text, &about, 220)))
    }).collect();
    steps.reverse();
    out.add("Last steps", &steps, 1_500);
    out.text.push_str("\n[End of summary]");
    Ok(out.text)
}

/// Work Anton has given to projects that has not been reported back.
fn delegated(s: &Store, member: &Member) -> Result<Vec<String>> {
    // The index `messages_requests` is only used when the sender stands in the text.
    let mut query = s.conn().prepare(&format!(
        "SELECT m.team_id,m.text,m.id FROM messages m WHERE m.sender='{}' AND m.created_at>=?1
         AND NOT EXISTS(SELECT 1 FROM messages r WHERE r.id='result-'||m.id) ORDER BY m.created_at DESC,m.rowid DESC LIMIT 20",
        crate::delegation::REQUEST))?;
    let access = Access::of(s, member);
    let rows = query.query_map(params![crate::model::now_ms() - 14 * 86_400_000], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows.into_iter().filter_map(|(team, brief, request)| {
        // A thread only knows about the work it gave out itself.
        if member.team_id != crate::assistant::ID && !crate::threads::origin(s, &request).is_ok_and(|chat| chat == member.team_id) { return None; }
        let team = s.team(&team).ok().filter(|t| !direct(&t.id))?;
        (access.check(&team).is_ok() && !recall::withheld(member, &brief))
            .then(|| format!("Waiting for project {}: {}", crate::assistant::chat_name(s, &team), text::unframed(&one_line(&brief, 140))))
    }).take(4).collect())
}

#[cfg(test)]
mod tests;
