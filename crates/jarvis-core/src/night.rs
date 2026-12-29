//! Night shift: jobs that the owner queues and Anton does one at a time while the owner sleeps.
//! Each job is a thread of its own, so its changes can be read, merged or taken back in the morning.
//!
//! This is the record and the rules. `supervisor::night_shift` starts and follows the jobs.
use crate::account_choice;
use crate::model::*;
use crate::quota::{self, AccountQuota};
use crate::store::Store;
use anyhow::{anyhow, ensure, Result};
use chrono::{DateTime, Days, Local, LocalResult, NaiveTime, TimeZone, Timelike};
use rusqlite::{params, OptionalExtension, Row, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The night begins here. The computer is often in use at this hour, so a job also waits until it is not.
pub const EVENING: u32 = 23;
pub const MORNING: u32 = 6;
/// Percent of a week's quota that one night may use, until the owner chooses.
pub const LIMIT: u8 = 10;
/// More than this in one night would leave too little for the week.
pub const MOST: u8 = 50;
const TEXT: usize = 4000;
const JOBS: i64 = 20;
/// Finished jobs are kept this long.
const KEEP_MS: i64 = 30 * 24 * 3_600_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Has not begun.
    Waiting,
    Running,
    /// Begun, but stopped by the limit or the morning. It goes on the next night.
    Paused,
    Done,
    /// Done as far as it goes without the owner's answer.
    Asks,
    Failed,
}

impl State {
    const ALL: [State; 6] = [State::Waiting, State::Running, State::Paused, State::Done, State::Asks, State::Failed];

    fn as_str(self) -> &'static str {
        match self {
            State::Waiting => "waiting",
            State::Running => "running",
            State::Paused => "paused",
            State::Done => "done",
            State::Asks => "asks",
            State::Failed => "failed",
        }
    }

    /// An unknown value from a newer version counts as finished, so nothing starts because of it.
    fn parse(text: &str) -> State {
        State::ALL.into_iter().find(|s| s.as_str() == text).unwrap_or(State::Failed)
    }

    pub fn is_over(self) -> bool {
        matches!(self, State::Done | State::Asks | State::Failed)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub id: String,
    pub text: String,
    /// The project folder, or empty.
    pub project: String,
    pub state: State,
    /// The conversation where it is done, once it has begun.
    pub thread: Option<String>,
    /// The morning after the night that it last ran.
    pub morning: Option<i64>,
    pub started: Option<i64>,
    pub ended: Option<i64>,
    /// Why it stopped, or the first lines of the answer.
    pub said: String,
    /// Percent of a week's quota that it has used.
    pub used: f64,
    /// How many times it has begun or gone on.
    pub tries: i64,
    asked: i64,
    /// Next evening after a missed night. A value also means the owner has been told.
    pub(crate) deferred_until: Option<i64>,
    /// Only imported assignments belong to a team. Keep its ID even if the team is deleted.
    pub(crate) source_team: Option<String>,
}

const COLUMNS: &str = "id,text,project,state,thread,morning,started,ended,said,used,tries,asked,deferred_until,source_team";

fn row(r: &Row) -> rusqlite::Result<Job> {
    Ok(Job {
        id: r.get(0)?, text: r.get(1)?, project: r.get(2)?, state: State::parse(&r.get::<_, String>(3)?),
        thread: r.get(4)?, morning: r.get(5)?, started: r.get(6)?, ended: r.get(7)?, said: r.get(8)?, used: r.get(9)?, tries: r.get(10)?,
        asked: r.get(11)?, deferred_until: r.get(12)?, source_team: r.get(13)?,
    })
}

// Time

fn on_clock(day: chrono::NaiveDate, hour: u32) -> Option<DateTime<Local>> {
    let wall = day.and_time(NaiveTime::from_hms_opt(hour, 0, 0)?);
    match Local.from_local_datetime(&wall) {
        LocalResult::Single(at) | LocalResult::Ambiguous(at, _) => Some(at),
        LocalResult::None => Local.from_local_datetime(&(wall + chrono::Duration::hours(1))).earliest(),
    }
}

fn local(now: i64) -> Result<DateTime<Local>> {
    Local.timestamp_millis_opt(now).single().ok_or_else(|| anyhow!("Ogiltig tid"))
}

/// The next morning. Everything from one morning to the next belongs to the same night.
pub fn morning_after(now: i64) -> Result<i64> {
    let at = local(now)?;
    let today = at.date_naive();
    let days = if at.hour() < MORNING { 0 } else { 1 };
    today.checked_add_days(Days::new(days)).and_then(|day| on_clock(day, MORNING))
        .map(|t| t.timestamp_millis()).ok_or_else(|| anyhow!("Ogiltig tid"))
}

/// When that night begins.
pub fn evening_before(morning: i64) -> Result<i64> {
    local(morning)?.date_naive().checked_sub_days(Days::new(1)).and_then(|day| on_clock(day, EVENING))
        .map(|t| t.timestamp_millis()).ok_or_else(|| anyhow!("Ogiltig tid"))
}

pub fn is_night(now: i64) -> bool {
    local(now).is_ok_and(|at| !(MORNING..EVENING).contains(&at.hour()))
}

// The plan

/// What the owner has decided about the nights.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Plan {
    /// Percent of a week's quota per night. Zero starts nothing.
    pub limit: u8,
    /// The owner said good night early. Jobs may start until this morning, whatever the clock says.
    pub open_until: i64,
}

impl Default for Plan {
    fn default() -> Self {
        Plan { limit: LIMIT, open_until: 0 }
    }
}

const PLAN: &str = "night_plan";

impl Plan {
    /// A plan that cannot be read starts nothing.
    pub fn load(s: &Store) -> Plan {
        match s.read_meta(PLAN) {
            Ok(None) => Plan::default(),
            Ok(Some(raw)) => serde_json::from_str(&raw).unwrap_or(Plan { limit: 0, open_until: 0 }),
            Err(_) => Plan { limit: 0, open_until: 0 },
        }
    }

    pub fn save(&self, s: &Store) -> Result<()> {
        s.set_meta(PLAN, &serde_json::to_string(&Plan { limit: self.limit.min(MOST), ..self.clone() })?)
    }

    pub fn is_open(&self, now: i64) -> bool {
        is_night(now) || now < self.open_until
    }
}

/// Good night: the jobs start as soon as they can, without waiting for the hour or for an idle computer.
pub fn begin(s: &Store, now: i64) -> Result<()> {
    Plan { open_until: morning_after(now)?, ..Plan::load(s) }.save(s)
}

/// Nothing more starts early. What already runs goes on.
pub fn wait_for_night(s: &Store) -> Result<()> {
    Plan { open_until: 0, ..Plan::load(s) }.save(s)
}

// What the night has used

/// Measured from the limits that the services report, so everything on the same accounts counts,
/// also the owner's own work while a night job runs. It can only stop the night too early.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Spent {
    morning: i64,
    pub percent: f64,
    /// The latest reading of each account while a job ran.
    last: BTreeMap<String, u8>,
}

const SPENT: &str = "night_spent";

/// What is left of the account's longest limit.
fn week_left(q: &AccountQuota, now: i64) -> Option<u8> {
    let left = |name: &str| quota::general_windows(q).filter(|w| w.label.ends_with(name))
        .map(|w| if w.resets_at_ms.is_some_and(|t| t <= now) { Some(100) } else { w.remaining_pct }).next().flatten();
    left("Veckogräns").or_else(|| left("Månadsgräns"))
}

fn readings(s: &Store, now: i64) -> Result<BTreeMap<String, u8>> {
    Ok(quota::load_all(s, &s.accounts()?).into_iter().filter_map(|(key, q)| Some((key, week_left(&q, now)?))).collect())
}

/// Whether this account's use can be measured at all.
pub(crate) fn measurable(s: &Store, p: Provider, account: Option<&str>, now: i64) -> bool {
    quota::load(s, p, account).is_some_and(|q| week_left(&q, now).is_some())
}

pub fn spent(s: &Store, now: i64) -> Result<f64> {
    let morning = morning_after(now)?;
    Ok(s.read_meta(SPENT)?.and_then(|raw| serde_json::from_str::<Spent>(&raw).ok())
        .filter(|x| x.morning == morning).map_or(0., |x| x.percent))
}

/// Adds what has been used since the last reading and returns the night's total.
/// `fresh`: a job begins now, so what was used before it does not count.
pub(crate) fn measure(s: &Store, now: i64, fresh: bool) -> Result<f64> {
    let (morning, seen) = (morning_after(now)?, readings(s, now)?);
    s.with_meta(SPENT, |raw| {
        let old: Spent = raw.and_then(|r| serde_json::from_str(&r).ok()).unwrap_or_default();
        // A job that goes on past the morning keeps its readings, but the new night has its own limit.
        let mut new = Spent { percent: if old.morning == morning { old.percent } else { 0. }, morning, last: old.last };
        for (key, left) in &seen {
            if let Some(last) = new.last.get(key).filter(|_| !fresh) {
                // More left than before means that the limit was reset in between.
                new.percent += f64::from(last.saturating_sub(*left));
            }
            new.last.insert(key.clone(), *left);
        }
        let total = new.percent;
        (serde_json::to_string(&new).ok(), total)
    })
}

/// Percent left of a week, for each account that the owner has and has not paused.
pub fn accounts(s: &Store, now: i64) -> Result<Vec<(Provider, String, u8)>> {
    let names = s.accounts()?;
    let choice = account_choice::AccountChoice::read(s)?;
    let mut out = Vec::new();
    for p in Provider::ALL {
        for id in account_choice::all(s, p)? {
            if choice.is_paused(p, id.as_deref()) { continue; }
            let Some(left) = quota::load(s, p, id.as_deref()).and_then(|q| week_left(&q, now)) else { continue };
            let name = id.and_then(|id| names.iter().find(|a| a.id == id)).map(|a| a.name.clone()).unwrap_or_default();
            out.push((p, name, left));
        }
    }
    Ok(out)
}

// The queue expires, but a thread in its own scratch folder still belongs to the
// selected project. The thread's normal deletion also removes its metadata.
const PROJECT: &str = "night_project:";

pub(crate) fn project(s: &Store, thread: &str) -> Result<Option<String>> {
    if !crate::threads::is_thread(thread) { return Ok(None); }
    s.read_meta(&format!("{PROJECT}{thread}"))
}

/// Read the associations together when checking many conversations.
pub(crate) fn projects(s: &Store) -> Result<BTreeMap<String, String>> {
    let mut query = s.conn().prepare_cached("SELECT substr(key,length(?1)+1),value FROM meta WHERE key GLOB ?2")?;
    let rows = query.query_map(params![PROJECT, format!("{PROJECT}*")], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

// The queue

/// Jobs that are not over, in the order they are done.
pub fn queue(s: &Store) -> Result<Vec<Job>> {
    let mut st = s.conn().prepare_cached(&format!(
        "SELECT {COLUMNS} FROM night_jobs WHERE state IN ('running','paused','waiting')
         ORDER BY CASE state WHEN 'running' THEN 0 WHEN 'paused' THEN 1 ELSE 2 END, place, rowid"))?;
    let rows = st.query_map([], row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The jobs that ran in the night before `morning`, in the order they began.
pub fn of_night(s: &Store, morning: i64) -> Result<Vec<Job>> {
    let mut st = s.conn().prepare_cached(&format!("SELECT {COLUMNS} FROM night_jobs WHERE morning=?1 ORDER BY started, rowid"))?;
    let rows = st.query_map([morning], row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The morning after the last night with a job.
pub fn last_morning(s: &Store) -> Result<Option<i64>> {
    Ok(s.conn().query_row("SELECT max(morning) FROM night_jobs", [], |r| r.get(0))?)
}

pub fn job(s: &Store, id: &str) -> Result<Option<Job>> {
    Ok(s.conn().query_row(&format!("SELECT {COLUMNS} FROM night_jobs WHERE id=?1"), [id], row).optional()?)
}

pub fn add(s: &Store, text: &str, project: &str, now: i64) -> Result<String> {
    let (text, project) = (text.trim(), project.trim());
    ensure!(!text.is_empty() && text.chars().count() <= TEXT, "Skriv vad som ska göras, högst 4 000 tecken.");
    ensure!(project.is_empty() || std::path::Path::new(project).is_dir(), "Projektmappen finns inte: {project}");
    s.retry_write(|| {
        let tx = Transaction::new_unchecked(s.conn(), TransactionBehavior::Immediate)?;
        let open: i64 = tx.query_row("SELECT count(*) FROM night_jobs WHERE state IN ('running','paused','waiting')", [], |r| r.get(0))?;
        ensure!(open < JOBS, "Kön är full. Ta bort ett jobb först.");
        let id = new_id();
        tx.execute("DELETE FROM night_jobs WHERE state IN ('done','asks','failed') AND ended<?1", [now - KEEP_MS])?;
        tx.execute("INSERT INTO night_jobs(id,text,project,place,state,asked)
            VALUES(?1,?2,?3,(SELECT coalesce(max(place),0)+1 FROM night_jobs),'waiting',?4)", params![id, text, project, now])?;
        tx.commit()?;
        Ok(id)
    })
}

/// A missed job waits until the next local evening, even if Anton reopens
/// several nights later. The notice and the new date must survive together.
pub(crate) fn move_missed(s: &Store, jobs: &mut [Job], now: i64) -> Result<()> {
    for job in jobs.iter_mut().filter(|j| j.state == State::Waiting) {
        if now < morning_after(job.deferred_until.unwrap_or(job.asked))? { continue; }
        let at = local(now)?;
        let day = at.date_naive().checked_add_days(Days::new(u64::from(at.hour() >= EVENING)))
            .ok_or_else(|| anyhow!("Ogiltig tid"))?;
        let next = on_clock(day, EVENING).ok_or_else(|| anyhow!("Ogiltig tid"))?.timestamp_millis();
        s.write(|| {
            let moved = s.conn().execute("UPDATE night_jobs SET deferred_until=?2
                WHERE id=?1 AND state='waiting' AND deferred_until IS ?3", params![job.id, next, job.deferred_until])?;
            if moved == 1 && job.deferred_until.is_none() {
                let name = std::path::Path::new(&job.project).file_name()
                    .map(|n| format!(" i {}", n.to_string_lossy())).unwrap_or_default();
                s.insert_display_message(&Message {
                    id: new_id(), team_id: crate::assistant::ID.into(), from: crate::assistant::NAME.into(), to: USER.into(),
                    text: format!("Nattjobbet{name} hann inte starta. Jag försöker igen nästa kväll."), created_at: now,
                })?;
            }
            Ok(())
        })?;
        job.deferred_until = Some(next);
    }
    Ok(())
}

/// Takes a job out of the queue. One that runs must be stopped in its conversation instead.
pub fn remove(s: &Store, id: &str) -> Result<()> {
    let gone = s.retry_write(|| Ok(s.conn().execute("DELETE FROM night_jobs WHERE id=?1 AND state IN ('waiting','paused')", [id])?))?;
    ensure!(gone == 1, "Jobbet har redan startat.");
    Ok(())
}

/// Puts a waiting job before (`-1`) or after (`1`) its neighbour.
pub fn shift(s: &Store, id: &str, by: i32) -> Result<()> {
    s.retry_write(|| {
        let tx = Transaction::new_unchecked(s.conn(), TransactionBehavior::Immediate)?;
        let mut ids: Vec<String> = {
            let mut st = tx.prepare("SELECT id FROM night_jobs WHERE state='waiting' ORDER BY place, rowid")?;
            let rows = st.query_map([], |r| r.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let Some(at) = ids.iter().position(|x| x == id) else { return Ok(()) };
        let Some(to) = at.checked_add_signed(by as isize).filter(|to| *to < ids.len()) else { return Ok(()) };
        ids.swap(at, to);
        for (place, id) in ids.iter().enumerate() {
            tx.execute("UPDATE night_jobs SET place=?2 WHERE id=?1", params![id, place as i64])?;
        }
        Ok(tx.commit()?)
    })
}

/// Check the previous turn before `started` replaces its timestamp. A reply
/// to a question is an owner message too, even if it has already been read.
pub(crate) fn finish_if_taken(s: &Store, id: &str, chat: &str, taken: &str, now: i64) -> Result<bool> {
    let replied: bool = s.conn().query_row(
        "SELECT EXISTS(SELECT 1 FROM night_jobs j JOIN messages m ON m.team_id=j.thread
          WHERE j.id=?1 AND m.sender=?2 AND m.created_at>=j.started)",
        [id, USER], |r| r.get(0))?;
    let (state, said) = if replied {
        (State::Done, taken)
    } else if crate::asks::waiting(s, chat)? > 0 {
        (State::Asks, "")
    } else {
        return Ok(false);
    };
    s.conn().execute("UPDATE night_jobs SET state=?2,said=?3,ended=?4 WHERE id=?1 AND state='paused'",
        params![id, state.as_str(), said, now])?;
    Ok(true)
}

/// The job begins, or goes on, in `thread`. Call it in the same transaction as its message.
pub(crate) fn started(s: &Store, id: &str, thread: &str, now: i64) -> Result<()> {
    let n = s.conn().execute("UPDATE night_jobs SET state='running',thread=?2,morning=?3,started=?4,ended=NULL,said='',tries=tries+1
        WHERE id=?1 AND state IN ('waiting','paused')", params![id, thread, morning_after(now)?, now])?;
    ensure!(n == 1, "Jobbet har redan startat.");
    // A Git checkout already has its project's identity in teams.project_path.
    s.conn().execute("INSERT OR IGNORE INTO meta(key,value)
        SELECT ?2,project FROM night_jobs WHERE id=?1 AND project<>''
        AND EXISTS(SELECT 1 FROM members WHERE team_id=?3 AND worktree=0)",
        params![id, format!("{PROJECT}{thread}"), thread])?;
    Ok(())
}

/// The job ends, or stops until the next night.
pub(crate) fn ended(s: &Store, id: &str, state: State, said: &str, now: i64) -> Result<()> {
    s.retry_write(|| {
        s.conn().execute("UPDATE night_jobs SET state=?2,said=?3,ended=?4 WHERE id=?1 AND state='running'",
            params![id, state.as_str(), said, now])?;
        Ok(())
    })
}

/// The job never began, or could not go on. The morning page says why.
pub(crate) fn could_not_start(s: &Store, id: &str, why: &str, now: i64) -> Result<()> {
    s.conn().execute("UPDATE night_jobs SET state='failed',said=?2,morning=?3,started=coalesce(started,?4),ended=?4
        WHERE id=?1 AND state IN ('waiting','paused')", params![id, why, morning_after(now)?, now])?;
    Ok(())
}

pub(crate) fn add_used(s: &Store, id: &str, percent: f64) -> Result<()> {
    if percent > 0. {
        s.conn().execute("UPDATE night_jobs SET used=used+?2 WHERE id=?1", params![id, percent])?;
    }
    Ok(())
}

/// The start of an answer, for the morning page: its first paragraph, without markup for links.
pub(crate) fn first_lines(text: &str) -> String {
    let plain = crate::threads::links::plain(text);
    let first = plain.split("\n\n").map(str::trim).find(|p| !p.is_empty() && !p.starts_with('#')).unwrap_or_else(|| plain.trim());
    crate::supervisor::one_line(first, 400)
}

pub(crate) fn is_running(s: &Store) -> bool {
    s.conn().query_row("SELECT EXISTS(SELECT 1 FROM night_jobs WHERE state='running')", [], |r| r.get(0)).unwrap_or(false)
}

/// One night assignment per team was all there was before the queue. It moves here with the team's folder.
pub(crate) fn take_over_assignments(s: &Store) -> Result<()> {
    let old: bool = s.conn().query_row("SELECT EXISTS(SELECT 1 FROM workday WHERE due IS NOT NULL)", [], |r| r.get(0))?;
    if !old { return Ok(()); }
    let tx = Transaction::new_unchecked(s.conn(), TransactionBehavior::Immediate)?;
    tx.execute("INSERT INTO night_jobs(id,text,project,place,state,asked,deferred_until,source_team)
        SELECT lower(hex(randomblob(16))),w.assignment,t.project_path,(SELECT coalesce(max(place),0) FROM night_jobs)+w.rowid,'waiting',w.due,
            CASE WHEN EXISTS(SELECT 1 FROM meta WHERE key='night_told:'||w.team_id AND value='1') THEN w.due END,w.team_id
        FROM workday w JOIN teams t ON t.id=w.team_id WHERE w.due IS NOT NULL AND w.assignment IS NOT NULL", [])?;
    tx.execute("UPDATE workday SET assignment=NULL,due=NULL WHERE due IS NOT NULL", [])?;
    Ok(tx.commit()?)
}

// Nobody is watching

/// A night job works in this conversation and the owner has not written there since it began.
/// A failed read counts as unattended.
pub fn unattended(s: &Store, chat: &str) -> bool {
    crate::threads::is_thread(chat) && s.conn().query_row(
        "SELECT EXISTS(SELECT 1 FROM night_jobs j WHERE j.thread=?1 AND j.state='running'
            AND NOT EXISTS(SELECT 1 FROM messages m WHERE m.team_id=?1 AND m.sender=?2 AND m.created_at>=j.started))",
        [chat, USER], |r| r.get(0)).unwrap_or(true)
}

/// What an agent is told when something would need the owner's yes at night.
pub const ASLEEP: &str = "The owner is asleep, so nothing that needs a yes runs tonight. Do not do the same thing another way. \
    Prepare everything so that it is one step away, go on with the rest, and ask with ask_owner at the end. The owner answers in the morning.";

/// Anton's own tools that a night job may use. Everything that reaches other people, other computers,
/// the owner's screen, other teams or the owner's phone waits.
const TOOLS: &[&str] = &["service_status", "status_of", "list_teams", "jarvis_health", "remember", "system_status", "game_lock",
    "calendar", "approve", "ask_owner", "close_questions", "get_roadmap", crate::brain::SEARCH];

pub(crate) fn check_tool(s: &Store, chat: &str, tool: &str) -> Result<()> {
    ensure!(TOOLS.contains(&tool) || !unattended(s, chat), "{ASLEEP}");
    Ok(())
}

/// True for a tool of a connected service, such as mail or a calendar. Nobody can see what it would do.
pub(crate) fn is_connector(tool: &str) -> bool {
    tool.starts_with("mcp__") && !tool.starts_with("mcp__jarvis__")
}

/// The job as the agent gets it.
pub(crate) fn brief(job: &Job, copy: bool) -> String {
    let place = if job.project.is_empty() || copy { String::new() } else {
        format!("\n\nThe project is in {}. It has no Git history, so a mistake there could not be taken back. Read it, but change \
            nothing in it. Put new and changed files in your own working folder, and say in the answer what belongs where.", job.project)
    };
    format!("Night shift job from the owner, who is asleep:\n\n{}{place}\n\n\
        Work until it is done and checked. {ASLEEP} Delete nothing that you did not make tonight. \
        Commit finished work on your own branch, and do not merge it. \
        The owner reads your answer in the morning: start it with one sentence that says what is done, in the language of the job.", job.text)
}

pub(crate) const GO_ON: &str = "The next night has begun. Go on with the night shift job where you stopped, with the same rules. \
    Check git status and your last messages first.";

#[cfg(test)]
mod tests;
