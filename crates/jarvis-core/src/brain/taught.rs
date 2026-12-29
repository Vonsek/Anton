//! What the owner teaches Anton by correcting him. Only the owner's own words are saved, as short
//! statements with a source. Nothing here is sent anywhere, and nothing can loosen a permission,
//! budget or service rule: those are checked in code after the model has read this advice.
//!
//! A wrong lesson costs more than a missed one, so only a plain instruction becomes a rule by itself
//! (`instruct`). Older messages only become suggestions, which do nothing until the owner saves them.
//!
//! The loop closes by itself: a lesson is noticed, sent with the turns it concerns, and judged by the
//! owner's next message. If he has to say it again it is repeated more firmly, or rewritten when he puts
//! it differently. Corrections that do not help and lessons nobody needs are dropped. A rule the owner
//! gave himself is never dropped for being ignored. It is listed by `unsolved` instead.
//!
//! A lesson stays where it was taught: a project team, or a conversation with Anton in one project
//! folder. What the owner says in the main chat applies in all his conversations with Anton, and
//! never reaches a project team.
use super::instruct::{self, core, Said};
use super::text;
use crate::assistant;
use crate::model::{new_id, now_ms, Member, Message, EVERYONE, USER};
use crate::claude_import::NOT_HISTORY;
use crate::store::Store;
use anyhow::{ensure, Result};
use rusqlite::{params, OptionalExtension, Row, Transaction, TransactionBehavior};
use std::collections::HashSet;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS owner_lessons (
    id TEXT PRIMARY KEY NOT NULL, scope TEXT NOT NULL, kind TEXT NOT NULL, text TEXT NOT NULL,
    source_message_id TEXT, about_message_id TEXT,
    created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
    seen INTEGER NOT NULL DEFAULT 1, active INTEGER NOT NULL DEFAULT 1, replaced_by TEXT, ended TEXT);
CREATE TABLE IF NOT EXISTS owner_lesson_uses (
    lesson_id TEXT NOT NULL REFERENCES owner_lessons(id) ON DELETE CASCADE, message_id TEXT NOT NULL,
    team_id TEXT NOT NULL, at INTEGER NOT NULL, matched INTEGER NOT NULL, returned INTEGER,
    PRIMARY KEY(lesson_id, message_id));
CREATE TABLE IF NOT EXISTS owner_lesson_messages (
    message_id TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE, lesson_id TEXT NOT NULL DEFAULT '',
    forgotten INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(message_id, lesson_id));
CREATE INDEX IF NOT EXISTS owner_lesson_uses_open ON owner_lesson_uses(team_id) WHERE returned IS NULL;
CREATE INDEX IF NOT EXISTS owner_lessons_scope ON owner_lessons(scope, active, updated_at);
CREATE UNIQUE INDEX IF NOT EXISTS owner_lessons_origin ON owner_lessons(source_message_id, kind, text) WHERE source_message_id IS NOT NULL;";
const COLUMNS: &str = "id,scope,kind,text,source_message_id,about_message_id,created_at,updated_at,seen,
    (SELECT COUNT(*) FROM owner_lesson_uses u WHERE u.lesson_id=owner_lessons.id),
    (SELECT COUNT(*) FROM owner_lesson_uses u WHERE u.lesson_id=owner_lessons.id AND u.returned=0),
    (SELECT COUNT(*) FROM owner_lesson_uses u WHERE u.lesson_id=owner_lessons.id AND u.returned=1),
    (SELECT substr(m.text,1,200) FROM messages m WHERE m.id=owner_lessons.source_message_id),ended";
/// A one-off that nobody has needed for this long is dropped.
const UNUSED_MS: i64 = 120 * 86_400_000;
const FOLDER: &str = "folder:";
const FROM_HISTORY: &str = "owner_lessons_from_history";
const HISTORY_MS: i64 = 90 * 86_400_000;
pub const MAX_CHARS: usize = instruct::MAX_CHARS;
const PROMPT_CHARS: usize = 1_400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Applies from now on: "never do that again", "always ...".
    Rule,
    /// Corrects one subject: "no, do it like this".
    Correction,
    /// The owner confirmed that an answer worked.
    Worked,
    /// The owner said that an answer was wrong.
    Failed,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self { Kind::Rule => "rule", Kind::Correction => "correction", Kind::Worked => "worked", Kind::Failed => "failed" }
    }

    fn parse(text: &str) -> Kind {
        match text { "rule" => Kind::Rule, "worked" => Kind::Worked, "failed" => Kind::Failed, _ => Kind::Correction }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lesson {
    pub id: String,
    /// The project's team ID, `anton-direct` for every conversation with Anton, or `folder:` and the
    /// path for his conversations in one project folder.
    pub scope: String,
    pub kind: Kind,
    pub text: String,
    pub source_message_id: Option<String>,
    /// The answer that worked or failed.
    pub about_message_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    /// How often the owner has had to say it.
    pub seen: i64,
    /// Requests it was sent with.
    pub used: i64,
    /// Requests after which the owner did not raise the problem again. Silence is a sign, not proof.
    pub held: i64,
    /// Requests after which the owner said it again, or said that the answer did not work.
    pub returned: i64,
    /// The start of the message it comes from.
    pub source: Option<String>,
    /// Why it is not used: `replaced`, `reworded`, `no_help`, `unused`, `withdrawn`, `newer_verdict` or
    /// `owner`. `suggested` waits for the owner, who may have `declined` it.
    pub ended: Option<String>,
}

impl Lesson {
    /// Says how something should be done, unlike a verdict on one answer.
    fn advice(&self) -> bool {
        matches!(self.kind, Kind::Rule | Kind::Correction)
    }

    /// The name of the project folder it belongs to.
    pub fn folder(&self) -> Option<&str> {
        self.scope.strip_prefix(FOLDER).map(|path| path.rsplit('\\').next().unwrap_or(path))
    }
}

fn row(r: &Row) -> rusqlite::Result<Lesson> {
    Ok(Lesson {
        id: r.get(0)?, scope: r.get(1)?, kind: Kind::parse(&r.get::<_, String>(2)?), text: r.get(3)?,
        source_message_id: r.get(4)?, about_message_id: r.get(5)?, created_at: r.get(6)?, updated_at: r.get(7)?, seen: r.get(8)?,
        used: r.get(9)?, held: r.get(10)?, returned: r.get(11)?, source: r.get(12)?, ended: r.get(13)?,
    })
}

pub(crate) fn migrate(s: &Store) -> Result<()> {
    s.conn().execute_batch(SCHEMA)?;
    Ok(())
}

/// Where a lesson from this conversation is kept.
pub(crate) fn scope(s: &Store, team: &str) -> Result<String> {
    if !super::direct(team) { return Ok(team.to_owned()); }
    if let Some(project) = crate::night::project(s, team)? { return Ok(place(team, &project)); }
    let path = if team == assistant::ID { String::new() } else { s.workspace(team)?.map(|t| t.project_path).unwrap_or_default() };
    Ok(place(team, &path))
}

/// The scope of conversations with Anton in the folder of this team or thread.
pub(super) fn place(team: &str, path: &str) -> String {
    let path = if team == assistant::ID { "" } else { path };
    let path = path.trim().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    // A conversation without a project has a folder of its own, named after it.
    if path.is_empty() || path.rsplit('\\').next() == Some(&team.to_lowercase()) { return assistant::ID.to_owned(); }
    format!("{FOLDER}{path}")
}

/// The scopes whose lessons apply in this conversation, its own first.
fn scopes(s: &Store, team: &str) -> Result<Vec<String>> {
    let own = scope(s, team)?;
    let main = super::direct(team) && own != assistant::ID;
    Ok([Some(own), main.then(|| assistant::ID.to_owned())].into_iter().flatten().collect())
}

/// A continued session gets the rules again after a change in one of its own scopes.
fn changed_key(scope: &str) -> String {
    format!("owner_lessons_changed:{scope}")
}

fn changed(s: &Store, scope: &str) -> Result<()> {
    s.set_meta(&changed_key(scope), &now_ms().to_string())
}

fn write<T>(s: &Store, apply: impl Fn() -> Result<T>) -> Result<T> {
    s.retry_write(|| {
        let tx = Transaction::new_unchecked(s.conn(), TransactionBehavior::Immediate)?;
        let result = apply()?;
        tx.commit()?;
        Ok(result)
    })
}

fn end(s: &Store, l: &Lesson, why: &str, by: Option<&str>, at: i64) -> Result<()> {
    s.conn().execute("UPDATE owner_lessons SET active=0,ended=?2,replaced_by=?3,updated_at=?4 WHERE id=?1", params![l.id, why, by, at])?;
    if l.kind == Kind::Rule { changed(s, &l.scope)?; }
    Ok(())
}

/// Remember which messages a lesson comes from, so forgetting it covers them all.
fn link(s: &Store, message: &str, lesson: &str) -> Result<()> {
    s.conn().execute("INSERT OR IGNORE INTO owner_lesson_messages(message_id,lesson_id) SELECT id,?2 FROM messages WHERE id=?1", [message, lesson])?;
    Ok(())
}

/// Messages behind lessons the owner removed. They are not recalled or summarised either. What is behind a
/// suggestion is ordinary history. Only the rule waits for the owner.
pub(crate) fn forgotten(s: &Store) -> Result<HashSet<String>> {
    let mut query = s.conn().prepare_cached(
        "SELECT DISTINCT message_id FROM owner_lesson_messages WHERE forgotten=1")?;
    let rows = query.query_map([], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn select(s: &Store, rest: &str, values: impl rusqlite::Params) -> Result<Vec<Lesson>> {
    let mut query = s.conn().prepare_cached(&format!("SELECT {COLUMNS} FROM owner_lessons WHERE {rest}"))?;
    let rows = query.query_map(values, row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn load(s: &Store, scopes: &[String]) -> Result<Vec<Lesson>> {
    let mut out = Vec::new();
    for scope in scopes { out.extend(select(s, "active=1 AND scope=?1 ORDER BY updated_at DESC,rowid DESC", [scope])?); }
    Ok(out)
}

/// Active lessons that apply in one conversation, its own first and then the newest.
pub fn list(s: &Store, team: &str) -> Result<Vec<Lesson>> {
    load(s, &scopes(s, team)?)
}

/// Everything the owner has taught, for the settings page.
pub fn all(s: &Store) -> Result<Vec<Lesson>> {
    select(s, "active=1 ORDER BY scope,updated_at DESC,rowid DESC", [])
}

/// Lessons that stopped being used in the last 30 days, also those a newer one replaced. Newest first.
pub fn dropped(s: &Store) -> Result<Vec<Lesson>> {
    select(s, "active=0 AND ended IN ('no_help','unused','withdrawn','replaced','reworded') AND updated_at>=?1 ORDER BY updated_at DESC,rowid DESC LIMIT 30", [now_ms() - 30 * 86_400_000])
}

/// Possible rules in older messages. They do nothing until the owner saves them.
pub fn suggestions(s: &Store) -> Result<Vec<Lesson>> {
    select(s, "active=0 AND ended='suggested' ORDER BY created_at DESC,rowid DESC", [])
}

/// Rules that wait for the owner, that he said no to or that he took back, in one conversation. The messages they come
/// from are still there, but he has not decided this. Saying it again does.
pub(super) fn undecided(s: &Store, team: &str) -> Result<Vec<String>> {
    let decided = list(s, team)?;
    let mut out = Vec::new();
    for scope in scopes(s, team)? { out.extend(select(s, "active=0 AND ended IN ('suggested','declined','withdrawn') AND scope=?1", [&scope])?); }
    Ok(out.into_iter().map(|l| l.text).filter(|text| !decided.iter().any(|l| text::repeats(core(&l.text), core(text)))).collect())
}

// ---------- reading the owner's messages ----------

/// What a reaction such as "det funkar inte" says about the answer right before it. Asking the same thing
/// again says nothing, because the owner may only want it done once more.
fn verdict(s: &Store, message: &Message) -> Result<Option<(Kind, String, String)>> {
    let Some(worked) = instruct::reaction(&message.text) else { return Ok(None) };
    let kind = if worked { Kind::Worked } else { Kind::Failed };
    Ok(super::recall::answered(s, message)?.map(|(answer, request)| (kind, answer, request.text)))
}

// ---------- checking whether a lesson helped ----------

/// Remember which lessons a request was answered with. Runs once per request, also when a turn is retried.
pub(crate) fn used(s: &Store, member: &Member, inbox: &[Message], lessons: &[(String, bool)]) -> Result<()> {
    let Some(request) = inbox.iter().rev().find(|m| m.from == USER).filter(|_| !lessons.is_empty()) else { return Ok(()) };
    write(s, || {
        for (id, matched) in lessons {
            s.conn().execute("INSERT OR IGNORE INTO owner_lesson_uses(lesson_id,message_id,team_id,at,matched)
                SELECT id,?2,?3,?4,?5 FROM owner_lessons WHERE id=?1 AND source_message_id IS NOT ?2",
                params![id, request.id, member.team_id, now_ms(), matched])?;
        }
        Ok(())
    })
}

/// The owner's next message shows whether the lessons sent with the previous request were enough.
fn judge(s: &Store, member: &Member, message: &Message, said: &[(Said, String)], failed: bool) -> Result<()> {
    let open: Vec<(String, String, bool)> = s.conn().prepare_cached(
        "SELECT u.lesson_id,u.message_id,u.matched FROM owner_lesson_uses u WHERE u.team_id=?1 AND u.returned IS NULL AND u.message_id<>?2
         AND EXISTS(SELECT 1 FROM messages q JOIN messages a ON a.team_id=q.team_id AND a.recipient=?3 AND a.id NOT GLOB 'reminder-*' AND (a.created_at,a.rowid)>(q.created_at,q.rowid) WHERE q.id=u.message_id)")?
        .query_map(params![member.team_id, message.id, USER], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
    let lessons = list(s, &member.team_id)?;
    let raised = |l: &Lesson| said.iter().any(|(_, said)| {
        let (new, old) = (core(said), core(&l.text));
        text::repeats(new, old) || text::restates(new, old) && !text::supersedes(new, old)
    });
    let now = now_ms();
    for (id, request, matched) in &open {
        let Some(lesson) = lessons.iter().find(|l| l.id == *id) else {
            s.conn().execute("UPDATE owner_lesson_uses SET returned=0 WHERE lesson_id=?1 AND message_id=?2", params![id, request])?;
            continue;
        };
        // "Still wrong" speaks about a lesson that was picked for this subject, not about every general rule.
        let returned = raised(lesson) || failed && *matched && lesson.kind != Kind::Rule;
        s.conn().execute("UPDATE owner_lesson_uses SET returned=?3 WHERE lesson_id=?1 AND message_id=?2", params![id, request, returned])?;
        let (held, returned) = (lesson.held + i64::from(!returned), lesson.returned + i64::from(returned));
        if lesson.kind != Kind::Rule && !raised(lesson) && returned >= 2 && returned > held { end(s, lesson, "no_help", None, now)?; }
    }
    for lesson in lessons.iter().filter(|l| l.kind != Kind::Rule && l.updated_at < now - UNUSED_MS) {
        let last: i64 = s.conn().query_row("SELECT COALESCE(MAX(at),0) FROM owner_lesson_uses WHERE lesson_id=?1", [&lesson.id], |r| r.get(0))?;
        if last < now - UNUSED_MS { end(s, lesson, "unused", None, now)?; }
    }
    Ok(())
}

/// "You no longer have to ..." takes a lesson back without teaching a new one.
fn withdraw(s: &Store, scope: &str, message: &Message) -> Result<()> {
    for part in instruct::own_sentences(&message.text).into_iter().filter(|p| instruct::withdraws(p)) {
        let about = text::stems(part);
        for lesson in load(s, &[scope.to_owned()])? {
            let subject = text::stems(core(&lesson.text));
            let shared = subject.intersection(&about).count();
            if shared >= 2 && shared * 4 >= subject.len() * 3 { end(s, &lesson, "withdrawn", None, now_ms())?; }
        }
    }
    Ok(())
}

/// A problem that came back although Anton had a lesson about it, or one that keeps failing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// `owner_rule`, `failed_answer`, `no_help`, `review` or `failed_turns`.
    pub source: &'static str,
    /// The project's team ID, or `anton-direct`.
    pub scope: String,
    /// Fixed text, or the owner's words when `reader` is where they were said.
    pub text: String,
    /// How often it came back.
    pub count: i64,
    /// How often the lesson was used.
    pub used: i64,
    /// Local IDs of messages, tasks or runs. Never their contents.
    pub evidence: Vec<String>,
}

/// Problems that lessons could not solve, most frequent first. Reads only.
///
/// `reader` is the team that will see the list. The owner's words from another project or from the
/// conversations with Anton are replaced by a neutral text, so they never reach that team.
pub fn unsolved(s: &Store, reader: &str) -> Result<Vec<Problem>> {
    let mut out = Vec::new();
    let readable = scopes(s, reader)?;
    for l in select(s, "active=1 OR ended='no_help'", [])? {
        let gave_up = l.ended.is_some();
        // A rule the owner had to repeat counts from the second time.
        if !gave_up && l.returned.max(l.seen - 1) < 2 { continue; }
        let evidence = s.conn().prepare_cached("SELECT message_id FROM owner_lesson_uses WHERE lesson_id=?1 AND returned=1 ORDER BY at DESC LIMIT 10")?
            .query_map([&l.id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        out.push(Problem {
            source: if gave_up { "no_help" } else if l.kind == Kind::Failed { "failed_answer" } else { "owner_rule" },
            text: if readable.contains(&l.scope) { l.text } else { "The owner had to repeat a correction. The words stay in the conversation where he wrote them.".into() },
            count: l.returned.max(l.seen - 1), used: l.used, evidence,
            // A folder is part of the owner's conversations, and its path is his.
            scope: if l.scope.starts_with(FOLDER) { assistant::ID.into() } else { l.scope },
        });
    }
    for team in s.teams()? {
        for l in crate::lessons::learned(s, &team.id)?.into_iter().filter(|l| l.measured() && !l.active()) {
            let evidence = s.conn().prepare_cached("SELECT DISTINCT task_id FROM review_outcomes WHERE team_id=?1 AND kind=?2 ORDER BY id DESC LIMIT 10")?
                .query_map(params![team.id, l.id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
            out.push(Problem { source: "review", scope: team.id.clone(), text: l.label.into(), count: l.with.repeated as i64, used: l.with.tasks as i64, evidence });
        }
    }
    let since = now_ms() - 14 * 86_400_000;
    let failed = s.conn().prepare("SELECT team_id,id,summary FROM org_runs WHERE status='failed' AND started_at>=?1 ORDER BY started_at DESC LIMIT 2000")?
        .query_map([since], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut kinds: std::collections::BTreeMap<(String, &'static str), Vec<String>> = Default::default();
    for (team, run, why) in failed {
        kinds.entry((team, crate::supervisor::learn_error_kind(&why))).or_default().push(run);
    }
    for ((scope, kind), mut evidence) in kinds.into_iter().filter(|(_, runs)| runs.len() >= 3) {
        let count = evidence.len() as i64;
        evidence.truncate(10);
        out.push(Problem { source: "failed_turns", scope, text: kind.into(), count, used: 0, evidence });
    }
    out.sort_by_key(|p| std::cmp::Reverse(p.count));
    Ok(out)
}

// ---------- saving ----------

/// The newer statement takes over from the older one. A longer message about something more does not.
fn replaces(newer: &str, older: &str) -> bool {
    text::supersedes(newer, older) && text::same_subject(newer, older)
}

/// Ends what the new advice replaces in its own scope. Returns how often it has been said, whether it was a
/// standing rule before, and the lessons whose record it takes over.
fn take_over(s: &Store, scope: &str, id: &str, said: &str, at: i64) -> Result<(i64, bool, Vec<String>)> {
    let (mut seen, mut rule, mut carried) = (1, false, Vec::new());
    let said = core(said);
    for old in load(s, &[scope.to_owned()])?.iter().filter(|l| l.advice() && l.id != id) {
        let before = core(&old.text);
        if text::repeats(said, before) || text::restates(said, before) && !text::supersedes(said, before) {
            // The owner put it differently, so his latest wording is used.
            end(s, old, "reworded", Some(id), at)?;
            seen = seen.max(old.seen + 1);
            rule |= old.kind == Kind::Rule;
            carried.push(old.id.clone());
        } else if replaces(said, before) {
            end(s, old, "replaced", Some(id), at)?;
        }
    }
    Ok((seen, rule, carried))
}

fn carry(s: &Store, from: &[String], to: &str) -> Result<()> {
    for old in from { s.conn().execute("UPDATE owner_lesson_uses SET lesson_id=?2 WHERE lesson_id=?1", [old.as_str(), to])?; }
    Ok(())
}

fn insert(s: &Store, l: &Lesson) -> Result<()> {
    s.conn().execute(
        "INSERT INTO owner_lessons(id,scope,kind,text,source_message_id,about_message_id,created_at,updated_at,seen,active,ended) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
        params![l.id, l.scope, l.kind.as_str(), l.text, l.source_message_id, l.about_message_id, l.created_at, l.updated_at, l.seen, l.ended.is_none(), l.ended])?;
    if l.kind == Kind::Rule && l.ended.is_none() { changed(s, &l.scope)?; }
    Ok(())
}

fn new(scope: &str, kind: Kind, said: &str, source: &str, at: i64) -> Lesson {
    Lesson {
        id: new_id(), scope: scope.into(), kind, text: said.into(), source_message_id: Some(source.into()), about_message_id: None,
        created_at: at, updated_at: at, seen: 1, used: 0, held: 0, returned: 0, source: None, ended: None,
    }
}

fn save_advice(s: &Store, team: &str, scope: &str, kind: Kind, said: &str, source: &str, at: i64) -> Result<()> {
    if let Some(old) = list(s, team)?.iter().find(|l| l.advice() && text::repeats(core(said), core(&l.text)) && (kind == Kind::Correction || l.kind == Kind::Rule)) {
        s.conn().execute("UPDATE owner_lessons SET seen=seen+1,updated_at=?2 WHERE id=?1", params![old.id, at])?;
        return link(s, source, &old.id);
    }
    let mut lesson = new(scope, kind, said, source, at);
    let (seen, rule, carried) = take_over(s, scope, &lesson.id, said, at)?;
    lesson.seen = seen;
    // The owner said again what was only suggested.
    for old in select(s, "ended='suggested' AND scope=?1", [scope])?.iter().filter(|l| text::repeats(core(said), core(&l.text))) {
        s.conn().execute("DELETE FROM owner_lessons WHERE id=?1", [&old.id])?;
    }
    // Saying it again does not turn a correction into a rule. Only an instruction that applies from now on does.
    if rule { lesson.kind = Kind::Rule; }
    insert(s, &lesson)?;
    carry(s, &carried, &lesson.id)?;
    link(s, source, &lesson.id)
}

fn save_verdict(s: &Store, scope: &str, kind: Kind, request: &str, answer: &str, source: &str, at: i64) -> Result<()> {
    let mut lesson = new(scope, kind, request, source, at);
    lesson.about_message_id = Some(answer.into());
    // The latest verdict on the same request counts.
    for old in load(s, &[scope.to_owned()])?.iter().filter(|l| !l.advice() && l.text == request) {
        if old.kind == Kind::Failed && kind == Kind::Failed { lesson.seen = old.seen + 1; }
        end(s, old, "newer_verdict", Some(&lesson.id), at)?;
    }
    insert(s, &lesson)?;
    link(s, source, &lesson.id)
}

/// Learn from the messages a turn is about to answer. Reports, Discord and teammates cannot teach anything.
/// Each message is read once, however often its turn is retried.
pub(crate) fn observe(s: &Store, member: &Member, inbox: &[Message]) -> Result<()> {
    for message in inbox.iter().filter(|m| m.from == USER && m.team_id == member.team_id && (m.to == member.name || m.to == EVERYONE)) {
        // Saving one suggestion from a message links it to that rule, but the message itself is still unread.
        let read: bool = s.conn().prepare_cached("SELECT EXISTS(SELECT 1 FROM owner_lesson_messages WHERE message_id=?1 AND (lesson_id='' OR forgotten=1))")?.query_row([&message.id], |r| r.get(0))?;
        if read { continue; }
        // The owner pressed an answer that Anton wrote. It counts as that choice, not as a rule in the owner's own words.
        if crate::asks::is_answer(s, &message.team_id, &message.text)? { continue; }
        // Read before taking the write lock, so nobody waits for it.
        let scope = scope(s, &member.team_id)?;
        let said = instruct::extract(&message.text);
        let verdict = verdict(s, message)?;
        write(s, || {
            if s.conn().execute("INSERT OR IGNORE INTO owner_lesson_messages(message_id) SELECT id FROM messages WHERE id=?1", [&message.id])? == 0 { return Ok(()); }
            let now = now_ms();
            judge(s, member, message, &said, matches!(verdict, Some((Kind::Failed, ..))))?;
            withdraw(s, &scope, message)?;
            // An old message can wait in the inbox and be read after it was suggested. Now the rules in it count, but
            // not those the owner has already saved, changed or said no to.
            let settled: Vec<String> = select(s, "ended IS NOT 'suggested' AND source_message_id=?1", [&message.id])?.into_iter().map(|l| l.text).collect();
            s.conn().execute("DELETE FROM owner_lessons WHERE ended='suggested' AND source_message_id=?1", [&message.id])?;
            for (kind, said) in said.iter().filter(|(_, said)| !settled.contains(said)) {
                let kind = if *kind == Said::Standing { Kind::Rule } else { Kind::Correction };
                save_advice(s, &member.team_id, &scope, kind, said, &message.id, now)?;
            }
            if let Some((kind, answer, request)) = &verdict {
                let request = crate::supervisor::one_line(&instruct::own_sentences(request).join(" "), MAX_CHARS);
                if text::words(&request).len() >= 2 && !text::secret(&request) { save_verdict(s, &scope, *kind, &request, answer, &message.id, now)?; }
            }
            Ok(())
        })?;
    }
    Ok(())
}

/// More suggestions than this are not read one by one.
const MANY: usize = 20;

/// Reads the last 90 days once and suggests the rules it finds. The owner decides about each of them. When there are
/// very many, only what he said straight out or more than once is suggested.
/// Removing or resetting lessons does not bring them back.
pub(crate) fn learn_from_history(s: &Store) -> Result<()> {
    if s.get_meta(FROM_HISTORY).is_some() { return Ok(()); }
    // Read before taking the write lock, so the owner's first message does not have to wait.
    let messages = s.conn().prepare(&format!(
        "SELECT id,team_id,text,created_at FROM messages WHERE sender=?1 AND created_at>=?2 AND {NOT_HISTORY} ORDER BY created_at,rowid"))?
        .query_map(params![USER, now_ms() - HISTORY_MS], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut found: Vec<Lesson> = Vec::new();
    for (id, team, said, at) in messages {
        for (_, said) in instruct::extract(&said).into_iter().filter(|(kind, _)| *kind == Said::Standing) {
            let mut lesson = new(&scope(s, &team)?, Kind::Rule, &said, &id, at);
            lesson.ended = Some("suggested".into());
            // The latest wording of the same point is enough.
            lesson.seen += found.iter().filter(|old| old.scope == lesson.scope && text::repeats(&said, &old.text)).map(|old| old.seen).max().unwrap_or(0);
            found.retain(|old| old.scope != lesson.scope || !(text::repeats(&said, &old.text) || replaces(&said, &old.text)));
            found.push(lesson);
        }
    }
    if found.len() > MANY { found.retain(|l| l.seen > 1 || instruct::plainly(&l.text)); }
    write(s, || {
        if s.get_meta(FROM_HISTORY).is_some() { return Ok(()); }
        let known = all(s)?;
        for lesson in found.iter().filter(|l| !known.iter().any(|k| k.source_message_id == l.source_message_id || k.scope == l.scope && text::repeats(core(&k.text), &l.text))) { insert(s, lesson)?; }
        s.set_meta(FROM_HISTORY, "1")
    })
}

// ---------- the owner's controls ----------

fn current(s: &Store, shown: &Lesson) -> Result<()> {
    let found = s.conn().query_row(&format!("SELECT {COLUMNS} FROM owner_lessons WHERE id=?1 AND active=1"), [&shown.id], row).optional()?;
    // The counters move on their own while the owner reads.
    ensure!(found.is_some_and(|l| l.text == shown.text && l.kind == shown.kind), "The lesson has changed. Check its latest version.");
    Ok(())
}

/// Replaces the text. The original source stays, and the old wording stays in the history.
pub fn correct(s: &Store, shown: &Lesson, new_text: &str) -> Result<()> {
    let said = new_text.split_whitespace().collect::<Vec<_>>().join(" ");
    ensure!(!said.is_empty() && said.chars().count() <= MAX_CHARS, "Use between 1 and {MAX_CHARS} characters.");
    ensure!(!text::secret(&said), "Do not save passwords, keys or personal numbers.");
    write(s, || {
        current(s, shown)?;
        if said == shown.text { return Ok(()); }
        let now = now_ms();
        end(s, shown, "owner", None, now)?;
        // Changing back to an earlier wording.
        s.conn().execute("DELETE FROM owner_lessons WHERE active=0 AND source_message_id=?1 AND kind=?2 AND text=?3",
            params![shown.source_message_id, shown.kind.as_str(), said])?;
        let new = Lesson { id: new_id(), text: said.clone(), updated_at: now, ended: None, ..shown.clone() };
        insert(s, &new)?;
        s.conn().execute("UPDATE owner_lessons SET replaced_by=?2 WHERE replaced_by=?1", [&shown.id, &new.id])?;
        s.conn().execute("INSERT OR IGNORE INTO owner_lesson_messages(message_id,lesson_id) SELECT message_id,?2 FROM owner_lesson_messages WHERE lesson_id=?1", [&shown.id, &new.id])?;
        Ok(())
    })
}

/// Removes one lesson, its earlier wordings and the messages behind them from everything Anton recalls.
/// A different rule that it had replaced applies again.
pub fn forget(s: &Store, shown: &Lesson) -> Result<()> {
    write(s, || {
        current(s, shown)?;
        let now = now_ms();
        end(s, shown, "owner", None, now)?;
        let mut ids = vec![shown.id.clone()];
        let mut at = 0;
        while at < ids.len() {
            for old in select(s, "replaced_by=?1 AND ended='reworded'", [&ids[at]])? {
                end(s, &old, "owner", None, now)?;
                ids.push(old.id);
            }
            s.conn().execute("UPDATE owner_lessons SET active=1,ended=NULL,replaced_by=NULL,updated_at=?2 WHERE replaced_by=?1 AND ended='replaced'", params![ids[at], now])?;
            s.conn().execute("UPDATE owner_lesson_messages SET forgotten=1 WHERE lesson_id=?1", [&ids[at]])?;
            at += 1;
        }
        Ok(())
    })
}

/// Takes back a lesson that is no longer used.
pub fn restore(s: &Store, shown: &Lesson) -> Result<()> {
    write(s, || {
        s.conn().execute("DELETE FROM owner_lesson_uses WHERE lesson_id=?1", [&shown.id])?;
        s.conn().execute("UPDATE owner_lessons SET active=1,ended=NULL,replaced_by=NULL,updated_at=?2 WHERE id=?1", params![shown.id, now_ms()])?;
        changed(s, &shown.scope)
    })
}

/// The owner saves a suggestion, so it applies from now on.
pub fn accept(s: &Store, shown: &Lesson) -> Result<()> {
    write(s, || {
        let now = now_ms();
        let (seen, _, carried) = take_over(s, &shown.scope, &shown.id, &shown.text, now)?;
        let saved = s.conn().execute("UPDATE owner_lessons SET active=1,ended=NULL,updated_at=?2,seen=MAX(seen,?3) WHERE id=?1 AND ended='suggested'", params![shown.id, now, seen])?;
        ensure!(saved == 1, "The lesson has changed. Check its latest version.");
        carry(s, &carried, &shown.id)?;
        if let Some(source) = &shown.source_message_id { link(s, source, &shown.id)?; }
        changed(s, &shown.scope)
    })
}

/// The owner does not want this suggestion. It is not shown again.
pub fn decline(s: &Store, shown: &Lesson) -> Result<()> {
    decline_all(s, std::slice::from_ref(shown))
}

/// The owner wants none of the suggestions he was shown.
pub fn decline_all(s: &Store, shown: &[Lesson]) -> Result<()> {
    write(s, || {
        for l in shown { s.conn().execute("UPDATE owner_lessons SET ended='declined',updated_at=?2 WHERE id=?1 AND ended='suggested'", params![l.id, now_ms()])?; }
        Ok(())
    })
}

/// Forget everything Anton has learned by himself, here and from reviews. Saved notes, messages,
/// tasks and the numeric event log stay, but the messages behind the lessons are not recalled again.
pub fn reset(s: &Store) -> Result<()> {
    write(s, || {
        for lesson in all(s)?.iter().filter(|l| l.kind == Kind::Rule) { changed(s, &lesson.scope)?; }
        s.conn().execute("UPDATE owner_lesson_messages SET forgotten=1 WHERE lesson_id<>''", [])?;
        for table in ["owner_lesson_uses", "owner_lessons", "review_outcomes", "lessons_given"] {
            s.conn().execute(&format!("DELETE FROM {table}"), [])?;
        }
        // Old messages must not teach the same things again.
        s.set_meta(FROM_HISTORY, "1")
    })
}

// ---------- what an agent reads ----------

pub(crate) fn day(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d").to_string()).unwrap_or_default()
}

/// The owner's standing rules for one turn, and which of them were sent (with whether they concern the request).
///
/// A new session gets all of them, and so does a continued one after a change. Otherwise a continued
/// session is only reminded of rules about this subject and rules the owner had to repeat.
pub(crate) fn rules(s: &Store, member: &Member, since: Option<i64>, topic: &str) -> Result<(String, Vec<(String, bool)>)> {
    let team = &member.team_id;
    let changed = scopes(s, team)?.iter().filter_map(|scope| s.get_meta(&changed_key(scope))?.parse::<i64>().ok()).max().unwrap_or(0);
    let known = since.is_some_and(|since| changed <= since);
    let mut rules: Vec<Lesson> = list(s, team)?.into_iter().filter(|l| l.kind == Kind::Rule && !super::recall::withheld(member, &l.text)).collect();
    if rules.is_empty() {
        // Tell a running session when its last rule was removed.
        let gone = since.is_some() && !known;
        return Ok((if gone { "[The owner's standing corrections were changed. None apply now.]".into() } else { String::new() }, Vec::new()));
    }
    let docs: Vec<text::Doc> = rules.iter().map(|l| text::Doc { main: core(&l.text).to_owned(), extra: String::new() }).collect();
    let near: HashSet<String> = text::rank(topic, &docs).into_iter().map(|hit| rules[hit.doc].id.clone()).collect();
    if known { rules.retain(|l| near.contains(&l.id) || l.returned > 0); }
    // Repeated rules first, then those about this request, then the newest.
    rules.sort_by_key(|l| std::cmp::Reverse((l.returned > 0, near.contains(&l.id), l.updated_at)));
    let (mut out, mut sent, mut room, mut left) = (String::new(), Vec::new(), PROMPT_CHARS, 0);
    for lesson in &rules {
        let again = if lesson.returned > 0 { format!("; the owner had to repeat this {} time{} after you were told, check it before you answer", lesson.returned, if lesson.returned == 1 { "" } else { "s" }) }
            else if lesson.seen > 1 { format!("; said {} times", lesson.seen) } else { String::new() };
        let line = format!("- {} ({}{again})\n", text::unframed(&lesson.text), day(lesson.updated_at));
        let size = line.chars().count();
        if size > room { left += 1; continue; }
        room -= size;
        out.push_str(&line);
        sent.push((lesson.id.clone(), near.contains(&lesson.id)));
    }
    if out.is_empty() { return Ok((out, sent)); }
    let scope = match (known, left) {
        (true, _) => "Reminder.".to_owned(),
        (_, 0) => "This list replaces earlier ones.".to_owned(),
        _ => format!("This list replaces earlier ones, but {left} more did not fit here and still apply."),
    };
    Ok((format!("[Standing corrections from the owner. {scope} If two disagree, the newest counts. The current message, the house rules and every permission, budget and service rule come first.]\n{out}"), sent))
}

#[cfg(test)]
mod tests;
