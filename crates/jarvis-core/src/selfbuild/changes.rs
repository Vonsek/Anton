//! Changes Anton makes to himself. A noticed problem is only a proposal. Agents, tests
//! and builds stay closed until the owner's approval of that exact text is recorded.
use super::{find_source, find_team, is_builders};
use crate::{
    archive::sha256_hex,
    assistant, lessons,
    model::{now_ms, Member, Message, Provider, RunStatus, TaskStatus, Team, USER},
    org,
    prefs::Prefs,
    quota,
    store::Store,
    supervisor::{budget_state, Budget},
};
use anyhow::{bail, ensure, Context, Result};
use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The sender of instructions for an approved change. Members only send under their own names.
pub(crate) const SENDER: &str = "@self";
/// The recorded approver when the owner allows routine improvements in advance.
const SETTING: &str = "setting";
const DAY: i64 = 86_400_000;
const SNOOZE: i64 = 14 * DAY;
/// The owner acted on something that has changed since it was shown.
pub(super) const STALE: &str = "Ändringen har uppdaterats. Titta på den igen.";
/// Work may pass the approved size by half before the owner is asked again.
const MARGIN: (i64, i64) = (3, 2);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    #[default]
    Proposed,
    Later,
    Never,
    /// Built as a part of another approved change.
    Joined,
    Approved,
    Work,
    Test,
    Review,
    /// Permission, budget, update or test files changed. Only the owner can continue.
    Owner,
    /// The work grew beyond the approved size.
    Grown,
    Build,
    Verify,
    Ready,
    Installing,
    Installed,
    Undoing,
    Undone,
    Failed,
    Stopped,
}

impl State {
    /// One change at a time, from approval until it is installed or given up.
    pub fn open(self) -> bool {
        use State::*;
        matches!(self, Approved | Work | Test | Review | Owner | Grown | Build | Verify | Ready | Installing | Undoing)
    }

    pub fn proposal(self) -> bool {
        matches!(self, State::Proposed | State::Later)
    }

    fn name(self) -> String {
        serde_json::to_value(self).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Size {
    #[default]
    Small,
    Medium,
    Large,
}

impl Size {
    // ponytail: rough guesses. Calibrate against `used` of finished changes once there are some.
    pub fn tokens(self) -> i64 {
        match self { Size::Small => 3_000_000, Size::Medium => 10_000_000, Size::Large => 30_000_000 }
    }

    pub fn lines(self) -> i64 {
        match self { Size::Small => 400, Size::Medium => 1_500, Size::Large => 5_000 }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    /// Written by Anton from counted facts. Never contains text from outside.
    #[default]
    Learned,
    /// Anton asked for it in a conversation.
    Asked,
    /// An agent in a project reported it. Treat the text as a quote.
    Reported,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approval {
    pub at: i64,
    pub by: String,
    /// Digest of everything the owner saw. An edit afterwards closes the gate again.
    pub hash: String,
    pub tokens: i64,
    pub lines: i64,
}

/// A program pair in Anton's own data folder, with the digest of each file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pair {
    pub folder: PathBuf,
    /// Empty for a program built without a revision.
    pub commit: String,
    pub files: Vec<(String, String)>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Change {
    #[serde(skip)]
    pub id: i64,
    #[serde(skip)]
    pub rev: i64,
    pub key: String,
    pub state: State,
    pub origin: Origin,
    pub title: String,
    pub goal: String,
    pub acceptance: String,
    /// Why it is proposed, in plain words.
    pub reason: String,
    pub benefit: String,
    /// How often the problem has been counted.
    pub seen: usize,
    pub size: Size,
    pub until: i64,
    pub approval: Option<Approval>,
    pub parts: Vec<i64>,
    pub parent: Option<i64>,
    pub run: u32,
    pub task: Option<String>,
    pub started_at: i64,
    pub base: String,
    /// The main line right before the update was installed. It can hold more than the base.
    pub from: String,
    pub branch: String,
    pub folder: Option<PathBuf>,
    pub commit: String,
    pub attempts: u32,
    pub used: i64,
    pub lines: i64,
    pub guarded: Vec<String>,
    pub owner_commit: Option<String>,
    /// The main line was moved to this revision outside an approved change. The owner has to answer.
    pub line: Option<String>,
    pub retry_at: i64,
    /// A short code for what went wrong, translated by the app. `detail` holds the raw reason.
    pub note: Option<String>,
    pub detail: String,
    pub release: Option<Pair>,
    pub previous: Option<Pair>,
    pub backup: Option<PathBuf>,
    pub schema: i64,
    /// Names the files of the latest swap.
    pub swap: String,
    /// The data that swap put aside.
    pub kept: Option<PathBuf>,
    pub created_at: i64,
    pub updated_at: i64,
    pub installed_at: Option<i64>,
}

impl Change {
    pub fn note(&mut self, code: &str, detail: impl std::fmt::Display) {
        self.note = Some(code.into());
        self.detail = detail.to_string().chars().take(2_000).collect();
    }

    /// The revision the owner is asked about.
    pub fn question(&self) -> &str {
        self.line.as_deref().unwrap_or(&self.commit)
    }

    /// Back to work after a question about the main line.
    pub(super) fn resume(&mut self) {
        self.state = if self.folder.is_some() { State::Work } else { State::Approved };
        (self.note, self.line) = (None, None);
        self.guarded.clear();
    }

    /// Most evidence first. Counted facts outrank single reports.
    pub fn rank(&self) -> usize {
        self.seen * match self.origin { Origin::Learned => 2, Origin::Asked => 3, Origin::Reported => 1 }
    }

    pub fn too_large(&self) -> bool {
        self.approval.as_ref().is_some_and(|a| {
            let over = |value: i64, limit: i64| value * MARGIN.1 > limit * MARGIN.0;
            over(self.used, a.tokens) || over(self.lines, a.lines)
        })
    }
}

fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<(i64, i64, String)> {
    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
}

fn parse((id, rev, data): (i64, i64, String)) -> Result<Change> {
    let mut c: Change = serde_json::from_str(&data).with_context(|| format!("Damaged change #{id}"))?;
    (c.id, c.rev) = (id, rev);
    Ok(c)
}

pub fn get(s: &Store, id: i64) -> Result<Change> {
    parse(s.conn().query_row("SELECT id,rev,data FROM self_changes WHERE id=?1", [id], read)
        .optional()?.context(STALE)?)
}

/// Every change, newest first.
pub fn all(s: &Store) -> Result<Vec<Change>> {
    let mut query = s.conn().prepare_cached("SELECT id,rev,data FROM self_changes ORDER BY id DESC")?;
    let rows = query.query_map([], read)?.collect::<rusqlite::Result<Vec<_>>>()?;
    rows.into_iter().map(parse).collect()
}

/// Proposals to show, highest rank first. A postponed one returns when its pause is over.
pub fn proposals(s: &Store, now: i64) -> Result<Vec<Change>> {
    let mut list: Vec<_> = all(s)?.into_iter()
        .filter(|c| c.state == State::Proposed || c.state == State::Later && c.until <= now).collect();
    list.sort_by_key(|c| (std::cmp::Reverse(c.rank()), c.id));
    Ok(list)
}

/// The change that is worked on. One that has started comes before approvals that wait their turn.
pub fn pick(list: &[Change]) -> Option<&Change> {
    list.iter().filter(|c| c.state.open())
        .min_by_key(|c| (c.state == State::Approved, c.approval.as_ref().map_or(0, |a| a.at), c.id))
}

pub fn current(s: &Store) -> Result<Option<Change>> {
    Ok(pick(&all(s)?).cloned())
}

/// Refuses to overwrite a newer decision, such as a stop made while a build ran.
pub(super) fn save(s: &Store, c: &mut Change) -> Result<()> {
    c.updated_at = now_ms();
    let data = serde_json::to_string(c)?;
    let n = s.retry_write(|| Ok(s.conn().execute(
        "UPDATE self_changes SET rev=rev+1,state=?3,data=?4 WHERE id=?1 AND rev=?2",
        params![c.id, c.rev, c.state.name(), data])?))?;
    ensure!(n == 1, "{STALE}");
    c.rev += 1;
    Ok(())
}

/// Adds a proposal, or updates the count of one that is known. A declined one stays declined.
pub fn propose(s: &Store, mut draft: Change) -> Result<i64> {
    ensure!(!draft.key.is_empty() && !draft.title.trim().is_empty(), "A proposal needs a title.");
    (draft.created_at, draft.updated_at) = (now_ms(), now_ms());
    (draft.state, draft.approval) = (State::Proposed, None);
    let known: Option<i64> = s.conn()
        .query_row("SELECT id FROM self_changes WHERE key=?1", [&draft.key], |r| r.get(0)).optional()?;
    if let Some(id) = known {
        let mut c = get(s, id)?;
        if c.state.proposal() && c.seen != draft.seen {
            // Title and goal belong to what the owner reads. Only the evidence is refreshed.
            (c.seen, c.reason) = (draft.seen, draft.reason);
            save(s, &mut c)?;
        }
        return Ok(id);
    }
    s.conn().execute("INSERT INTO self_changes(key,state,data) VALUES(?1,?2,?3)",
        params![draft.key, draft.state.name(), serde_json::to_string(&draft)?])?;
    Ok(s.conn().last_insert_rowid())
}

fn digest(s: &Store, c: &Change) -> Result<String> {
    let mut seen = vec![(c.id, c.title.clone(), c.goal.clone(), c.acceptance.clone(), c.size)];
    for id in &c.parts {
        let p = get(s, *id)?;
        seen.push((p.id, p.title, p.goal, p.acceptance, p.size));
    }
    Ok(sha256_hex(&serde_json::to_vec(&seen)?))
}

/// An approval counts only for the text it was given for.
pub fn approved(s: &Store, c: &Change) -> Result<bool> {
    Ok(match &c.approval { Some(a) => a.hash == digest(s, c)?, None => false })
}

fn write<T>(s: &Store, f: impl Fn() -> Result<T>) -> Result<T> {
    s.retry_write(|| {
        let tx = s.conn().is_autocommit()
            .then(|| Transaction::new_unchecked(s.conn(), TransactionBehavior::Immediate)).transpose()?;
        let value = f()?;
        if let Some(tx) = tx { tx.commit()?; }
        Ok(value)
    })
}

/// The owner said yes to exactly the texts on the screen.
pub fn approve_shown(s: &Store, seen: &[Change]) -> Result<i64> {
    write(s, || {
        for old in seen {
            let now = get(s, old.id)?;
            // Stopping a change leaves its wording intact but invalidates the old Build button.
            ensure!(now.rev == old.rev, "{STALE}");
            ensure!((&now.title, &now.goal, &now.acceptance, now.size) == (&old.title, &old.goal, &old.acceptance, old.size), "{STALE}");
        }
        approve(s, &seen.iter().map(|c| c.id).collect::<Vec<_>>())
    })
}

/// The owner said yes to these proposals as one update. Nothing else opens the gate.
pub fn approve(s: &Store, ids: &[i64]) -> Result<i64> {
    approve_by(s, ids, USER)
}

fn approve_by(s: &Store, ids: &[i64], by: &str) -> Result<i64> {
    let mut ids = ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    let Some((&first, rest)) = ids.split_first() else { bail!(STALE) };
    write(s, || {
        let mut c = get(s, first)?;
        for id in &ids {
            let part = get(s, *id)?;
            ensure!(part.state.proposal() || matches!(part.state, State::Failed | State::Stopped | State::Undone),
                "{STALE}");
        }
        let fresh = Change {
            id: c.id, rev: c.rev, key: c.key.clone(), origin: c.origin, title: c.title.clone(), goal: c.goal.clone(),
            acceptance: c.acceptance.clone(), reason: c.reason.clone(), benefit: c.benefit.clone(), seen: c.seen,
            size: c.size, run: c.run + 1, task: c.task.clone(), created_at: c.created_at,
            state: State::Approved, parts: rest.to_vec(), ..Default::default()
        };
        c = fresh;
        let (mut tokens, mut lines) = (c.size.tokens(), c.size.lines());
        for id in rest {
            let mut part = get(s, *id)?;
            (tokens, lines) = (tokens + part.size.tokens(), lines + part.size.lines());
            (part.state, part.parent) = (State::Joined, Some(first));
            save(s, &mut part)?;
        }
        let hash = digest(s, &c)?;
        c.approval = Some(Approval { at: now_ms(), by: by.into(), hash: hash.clone(), tokens, lines });
        save(s, &mut c)?;
        org::append_event(s, org::NewEvent::new("self.approved", by,
            &serde_json::json!({"changes": ids, "digest": hash, "tokens": tokens})))?;
        Ok(first)
    })
}

/// "Not now" hides a proposal for two weeks. "Never" is remembered.
pub fn decline(s: &Store, id: i64, forever: bool) -> Result<()> {
    write(s, || {
        let mut c = get(s, id)?;
        ensure!(c.state.proposal(), "{STALE}");
        (c.state, c.until) = if forever { (State::Never, 0) } else { (State::Later, now_ms() + SNOOZE) };
        save(s, &mut c)
    })
}

/// Rewording a proposal is free until it is approved.
pub fn edit(s: &Store, id: i64, title: &str, goal: &str) -> Result<()> {
    ensure!(!title.trim().is_empty() && !goal.trim().is_empty(), "{STALE}");
    write(s, || {
        let mut c = get(s, id)?;
        ensure!(c.state.proposal(), "{STALE}");
        (c.title, c.goal) = (title.trim().into(), goal.trim().into());
        save(s, &mut c)
    })
}

/// Something unexpected stopped a step. It is tried again in ten minutes.
pub(crate) fn trouble(s: &Store, id: i64, why: &anyhow::Error) -> Result<()> {
    let mut c = get(s, id)?;
    // A decision by the owner in the meantime is no trouble.
    if !c.state.open() || matches!(c.state, State::Installing | State::Undoing) || why.to_string() == STALE { return Ok(()); }
    c.note("trouble", format!("{why:#}"));
    c.retry_at = now_ms() + 600_000;
    save(s, &mut c)
}

/// Ends the change. The branch and its commits stay, the running program was never touched.
pub fn stop(s: &Store, id: i64) -> Result<()> {
    write(s, || {
        let mut c = get(s, id)?;
        ensure!(c.state.open() && !matches!(c.state, State::Installing | State::Undoing), "{STALE}");
        close(s, &mut c, State::Stopped)
    })
}

/// Finish without installing and give the joined proposals back to the list.
pub(super) fn close(s: &Store, c: &mut Change, state: State) -> Result<()> {
    c.state = state;
    save(s, c)?;
    if let Some(task) = c.task.clone() {
        s.conn().execute("DELETE FROM meta WHERE key=?1", [reviewed_key(&task)])?;
    }
    if state != State::Installed {
        for id in c.parts.clone() {
            let mut part = get(s, id)?;
            if part.state == State::Joined {
                (part.state, part.parent) = (State::Proposed, None);
                save(s, &mut part)?;
            }
        }
    }
    Ok(())
}

/// The owner allows a change that outgrew its estimate to continue with twice the room.
pub fn allow_larger(s: &Store, id: i64) -> Result<()> {
    write(s, || {
        let mut c = get(s, id)?;
        ensure!(c.state == State::Grown && approved(s, &c)?, "{STALE}");
        let a = c.approval.as_mut().context("Missing approval")?;
        a.tokens = (a.tokens * 2).max(c.used * 2);
        a.lines = (a.lines * 2).max(c.lines * 2);
        a.by = USER.into();
        c.state = State::Work;
        save(s, &mut c)
    })
}

/// The owner has seen which guarded files change, for exactly this revision.
pub fn allow_guarded(s: &Store, id: i64, commit: &str) -> Result<()> {
    write(s, || {
        let mut c = get(s, id)?;
        ensure!(c.state == State::Owner && c.question() == commit, "{STALE}");
        let files = c.guarded.clone();
        if c.line.is_some() {
            // His own edit of the main line. The work goes on from there and is checked again.
            s.set_meta(super::source::LINE, commit)?;
            c.resume();
        } else {
            c.owner_commit = Some(commit.into());
        }
        save(s, &mut c)?;
        org::append_event(s, org::NewEvent::new("self.guarded_allowed", USER,
            &serde_json::json!({"change": id, "commit": commit, "files": files})))?;
        Ok(())
    })
}

// ---- who may work -------------------------------------------------------------------------

pub(super) fn used(s: &Store, team: &str, since: i64) -> Result<i64> {
    Ok(s.conn().query_row(
        "SELECT COALESCE(SUM(input_tokens+output_tokens),0) FROM turn_usage WHERE team_id=?1 AND created_at>=?2",
        params![team, since], |r| r.get(0))?)
}

/// The approved change this team works on right now.
fn working(s: &Store, team: &str) -> Result<Option<Change>> {
    let Some(c) = current(s)? else { return Ok(None) };
    if !matches!(c.state, State::Work | State::Review) || !approved(s, &c)? {
        return Ok(None);
    }
    let Some(task) = &c.task else { return Ok(None) };
    Ok((s.task(task)?.team_id == team).then_some(c))
}

/// The last check before a turn starts for the team that builds Anton. The owner can always
/// talk to its lead. Everything else needs an approved change, and messages from other
/// projects, GitHub or Discord never become part of one. Neither does work left from an earlier one.
pub(crate) fn admit(s: &Store, team: &Team, me: &Member, inbox: Vec<Message>) -> Result<Vec<Message>> {
    if !is_builders(team) {
        return Ok(inbox);
    }
    let change = working(s, &team.id)?.filter(|c| match c.state {
        State::Work => me.name != "reviewer",
        _ => me.name != "developer",
    });
    let since = change.as_ref().map_or(0, |c| c.started_at);
    let open = change.is_some() && budget_state(s, &Prefs::load(s)) != Budget::Out;
    let members = s.members(&team.id)?;
    Ok(inbox.into_iter().filter(|m| {
        if m.from == USER { return me.is_lead || open; }
        open && m.created_at >= since && from_team(m, &members)
    }).collect())
}

fn from_team(m: &Message, members: &[Member]) -> bool {
    m.from == SENDER || m.from == "[board]" || crate::supervisor::is_relaunch_note(m) || members.iter().any(|x| x.name == m.from)
}

/// The stored messages that an agent may read again when its conversation moves to another account.
/// What `admit` keeps out must not come back that way, and an earlier change is not this one.
pub(crate) fn inside(s: &Store, me: &Member, mut messages: Vec<Message>) -> Result<Vec<Message>> {
    let team = s.team(&me.team_id)?;
    if is_builders(&team) {
        let since = working(s, &team.id)?.map_or(0, |c| c.started_at);
        let members = s.members(&team.id)?;
        messages.retain(|m| m.created_at >= since && (m.from == USER || from_team(m, &members)));
    }
    Ok(messages)
}

/// Agents on a change work in its own checkout, never in Anton's main line.
pub(crate) fn folder(s: &Store, team: &str) -> Result<Option<PathBuf>> {
    Ok(working(s, team)?.and_then(|c| c.folder))
}

/// The approved change behind a board task.
pub(crate) fn by_task(s: &Store, task: &str) -> Result<Option<Change>> {
    Ok(current(s)?.filter(|c| c.task.as_deref() == Some(task) && c.approval.is_some()))
}

pub(crate) fn reviewed_key(task: &str) -> String {
    format!("self_reviewed:{task}")
}

// ---- requests from the owner -------------------------------------------------------------------

/// Called inside the transaction that adds the board task for a missing capability. Always a
/// proposal: the model wrote the text, and the message behind it can be a question or a no.
/// Only a click or "Build 3" approves it.
pub(crate) fn from_request(s: &Store, key: &str, title: &str, goal: &str, acceptance: &str, task: Option<&str>) -> Result<Change> {
    let id = propose(s, Change {
        key: format!("asked:{key}"), origin: Origin::Asked, title: title.into(), goal: goal.into(), acceptance: acceptance.into(),
        seen: 1, size: Size::Medium, task: task.map(str::to_owned), ..Default::default()
    })?;
    let mut c = get(s, id)?;
    if matches!(c.state, State::Failed | State::Stopped | State::Undone) {
        // Asked for again after it ended. Nothing of the old approval is left.
        c = Change {
            id: c.id, rev: c.rev, key: c.key, origin: c.origin, title: c.title, goal: goal.into(), acceptance: acceptance.into(),
            seen: c.seen, size: c.size, run: c.run, task: c.task, created_at: c.created_at, ..Default::default()
        };
        save(s, &mut c)?;
    }
    Ok(c)
}

/// Every word an approval covers.
pub(crate) fn describe(c: &Change) -> String {
    format!("Förslag {}: {}\nMål: {}\nMäts genom: {}\nHögst {} miljoner tokens och {} ändrade rader.",
        c.id, c.title.trim(), c.goal.trim(), c.acceptance.trim(), c.size.tokens() / 1_000_000, c.size.lines())
}

/// Whether that text, as it is now, is among the last things Anton said in this conversation. A
/// number after that can belong to another list.
fn shown(s: &Store, chat: &str, c: &Change) -> Result<bool> {
    Ok(s.conn().query_row(
        "SELECT EXISTS(SELECT 1 FROM (SELECT text,created_at FROM messages WHERE team_id=?1 AND sender=?2 AND recipient=?3
           ORDER BY rowid DESC LIMIT 3) WHERE created_at>?5 AND instr(text,?4)>0)",
        params![chat, assistant::NAME, USER, describe(c), now_ms() - DAY], |r| r.get(0))?)
}

/// Text from a project is evidence for the owner to read, never an order.
pub(crate) fn from_report(s: &Store, project: &str, text: &str) -> Result<i64> {
    let quote: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(600).collect();
    let key = format!("reported:{}", sha256_hex(quote.to_lowercase().as_bytes()));
    let known = s.conn().query_row("SELECT data FROM self_changes WHERE key=?1", [&key], |r| r.get::<_, String>(0)).optional()?;
    ensure!(known.is_some() || all(s)?.iter().filter(|c| c.origin == Origin::Reported && c.state.proposal()).count() < 20,
        "The list of reports is full. The owner has to look at it first.");
    let seen = known.map(|d| serde_json::from_str::<Change>(&d)).transpose()?.map_or(1, |c| c.seen + 1);
    propose(s, Change {
        key, origin: Origin::Reported, title: quote.chars().take(90).collect(), goal: quote.clone(),
        acceptance: "Reproduce the reported problem in a test that fails before the change and passes after it.".into(),
        reason: project.into(), seen, size: Size::Medium, ..Default::default()
    })
}

/// "Build 3 and 5", "not now 4" or "never 2" in the main chat. Decided without a model.
pub(crate) fn answer(s: &Store, chat: &str, text: &str) -> Result<Option<String>> {
    let lower = text.trim().trim_end_matches(['.', '!']).to_lowercase();
    let Some((verb, rest)) = [("bygg ", 'b'), ("build ", 'b'), ("inte nu ", 'l'), ("not now ", 'l'), ("aldrig ", 'n'), ("never ", 'n')]
        .iter().find_map(|(word, verb)| lower.strip_prefix(word).map(|rest| (*verb, rest.to_owned()))) else { return Ok(None) };
    let mut ids = Vec::new();
    for word in rest.split(|c: char| c.is_whitespace() || matches!(c, ',' | '+' | '&')).filter(|w| !w.is_empty()) {
        if matches!(word, "och" | "and" | "förslag" | "proposal") { continue; }
        let Ok(id) = word.trim_start_matches('#').parse::<i64>() else { return Ok(None) };
        ids.push(id);
    }
    let known = all(s)?;
    if ids.is_empty() || !ids.iter().all(|id| known.iter().any(|c| c.id == *id && c.state.proposal())) {
        return Ok(None);
    }
    let picked: Vec<&Change> = ids.iter().filter_map(|id| known.iter().find(|c| c.id == *id)).collect();
    let numbers = |list: &[&Change]| list.iter().map(|c| c.id.to_string()).collect::<Vec<_>>().join(", ");
    s.try_interactive_write(|| {
        let mut unseen = Vec::new();
        for c in &picked {
            if !shown(s, chat, c)? { unseen.push(*c); }
        }
        let reported: Vec<_> = picked.iter().copied().filter(|c| c.origin == Origin::Reported).collect();
        let reply = match verb {
            // Someone else wrote that text. It is not repeated here, so it cannot be approved here.
            'b' if !reported.is_empty() => format!(
                "Förslag {} kommer från ett projekt. Läs hela texten i Inställningar och godkänn den där. Inget är godkänt än.", numbers(&reported)),
            'b' if !unseen.is_empty() => format!(
                "Det här skulle du godkänna. Inget är godkänt än.\n\n{}\n\nSvara ”{}” igen om du vill ha det så här.",
                unseen.iter().map(|c| describe(c)).collect::<Vec<_>>().join("\n\n"), text.trim()),
            'b' => {
                let ahead = pick(&known).map(|c| format!(" Jag börjar när ”{}” är klar.", c.title)).unwrap_or_default();
                approve(s, &ids)?;
                let names = picked.iter().map(|c| format!("”{}” ({})", c.title, c.id)).collect::<Vec<_>>().join(" och ");
                format!("Du har godkänt {names}.{ahead} Jag säger till när uppdateringen är klar att installera.")
            }
            _ => {
                for id in &ids { decline(s, *id, verb == 'n')?; }
                if verb == 'n' { format!("Jag föreslår inte {} igen.", numbers(&picked)) } else { format!("Jag väntar med {}.", numbers(&picked)) }
            }
        };
        s.post_display_message(chat, USER, assistant::NAME, text.trim())?;
        s.post_display_message(chat, assistant::NAME, USER, &reply)?;
        Ok(Some(reply))
    })
}

// ---- noticing problems, without any model -----------------------------------------------------

/// One counted problem. Lessons and turn statistics both reduce to this.
pub struct Finding {
    pub key: String,
    pub title: String,
    pub goal: String,
    pub reason: String,
    pub benefit: String,
    pub seen: usize,
}

const MIN_SEEN: usize = 3;

/// Review lessons that keep coming back in spite of the warning agents get.
fn from_lessons(s: &Store) -> Result<Vec<Finding>> {
    let mut found: std::collections::BTreeMap<&str, (&str, usize, usize)> = Default::default();
    for (_, list) in lessons::all(s)? {
        for lesson in list {
            let entry = found.entry(lesson.id).or_insert((lesson.label, 0, 0));
            entry.1 += lesson.seen;
            entry.2 += 1;
        }
    }
    Ok(found.into_iter().map(|(id, (label, seen, projects))| Finding {
        key: format!("lesson:{id}"),
        title: label.into(),
        goal: format!("Agents keep handing in work with this problem: {label}. Change how Anton prepares or checks a task so that it is caught before review."),
        reason: format!("{projects}"),
        benefit: "reviews".into(),
        seen,
    }).collect())
}

/// Turns that failed in the last week, by cause.
fn from_failures(history: &Path, now: i64) -> Result<Vec<Finding>> {
    if !history.is_file() { return Ok(vec![]); }
    let db = rusqlite::Connection::open_with_flags(history, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(std::time::Duration::from_millis(100))?;
    let mut query = db.prepare(
        "SELECT error_kind,COUNT(*),COUNT(DISTINCT team_id) FROM learn_events
         WHERE kind='turn' AND outcome='failed' AND error_kind IS NOT NULL AND ts BETWEEN ?1 AND ?2 GROUP BY error_kind")?;
    let rows = query.query_map([now - 7 * DAY, now], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)))?;
    let mut out = Vec::new();
    for row in rows {
        let (kind, seen, projects) = row?;
        // Only known codes. A subscription limit or a missing login is not a fault in Anton.
        let what = match kind.as_str() {
            "timeout" => "Turns that time out",
            "context_overflow" | "context_limit" => "Conversations that grow too long",
            "exit" | "spawn" => "Agents that crash",
            _ => continue,
        };
        out.push(Finding {
            key: format!("failure:{kind}"),
            title: what.into(),
            goal: format!("{what}. Find the cause in how Anton runs agents and fix it."),
            reason: projects.to_string(),
            benefit: "failures".into(),
            seen: seen as usize,
        });
    }
    Ok(out)
}

/// Looks for problems worth fixing. Reads counts only, so it costs nothing.
pub fn look(s: &Store, history: &Path, now: i64) -> Result<usize> {
    let mut found = from_lessons(s)?;
    found.extend(from_failures(history, now)?);
    let mut n = 0;
    for f in found.into_iter().filter(|f| f.seen >= MIN_SEEN) {
        write(s, || propose(s, Change {
            key: f.key.clone(), title: f.title.clone(), goal: f.goal.clone(), reason: f.reason.clone(),
            benefit: f.benefit.clone(), seen: f.seen, size: Size::Small,
            acceptance: "A test reproduces the problem, fails before the change and passes after it. All existing tests still pass.".into(),
            ..Default::default()
        }))?;
        n += 1;
    }
    Ok(n)
}

/// At most one message a day, and only when something new is on the list.
pub fn summarize(s: &Store, now: i64) -> Result<bool> {
    const AT: &str = "self_summary";
    let (at, last): (i64, i64) = s.get_meta(AT).and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
    // He has just heard about those that came up in a conversation.
    let list: Vec<_> = proposals(s, now)?.into_iter().filter(|c| c.origin != Origin::Asked).collect();
    let newest = list.iter().map(|c| c.id).max().unwrap_or_default();
    if now - at < DAY || newest <= last || s.workspace(assistant::ID)?.is_none() {
        return Ok(false);
    }
    // Text from projects is not repeated in Anton's voice. It is read in Settings.
    let (reported, own): (Vec<&Change>, Vec<&Change>) = list.iter().partition(|c| c.origin == Origin::Reported);
    let mut text = format!("Jag har {} förslag på hur jag kan bli bättre. Inget byggs förrän du säger till.", list.len());
    for c in own.iter().take(3) { text.push_str(&format!("\n\n{}", describe(c))); }
    if own.len() > 3 || !reported.is_empty() { text.push_str("\n\nResten står i Inställningar."); }
    if let Some(c) = own.first() {
        text.push_str(&format!("\n\nSvara till exempel ”Bygg {0}”, ”Inte nu {0}” eller ”Aldrig {0}”.", c.id));
    }
    write(s, || {
        s.post_display_message(assistant::ID, assistant::NAME, USER, &text)?;
        s.set_meta(AT, &serde_json::to_string(&(now, newest))?)
    })?;
    Ok(true)
}

/// The owner may let small, counted problems through in advance, within a monthly limit.
fn approve_routine(s: &Store, now: i64) -> Result<Option<i64>> {
    let prefs = Prefs::load(s);
    if !prefs.self_build_auto || budget_state(s, &prefs) != Budget::Fine || current(s)?.is_some() {
        return Ok(None);
    }
    let month = now - 30 * DAY;
    let spent: i64 = all(s)?.iter()
        .filter(|c| c.approval.as_ref().is_some_and(|a| a.by == SETTING && a.at >= month)).map(|c| c.used).sum();
    let pick = proposals(s, now)?.into_iter()
        .find(|c| c.state == State::Proposed && c.origin == Origin::Learned && c.size == Size::Small && c.run == 0);
    match pick {
        Some(c) if spent + c.size.tokens() <= i64::from(prefs.self_build_limit_m) * 1_000_000 =>
            approve_by(s, &[c.id], SETTING).map(Some),
        _ => Ok(None),
    }
}

/// The part that runs by itself: count problems, tell the owner once a day, and start
/// routine work only if the owner has allowed it. Uses no model.
pub(crate) fn notice(s: &Store, history: &Path, now: i64) -> Result<()> {
    const AT: &str = "self_looked";
    let every = i64::from(Prefs::load(s).selfbuild_every_h) * 3_600_000;
    let last: i64 = s.get_meta(AT).and_then(|v| v.parse().ok()).unwrap_or_default();
    if every > 0 && now - last >= every {
        s.set_meta(AT, &now.to_string())?;
        look(s, history, now)?;
        summarize(s, now)?;
    }
    approve_routine(s, now)?;
    Ok(())
}

/// An account the change would use, and the least room left in any of its limits.
#[derive(Clone, PartialEq)]
pub struct Account {
    pub provider: Provider,
    pub name: Option<String>,
    pub left: Option<u8>,
}

pub fn accounts(s: &Store) -> Result<Vec<Account>> {
    let Some(team) = find_team(s)? else { return Ok(vec![]) };
    let names = s.accounts()?;
    let mut out: Vec<(String, Account)> = Vec::new();
    for m in s.members(&team.id)? {
        let key = quota::key(m.provider, m.account_id.as_deref());
        if out.iter().any(|(k, _)| *k == key) { continue; }
        out.push((key, Account {
            provider: m.provider,
            name: names.iter().find(|a| Some(&a.id) == m.account_id.as_ref()).map(|a| a.name.clone()),
            left: quota::load(s, m.provider, m.account_id.as_deref())
                .and_then(|q| q.windows.iter().filter_map(|w| w.remaining_pct).min()),
        }));
    }
    Ok(out.into_iter().map(|(_, a)| a).collect())
}

/// Sends the approved text to an agent of the change.
pub(super) fn tell(s: &Store, team: &str, to: &str, text: &str) -> Result<()> {
    let member = s.member_by_name(team, to)?.with_context(|| format!("Missing team member {to}."))?;
    let message = s.post_display_message(team, SENDER, &member.name, text)?;
    s.conn().execute("INSERT INTO inbox(message_id,member_id,delivered_at) VALUES(?1,?2,NULL)", params![message.id, member.id])?;
    Ok(())
}

/// Opens the work of an approved change: a clean conversation and one order with the approved text.
pub(super) fn open_work(s: &Store, c: &mut Change, team: &Team) -> Result<()> {
    let members = s.members(&team.id)?;
    let mut next = c.clone();
    let tx = Transaction::new_unchecked(s.conn(), TransactionBehavior::Immediate)?;
    ensure!(approved(s, &next)?, "{STALE}");
    next.started_at = now_ms();
    for m in &members {
        // Whatever other projects left here was never approved.
        tx.execute("UPDATE inbox SET delivered_at=?2 WHERE member_id=?1 AND delivered_at IS NULL", params![m.id, now_ms()])?;
        crate::supervisor::recover::drop_held(s, &m.id)?;
        s.update_runtime(&m.id, |r| {
            r.session_id = None;
            if matches!(r.status, RunStatus::Paused | RunStatus::Error) {
                (r.status, r.last_error) = (RunStatus::Idle, None);
            }
        })?;
    }
    let mut order = String::new();
    for id in std::iter::once(next.id).chain(next.parts.iter().copied()) {
        let part = get(s, id)?;
        order.push_str(&format!("\n\n{}\nGoal: {}\nMeasured by: {}", part.title, part.goal, part.acceptance));
    }
    let known = next.task.as_deref().and_then(|id| s.task(id).ok()).filter(|t| t.team_id == team.id);
    let task = match known {
        Some(mut t) => {
            (t.description, t.status, t.assignee) = (order.trim().into(), TaskStatus::Todo, None);
            s.update_task(&t)?;
            t
        }
        None => Store::insert_task(&tx, &team.id, &next.title, order.trim(), None, assistant::NAME)?,
    };
    let number = task.number;
    next.task = Some(task.id);
    tell(s, &team.id, &s.lead(&team.id)?.name, &format!(
        "The owner approved change {} of the Anton application. It is task #{number}. Do exactly this and nothing more.{order}\n\n\
You all work in {}, a separate checkout on the branch {}. Commit there with #{number} in the message. Never push, publish, merge or install.\n\
Existing tests, build files, permission checks, budget limits and update checks stop the change for the owner if they are touched. Avoid that unless the goal needs it.\n\
Assign the task to developer. When the work is committed, move it to review. Anton then runs all tests himself and asks the reviewer.",
        next.id, next.folder.as_deref().unwrap_or(Path::new("")).display(), next.branch))?;
    s.set_meta(&crate::delegation::start_key(&team.id), &team.id)?;
    next.state = State::Work;
    save(s, &mut next)?;
    tx.commit()?;
    *c = next;
    Ok(())
}

/// True when the background step has something to do.
pub(crate) fn due(s: &Store) -> Result<bool> {
    Ok(find_source(s).is_some() || s.conn().query_row("SELECT EXISTS(SELECT 1 FROM self_changes)", [], |r| r.get(0))?)
}
