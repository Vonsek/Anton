//! SQLite storage shared by the GUI process and the per-agent MCP bridge processes.
//! WAL mode plus a busy timeout makes concurrent writers safe.

use crate::model::*;
use crate::portable::PortableMember;
use anyhow::{anyhow, bail, Context, Result};
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

#[cfg(test)]
mod cleanup_tests;
mod device_delivery;
pub mod drafts;
#[cfg(test)]
mod plan_tests;
mod private_retry;
mod revisions;

pub(crate) enum TurnDelivery<'a> {
    Pending(&'a [String]),
    Reserved(&'a [String]),
}

/// Saved with the start of a turn and removed with its end.
#[derive(serde::Serialize, serde::Deserialize)]
struct RunningTurn {
    /// Its place in the run ledger.
    run: Option<String>,
    ids: Vec<String>,
}

pub struct Store {
    conn: Connection,
    path: PathBuf,
    // Only the desktop delivery worker may wait for a competing writer.
    // Other interactive callers must return immediately with their draft.
    delivery_cancelled: Option<Arc<AtomicBool>>,
    device_request: Option<device_delivery::Receipt>,
    sent_drafts: Option<(String, Vec<drafts::Draft>)>,
    phone_place: Option<crate::connect::PhoneReplyCursor>,
    /// The longest wait for another program's write. None is the usual patience.
    limit: Option<Duration>,
}

/// What the write-ahead log may keep on disk between writes. It is normally 4 MB.
const WAL_LIMIT: i64 = 16 * 1024 * 1024;

/// Every connection waits this long for another connection's write.
const BUSY_TIMEOUT: Duration = Duration::from_secs(10);
/// A click may wait this long for an agent's write. Longer holds return the draft at once.
/// An ordinary write takes 15 to 40 ms on a busy disk, and the window may not stand still for 100 ms.
pub const CLICK_WAIT: Duration = Duration::from_millis(60);
/// Upper bound on the whole wait for one retried write, including all its tries.
pub(crate) const BUSY_DEADLINE: Duration = Duration::from_secs(15);

pub(crate) fn is_busy(e: &rusqlite::Error) -> bool {
    matches!(
        e,
        rusqlite::Error::SqliteFailure(err, _)
            if matches!(err.code, rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
    )
}

/// What a click says when another program held the database for longer than a click waits.
pub const NOT_SAVED: &str = "Databasen är upptagen. Ändringen sparades inte. Försök igen.";

/// Another program held the database too long. The same read or write can work a moment later.
pub fn is_busy_anyhow(e: &anyhow::Error) -> bool {
    e.downcast_ref::<rusqlite::Error>().is_some_and(is_busy)
}

/// The busy timeout this connection was opened with.
fn busy_timeout_of(conn: &Connection) -> Duration {
    let ms: i64 = conn.query_row("PRAGMA busy_timeout", [], |r| r.get(0)).unwrap_or(0);
    Duration::from_millis(ms.max(1) as u64)
}

/// Followed by the id of a removed workspace whose activity log is not gone yet.
const LOGS_TO_REMOVE: &str = "logs_to_remove:";

// Old profiles gain checkout columns in migrate, so these indexes must run after SCHEMA.
const TASK_INDEXES: &str = r#"
CREATE INDEX IF NOT EXISTS tasks_by_team ON tasks(team_id,number);
CREATE INDEX IF NOT EXISTS tasks_by_checkout ON tasks(team_id,checkout_at,updated_at,checkout_by)
    WHERE checkout_at IS NOT NULL;
CREATE INDEX IF NOT EXISTS tasks_by_quiet_time ON tasks(team_id,updated_at,id)
    WHERE status='in_progress' AND checkout_by IS NULL AND assignee IS NOT NULL;
CREATE INDEX IF NOT EXISTS comments_by_task_time ON task_comments(task_id,created_at);
"#;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS accounts (
  id TEXT PRIMARY KEY, name TEXT NOT NULL, provider TEXT NOT NULL,
  config_dir TEXT NOT NULL, created_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS teams (
  id TEXT PRIMARY KEY, name TEXT NOT NULL UNIQUE COLLATE NOCASE, description TEXT NOT NULL,
  project_path TEXT NOT NULL, permission_mode TEXT NOT NULL, isolate_plugins INTEGER NOT NULL,
  created_at INTEGER NOT NULL);
CREATE TRIGGER IF NOT EXISTS lab_project_changed AFTER UPDATE OF project_path ON teams
WHEN NEW.project_path <> OLD.project_path BEGIN
  DELETE FROM meta WHERE key IN ('lab:trust:' || OLD.id,'lab:queued:' || OLD.id,'lab_result:' || OLD.id);
END;
CREATE TRIGGER IF NOT EXISTS lab_project_removed AFTER DELETE ON teams BEGIN
  DELETE FROM meta WHERE key IN ('lab:trust:' || OLD.id,'lab:queued:' || OLD.id,'lab_result:' || OLD.id);
END;
CREATE TABLE IF NOT EXISTS members (
  id TEXT PRIMARY KEY, team_id TEXT NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
  name TEXT NOT NULL, is_lead INTEGER NOT NULL, prompt TEXT NOT NULL, provider TEXT NOT NULL,
  model TEXT NOT NULL, effort TEXT NOT NULL, account_id TEXT, worktree INTEGER NOT NULL,
  position INTEGER NOT NULL, UNIQUE(team_id, name));
CREATE TABLE IF NOT EXISTS runtime (
  member_id TEXT PRIMARY KEY REFERENCES members(id) ON DELETE CASCADE,
  status TEXT NOT NULL, session_id TEXT, pid INTEGER, activity TEXT NOT NULL,
  last_error TEXT, turns INTEGER NOT NULL, input_tokens INTEGER NOT NULL,
  output_tokens INTEGER NOT NULL, cost_usd REAL NOT NULL, updated_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS tasks (
  id TEXT PRIMARY KEY, team_id TEXT NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
  number INTEGER NOT NULL, title TEXT NOT NULL, description TEXT NOT NULL, status TEXT NOT NULL,
  assignee TEXT, created_by TEXT NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
  checkout_by TEXT, checkout_at INTEGER, goal_id TEXT REFERENCES org_goals(id) ON DELETE SET NULL);
CREATE TABLE IF NOT EXISTS task_comments (
  id TEXT PRIMARY KEY, task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  author TEXT NOT NULL, text TEXT NOT NULL, created_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS messages (
  id TEXT PRIMARY KEY, team_id TEXT NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
  sender TEXT NOT NULL, recipient TEXT NOT NULL, text TEXT NOT NULL, created_at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS messages_team ON messages(team_id, created_at);
DROP INDEX IF EXISTS messages_owner;
CREATE INDEX IF NOT EXISTS messages_chat ON messages(team_id, created_at)
    WHERE recipient='user' OR sender IN ('user','discord','@anton');
CREATE INDEX IF NOT EXISTS messages_requests ON messages(team_id,created_at) WHERE sender='@anton';
CREATE TABLE IF NOT EXISTS chat_revisions (team_id TEXT PRIMARY KEY, revision INTEGER NOT NULL);
CREATE TRIGGER IF NOT EXISTS chat_added AFTER INSERT ON messages BEGIN
  DELETE FROM chat_revisions WHERE team_id=NEW.team_id;
  INSERT INTO chat_revisions VALUES(NEW.team_id,random());
END;
CREATE TRIGGER IF NOT EXISTS chat_edited AFTER UPDATE ON messages BEGIN
  DELETE FROM chat_revisions WHERE team_id=NEW.team_id;
  INSERT INTO chat_revisions VALUES(NEW.team_id,random());
END;
CREATE TRIGGER IF NOT EXISTS chat_shortened AFTER DELETE ON messages
WHEN EXISTS(SELECT 1 FROM teams WHERE id=OLD.team_id) BEGIN
  DELETE FROM chat_revisions WHERE team_id=OLD.team_id;
  INSERT INTO chat_revisions VALUES(OLD.team_id,random());
END;
CREATE TRIGGER IF NOT EXISTS chat_removed AFTER DELETE ON teams BEGIN
  DELETE FROM chat_revisions WHERE team_id=OLD.id;
END;
CREATE TABLE IF NOT EXISTS inbox (
  message_id TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
  member_id TEXT NOT NULL REFERENCES members(id) ON DELETE CASCADE,
  delivered_at INTEGER, PRIMARY KEY(message_id, member_id));
CREATE INDEX IF NOT EXISTS inbox_pending_member ON inbox(member_id,message_id) WHERE delivered_at IS NULL;
CREATE TABLE IF NOT EXISTS logs (
  id INTEGER PRIMARY KEY AUTOINCREMENT, team_id TEXT NOT NULL, member TEXT NOT NULL,
  kind TEXT NOT NULL, text TEXT NOT NULL, created_at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS logs_team ON logs(team_id, id);
CREATE TABLE IF NOT EXISTS permissions (
  id TEXT PRIMARY KEY, team_id TEXT NOT NULL, member TEXT NOT NULL, tool TEXT NOT NULL,
  input TEXT NOT NULL, state TEXT NOT NULL, reason TEXT, created_at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS permissions_pending_time ON permissions(created_at,team_id) WHERE state='pending';
CREATE TABLE IF NOT EXISTS templates (
  id TEXT PRIMARY KEY, name TEXT NOT NULL, description TEXT NOT NULL,
  lead_prompt TEXT NOT NULL, members_json TEXT NOT NULL, created_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS secrets (
  id TEXT PRIMARY KEY, name TEXT NOT NULL UNIQUE, sealed TEXT NOT NULL, masked TEXT NOT NULL,
  share INTEGER NOT NULL, source TEXT NOT NULL, created_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS projects (
  path TEXT PRIMARY KEY, name TEXT NOT NULL, last_used INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS spend (
  month TEXT NOT NULL, team TEXT NOT NULL, provider TEXT NOT NULL, model TEXT NOT NULL,
  account TEXT NOT NULL, cost_usd REAL NOT NULL, tokens INTEGER NOT NULL,
  PRIMARY KEY(month, team, provider, model, account));
CREATE TABLE IF NOT EXISTS spend_day (
  day TEXT NOT NULL, provider TEXT NOT NULL, account TEXT NOT NULL, team TEXT NOT NULL,
  tokens INTEGER NOT NULL, PRIMARY KEY(day, provider, account, team));
CREATE TABLE IF NOT EXISTS workday (
  team_id TEXT PRIMARY KEY REFERENCES teams(id) ON DELETE CASCADE,
  notes TEXT NOT NULL DEFAULT '', assignment TEXT, due INTEGER, last_sent INTEGER);
CREATE TABLE IF NOT EXISTS reminders (
  id TEXT PRIMARY KEY, team_id TEXT NOT NULL, text TEXT NOT NULL, asked INTEGER NOT NULL, due INTEGER NOT NULL, delivered INTEGER);
CREATE TABLE IF NOT EXISTS night_jobs (
  id TEXT PRIMARY KEY, text TEXT NOT NULL, project TEXT NOT NULL, place INTEGER NOT NULL, state TEXT NOT NULL,
  asked INTEGER NOT NULL, deferred_until INTEGER, thread TEXT, morning INTEGER, started INTEGER, ended INTEGER,
  said TEXT NOT NULL DEFAULT '', used REAL NOT NULL DEFAULT 0, tries INTEGER NOT NULL DEFAULT 0, source_team TEXT);
CREATE INDEX IF NOT EXISTS night_jobs_thread ON night_jobs(thread);
CREATE INDEX IF NOT EXISTS night_jobs_morning ON night_jobs(morning);
CREATE TABLE IF NOT EXISTS recipes (
  id TEXT PRIMARY KEY, name TEXT NOT NULL, text TEXT NOT NULL, project TEXT NOT NULL DEFAULT '', icon INTEGER NOT NULL DEFAULT 0,
  answers TEXT NOT NULL DEFAULT '{}', created INTEGER NOT NULL, runs INTEGER NOT NULL DEFAULT 0, last_run INTEGER);
CREATE TABLE IF NOT EXISTS go_reviews (
  id INTEGER PRIMARY KEY, task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  team_id TEXT NOT NULL, category TEXT NOT NULL, run_id TEXT NOT NULL,
  approved INTEGER, submitted INTEGER NOT NULL, service TEXT);
CREATE INDEX IF NOT EXISTS go_reviews_team ON go_reviews(team_id,category,id);
CREATE INDEX IF NOT EXISTS go_reviews_task ON go_reviews(task_id,approved);
CREATE TABLE IF NOT EXISTS review_outcomes (
  id INTEGER PRIMARY KEY, team_id TEXT NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
  task_id TEXT NOT NULL, kind TEXT, comment INTEGER NOT NULL, at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS review_outcomes_team ON review_outcomes(team_id,at);
CREATE INDEX IF NOT EXISTS review_outcomes_task ON review_outcomes(task_id);
CREATE TABLE IF NOT EXISTS lessons_given (
  task_id TEXT NOT NULL, kind TEXT NOT NULL,
  team_id TEXT NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
  at INTEGER NOT NULL, last_review_id INTEGER, PRIMARY KEY(task_id,kind));
CREATE INDEX IF NOT EXISTS lessons_given_team ON lessons_given(team_id,at);
CREATE TABLE IF NOT EXISTS turn_usage (
  id INTEGER PRIMARY KEY AUTOINCREMENT, team_id TEXT NOT NULL, member TEXT NOT NULL,
  provider TEXT NOT NULL, usage_mode TEXT NOT NULL, tier INTEGER NOT NULL,
  model TEXT NOT NULL, effort TEXT NOT NULL, input_tokens INTEGER NOT NULL,
  output_tokens INTEGER NOT NULL, created_at INTEGER NOT NULL, run_id TEXT);
CREATE INDEX IF NOT EXISTS turn_usage_team ON turn_usage(team_id, created_at);
CREATE INDEX IF NOT EXISTS turn_usage_member ON turn_usage(team_id,member,id);
CREATE INDEX IF NOT EXISTS turn_usage_time ON turn_usage(created_at);
CREATE TABLE IF NOT EXISTS quick_replies (
  message_id TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
  reply TEXT NOT NULL, created_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS org_projects (
  id TEXT PRIMARY KEY, name TEXT NOT NULL UNIQUE COLLATE NOCASE,
  aliases_json TEXT NOT NULL, root_path TEXT NOT NULL, status TEXT NOT NULL,
  summary TEXT NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS org_decisions (
  id TEXT PRIMARY KEY, project_id TEXT, team_id TEXT, title TEXT NOT NULL,
  decision TEXT NOT NULL, rationale TEXT NOT NULL, decided_by TEXT NOT NULL,
  status TEXT NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
  expires_at INTEGER, payload_hash TEXT NOT NULL DEFAULT '',
  target TEXT NOT NULL DEFAULT '', consumed_at INTEGER);
CREATE INDEX IF NOT EXISTS org_decisions_status ON org_decisions(status, created_at DESC);
CREATE TABLE IF NOT EXISTS org_capability_requests (
  team_id TEXT NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
  task_id TEXT NOT NULL UNIQUE REFERENCES tasks(id) ON DELETE CASCADE,
  name_key TEXT NOT NULL, requested_at INTEGER NOT NULL,
  notified TEXT CHECK(notified IN ('active','blocked')),
  PRIMARY KEY(team_id,name_key));
CREATE TABLE IF NOT EXISTS self_changes (
  id INTEGER PRIMARY KEY AUTOINCREMENT, key TEXT NOT NULL UNIQUE, rev INTEGER NOT NULL DEFAULT 0,
  state TEXT NOT NULL, data TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS org_blockers (
  id TEXT PRIMARY KEY, project_id TEXT, team_id TEXT, task_id TEXT,
  title TEXT NOT NULL, owner TEXT, severity TEXT NOT NULL, status TEXT NOT NULL,
  created_at INTEGER NOT NULL, resolved_at INTEGER);
CREATE INDEX IF NOT EXISTS org_blockers_status ON org_blockers(status, created_at DESC);
CREATE TABLE IF NOT EXISTS org_budgets (
  id TEXT PRIMARY KEY, scope_type TEXT NOT NULL, scope_id TEXT NOT NULL,
  metric TEXT NOT NULL, limit_val REAL NOT NULL, used_val REAL NOT NULL,
  window_start INTEGER NOT NULL, window_end INTEGER NOT NULL, updated_at INTEGER NOT NULL,
  UNIQUE(scope_type, scope_id, metric));
CREATE TABLE IF NOT EXISTS org_verified_results (
  id TEXT PRIMARY KEY, project_id TEXT, team_id TEXT, task_id TEXT,
  kind TEXT NOT NULL, commit_sha TEXT NOT NULL, branch TEXT NOT NULL,
  status TEXT NOT NULL, summary TEXT NOT NULL, artifact_path TEXT,
  verified_by TEXT NOT NULL, verified_at INTEGER NOT NULL,
  origin TEXT NOT NULL DEFAULT 'legacy', commit_author TEXT NOT NULL DEFAULT '');
CREATE INDEX IF NOT EXISTS org_verified_task ON org_verified_results(team_id,task_id,kind,verified_at DESC);
CREATE INDEX IF NOT EXISTS org_verified_project ON org_verified_results(project_id, verified_at DESC);
CREATE INDEX IF NOT EXISTS org_verified_team ON org_verified_results(team_id, verified_at DESC);
CREATE TABLE IF NOT EXISTS org_events (
  seq INTEGER PRIMARY KEY AUTOINCREMENT, event_id TEXT NOT NULL UNIQUE,
  idempotency_key TEXT UNIQUE, event_type TEXT NOT NULL, project_id TEXT,
  team_id TEXT, actor TEXT NOT NULL, payload_json TEXT NOT NULL,
  payload_hash TEXT NOT NULL DEFAULT '', created_at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS org_events_project ON org_events(project_id, seq);
CREATE INDEX IF NOT EXISTS org_events_team ON org_events(team_id, seq);
CREATE INDEX IF NOT EXISTS org_events_type ON org_events(event_type, seq);
CREATE TABLE IF NOT EXISTS org_routed_requests (
  idempotency_key TEXT PRIMARY KEY, team_id TEXT NOT NULL,
  message_id TEXT, payload_hash TEXT NOT NULL DEFAULT '',
  created_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS org_goals (
  id TEXT PRIMARY KEY, parent_id TEXT REFERENCES org_goals(id) ON DELETE CASCADE,
  owner TEXT NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
  level INTEGER NOT NULL, position INTEGER NOT NULL, title TEXT NOT NULL,
  acceptance TEXT NOT NULL DEFAULT '', status TEXT NOT NULL DEFAULT 'open',
  UNIQUE(owner,level,position),
  CHECK((level=0 AND parent_id IS NULL AND position=0)
     OR (level=1 AND parent_id IS NOT NULL AND parent_id<>id AND position>=0)));
CREATE TABLE IF NOT EXISTS org_goal_watch (
  goal_id TEXT PRIMARY KEY REFERENCES org_goals(id) ON DELETE CASCADE);
CREATE TABLE IF NOT EXISTS org_goal_reviews (
  goal_id TEXT NOT NULL REFERENCES org_goal_watch(goal_id) ON DELETE CASCADE,
  task_id TEXT NOT NULL, PRIMARY KEY(goal_id,task_id));
CREATE TRIGGER IF NOT EXISTS org_goal_parent BEFORE INSERT ON org_goals WHEN NEW.level=1
BEGIN
  SELECT RAISE(ABORT,'invalid milestone parent') WHERE NOT EXISTS (
    SELECT 1 FROM org_goals WHERE id=NEW.parent_id AND level=0 AND owner=NEW.owner);
END;
CREATE TRIGGER IF NOT EXISTS org_goal_identity BEFORE UPDATE OF owner,parent_id,level,id ON org_goals
BEGIN
  SELECT RAISE(ABORT,'replace a goal as a unit');
END;
-- Snapshot the task identity. Removing a task must not shrink a goal or attach its replacement.
CREATE TABLE IF NOT EXISTS org_goal_tasks (
  goal_id TEXT NOT NULL REFERENCES org_goals(id) ON DELETE CASCADE,
  task_id TEXT NOT NULL, team_id TEXT NOT NULL, number INTEGER NOT NULL, position INTEGER NOT NULL,
  PRIMARY KEY(goal_id,task_id), UNIQUE(goal_id,position));
CREATE INDEX IF NOT EXISTS org_goal_tasks_by_task ON org_goal_tasks(task_id,team_id);
CREATE VIEW IF NOT EXISTS org_goal_members AS
  SELECT goal_id,task_id,team_id,number FROM org_goal_tasks
  UNION ALL
  SELECT g.parent_id,l.task_id,l.team_id,l.number FROM org_goal_tasks l
  JOIN org_goals g ON g.id=l.goal_id WHERE g.parent_id IS NOT NULL;
CREATE VIEW IF NOT EXISTS org_goal_progress AS
  SELECT l.goal_id, COUNT(*) AS total,
         SUM(CASE WHEN t.status='done' THEN 1 ELSE 0 END) AS done
  FROM org_goal_members l LEFT JOIN tasks t ON t.id=l.task_id AND t.team_id=l.team_id AND t.number=l.number
  GROUP BY l.goal_id;
CREATE TRIGGER IF NOT EXISTS org_goal_missing AFTER DELETE ON tasks
BEGIN
  UPDATE org_goals SET status='open'
  WHERE id IN (SELECT goal_id FROM org_goal_members WHERE task_id=OLD.id);
END;
CREATE TABLE IF NOT EXISTS org_workspaces (
  team_id TEXT NOT NULL, member_id TEXT NOT NULL, task_id TEXT,
  path TEXT NOT NULL COLLATE NOCASE UNIQUE, branch TEXT NOT NULL, base_commit TEXT NOT NULL,
  status TEXT NOT NULL CHECK(status IN ('accepted','ready','indeterminate','archived')),
  archived INTEGER NOT NULL DEFAULT 0, deleted INTEGER NOT NULL DEFAULT 0,
  reason TEXT NOT NULL DEFAULT '', updated_at INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY(team_id,member_id));
CREATE TABLE IF NOT EXISTS org_runs (
  id TEXT PRIMARY KEY,
  team_id TEXT NOT NULL,
  member TEXT NOT NULL,
  task_id TEXT,
  provider TEXT NOT NULL,
  provider_session_id TEXT,
  reason TEXT NOT NULL,
  status TEXT NOT NULL,
  exit_code INTEGER,
  head_before TEXT,
  head_after TEXT,
  summary TEXT NOT NULL DEFAULT '',
  started_at INTEGER NOT NULL,
  ended_at INTEGER,
  owner_identity TEXT);
CREATE UNIQUE INDEX IF NOT EXISTS org_runs_one_running_per_member
  ON org_runs(team_id, member) WHERE status = 'running';
CREATE INDEX IF NOT EXISTS org_runs_team_started ON org_runs(team_id, started_at DESC);
CREATE INDEX IF NOT EXISTS org_runs_task ON org_runs(task_id, started_at DESC);
CREATE TABLE IF NOT EXISTS org_run_brakes (
  team_id TEXT PRIMARY KEY,
  state TEXT NOT NULL,
  opened_at INTEGER,
  next_probe_at INTEGER,
  failures INTEGER NOT NULL DEFAULT 0,
  probe_owner TEXT,
  probe_expires_at INTEGER,
  probe_token TEXT);
CREATE TABLE IF NOT EXISTS org_policy (
  kind TEXT PRIMARY KEY,
  verdict TEXT NOT NULL CHECK (verdict IN ('block', 'owner', 'lead_after_qa')),
  updated_at INTEGER NOT NULL,
  updated_by TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS memories (
  id TEXT PRIMARY KEY,
  text TEXT NOT NULL,
  source_who TEXT NOT NULL,
  source_kind TEXT NOT NULL,
  source_team_id TEXT,
  source_message_id TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  corrected_by TEXT,
  corrected_at INTEGER,
  pinned INTEGER NOT NULL DEFAULT 0,
  active INTEGER NOT NULL DEFAULT 1,
  project_only INTEGER NOT NULL DEFAULT 0);
CREATE INDEX IF NOT EXISTS memories_active ON memories(active, pinned, created_at);
CREATE VIRTUAL TABLE IF NOT EXISTS memories_fts USING fts5(
  text, content='memories', content_rowid='rowid', tokenize='unicode61 remove_diacritics 2');
CREATE TRIGGER IF NOT EXISTS memories_ai AFTER INSERT ON memories BEGIN
  INSERT INTO memories_fts(rowid, text) VALUES (new.rowid, new.text);
END;
CREATE TRIGGER IF NOT EXISTS memories_ad AFTER DELETE ON memories BEGIN
  INSERT INTO memories_fts(memories_fts, rowid, text) VALUES('delete', old.rowid, old.text);
END;
CREATE TRIGGER IF NOT EXISTS memories_au AFTER UPDATE OF text ON memories BEGIN
  INSERT INTO memories_fts(memories_fts, rowid, text) VALUES('delete', old.rowid, old.text);
  INSERT INTO memories_fts(rowid, text) VALUES (new.rowid, new.text);
END;
"#;

/// One recorded agent turn: tier, chosen model, effort and tokens in/out for measuring savings.
#[derive(Debug, Clone, PartialEq)]
pub struct TurnUsage {
    pub team_id: String,
    pub member: String,
    pub provider: String,
    pub usage_mode: String,
    pub tier: u8,
    pub model: String,
    pub effort: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub created_at: i64,
    pub run_id: Option<String>,
}

/// The provider and model a member's latest recorded turn actually ran on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastTurnModel {
    pub provider: String,
    pub model: String,
}

impl LastTurnModel {
    /// True when this recorded turn still describes how `m` would run now:
    /// same provider, and the model still equals the configured one or is a
    /// cheaper member of the configured model's family that the router may pick.
    pub fn fits(&self, m: &Member) -> bool {
        self.provider == m.provider.as_str()
            && crate::router::used_model_fits(m.provider, &m.model, &self.model)
    }
}

/// One row of the monthly spend ledger.
#[derive(Debug, Clone, PartialEq)]
pub struct Spend {
    pub team: String,
    pub provider: String,
    pub model: String,
    pub account: String,
    pub cost_usd: f64,
    pub tokens: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UsedToday {
    pub provider: String,
    pub account: String,
    pub team: String,
    pub tokens: i64,
}

fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

pub fn this_month() -> String {
    chrono::Local::now().format("%Y-%m").to_string()
}

fn member_from_row(r: &Row) -> rusqlite::Result<Member> {
    Ok(Member {
        id: r.get(0)?,
        team_id: r.get(1)?,
        name: r.get(2)?,
        is_lead: r.get::<_, i64>(3)? != 0,
        prompt: r.get(4)?,
        provider: Provider::parse(&r.get::<_, String>(5)?).unwrap_or_default(),
        model: r.get(6)?,
        effort: Effort::parse(&r.get::<_, String>(7)?),
        account_id: r.get(8)?,
        worktree: r.get::<_, i64>(9)? != 0,
        position: r.get(10)?,
    })
}
const MEMBER_COLS: &str =
    "id, team_id, name, is_lead, prompt, provider, model, effort, account_id, worktree, position";

fn team_from_row(r: &Row) -> rusqlite::Result<Team> {
    Ok(Team {
        id: r.get(0)?,
        name: r.get(1)?,
        description: r.get(2)?,
        project_path: r.get(3)?,
        permission_mode: PermissionMode::parse(&r.get::<_, String>(4)?),
        isolate_plugins: r.get::<_, i64>(5)? != 0,
        created_at: r.get(6)?,
    })
}
const TEAM_COLS: &str =
    "id, name, description, project_path, permission_mode, isolate_plugins, created_at";

fn task_from_row(r: &Row) -> rusqlite::Result<Task> {
    Ok(Task {
        id: r.get(0)?,
        team_id: r.get(1)?,
        number: r.get(2)?,
        title: r.get(3)?,
        description: r.get(4)?,
        status: TaskStatus::parse(&r.get::<_, String>(5)?).unwrap_or_default(),
        assignee: r.get(6)?,
        created_by: r.get(7)?,
        created_at: r.get(8)?,
        updated_at: r.get(9)?,
        checkout_by: r.get(10)?,
        checkout_at: r.get(11)?,
    })
}
const TASK_COLS: &str =
    "id, team_id, number, title, description, status, assignee, created_by, created_at, updated_at, checkout_by, checkout_at";

/// Default staleness threshold for task checkout locks (30 minutes).
pub const DEFAULT_CHECKOUT_STALE_MS: i64 = 30 * 60 * 1000;

fn assignee_changed(old: Option<&str>, new: Option<&str>) -> bool {
    match (old.map(str::trim), new.map(str::trim)) {
        (None, None) => false,
        (Some(a), Some(b)) if a.is_empty() && b.is_empty() => false,
        (Some(a), Some(b)) => !a.eq_ignore_ascii_case(b),
        (Some(a), None) => !a.is_empty(),
        (None, Some(b)) => !b.is_empty(),
    }
}

/// Result of attempting to claim a task's checkout lock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimOutcome {
    Claimed,
    AlreadyHeld,
    Adopted { previous_holder: String },
    Busy { holder: String },
}

fn runtime_from_row(r: &Row) -> rusqlite::Result<MemberRuntime> {
    Ok(MemberRuntime {
        member_id: r.get(0)?,
        status: RunStatus::parse(&r.get::<_, String>(1)?),
        session_id: r.get(2)?,
        pid: r.get::<_, Option<i64>>(3)?.map(|p| p as u32),
        activity: r.get(4)?,
        last_error: r.get(5)?,
        turns: r.get(6)?,
        input_tokens: r.get(7)?,
        output_tokens: r.get(8)?,
        cost_usd: r.get(9)?,
        updated_at: r.get(10)?,
    })
}
const RUNTIME_COLS: &str = "member_id, status, session_id, pid, activity, last_error, turns, input_tokens, output_tokens, cost_usd, updated_at";

fn message_from_row(r: &Row) -> rusqlite::Result<Message> {
    Ok(Message {
        id: r.get(0)?,
        team_id: r.get(1)?,
        from: r.get(2)?,
        to: r.get(3)?,
        text: r.get(4)?,
        created_at: r.get(5)?,
    })
}

fn perm_from_row(r: &Row) -> rusqlite::Result<PermissionRequest> {
    Ok(PermissionRequest {
        id: r.get(0)?,
        team_id: r.get(1)?,
        member: r.get(2)?,
        tool: r.get(3)?,
        input: r.get(4)?,
        state: PermissionState::parse(&r.get::<_, String>(5)?),
        reason: r.get(6)?,
        created_at: r.get(7)?,
    })
}

impl Store {
    /// One write that is saved whole or not at all, and waits its turn while the database is busy.
    /// Inside another write it belongs to that one, and leaves nothing behind when it fails. Pass
    /// that error on: a full disk has then ended the outer write too.
    ///
    /// The write lock is taken before `op`, so `op` runs only once and what it reads is current.
    /// What cannot be undone (start, stop, wake) belongs after this has returned.
    /// It never waits longer than the limit of the connection (`wait_at_most`).
    pub fn write<T>(&self, op: impl FnOnce() -> Result<T>) -> Result<T> {
        // Whoever opened a delivery connection waits for it, so its own shorter limit counts.
        let wait = if self.delivery_cancelled.is_some() { busy_timeout_of(&self.conn) } else { self.limit.unwrap_or(BUSY_DEADLINE) };
        self.write_for(wait, op)
    }

    fn write_for<T>(&self, wait: Duration, op: impl FnOnce() -> Result<T>) -> Result<T> {
        if !self.conn.is_autocommit() {
            self.conn.execute_batch("SAVEPOINT part")?;
            let result = op().and_then(|out| {
                self.conn.execute_batch("RELEASE part")?;
                Ok(out)
            });
            if result.is_err() {
                let _ = self.conn.execute_batch("ROLLBACK TO part; RELEASE part");
            }
            return result;
        }
        let tx = self.retry_write_for(wait, || {
            Ok(rusqlite::Transaction::new_unchecked(&self.conn, rusqlite::TransactionBehavior::Immediate)?)
        })?;
        let out = op()?;
        tx.commit()?;
        Ok(out)
    }

    /// Repeats `op` while the database is busy, for at most `BUSY_DEADLINE` in all. For a single
    /// statement, or for steps that begin their own transaction. Everything else uses `write`.
    pub(crate) fn retry_write<T>(&self, op: impl FnMut() -> Result<T>) -> Result<T> {
        self.retry_write_for(self.limit.unwrap_or(BUSY_DEADLINE), op)
    }

    /// Limits how long the writes of this connection wait, and returns the limit before. The window
    /// stands still while it waits, so only its clicks need this.
    pub fn wait_at_most(&mut self, limit: Option<Duration>) -> Option<Duration> {
        if let Err(error) = self.conn.busy_timeout(limit.unwrap_or(BUSY_TIMEOUT)) {
            eprintln!("Busy timeout: {error}");
        }
        std::mem::replace(&mut self.limit, limit)
    }

    fn retry_write_for<T>(&self, deadline: Duration, mut op: impl FnMut() -> Result<T>) -> Result<T> {
        let configured = busy_timeout_of(&self.conn);
        let start = Instant::now();
        let mut attempt = 0u32;
        let mut last_busy: Option<anyhow::Error> = None;
        loop {
            let left = deadline.saturating_sub(start.elapsed());
            if left.is_zero() {
                let _ = self.conn.busy_timeout(configured);
                if let Some(e) = last_busy {
                    return Err(e);
                }
            }
            // SQLite's own waits grow and end late on Windows. A click asks often instead, so it
            // continues as soon as the other write is done and never waits past its limit.
            let click = deadline <= CLICK_WAIT;
            let per_try = if click { Duration::ZERO } else { left.min(configured).max(Duration::from_millis(1)) };
            let _ = self.conn.busy_timeout(per_try);
            match op() {
                Ok(v) => {
                    let _ = self.conn.busy_timeout(configured);
                    return Ok(v);
                }
                Err(e) if is_busy_anyhow(&e) => {
                    last_busy = Some(e);
                    let left = deadline.saturating_sub(start.elapsed());
                    let _ = self.conn.busy_timeout(configured);
                    if left.is_zero() {
                        return Err(last_busy.take().unwrap_or_else(|| anyhow!("database busy")));
                    }
                    attempt += 1;
                    let pause = Duration::from_millis(if click { 2 } else { 25u64 << (attempt - 1).min(4) });
                    std::thread::sleep(pause.min(left));
                }
                Err(e) => {
                    let _ = self.conn.busy_timeout(configured);
                    return Err(e);
                }
            }
        }
    }

    pub fn open(path: &Path) -> Result<Store> {
        let kept = match crate::selfbuild::release::lost(path) {
            None => crate::profile_backup::rescue::missing(path)
                .with_context(|| format!("Kan inte öppna databasen {}", path.display()))?,
            kept => kept,
        };
        if let Some(kept) = kept {
            bail!("Antons datafil saknas, så han stannade i stället för att börja om tomt. En kopia finns här: {}. Öppna Anton, så kan du välja att använda den.", kept.display());
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("Kan inte skapa mappen {}", dir.display()))?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("Kan inte öppna databasen {}", path.display()))?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        let schema_guard = crate::migration::prepare(&conn, path, BUSY_DEADLINE)?;
        let store = Store { conn, path: path.to_path_buf(), delivery_cancelled: None, device_request: None, sent_drafts: None, phone_place: None, limit: None };
        store.retry_write(|| {
            // Most opens find WAL already on; asking for it again wants a lock we do not need.
            let mode: String = store.conn.query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap_or_default();
            if !mode.eq_ignore_ascii_case("wal") {
                store.conn.pragma_update(None, "journal_mode", "WAL")?;
            }
            store.conn.pragma_update(None, "synchronous", "NORMAL")?;
            // After one large write the log file would keep its size for as long as Anton runs.
            store.conn.pragma_update(None, "journal_size_limit", WAL_LIMIT)?;
            store.conn.pragma_update(None, "foreign_keys", "ON")?;
            store.conn.execute_batch(SCHEMA)?;
            Ok(())
        })?;
        store.retry_write(|| {
            store.migrate()?;
            crate::supervisor::learning::install(&store)
        })?;
        if schema_guard.is_some() {
            // Lessons only advise. Never keep the owner out of the profile for them.
            if let Err(error) = store.retry_write(|| crate::lessons::learn_from_history(&store)) {
                eprintln!("Lessons from history: {error:#}");
            }
            store.retry_write(|| {
                store.conn.pragma_update(None, "user_version", crate::migration::VERSION)?;
                Ok(())
            })?;
        }
        Ok(store)
    }

    /// A background send uses an initialized profile. Never recreate, migrate
    /// or change the journal of a profile while the window is closing.
    pub fn open_delivery(path: &Path, cancelled: Arc<AtomicBool>) -> Result<Store> {
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        conn.busy_timeout(Duration::from_secs(3))?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        Ok(Store { conn, path: path.to_owned(), delivery_cancelled: Some(cancelled), device_request: None, sent_drafts: None, phone_place: None, limit: None })
    }

    pub(crate) fn check_delivery(&self) -> Result<()> {
        if self.delivery_cancelled.as_ref().is_some_and(|stop| stop.load(Ordering::Acquire)) {
            bail!("Meddelandet avbröts.");
        }
        Ok(())
    }

    /// Open an existing profile without schema work or write permissions.
    /// Background observers can use a short timeout and retain the last good view.
    pub fn open_reader(path: &Path, timeout: Duration) -> Result<Store> {
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.busy_timeout(timeout)?;
        Ok(Store { conn, path: path.to_owned(), delivery_cancelled: None, device_request: None, sent_drafts: None, phone_place: None, limit: None })
    }

    /// Keep a full display refresh on one committed version, even if a model
    /// writes to the board between the summary and the conversation queries.
    pub fn read_snapshot<T>(&self, read: impl FnOnce(&Self) -> Result<T>) -> Result<T> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn, rusqlite::TransactionBehavior::Deferred,
        )?;
        let view = read(self)?;
        tx.commit()?;
        Ok(view)
    }

    pub fn open_in_memory() -> Result<Store> {
        let conn = Connection::open_in_memory()?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.execute_batch(SCHEMA)?;
        let store = Store { conn, path: PathBuf::from(":memory:"), delivery_cancelled: None, device_request: None, sent_drafts: None, phone_place: None, limit: None };
        store.migrate()?;
        Ok(store)
    }

    pub(crate) fn conn(&self) -> &Connection {
        &self.conn
    }

    /// One-time startup migrations for existing databases.
    fn has_column(&self, table: &str, col: &str) -> Result<bool> {
        let mut s = self.conn.prepare(&format!("PRAGMA table_info({table})"))?;
        let names = s
            .query_map([], |r| r.get::<_, String>(1))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(names.iter().any(|n| n.eq_ignore_ascii_case(col)))
    }

    fn migrate(&self) -> Result<()> {
        if self.read_meta("migrated_all_plugins_v1")?.is_none() {
            self.write(|| {
                self.conn.execute("UPDATE teams SET isolate_plugins=0 WHERE isolate_plugins!=0", [])?;
                self.set_meta("migrated_all_plugins_v1", "1")
            })?;
        }
        // Before the memory import, which writes this column.
        self.retry_write(|| {
            let tx = rusqlite::Transaction::new_unchecked(&self.conn, rusqlite::TransactionBehavior::Deferred)?;
            if !self.has_column("memories", "project_only")? {
                tx.execute("ALTER TABLE memories ADD COLUMN project_only INTEGER NOT NULL DEFAULT 0", [])?;
            }
            Ok(tx.commit()?)
        })?;
        crate::memory::migrate_if_needed(self)?;
        self.retry_write(|| {
            // Normal opens only inspect the schema. Upgrade to a writer on actual DDL.
            // A concurrent migration can invalidate our snapshot; retry_write rechecks it.
            let tx = rusqlite::Transaction::new_unchecked(&self.conn, rusqlite::TransactionBehavior::Deferred)?;
            let install_tree = !self.has_column("tasks", "goal_id")?;
            if install_tree {
                tx.execute("ALTER TABLE tasks ADD COLUMN goal_id TEXT REFERENCES org_goals(id) ON DELETE SET NULL", [])?;
            }
            tx.execute_batch(include_str!("roadmap/links.sql"))?;
            if install_tree || tx.query_row("PRAGMA user_version", [], |row| row.get::<_,i64>(0))? == 0 {
                crate::roadmap::tree::import_legacy(&tx)?;
            }
            if !self.has_column("org_events", "payload_hash")? {
                tx.execute(
                    "ALTER TABLE org_events ADD COLUMN payload_hash TEXT NOT NULL DEFAULT ''",
                    [],
                )?;
            }
            if !self.has_column("org_routed_requests", "payload_hash")? {
                tx.execute(
                    "ALTER TABLE org_routed_requests ADD COLUMN payload_hash TEXT NOT NULL DEFAULT ''",
                    [],
                )?;
            }
            if !self.has_column("tasks", "checkout_by")? {
                tx.execute("ALTER TABLE tasks ADD COLUMN checkout_by TEXT", [])?;
            }
            if !self.has_column("tasks", "checkout_at")? {
                tx.execute("ALTER TABLE tasks ADD COLUMN checkout_at INTEGER", [])?;
            }
            tx.execute_batch(TASK_INDEXES)?;
            if !self.has_column("turn_usage", "run_id")? {
                tx.execute("ALTER TABLE turn_usage ADD COLUMN run_id TEXT", [])?;
            }
            if !self.has_column("night_jobs", "deferred_until")? {
                tx.execute("ALTER TABLE night_jobs ADD COLUMN deferred_until INTEGER", [])?;
            }
            if !self.has_column("night_jobs", "source_team")? {
                tx.execute("ALTER TABLE night_jobs ADD COLUMN source_team TEXT", [])?;
            }
            if !self.has_column("go_reviews", "service")? {
                tx.execute("ALTER TABLE go_reviews ADD COLUMN service TEXT", [])?;
            }
            if !self.has_column("lessons_given", "last_review_id")? {
                // Earlier writers did not record the order of reviews and warnings within one millisecond.
                tx.execute("ALTER TABLE lessons_given ADD COLUMN last_review_id INTEGER", [])?;
            }
            tx.execute("CREATE INDEX IF NOT EXISTS turn_usage_run ON turn_usage(run_id)", [])?;
            if !self.has_column("org_runs", "owner_identity")? {
                tx.execute("ALTER TABLE org_runs ADD COLUMN owner_identity TEXT", [])?;
            }
            if !self.has_column("org_run_brakes", "probe_owner")? {
                tx.execute("ALTER TABLE org_run_brakes ADD COLUMN probe_owner TEXT", [])?;
            }
            if !self.has_column("org_run_brakes", "probe_expires_at")? {
                tx.execute("ALTER TABLE org_run_brakes ADD COLUMN probe_expires_at INTEGER", [])?;
            }
            if !self.has_column("org_run_brakes", "probe_token")? {
                tx.execute("ALTER TABLE org_run_brakes ADD COLUMN probe_token TEXT", [])?;
            }
            if !self.has_column("org_decisions", "expires_at")? {
                tx.execute("ALTER TABLE org_decisions ADD COLUMN expires_at INTEGER", [])?;
            }
            if !self.has_column("org_decisions", "payload_hash")? {
                tx.execute("ALTER TABLE org_decisions ADD COLUMN payload_hash TEXT NOT NULL DEFAULT ''", [])?;
            }
            if !self.has_column("org_decisions", "target")? {
                tx.execute("ALTER TABLE org_decisions ADD COLUMN target TEXT NOT NULL DEFAULT ''", [])?;
            }
            if !self.has_column("org_decisions", "consumed_at")? {
                tx.execute("ALTER TABLE org_decisions ADD COLUMN consumed_at INTEGER", [])?;
            }
            if !self.has_column("org_verified_results", "origin")? {
                tx.execute("ALTER TABLE org_verified_results ADD COLUMN origin TEXT NOT NULL DEFAULT 'legacy'", [])?;
            }
            if !self.has_column("org_verified_results", "commit_author")? {
                tx.execute("ALTER TABLE org_verified_results ADD COLUMN commit_author TEXT NOT NULL DEFAULT ''", [])?;
            }
            // Existing profiles may have task retirement without project
            // retirement. The idempotent batch writes only missing objects.
            tx.execute_batch(include_str!("review_proof/current.sql"))?;
            tx.execute_batch(include_str!("store/revisions.sql"))?;
            tx.commit()?;
            Ok(())
        })?;
        self.retry_write(|| crate::supervisor::accounts::release_rotated(self))?;
        self.retry_write(|| crate::night::take_over_assignments(self))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// PRAGMA data_version excludes writes by this connection.
    pub fn local_changes(&self) -> Option<i64> {
        self.conn.query_row("SELECT total_changes()", [], |r| r.get(0)).ok()
    }

    /// Cheap change counter for commits from other connections.
    pub fn data_version(&self) -> i64 {
        self.conn
            .query_row("PRAGMA data_version", [], |r| r.get(0))
            .unwrap_or(0)
    }

    // ---------- meta ----------
    pub fn get_meta(&self, key: &str) -> Option<String> {
        self.read_meta(key).ok().flatten()
    }
    /// For values that protect the owner: a failed read must not look like a missing value.
    pub fn read_meta(&self, key: &str) -> Result<Option<String>> {
        Ok(self.conn.query_row("SELECT value FROM meta WHERE key=?1", [key], |r| r.get(0)).optional()?)
    }
    /// Atomically reads, merges and writes one meta entry in an IMMEDIATE transaction,
    /// so concurrent quota probes/live writers cannot overwrite each other.
    /// Inside another write it belongs to that one.
    pub fn with_meta<T>(&self, key: &str, f: impl FnOnce(Option<String>) -> (Option<String>, T)) -> Result<T> {
        self.write(|| {
            let (next, out) = f(self.read_meta(key)?);
            if let Some(value) = next {
                self.set_meta(key, &value)?;
            }
            Ok(out)
        })
    }

    /// Short interactive operations must commit as a unit or leave the draft intact.
    pub fn try_interactive_write<T>(&self, write: impl FnOnce() -> Result<T>) -> Result<T> {
        if self.delivery_cancelled.is_some() {
            return self.write(|| {
                self.check_delivery()?;
                write()
            });
        }
        self.write_within(CLICK_WAIT, write)?.ok_or_else(|| anyhow!(NOT_SAVED))
    }

    /// Returning None lets a later frame retry a nonessential write.
    pub(crate) fn try_write_now<T>(&self, write: impl FnOnce() -> Result<T>) -> Result<Option<T>> {
        self.write_within(Duration::ZERO, write)
    }

    fn write_within<T>(&self, wait: Duration, write: impl FnOnce() -> Result<T>) -> Result<Option<T>> {
        match self.write_for(wait, write) {
            Err(e) if is_busy_anyhow(&e) => Ok(None),
            other => other.map(Some),
        }
    }

    /// An autosave is retried by the next frame when another connection owns
    /// the write lock. Restore the regular timeout for durable user actions.
    pub fn try_set_meta(&self, key: &str, value: &str) -> Result<bool> {
        let timeout = busy_timeout_of(&self.conn);
        self.conn.busy_timeout(Duration::ZERO)?;
        let result = self.set_meta(key, value);
        self.conn.busy_timeout(timeout)?;
        match result {
            Err(e) if is_busy_anyhow(&e) => Ok(false),
            other => other.map(|()| true),
        }
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO meta(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    // ---------- accounts ----------
    pub fn accounts(&self) -> Result<Vec<Account>> {
        let mut st = self.conn.prepare(
            "SELECT id,name,provider,config_dir,created_at FROM accounts ORDER BY provider, name",
        )?;
        let rows = st.query_map([], |r| {
            Ok(Account {
                id: r.get(0)?,
                name: r.get(1)?,
                provider: Provider::parse(&r.get::<_, String>(2)?).unwrap_or_default(),
                config_dir: r.get(3)?,
                created_at: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn add_account(&self, a: &Account) -> Result<()> {
        if a.name.trim().is_empty() {
            bail!("Kontot behöver ett namn");
        }
        self.conn.execute(
            "INSERT INTO accounts(id,name,provider,config_dir,created_at) VALUES(?1,?2,?3,?4,?5)",
            params![a.id, a.name.trim(), a.provider.as_str(), a.config_dir, a.created_at],
        )?;
        Ok(())
    }

    pub fn rename_account(&self, id: &str, name: &str) -> Result<()> {
        if name.trim().is_empty() {
            bail!("Kontot behöver ett namn");
        }
        self.conn.execute("UPDATE accounts SET name=?2 WHERE id=?1", params![id, name.trim()])?;
        Ok(())
    }

    pub fn delete_account(&self, id: &str) -> Result<()> {
        self.write(|| {
            let teams = self.conn.prepare(
                "SELECT team_id FROM members WHERE name='reviewer' AND account_id=?1"
            )?.query_map([id], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            let users = self.conn.prepare("SELECT id FROM members WHERE account_id=?1")?
                .query_map([id], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            for member in users {
                crate::supervisor::accounts::leave_session(self, &member)?;
            }
            self.conn.execute("UPDATE members SET account_id=NULL WHERE account_id=?1", [id])?;
            self.conn.execute("DELETE FROM accounts WHERE id=?1", [id])?;
            for team in teams {
                crate::review_proof::roster::account_removed(self, &team)?;
            }
            Ok(())
        })
    }

    // ---------- teams ----------
    pub fn teams(&self) -> Result<Vec<Team>> {
        Ok(self.workspaces()?.into_iter().filter(|t| !crate::assistant::is_direct(&t.id)).collect())
    }

    /// Runtime and chat views also need the owner's direct conversation.
    pub fn workspaces(&self) -> Result<Vec<Team>> {
        let mut st = self
            .conn
            .prepare(&format!("SELECT {TEAM_COLS} FROM teams ORDER BY created_at"))?;
        let rows = st.query_map([], team_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn team(&self, id: &str) -> Result<Team> {
        self.workspace(id)?.ok_or_else(|| anyhow!("Teamet finns inte längre"))
    }

    pub(crate) fn workspace(&self, id: &str) -> Result<Option<Team>> {
        Ok(self.conn
            .query_row(&format!("SELECT {TEAM_COLS} FROM teams WHERE id=?1"), [id], team_from_row)
            .optional()?)
    }

    pub fn team_by_name(&self, name: &str) -> Result<Option<Team>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {TEAM_COLS} FROM teams WHERE name=?1"),
                [name],
                team_from_row,
            )
            .optional()?)
    }

    /// Creates a team with its lead and members in one transaction.
    pub fn create_team(&mut self, team: &Team, members: &[Member]) -> Result<()> {
        self.write(|| Self::create_team_in(&self.conn, team, members))
    }

    pub(crate) fn create_team_in(tx: &Connection, team: &Team, members: &[Member]) -> Result<()> {
        if crate::assistant::is_direct(&team.id) {
            bail!("Huvudchatten är reserverad för Anton");
        }
        if team.name.trim().is_empty() {
            bail!("Teamet behöver ett namn");
        }
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM teams WHERE name=?1)", [team.name.trim()], |r| r.get(0),
        )?;
        if exists {
            bail!("Det finns redan ett team som heter \"{}\"", team.name.trim());
        }
        let leads = members.iter().filter(|m| m.is_lead).count();
        if leads != 1 {
            bail!("Ett team måste ha exakt en lead");
        }
        let mut names = std::collections::HashSet::new();
        for m in members {
            crate::portable::validate_member_name(&m.name)?;
            if !names.insert(m.name.to_ascii_lowercase()) {
                bail!("Namnet \"{}\" finns två gånger i teamet", m.name);
            }
        }
        Self::insert_workspace_in(tx, team, members)
    }

    pub(crate) fn insert_workspace(&self, team: &Team, members: &[Member]) -> Result<()> {
        self.write(|| Self::insert_workspace_in(&self.conn, team, members))
    }

    pub(crate) fn insert_workspace_in(tx: &Connection, team: &Team, members: &[Member]) -> Result<()> {
        tx.execute(
            &format!("INSERT INTO teams({TEAM_COLS}) VALUES(?1,?2,?3,?4,?5,?6,?7)"),
            params![
                team.id,
                team.name.trim(),
                team.description,
                team.project_path,
                team.permission_mode.as_str(),
                team.isolate_plugins as i64,
                team.created_at
            ],
        )?;
        for m in members {
            Self::insert_member_tx(tx, m)?;
        }
        Ok(())
    }

    fn insert_member_tx(tx: &Connection, m: &Member) -> Result<()> {
        tx.execute(
            &format!("INSERT INTO members({MEMBER_COLS}) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)"),
            params![
                m.id,
                m.team_id,
                m.name.trim(),
                m.is_lead as i64,
                m.prompt,
                m.provider.as_str(),
                m.model,
                m.effort.as_str(),
                m.account_id,
                m.worktree as i64,
                m.position
            ],
        )?;
        Ok(())
    }

    pub fn update_team(&self, team: &Team) -> Result<()> {
        if let Some(other) = self.team_by_name(team.name.trim())? {
            if other.id != team.id {
                bail!("Det finns redan ett team som heter \"{}\"", team.name.trim());
            }
        }
        self.conn.execute(
            "UPDATE teams SET name=?2, description=?3, project_path=?4, permission_mode=?5, isolate_plugins=?6 WHERE id=?1",
            params![
                team.id,
                team.name.trim(),
                team.description,
                team.project_path,
                team.permission_mode.as_str(),
                team.isolate_plugins as i64
            ],
        )?;
        Ok(())
    }

    pub fn delete_team(&self, id: &str) -> Result<()> {
        // A thread can have a merge, discard or undo that was cut off, with the project's files moved
        // aside. Whoever lets the owner delete threads must first call `threads::changes::mend`, and
        // refuse while it returns false.
        if crate::assistant::is_direct(id) {
            bail!("Huvudchatten kan inte tas bort som ett team");
        }
        self.delete_workspace(id, |_| Ok(()))
    }

    /// Deletes a workspace of any kind. `also` runs in the same transaction, before the team is gone.
    /// Everything the owner can see goes at once. Only the activity log, which can be large, goes after it.
    pub(crate) fn delete_workspace(&self, id: &str, also: impl FnOnce(&Connection) -> Result<()>) -> Result<()> {
        self.write(|| {
            let tx = &self.conn;
            // Settings and state use the id of the team or a member as one part of the key.
            tx.execute(
                "DELETE FROM meta WHERE EXISTS(
                   SELECT 1 FROM (SELECT ?1 AS id UNION ALL SELECT id FROM members WHERE team_id=?1) gone
                   WHERE instr(':'||meta.key||':', ':'||gone.id||':')>0)", [id])?;
            // Not org_workspaces: the folders remain on disk, and this is the only list of them.
            for table in ["permissions", "org_runs", "org_run_brakes", "org_events", "org_verified_results",
                "org_blockers", "org_decisions", "org_routed_requests"] {
                tx.execute(&format!("DELETE FROM {table} WHERE team_id=?1"), [id])?;
            }
            tx.execute("DELETE FROM org_budgets WHERE scope_type='team' AND scope_id=?1", [id])?;
            tx.execute("DELETE FROM owner_lessons WHERE scope=?1", [id])?;
            also(tx)?;
            tx.execute("DELETE FROM teams WHERE id=?1", [id])?;
            self.set_meta(&format!("{LOGS_TO_REMOVE}{id}"), "1")
        })?;
        // The workspace is gone now. What cannot be removed here goes at the next start.
        if let Err(error) = self.finish_removals() {
            eprintln!("Activity log of a removed project: {error:#}");
        }
        Ok(())
    }

    /// Removes the activity log of workspaces that are gone, also after a crash in the middle.
    /// Small batches with a pause, so the owner's clicks and the agents' writes get in between.
    pub(crate) fn finish_removals(&self) -> Result<()> {
        let gone: Vec<String> = self.conn.prepare("SELECT substr(key,length(?1)+1) FROM meta WHERE substr(key,1,length(?1))=?1")?
            .query_map([LOGS_TO_REMOVE], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        for id in gone {
            while self.retry_write(|| Ok(self.conn.execute(
                "DELETE FROM logs WHERE id IN (SELECT id FROM logs WHERE team_id=?1 LIMIT 500)", [&id],
            )?))? == 500 {
                std::thread::sleep(Duration::from_millis(5));
            }
            self.retry_write(|| Ok(self.conn.execute("DELETE FROM meta WHERE key=?1", [format!("{LOGS_TO_REMOVE}{id}")])?))?;
        }
        Ok(())
    }

    /// Removes activity rows that are both older than 30 days and not among the team's newest
    /// 2,000. Small batches, so agents that write only wait a moment.
    pub(crate) fn prune_logs(&self, now: i64) -> Result<usize> {
        const KEEP_MS: i64 = 30 * 24 * 60 * 60 * 1000;
        const KEEP_ROWS: i64 = 2000;
        let teams: Vec<String> = self.conn.prepare("SELECT DISTINCT team_id FROM logs")?
            .query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        let mut removed = 0;
        for team in teams {
            let edge: Option<i64> = self.conn.query_row(
                "SELECT id FROM logs WHERE team_id=?1 ORDER BY id DESC LIMIT 1 OFFSET ?2", params![team, KEEP_ROWS - 1], |r| r.get(0),
            ).optional()?;
            let Some(edge) = edge else { continue };
            loop {
                // Row numbers follow time, so only the oldest 500 are looked at. To search for old rows
                // among all the newer ones would hold up everyone who wants to write.
                let n = self.retry_write(|| Ok(self.conn.execute(
                    "DELETE FROM logs WHERE id IN (SELECT id FROM (SELECT id,created_at FROM logs
                       WHERE team_id=?1 AND id<?2 ORDER BY id LIMIT 500) WHERE created_at<?3)",
                    params![team, edge, now - KEEP_MS],
                )?))?;
                removed += n;
                // Fewer than 500 can also mean a row in between that the clock dated ahead.
                if n == 0 {
                    break;
                }
            }
        }
        Ok(removed)
    }

    // ---------- members ----------
    pub fn members(&self, team_id: &str) -> Result<Vec<Member>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {MEMBER_COLS} FROM members WHERE team_id=?1 ORDER BY is_lead DESC, position, name"
        ))?;
        let rows = st.query_map([team_id], member_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn member(&self, id: &str) -> Result<Member> {
        self.conn
            .query_row(
                &format!("SELECT {MEMBER_COLS} FROM members WHERE id=?1"),
                [id],
                member_from_row,
            )
            .optional()?
            .ok_or_else(|| anyhow!("Medlemmen finns inte längre"))
    }

    pub fn member_by_name(&self, team_id: &str, name: &str) -> Result<Option<Member>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {MEMBER_COLS} FROM members WHERE team_id=?1 AND name=?2 COLLATE NOCASE"
                ),
                params![team_id, name.trim()],
                member_from_row,
            )
            .optional()?)
    }

    pub fn lead(&self, team_id: &str) -> Result<Member> {
        self.members(team_id)?
            .into_iter()
            .find(|m| m.is_lead)
            .ok_or_else(|| anyhow!("Teamet saknar lead"))
    }

    pub fn add_member(&self, m: &Member) -> Result<()> {
        if crate::assistant::is_direct(&m.team_id) {
            bail!("Bara Anton deltar i huvudchatten");
        }
        crate::portable::validate_member_name(&m.name)?;
        if self.member_by_name(&m.team_id, &m.name)?.is_some() {
            bail!("Det finns redan en medlem som heter \"{}\"", m.name);
        }
        if m.is_lead {
            bail!("Teamet har redan en lead");
        }
        crate::review_proof::roster::edit(self, &m.team_id, || Self::insert_member_tx(&self.conn, m))
    }

    pub fn update_member(&self, m: &Member) -> Result<()> {
        crate::review_proof::roster::edit(self, &m.team_id, || self.edit_member(m))
    }

    fn edit_member(&self, m: &Member) -> Result<()> {
        let current = self.member(&m.id)?;
        if current.team_id != m.team_id {
            bail!("The member belongs to another team.");
        }
        crate::portable::validate_member_name(&m.name)?;
        if let Some(other) = self.member_by_name(&m.team_id, &m.name)? {
            if other.id != m.id {
                bail!("Det finns redan en medlem som heter \"{}\"", m.name);
            }
        }
        if current.name != m.name.trim() {
            self.rename_member(&current, m.name.trim())?;
        }
        // Use the same whitespace rules as review admission. A pasted marker
        // after a line break is already present and must not be added twice.
        let protected = (current.is_lead
            && crate::adaptive::managed(&current.prompt)
            && !crate::adaptive::managed(&m.prompt))
            .then(|| format!("{} {}", crate::templates::NEON_GATE, m.prompt));
        self.conn.execute(
            "UPDATE members SET name=?2, prompt=?3,
             provider=?4, model=?5, effort=?6, account_id=?7, worktree=?8, position=?9 WHERE id=?1",
            params![
                m.id,
                m.name.trim(),
                protected.as_deref().unwrap_or(m.prompt.as_str()),
                m.provider.as_str(),
                m.model,
                m.effort.as_str(),
                m.account_id,
                m.worktree as i64,
                m.position,
            ],
        )?;
        // A session keeps what it has read, so it cannot go on with a model that may not read a restricted folder.
        let narrower = crate::adaptive::check_turn(crate::adaptive::RESTRICTED, "", &current).is_ok()
            && crate::adaptive::check_turn(crate::adaptive::RESTRICTED, "", m).is_err();
        if narrower || (current.provider, &current.account_id) != (m.provider, &m.account_id) {
            crate::supervisor::accounts::leave_session(self, &m.id)?;
        }
        Ok(())
    }

    /// Work, locks, approvals and history belong to a name, so they follow it. A running agent
    /// knows itself by the old name until it stops.
    fn rename_member(&self, current: &Member, name: &str) -> Result<()> {
        if self.runtime(&current.id).status.is_busy() {
            bail!("{} arbetar nu. Stoppa agenten innan du byter namn.", current.name);
        }
        for (table, column) in [
            ("tasks", "assignee"), ("tasks", "checkout_by"), ("permissions", "member"),
            ("org_runs", "member"), ("turn_usage", "member"), ("logs", "member"),
        ] {
            self.conn.execute(
                &format!("UPDATE {table} SET {column}=?3 WHERE team_id=?1 AND {column}=?2 COLLATE NOCASE"),
                params![current.team_id, current.name, name],
            )?;
        }
        Ok(())
    }

    /// The member, when it may be removed from its team.
    pub(crate) fn removable_member(&self, id: &str) -> Result<Member> {
        let m = self.member(id)?;
        if crate::assistant::is_direct(&m.team_id) {
            bail!("Anton kan inte tas bort från huvudchatten");
        }
        if m.is_lead {
            bail!("Leaden kan inte tas bort. Byt modell eller prompt i stället.");
        }
        Ok(m)
    }

    /// Only the record. `Supervisor::remove_member` stops the agent first.
    pub(crate) fn delete_member(&self, id: &str) -> Result<()> {
        let m = self.removable_member(id)?;
        crate::review_proof::roster::edit(self, &m.team_id, || {
            self.conn.execute("DELETE FROM members WHERE id=?1", [id])?;
            self.conn.execute(
                "UPDATE tasks SET checkout_by=NULL, checkout_at=NULL WHERE team_id=?1 AND checkout_by=?2 COLLATE NOCASE",
                params![m.team_id, m.name],
            )?;
            Ok(())
        })
    }

    /// Replaces all non-lead members (members JSON import). The lead is kept.
    /// `Supervisor::replace_members` stops the agents first.
    pub(crate) fn replace_members(&mut self, team_id: &str, incoming: &[PortableMember]) -> Result<Vec<String>> {
        crate::review_proof::roster::edit(self, team_id, || {
            let mut warnings = Vec::new();
            let lead = self.lead(team_id)?;
            self.conn.execute("DELETE FROM members WHERE team_id=?1 AND is_lead=0", [team_id])?;
            let mut pos = 1;
            for p in incoming {
                if p.is_lead() || p.name.eq_ignore_ascii_case(&lead.name) {
                    warnings.push(format!("{} hoppades över: leaden byts inte via JSON", p.name));
                    continue;
                }
                let (m, w) = p.to_member(team_id, pos);
                warnings.extend(w);
                Self::insert_member_tx(&self.conn, &m)?;
                pos += 1;
            }
            Ok(warnings)
        })
    }

    // ---------- runtime ----------
    pub fn runtime(&self, member_id: &str) -> MemberRuntime {
        self.read_runtime(member_id).unwrap_or_else(|_| MemberRuntime { member_id: member_id.to_string(), ..Default::default() })
    }

    /// For what is written back: a failed read must not replace the row with an empty one.
    fn read_runtime(&self, member_id: &str) -> Result<MemberRuntime> {
        Ok(self.conn
            .query_row(
                &format!("SELECT {RUNTIME_COLS} FROM runtime WHERE member_id=?1"),
                [member_id],
                runtime_from_row,
            )
            .optional()?
            .unwrap_or_else(|| MemberRuntime { member_id: member_id.to_string(), ..Default::default() }))
    }

    pub fn put_runtime(&self, rt: &MemberRuntime) -> Result<()> {
        self.write_runtime_at(rt, now_ms())
    }

    fn write_runtime_at(&self, rt: &MemberRuntime, at: i64) -> Result<()> {
        self.conn.execute(
            &format!(
                "INSERT INTO runtime({RUNTIME_COLS}) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
                 ON CONFLICT(member_id) DO UPDATE SET status=excluded.status, session_id=excluded.session_id,
                 pid=excluded.pid, activity=excluded.activity, last_error=excluded.last_error, turns=excluded.turns,
                 input_tokens=excluded.input_tokens, output_tokens=excluded.output_tokens,
                 cost_usd=excluded.cost_usd, updated_at=excluded.updated_at"
            ),
            params![
                rt.member_id,
                rt.status.as_str(),
                rt.session_id,
                rt.pid.map(|p| p as i64),
                rt.activity,
                rt.last_error,
                rt.turns,
                rt.input_tokens,
                rt.output_tokens,
                rt.cost_usd,
                at
            ],
        )?;
        Ok(())
    }

    pub fn update_runtime(&self, member_id: &str, f: impl FnOnce(&mut MemberRuntime)) -> Result<MemberRuntime> {
        self.update_runtime_quietly(member_id, |rt| {
            f(rt);
            rt.updated_at = now_ms();
        })
    }

    /// Like `update_runtime`, but `updated_at` moves only if `f` moves it. A paused agent starts on
    /// messages newer than `updated_at`, so clean-up after a stop must leave it alone.
    pub(crate) fn update_runtime_quietly(
        &self, member_id: &str, f: impl FnOnce(&mut MemberRuntime),
    ) -> Result<MemberRuntime> {
        // An ending turn and its replacement can update the same row from two connections,
        // so the row is read under the write lock.
        self.write(|| {
            let mut rt = self.read_runtime(member_id)?;
            f(&mut rt);
            self.write_runtime_at(&rt, rt.updated_at)?;
            Ok(rt)
        })
    }

    /// Every runtime row that claims to be live but whose process is gone is reset.
    /// Called on startup so a crash never leaves "Jobbar" forever.
    pub fn reconcile_stale_runtimes(&self, is_alive: impl Fn(u32) -> bool) -> Result<usize> {
        self.reconcile_stale_runtimes_for(|_, pid| is_alive(pid))
    }

    pub fn reconcile_stale_runtimes_for(&self, is_owned: impl Fn(&str, u32) -> bool) -> Result<usize> {
        let mut st = self.conn.prepare(&format!("SELECT {RUNTIME_COLS} FROM runtime"))?;
        let rows: Vec<MemberRuntime> =
            st.query_map([], runtime_from_row)?.collect::<rusqlite::Result<_>>()?;
        // The processes are looked up before the lock is taken, because that can be slow.
        let gone: Vec<MemberRuntime> = rows.into_iter()
            // A pause or an error lasts over a restart. Otherwise the next start repeats the failed work by itself.
            .filter(|rt| if rt.status.halted() { rt.pid.is_some() } else { rt.status != RunStatus::Offline })
            .filter(|rt| !rt.pid.is_some_and(|pid| is_owned(&rt.member_id, pid)))
            .collect();
        let asked: bool = self.conn.query_row("SELECT EXISTS(SELECT 1 FROM permissions WHERE state='pending')", [], |r| r.get(0))?;
        crate::review_proof::forget_unfinished(self)?;
        // Also a write that changes nothing waits for other programs, and the start waits for this.
        if gone.is_empty() && !asked {
            return Ok(0);
        }
        self.write(|| {
            for rt in &gone {
                let mut rt = rt.clone();
                rt.pid = None;
                if !rt.status.halted() {
                    rt.status = RunStatus::Offline;
                    rt.activity.clear();
                }
                self.put_runtime(&rt)?;
            }
            self.conn.execute("UPDATE permissions SET state='expired' WHERE state='pending'", [])?;
            Ok(gone.len())
        })
    }

    // ---------- tasks ----------
    pub fn tasks(&self, team_id: &str) -> Result<Vec<Task>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {TASK_COLS} FROM tasks WHERE team_id=?1 ORDER BY number"
        ))?;
        let rows = st.query_map([team_id], task_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn pending_reviews(&self, team: &str) -> Result<Vec<Task>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {TASK_COLS} FROM tasks WHERE team_id=?1 AND status='review' ORDER BY number"
        ))?;
        let rows = st.query_map([team], task_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn task(&self, id: &str) -> Result<Task> {
        self.conn
            .query_row(&format!("SELECT {TASK_COLS} FROM tasks WHERE id=?1"), [id], task_from_row)
            .optional()?
            .ok_or_else(|| anyhow!("Uppgiften finns inte"))
    }

    pub fn task_by_number(&self, team_id: &str, number: i64) -> Result<Task> {
        self.conn
            .query_row(
                &format!("SELECT {TASK_COLS} FROM tasks WHERE team_id=?1 AND number=?2"),
                params![team_id, number],
                task_from_row,
            )
            .optional()?
            .ok_or_else(|| anyhow!("Uppgift #{number} finns inte"))
    }

    pub fn create_task(
        &self,
        team_id: &str,
        title: &str,
        description: &str,
        assignee: Option<&str>,
        created_by: &str,
    ) -> Result<Task> {
        self.write(|| Self::insert_task(&self.conn, team_id, title, description, assignee, created_by))
    }

    /// The caller reserves the writer before numbering the task, so creating
    /// its inbox message and any follow-up can be committed as one operation.
    pub(crate) fn insert_task(
        tx: &Connection,
        team_id: &str,
        title: &str,
        description: &str,
        assignee: Option<&str>,
        created_by: &str,
    ) -> Result<Task> {
        if title.trim().is_empty() {
            bail!("Uppgiften behöver en titel");
        }
        let number: i64 = tx.query_row(
            "SELECT COALESCE(MAX(number),0)+1 FROM tasks WHERE team_id=?1",
            [team_id],
            |r| r.get(0),
        )?;
        let now = now_ms();
        let t = Task {
            id: new_id(),
            team_id: team_id.to_string(),
            number,
            title: title.trim().to_string(),
            description: description.to_string(),
            status: TaskStatus::Todo,
            assignee: assignee.map(str::to_string).filter(|s| !s.trim().is_empty()),
            created_by: created_by.to_string(),
            created_at: now,
            updated_at: now,
            checkout_by: None,
            checkout_at: None,
        };
        tx.execute(
            &format!("INSERT INTO tasks({TASK_COLS}) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)"),
            params![
                t.id,
                t.team_id,
                t.number,
                t.title,
                t.description,
                t.status.as_str(),
                t.assignee,
                t.created_by,
                t.created_at,
                t.updated_at,
                t.checkout_by,
                t.checkout_at
            ],
        )?;
        Ok(t)
    }

    // Called inside update_task_checked's write transaction. The marker orders review
    // rounds even when a reopen and a previous report share the same millisecond.
    fn return_to_flash(&self, next: &Task) -> Result<()> {
        let current = self.task(&next.id)?;
        if current.status != TaskStatus::Review ||
            !self.lead(&current.team_id)?.prompt.trim().starts_with(crate::templates::NEON_GATE) {
            return Ok(());
        }
        let reviewer = self.member_by_name(&current.team_id, "reviewer")?
            .filter(|m| crate::adaptive::SERVICES.contains(&m.provider) && !m.is_lead)
            .ok_or_else(|| anyhow!("Endast granskaren får begära rättningar."))?;
        if !crate::review_proof::automatic::selected(self, &reviewer)? {
            bail!("Only the active reviewer on the selected service can request changes.");
        }
        let developer = self.member_by_name(&current.team_id, "developer")?
            .filter(|m| !m.is_lead)
            .ok_or_else(|| anyhow!("Teamet saknar en utvecklare med namnet developer."))?;
        if next.assignee.as_deref() != Some(&developer.name) || next.status != TaskStatus::Todo {
            bail!("Returnera med status todo och developer som ansvarig.");
        }
        let feedback: String = self.conn.query_row(
            "SELECT text FROM task_comments WHERE task_id=?1 AND author=?2 AND rowid >
             (SELECT MAX(rowid) FROM task_comments WHERE task_id=?1 AND author='[review]')
             ORDER BY rowid DESC LIMIT 1", params![current.id, reviewer.name], |r| r.get(0),
        ).optional()?.filter(|text: &String| !text.trim().is_empty() && !text.starts_with("TEST PASS:"))
            .ok_or_else(|| anyhow!("Kommentera vad som ska rättas innan uppgiften returneras."))?;
        // MCP already sends an assignment message when the assignee changes.
        if current.assignee == next.assignee {
            let id = new_id();
            let body = format!("Fix #{} and resubmit for review.\n{feedback}",current.number);
            self.conn.execute(
                "INSERT INTO messages(id,team_id,sender,recipient,text,created_at) VALUES(?1,?2,?3,?4,?5,?6)",
                params![id,current.team_id,reviewer.name,developer.name,body,now_ms()])?;
            self.conn.execute("INSERT INTO inbox(message_id,member_id,delivered_at) VALUES(?1,?2,NULL)",
                params![id,developer.id])?;
        }
        Ok(())
    }

    fn check_independent_review(&self, next: &Task, actor: &str, proof: Option<&str>) -> Result<()> {
        let current = self.task(&next.id)?;
        let prompt: String = self.conn.query_row(
            "SELECT prompt FROM members WHERE team_id=?1 AND is_lead=1",
            [&current.team_id],
            |r| r.get(0),
        )?;
        if !crate::adaptive::managed(&prompt) {
            return Ok(());
        }
        let reviewer = self.member_by_name(&current.team_id, "reviewer")?
            .filter(|m| crate::adaptive::SERVICES.contains(&m.provider) && !m.is_lead)
            .ok_or_else(|| anyhow!("Teamet behöver en granskare via Neon, Claude eller Codex med namnet reviewer."))?;
        let changed = next.title.trim() != current.title || next.description != current.description;
        if next.status == TaskStatus::Done {
            if !crate::review_proof::automatic::selected(self, &reviewer)? {
                bail!("Only the active reviewer on the selected service can approve.");
            }
            if actor != reviewer.name || current.status != TaskStatus::Review || changed {
                bail!("Bara granskare via Neon, Claude eller Codex får godkänna en oförändrad uppgift i review.");
            }
            let unconfirmed = crate::review_proof::require(self,next,proof)?;
            let report: Option<String> = self.conn.query_row(
                "SELECT text FROM task_comments WHERE task_id=?1 AND author=?2 AND rowid >
                 (SELECT MAX(rowid) FROM task_comments WHERE task_id=?1 AND author IN ('[review]', '[lab]'))
                 ORDER BY rowid DESC LIMIT 1",
                params![next.id, reviewer.name], |r| r.get(0),
            ).optional()?;
            if !report.as_deref().and_then(|s| s.strip_prefix("TEST PASS:"))
                .is_some_and(|s| !s.trim().is_empty()) {
                bail!("Kör testerna och kommentera TEST PASS: <kommando och resultat> efter det senaste testresultatet i denna granskning.");
            }
            if unconfirmed {
                crate::review_proof::mark_unconfirmed(self, next)?;
            }
        } else if current.status != TaskStatus::Review || changed {
            self.add_comment(&next.id, "[review]", "Väntar på ny testkörning av granskaren.")?;
            crate::review_proof::begin(self,next)?;
            // An explicit reassignment already queues the reviewer's inbox via MCP.
            if next.assignee.as_deref() != Some(&reviewer.name) || next.assignee == current.assignee {
                let id = new_id();
                let msg = format!("Review #{}: inspect the diff and run tests before approval.", current.number);
                self.conn.execute(
                    "INSERT INTO messages(id,team_id,sender,recipient,text,created_at) VALUES(?1,?2,?3,?4,?5,?6)",
                    params![id, current.team_id, actor, reviewer.name, msg, now_ms()],
                )?;
                self.conn.execute(
                    "INSERT INTO inbox(message_id,member_id,delivered_at) VALUES(?1,?2,NULL)",
                    params![id, reviewer.id],
                )?;
            }
        }
        Ok(())
    }

    /// Atomically verifies the task checkout lock and updates the task inside a single
    /// `BEGIN IMMEDIATE` transaction so a concurrent claim cannot be overwritten by a stale read.
    ///
    /// - Refuses with a Swedish error if another member currently holds the lock.
    /// - Releases the lock when moving to `TaskStatus::Review` or `TaskStatus::Done`.
    /// - When `auto_claim_in_progress` is true and the task is unlocked and moving to
    ///   `TaskStatus::InProgress`, claims the lock for `actor` in the same `UPDATE`.
    pub fn update_task_checked(&self, t: &Task, actor: &str, auto_claim_in_progress: bool) -> Result<()> {
        self.update_task_with(t, actor, auto_claim_in_progress, |_| Ok(()))
    }

    /// `also` gets the assignee that the task had. What it writes is saved together with the change, or neither is.
    pub(crate) fn update_task_with(
        &self, t: &Task, actor: &str, auto_claim_in_progress: bool, also: impl FnOnce(Option<&str>) -> Result<()>,
    ) -> Result<()> {
        let title = t.title.trim().to_string();
        if title.is_empty() {
            bail!("Uppgiften behöver en titel");
        }
        let actor = actor.trim().to_string();
        let proof=crate::review_proof::candidate(self,t,&actor)?;
        self.write(|| {
            let tx = &self.conn;
            let (current_holder, current_assignee): (Option<String>, Option<String>) = tx
                .query_row(
                    "SELECT checkout_by, assignee FROM tasks WHERE id=?1",
                    params![t.id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?
                .ok_or_else(|| anyhow!("Uppgiften finns inte"))?;
            let reassigned = assignee_changed(current_assignee.as_deref(), t.assignee.as_deref());
            let actor_is_lead = tx
                .query_row(
                    "SELECT is_lead FROM members WHERE team_id=(SELECT team_id FROM tasks WHERE id=?1) AND LOWER(name)=LOWER(?2)",
                    params![t.id, &actor],
                    |r| r.get::<_, i64>(0),
                )
                .optional()?
                .unwrap_or(0)
                != 0;
            if let Some(ref holder) = current_holder {
                if !holder.eq_ignore_ascii_case(&actor) && !(reassigned && actor_is_lead) {
                    bail!(
                        "Uppgift #{} är utcheckad av {holder}. Bara innehavaren får ändra uppgiften medan låset är aktivt.",
                        t.number
                    );
                }
            }
            if matches!(t.status, TaskStatus::Review | TaskStatus::Done) {
                self.check_independent_review(t, &actor,proof.as_deref())?;
            } else if actor == "reviewer" {
                self.return_to_flash(t)?;
            }
            crate::adaptive::observe(self, t, &actor)?;
            crate::lessons::observe(self, t, &actor)?;
            let now = now_ms();
            if reassigned || matches!(t.status, TaskStatus::Review | TaskStatus::Done) {
                tx.execute(
                    "UPDATE tasks SET title=?2, description=?3, status=?4, assignee=?5, updated_at=?6, \
                     checkout_by=NULL, checkout_at=NULL WHERE id=?1",
                    params![t.id, title, t.description, t.status.as_str(), t.assignee, now],
                )?;
            } else if auto_claim_in_progress
                && t.status == TaskStatus::InProgress
                && current_holder.is_none()
            {
                tx.execute(
                    "UPDATE tasks SET title=?2, description=?3, status=?4, assignee=?5, updated_at=?6, \
                     checkout_by=?7, checkout_at=?6 WHERE id=?1",
                    params![t.id, title, t.description, t.status.as_str(), t.assignee, now, actor],
                )?;
            } else {
                tx.execute(
                    "UPDATE tasks SET title=?2, description=?3, status=?4, assignee=?5, updated_at=?6 WHERE id=?1",
                    params![t.id, title, t.description, t.status.as_str(), t.assignee, now],
                )?;
            }
            also(current_assignee.as_deref())
        })?;
        crate::supervisor::learning::resume(self);
        Ok(())
    }

    /// Atomically verifies the task checkout lock and inserts a comment inside a single
    /// `BEGIN IMMEDIATE` transaction so a concurrent claim cannot be bypassed by a stale read.
    pub fn add_comment_checked(
        &self,
        task_id: &str,
        task_number: i64,
        author: &str,
        text: &str,
    ) -> Result<TaskComment> {
        self.add_review_comment(task_id, task_number, author, text, None)
    }

    /// `reasons` are the mistake kinds a reviewer returned the work for.
    pub fn add_review_comment(
        &self,
        task_id: &str,
        task_number: i64,
        author: &str,
        text: &str,
        reasons: Option<&[String]>,
    ) -> Result<TaskComment> {
        let trimmed = text.trim().to_string();
        if trimmed.is_empty() {
            bail!("Kommentaren är tom");
        }
        let author = author.trim().to_string();
        self.write(|| {
            let tx = &self.conn;
            let current_holder: Option<String> = tx
                .query_row(
                    "SELECT checkout_by FROM tasks WHERE id=?1",
                    params![task_id],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or_else(|| anyhow!("Uppgiften finns inte"))?;
            if let Some(ref holder) = current_holder {
                if !holder.eq_ignore_ascii_case(&author) {
                    bail!(
                        "Uppgift #{task_number} är utcheckad av {holder}. Bara innehavaren får kommentera medan låset är aktivt."
                    );
                }
            }
            let c = TaskComment {
                id: new_id(),
                task_id: task_id.to_string(),
                author: author.clone(),
                text: trimmed.clone(),
                created_at: now_ms(),
            };
            tx.execute(
                "INSERT INTO task_comments(id,task_id,author,text,created_at) VALUES(?1,?2,?3,?4,?5)",
                params![c.id, c.task_id, c.author, c.text, c.created_at],
            )?;
            let row = tx.last_insert_rowid();
            crate::lessons::observe_comment(self, &self.task(task_id)?, &author, (row, c.created_at), &c.text, reasons)?;
            Ok(c)
        })
    }

    pub fn update_task(&self, t: &Task) -> Result<()> {
        let old = self.write(|| {
            if t.title.trim().is_empty() {
                bail!("Uppgiften behöver en titel");
            }
            // Board edits and their review round must commit together, just
            // like agent edits. Direct board completion stays an owner action.
            let old = self.task(&t.id)?;
            if t.status == TaskStatus::Review
                && crate::review_proof::roster::has_reviewer(self, &old.team_id)?
            {
                self.check_independent_review(t, "[board]", None)?;
            }
            self.observe_board(&t.id, t.status)?;
            let reassigned = assignee_changed(old.assignee.as_deref(), t.assignee.as_deref());
            if reassigned || matches!(t.status, TaskStatus::Review | TaskStatus::Done) {
                self.conn.execute(
                    "UPDATE tasks SET title=?2, description=?3, status=?4, assignee=?5, updated_at=?6, \
                     checkout_by=NULL, checkout_at=NULL WHERE id=?1",
                    params![t.id, t.title.trim(), t.description, t.status.as_str(), t.assignee, now_ms()],
                )?;
            } else {
                self.conn.execute(
                    "UPDATE tasks SET title=?2, description=?3, status=?4, assignee=?5, updated_at=?6 WHERE id=?1",
                    params![t.id, t.title.trim(), t.description, t.status.as_str(), t.assignee, now_ms()],
                )?;
            }
            Ok(old)
        })?;
        if old.status != t.status {
            crate::supervisor::learning::wake(self);
        }
        Ok(())
    }

    /// Insert the card, open its review round and queue its assignment together.
    /// All changes use the ID returned by this insert, even if a trigger creates
    /// another task before the board can refresh.
    pub fn create_board_task(&self, draft: &Task, notify: bool) -> Result<Task> {
        let task = self.write(|| {
            let tx = &self.conn;
            let created = Self::insert_task(
                tx, &draft.team_id, &draft.title, &draft.description, draft.assignee.as_deref(), USER,
            )?;
            if draft.status != TaskStatus::Todo {
                self.write_task_status(&created.id, draft.status)?;
            }
            let task = self.task(&created.id)?;
            if let Some(name) = &task.assignee {
                let member = self.member_by_name(&task.team_id, name)?
                    .ok_or_else(|| anyhow!("The assigned team member is no longer available."))?;
                if crate::control::state(self, &member.id)? == "retired" {
                    bail!("This team member has retired. Choose another recipient.");
                }
                if notify {
                    let message = self.post_display_message(
                        &task.team_id, USER, &member.name,
                        &format!("I added task #{} for you: {}\n{}", task.number, task.title, task.description),
                    )?;
                    let queued = tx.execute(
                        "INSERT INTO inbox(message_id,member_id,delivered_at) VALUES(?1,?2,NULL)",
                        params![message.id, member.id],
                    )?;
                    if queued != 1 {
                        bail!("The assignment could not be delivered.");
                    }
                }
            }
            Ok(task)
        })?;
        if task.status != TaskStatus::Todo {
            crate::supervisor::learning::wake(self);
        }
        Ok(task)
    }

    /// The caller holds the writer and wakes the learner only after commit.
    fn write_task_status(&self, id: &str, status: TaskStatus) -> Result<Task> {
        let old = self.task(id)?;
        if status == TaskStatus::Review && old.status != status
            && crate::review_proof::roster::has_reviewer(self, &old.team_id)?
        {
            let next = Task { status, ..old.clone() };
            self.check_independent_review(&next, "[board]", None)?;
        }
        let n = if matches!(status, TaskStatus::Review | TaskStatus::Done) {
            self.conn.execute(
                "UPDATE tasks SET status=?2, updated_at=?3, checkout_by=NULL, checkout_at=NULL WHERE id=?1",
                params![id, status.as_str(), now_ms()],
            )?
        } else {
            self.conn.execute(
                "UPDATE tasks SET status=?2, updated_at=?3 WHERE id=?1",
                params![id, status.as_str(), now_ms()],
            )?
        };
        if n == 0 {
            bail!("Uppgiften finns inte");
        }
        Ok(old)
    }

    /// Reviewed work the owner finishes on the board is an approval to learn from.
    fn observe_board(&self, id: &str, status: TaskStatus) -> Result<()> {
        if status != TaskStatus::Done { return Ok(()); }
        crate::lessons::observe(self, &Task { status, ..self.task(id)? }, crate::lessons::OWNER)
    }

    pub fn set_task_status(&self, id: &str, status: TaskStatus) -> Result<()> {
        let old = self.write(|| {
            self.observe_board(id, status)?;
            self.write_task_status(id, status)
        })?;
        if old.status != status {
            crate::supervisor::learning::wake(self);
        }
        Ok(())
    }

    /// Atomically claims a task checkout lock for `member_name`.
    ///
    /// - Succeeds if unlocked, already held by `member_name`, or stale (`checkout_at < now - stale_after_ms`)
    ///   AND the previous holder has no live `runtime` row (`starting`/`working`).
    /// - On stale adoption, writes `task.checkout_adopted` to `org_events` in the same write.
    pub fn claim_task(&self, task_id: &str, member_name: &str, stale_after_ms: i64) -> Result<ClaimOutcome> {
        let member = member_name.trim();
        if member.is_empty() {
            bail!("Medlemsnamn krävs för att checka ut en uppgift");
        }
        self.write(|| {
            let (team_id, prev_holder): (String, Option<String>) = self
                .conn
                .query_row(
                    "SELECT team_id, checkout_by FROM tasks WHERE id=?1",
                    params![task_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?
                .ok_or_else(|| anyhow!("Uppgiften finns inte"))?;

            let now = now_ms();
            let stale_cutoff = now.saturating_sub(stale_after_ms);
            let changed = self.conn.execute(
                "UPDATE tasks \
                 SET checkout_by=?2, checkout_at=?3, updated_at=?3 \
                 WHERE id=?1 \
                   AND ( \
                     checkout_by IS NULL \
                     OR LOWER(checkout_by) = LOWER(?2) \
                     OR ( \
                       checkout_at < ?4 \
                       AND NOT EXISTS ( \
                         SELECT 1 FROM members m \
                         JOIN runtime r ON r.member_id = m.id \
                         WHERE m.team_id = tasks.team_id \
                           AND LOWER(m.name) = LOWER(tasks.checkout_by) \
                           AND r.status IN ('starting', 'working', 'needs_approval') \
                       ) \
                     ) \
                   )",
                params![task_id, member, now, stale_cutoff],
            )?;

            if changed == 0 {
                let holder: String = self
                    .conn
                    .query_row(
                        "SELECT COALESCE(checkout_by, '') FROM tasks WHERE id=?1",
                        params![task_id],
                        |r| r.get(0),
                    )
                    .unwrap_or_default();
                return Ok(ClaimOutcome::Busy { holder });
            }

            match prev_holder {
                None => Ok(ClaimOutcome::Claimed),
                Some(prev) if prev.eq_ignore_ascii_case(member) => Ok(ClaimOutcome::AlreadyHeld),
                Some(prev) => {
                    let payload = serde_json::json!({
                        "task_id": task_id,
                        "previous_holder": prev,
                        "new_holder": member,
                    });
                    crate::org::append_event(
                        self,
                        crate::org::NewEvent::new("task.checkout_adopted", member, &payload)
                            .with_team(Some(team_id)),
                    )?;
                    Ok(ClaimOutcome::Adopted { previous_holder: prev })
                }
            }
        })
    }

    /// Releases a task checkout lock if held by `member_name`.
    pub fn release_task_checkout(&self, task_id: &str, member_name: &str) -> Result<bool> {
        self.retry_write(|| {
            let n = self.conn.execute(
                "UPDATE tasks SET checkout_by=NULL, checkout_at=NULL, updated_at=?3 \
                 WHERE id=?1 AND LOWER(checkout_by)=LOWER(?2)",
                params![task_id, member_name.trim(), now_ms()],
            )?;
            Ok(n > 0)
        })
    }

    pub fn delete_task(&self, id: &str) -> Result<()> {
        self.retry_write(|| {
            self.conn.execute("DELETE FROM tasks WHERE id=?1", [id])?;
            Ok(())
        })
    }

    pub fn add_comment(&self, task_id: &str, author: &str, text: &str) -> Result<TaskComment> {
        self.retry_write(|| {
            if text.trim().is_empty() {
                bail!("Kommentaren är tom");
            }
            let c = TaskComment {
                id: new_id(),
                task_id: task_id.to_string(),
                author: author.to_string(),
                text: text.trim().to_string(),
                created_at: now_ms(),
            };
            self.conn.execute(
                "INSERT INTO task_comments(id,task_id,author,text,created_at) VALUES(?1,?2,?3,?4,?5)",
                params![c.id, c.task_id, c.author, c.text, c.created_at],
            )?;
            Ok(c)
        })
    }

    pub fn comments(&self, task_id: &str) -> Result<Vec<TaskComment>> {
        let mut st = self.conn.prepare(
            "SELECT id,task_id,author,text,created_at FROM task_comments WHERE task_id=?1 ORDER BY created_at",
        )?;
        let rows = st.query_map([task_id], |r| {
            Ok(TaskComment {
                id: r.get(0)?,
                task_id: r.get(1)?,
                author: r.get(2)?,
                text: r.get(3)?,
                created_at: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // ---------- messages ----------
    /// Stores a message and queues it for every recipient agent.
    /// `to` is a member name, `team` (everyone except the sender) or `user`.
    pub fn send_message(&mut self, team_id: &str, from: &str, to: &str, text: &str) -> Result<Message> {
        self.send_message_for(team_id,from,to,text,BUSY_DEADLINE, |_| Ok(()))
    }

    /// What `on_queue` writes is saved together with the message, or not at all.
    pub(crate) fn send_with(
        &self, team_id: &str, from: &str, to: &str, text: &str, on_queue: impl Fn(&Store) -> Result<()>,
    ) -> Result<Message> {
        self.send_message_for(team_id, from, to, text, BUSY_DEADLINE, on_queue)
    }

    /// An update resume note and its checkpoint acknowledgment must commit together.
    pub(crate) fn send_system_with(
        &mut self, team_id: &str, to: &str, text: &str, on_queue: impl Fn(&Store) -> Result<()>,
    ) -> Result<Message> {
        self.send_message_for(team_id, "jarvis", to, text, Duration::ZERO, on_queue)
    }

    /// The composer keeps its draft until the message and its inbox rows are committed.
    pub fn send_owner_message(&mut self, team_id: &str, to: &str, text: &str) -> Result<Message> {
        self.send_owner_with(team_id, to, text, |_| Ok(()))
    }

    /// A cold conversation starts only if its first inbox entry commits.
    pub(crate) fn send_owner_with(
        &mut self, team_id: &str, to: &str, text: &str, on_queue: impl Fn(&Store) -> Result<()>,
    ) -> Result<Message> {
        self.check_delivery()?;
        let wait = if self.delivery_cancelled.is_some() {
            Duration::from_secs(3)
        } else {
            CLICK_WAIT
        };
        match self.send_message_for(team_id, USER, to, text, wait, on_queue) {
            Err(e) if is_busy_anyhow(&e) => bail!("Databasen är upptagen. Meddelandet skickades inte. Försök igen."),
            result => result,
        }
    }

    fn send_message_for(
        &self, team_id: &str, from: &str, to: &str, text: &str, deadline: Duration,
        on_queue: impl Fn(&Store) -> Result<()>,
    ) -> Result<Message> {
        if crate::assistant::is_direct(team_id)
            && !((from == USER && to == crate::assistant::NAME)
                || (from == crate::assistant::NAME && to == USER)
                || (from == "jarvis" && to == crate::assistant::NAME)
                || (from == crate::assistant::DISCORD && to == crate::assistant::NAME))
        {
            bail!("Bara du, Anton och godkända Discord-förslag deltar i huvudchatten");
        }
        self.write_for(deadline, || {
            self.check_delivery()?;
            if text.trim().is_empty() {
                bail!("Meddelandet är tomt");
            }
            let members = self.members(team_id)?;
            let to_norm = if to.eq_ignore_ascii_case("lead") {
                members
                    .iter()
                    .find(|m| m.is_lead)
                    .map(|m| m.name.clone())
                    .ok_or_else(|| anyhow!("Teamet saknar lead"))?
            } else if to.eq_ignore_ascii_case(EVERYONE) || to.eq_ignore_ascii_case("all") {
                EVERYONE.to_string()
            } else if to.eq_ignore_ascii_case(USER) {
                USER.to_string()
            } else {
                members
                    .iter()
                    .find(|m| m.name.eq_ignore_ascii_case(to.trim()))
                    .map(|m| m.name.clone())
                    .ok_or_else(|| {
                        let names: Vec<_> = members.iter().map(|m| m.name.as_str()).collect();
                        anyhow!("Ingen medlem heter \"{to}\". Finns: {}, user, team", names.join(", "))
                    })?
            };
            let msg = Message {
                id: new_id(),
                team_id: team_id.to_string(),
                from: from.to_string(),
                to: to_norm.clone(),
                text: text.trim().to_string(),
                created_at: now_ms(),
            };
            self.conn.execute(
                "INSERT INTO messages(id,team_id,sender,recipient,text,created_at) VALUES(?1,?2,?3,?4,?5,?6)",
                params![msg.id, msg.team_id, msg.from, msg.to, msg.text, msg.created_at],
            )?;
            for m in &members {
                let gets_it = if to_norm == EVERYONE {
                    !m.name.eq_ignore_ascii_case(from)
                } else {
                    m.name == to_norm
                };
                if gets_it {
                    // Paused members can resume. Retired members keep their
                    // history but can never consume another queued message.
                    if crate::control::state(self, &m.id)? == "retired" {
                        if to_norm == EVERYONE {
                            continue;
                        }
                        bail!("This team member has retired. Choose another recipient.");
                    }
                    self.conn.execute(
                        "INSERT OR IGNORE INTO inbox(message_id, member_id, delivered_at) VALUES(?1,?2,NULL)",
                        params![msg.id, m.id],
                    )?;
                }
            }
            on_queue(self)?;
            self.check_delivery()?;
            self.record_device_message(&msg)?;
            self.drop_sent_drafts(&msg)?;
            Ok(msg)
        })
    }

    /// Stores a message that is shown in chat but wakes nobody
    /// (an agent's plain reply to the user). This is what prevents reply loops.
    pub fn post_display_message(&self, team_id: &str, from: &str, to: &str, text: &str) -> Result<Message> {
        self.post_display_message_as(new_id(), team_id, from, to, text)
    }

    /// The same for a message whose id says what it is.
    pub(crate) fn post_display_message_as(&self, id: Id, team_id: &str, from: &str, to: &str, text: &str) -> Result<Message> {
        self.write(|| {
            let msg = Message {
                id,
                team_id: team_id.to_string(),
                from: from.to_string(),
                to: to.to_string(),
                text: text.trim().to_string(),
                created_at: now_ms(),
            };
            self.insert_display_message(&msg)?;
            self.drop_sent_drafts(&msg)?;
            Ok(msg)
        })
    }

    pub(crate) fn insert_display_message(&self, msg: &Message) -> Result<()> {
        self.conn.execute(
            "INSERT INTO messages(id,team_id,sender,recipient,text,created_at) VALUES(?1,?2,?3,?4,?5,?6)",
            params![msg.id, msg.team_id, msg.from, msg.to, msg.text, msg.created_at],
        )?;
        self.record_device_message(msg)
    }

    /// Uncertain effects stay out of automatic delivery. Only the original
    /// IDs are needed for an owner-initiated retry, never a copy of the text.
    pub(crate) fn held_inputs(&self, member: &str) -> Result<Vec<String>> {
        let raw: Option<String> = self.conn.query_row(
            "SELECT value FROM meta WHERE key=?1",
            [format!("interrupted:{member}")],
            |r| r.get(0),
        ).optional()?;
        match raw {
            Some(json) => Ok(serde_json::from_str(&json)?),
            None => Ok(Vec::new()),
        }
    }

    /// The first builds wrote only the list. One that cannot be read must not keep a team from starting.
    fn running_record(&self, member: &str) -> Result<Option<RunningTurn>> {
        let Some(json) = self.read_meta(&format!("running_turn:{member}"))? else { return Ok(None) };
        Ok(serde_json::from_str(&json).or_else(|_| serde_json::from_str(&json).map(|ids| RunningTurn { run: None, ids }))
            .inspect_err(|e| eprintln!("The record of a running turn cannot be read: {e}")).ok())
    }

    /// What a turn was given, until its end is saved. After a stop or a crash it is what was cut off.
    pub(crate) fn running_turn(&self, member: &str) -> Result<Option<Vec<String>>> {
        Ok(self.running_record(member)?.map(|turn| turn.ids))
    }

    /// The agent has worked since the turn that is remembered as running. An older version of Anton
    /// did that: it keeps no such records and leaves the one it finds.
    pub(crate) fn running_turn_is_old(&self, member: &str) -> Result<bool> {
        let Some(run) = self.running_record(member)?.and_then(|turn| turn.run) else { return Ok(false) };
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM org_runs own JOIN org_runs newer
                ON newer.team_id=own.team_id AND newer.member=own.member AND newer.rowid>own.rowid
                AND newer.started_at>own.started_at
             WHERE own.id=?1)", [run], |r| r.get(0),
        )?)
    }

    /// The record of the running turn is this one's. A stopped turn that goes on gets the same
    /// messages again, so they do not tell the two apart.
    pub(crate) fn turn_runs(&self, member: &str, run: &str, ids: &[String]) -> Result<bool> {
        Ok(self.running_record(member)?.is_some_and(|turn| turn.ids == ids && turn.run.is_none_or(|own| own == run)))
    }

    /// `ids` is what the ended turn was given. A newer turn keeps its own record.
    pub(crate) fn end_running_turn(&self, member: &str, ids: &[String]) -> Result<()> {
        self.write(|| {
            if self.running_turn(member)?.as_deref() == Some(ids) {
                self.drop_running_turn(member)?;
            }
            Ok(())
        })
    }

    /// Nobody waits for the turn any more, whatever it was given.
    pub(crate) fn drop_running_turn(&self, member: &str) -> Result<()> {
        self.conn.execute("DELETE FROM meta WHERE key=?1", [format!("running_turn:{member}")])?;
        Ok(())
    }

    /// Ends a turn that went well, together with its answer: a crash keeps both or neither.
    /// Safe to repeat, because an answer that is already there is not written again.
    pub(crate) fn finish_turn(&self, member: &str, run: &str, ids: &[String], answer: Option<&Message>) -> Result<()> {
        self.write(|| {
            if let Some(answer) = answer {
                if self.message(&answer.id)?.is_none() {
                    self.insert_display_message(answer)?;
                }
            }
            // A stop that came while the answer was being saved has nothing to go on with. Neither
            // has a "Continue" after it, which had queued the messages again.
            self.conn.execute(
                "DELETE FROM meta WHERE key=?1 AND value=?2",
                params![format!("interrupted:{member}"), serde_json::to_string(ids)?],
            )?;
            self.withdraw_queued(member, ids)?;
            if self.turn_runs(member, run, ids)? { self.drop_running_turn(member) } else { Ok(()) }
        })
    }

    /// Withdraw only these queued messages in the caller's transaction. Keep earlier delivery times.
    pub(crate) fn withdraw_queued(&self, member: &str, ids: &[String]) -> Result<()> {
        for id in ids {
            self.conn.execute(
                "UPDATE inbox SET delivered_at=?3 WHERE member_id=?1 AND message_id=?2 AND delivered_at IS NULL",
                params![member, id, now_ms()],
            )?;
        }
        Ok(())
    }

    /// What a finished turn read, its reply and the brief it answers, while whoever gave it the
    /// work has not heard of it.
    pub(crate) fn unreported(&self, member: &str) -> Result<Option<(Vec<String>, Option<String>, Option<String>)>> {
        self.read_meta(&format!("unreported:{member}"))?.map(|json| Ok(serde_json::from_str(&json)?)).transpose()
    }

    pub(crate) fn keep_unreported(&self, member: &str, ids: &[String], reply: Option<&str>, brief: Option<&str>) -> Result<()> {
        self.set_meta(&format!("unreported:{member}"), &serde_json::to_string(&(ids, reply, brief))?)
    }

    pub(crate) fn drop_unreported(&self, member: &str) -> Result<()> {
        self.conn.execute("DELETE FROM meta WHERE key=?1", [format!("unreported:{member}")])?;
        Ok(())
    }

    /// Queues the messages of a refused turn again and makes the agent ready for them, unless
    /// the owner stopped it meanwhile.
    pub(crate) fn retry_turn(&self, member: &str, ids: &[String], activity: &str) -> Result<()> {
        self.write(|| {
            self.requeue(member, ids)?;
            self.end_running_turn(member, ids)?;
            self.update_runtime_quietly(member, |r| {
                r.pid = None;
                r.session_id = None;
                r.last_error = None;
                if r.status != RunStatus::Paused {
                    r.status = RunStatus::Idle;
                    r.activity = activity.to_owned();
                    r.updated_at = now_ms();
                }
            })?;
            Ok(())
        })
    }

    /// Keep the error and the inbox decision together. A restart either sees
    /// the pre-work request queued or sees interrupted work in history only.
    pub(crate) fn fail_turn(
        &self, member: &str, ids: &[String], error: &str, interrupted: bool,
    ) -> Result<()> {
        self.write(|| {
            if interrupted {
                self.set_meta(&format!("interrupted:{member}"), &serde_json::to_string(ids)?)?;
            } else {
                self.requeue(member, ids)?;
            }
            self.end_running_turn(member, ids)?;
            self.update_runtime_quietly(member, |r| {
                r.pid = None;
                r.last_error = Some(error.to_string());
                // The owner can stop the agent while its failed turn is being recorded.
                if r.status != RunStatus::Paused {
                    r.status = RunStatus::Error;
                    r.activity.clear();
                    r.updated_at = now_ms();
                }
            })?;
            Ok(())
        })
    }

    /// Marks messages as not delivered again (after a failed turn).
    pub fn requeue(&self, member_id: &str, ids: &[String]) -> Result<()> {
        self.write(|| {
            for id in ids {
                self.conn.execute(
                    "UPDATE inbox SET delivered_at=NULL WHERE member_id=?1 AND message_id=?2",
                    params![member_id, id],
                )?;
            }
            Ok(())
        })
    }

    /// Number of queued messages per member id.
    pub fn inbox_counts(&self, team_id: &str) -> Result<std::collections::HashMap<String, i64>> {
        let mut st = self.conn.prepare(
            "SELECT i.member_id, COUNT(*) FROM inbox i JOIN members m ON m.id=i.member_id
             WHERE m.team_id=?1 AND i.delivered_at IS NULL GROUP BY i.member_id",
        )?;
        let rows = st.query_map([team_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn messages(&self, team_id: &str, limit: usize) -> Result<Vec<Message>> {
        let mut st = self.conn.prepare(
            "SELECT id,team_id,sender,recipient,text,created_at FROM (SELECT rowid AS rn,id,team_id,sender,recipient,text,created_at FROM messages
             WHERE team_id=?1 ORDER BY created_at DESC, rn DESC LIMIT ?2) ORDER BY created_at, rn",
        )?;
        let rows = st.query_map(params![team_id, limit as i64], message_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// A new number each time a message in this chat is added, edited or removed, by any program.
    pub fn chat_revision(&self, team: &str) -> Result<i64> {
        Ok(self.conn.query_row("SELECT revision FROM chat_revisions WHERE team_id=?1", [team], |r| r.get(0))
            .optional()?.unwrap_or(0))
    }

    /// Keep a full owner window alongside recent team activity. A single
    /// SQLite statement gives both windows the same cutoff, even during a
    /// concurrent delivery. UNION de-duplicates overlaps by rowid.
    pub fn conversation_window(&self, team: &str, limit: usize) -> Result<Vec<Message>> {
        let mut st = self.conn.prepare(
            "SELECT id,team_id,sender,recipient,text,created_at FROM messages
             WHERE rowid IN (
               SELECT * FROM (SELECT rowid FROM messages WHERE team_id=?1
                              ORDER BY created_at DESC,rowid DESC LIMIT ?2)
               UNION
               SELECT * FROM (SELECT rowid FROM messages WHERE team_id=?1
                              AND (recipient='user' OR sender IN ('user','discord','@anton'))
                              ORDER BY created_at DESC,rowid DESC LIMIT ?2)
             ) ORDER BY created_at,rowid",
        )?;
        let rows = st.query_map(params![team, i64::try_from(limit)?], message_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// One page of the owner's conversation, including an optional exact search hit.
    /// Filter before limiting so a burst of internal traffic cannot displace the chat.
    pub fn owner_messages(&self, team: &str, until: Option<&str>, limit: usize) -> Result<Vec<Message>> {
        let limit = i64::try_from(limit)?;
        let end = if let Some(id) = until {
            let at = self.conn.query_row(
                "SELECT created_at,rowid FROM messages WHERE team_id=?1 AND id=?2",
                params![team, id],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            ).optional()?;
            let Some(at) = at else { return Ok(Vec::new()) };
            at
        } else {
            (i64::MAX, i64::MAX)
        };
        let mut st = self.conn.prepare(
            "SELECT id,team_id,sender,recipient,text,created_at FROM messages
             WHERE team_id=?1 AND (created_at,rowid) <= (?2,?3)
               AND (recipient='user' OR sender IN ('user','discord','@anton'))
               AND (recipient=?4 OR (?5 AND sender IN (?6,'@anton')) OR (sender=?4 AND
                    (recipient='lead' OR ?5 OR recipient=(
                        SELECT name FROM members WHERE team_id=?1 AND is_lead=1 LIMIT 1))))
             ORDER BY created_at DESC, rowid DESC LIMIT ?7",
        )?;
        let rows = st.query_map(
            params![team, end.0, end.1, USER, crate::assistant::is_direct(team), crate::assistant::DISCORD, limit],
            message_from_row,
        )?;
        let mut page = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        if until.is_some() && page.first().map(|m| m.id.as_str()) != until {
            return Ok(Vec::new());
        }
        page.reverse();
        Ok(page)
    }

    /// Update the original without queuing a second delivery or re-running past work.
    pub fn edit_user_message(&self, team: &str, id: &str, expected: &str, text: &str) -> Result<()> {
        let text = text.trim();
        anyhow::ensure!(!text.is_empty(), "Skriv något först");
        let files = |body: &str| body.lines().filter(|l| l.trim_start().starts_with("Bifogad fil:")).map(str::to_owned).collect::<Vec<_>>();
        anyhow::ensure!(files(text) == files(expected), "Bilagor kan inte ändras i efterhand");
        self.try_interactive_write(|| {
            let changed = self.conn.execute(
                "UPDATE messages SET text=?1 WHERE id=?2 AND team_id=?3 AND sender=?4 AND text=?5",
                rusqlite::params![text, id, team, USER, expected],
            )?;
            anyhow::ensure!(changed == 1, "Meddelandet har ändrats eller kan inte redigeras");
            Ok(())
        })
    }

    /// One message by id, if it still exists.
    pub fn message(&self, id: &str) -> Result<Option<Message>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id,team_id,sender,recipient,text,created_at FROM messages WHERE id=?1",
                [id],
                message_from_row,
            )
            .optional()?)
    }

    /// Undelivered messages for a member, oldest first.
    pub fn pending_inbox(&self, member_id: &str) -> Result<Vec<Message>> {
        let mut st = self.conn.prepare(
            "SELECT m.id,m.team_id,m.sender,m.recipient,m.text,m.created_at FROM inbox i
             JOIN messages m ON m.id=i.message_id WHERE i.member_id=?1 AND i.delivered_at IS NULL
             ORDER BY m.created_at, m.rowid",
        )?;
        let rows = st.query_map([member_id], message_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn mark_delivered(&self, member_id: &str, ids: &[String]) -> Result<()> {
        self.write(|| {
            let now = now_ms();
            for id in ids {
                self.conn.execute(
                    "UPDATE inbox SET delivered_at=?3 WHERE member_id=?1 AND message_id=?2",
                    params![member_id, id, now],
                )?;
            }
            Ok(())
        })
    }

    fn claim_turn_inputs(
        tx: &Connection, member: &str, ids: &[String], now: i64,
    ) -> Result<()> {
        for id in ids {
            let changed = tx.execute(
                "UPDATE inbox SET delivered_at=?3 WHERE member_id=?1 AND message_id=?2 AND delivered_at IS NULL",
                params![member, id, now],
            )?;
            if changed != 1 {
                bail!("The queued request is no longer available for this turn.");
            }
        }
        Ok(())
    }

    /// An argument-based worker can act as soon as the OS creates the process.
    /// Before that point, make delivery durable and recoverable across a crash.
    pub(crate) fn reserve_argument_turn(
        &self, member: &str, ids: &[String], previous: &[String],
    ) -> Result<()> {
        self.write(|| {
            anyhow::ensure!(crate::control::state(self, member)? == "active", "Worker is no longer active");
            anyhow::ensure!(self.held_inputs(member)? == previous, "The interrupted turn changed");
            Self::claim_turn_inputs(&self.conn, member, ids, now_ms())?;
            self.set_meta(&format!("interrupted:{member}"), &serde_json::to_string(ids)?)?;
            if !previous.is_empty() && crate::assistant::is_direct(&self.member(member)?.team_id) {
                self.reserve_private_retry(member, ids, previous)?;
            }
            Ok(())
        })
    }

    /// Only call this when no child was created. Once a child exists, retry
    /// must be an explicit owner decision even if saving its PID fails.
    pub(crate) fn release_argument_turn(
        &self, member: &str, ids: &[String], previous: &[String],
    ) -> Result<()> {
        self.write(|| {
            if !previous.is_empty() && crate::assistant::is_direct(&self.member(member)?.team_id)
                && self.release_stopped_retry(member, ids, previous)? {
                return Ok(());
            }
            anyhow::ensure!(self.held_inputs(member)? == ids, "The turn reservation changed");
            self.requeue(member, ids)?;
            // A pause during the reservation still allows fresh messages back into the queue.
            if !previous.is_empty() && self.read_runtime(member)?.status == RunStatus::Paused
                && crate::assistant::is_direct(&self.member(member)?.team_id) {
                self.withdraw_queued(member, previous)?;
            }
            self.set_meta(&format!("interrupted:{member}"), &serde_json::to_string(previous)?)?;
            Ok(())
        })
    }

    /// Piped workers only receive their prompt after the inbox and PID commit together.
    /// Returns false, with nothing claimed, when the agent was paused after this turn was admitted.
    pub fn commit_turn_start(
        &self,
        member_id: &str,
        ids: &[String],
        pid: u32,
        activity: &str,
        pid_identity: Option<&str>,
    ) -> Result<bool> {
        self.publish_turn_start(member_id, TurnDelivery::Pending(ids), pid, activity, pid_identity)
    }

    pub(crate) fn publish_turn_start(
        &self, member_id: &str, delivery: TurnDelivery<'_>, pid: u32,
        activity: &str, pid_identity: Option<&str>,
    ) -> Result<bool> {
        self.retry_write(|| {
            let now = now_ms();
            let tx = rusqlite::Transaction::new_unchecked(
                &self.conn,
                rusqlite::TransactionBehavior::Immediate,
            )?;
            let ids = match delivery {
                TurnDelivery::Pending(ids) => {
                    Self::claim_turn_inputs(&tx, member_id, ids, now)?;
                    ids
                }
                TurnDelivery::Reserved(ids) => {
                    anyhow::ensure!(self.held_inputs(member_id)? == ids, "The turn reservation changed");
                    if !self.publish_private_retry(member_id, ids)? {
                        return Ok(false);
                    }
                    ids
                }
            };
            let cur = tx
                .query_row(
                    &format!("SELECT {RUNTIME_COLS} FROM runtime WHERE member_id=?1"),
                    [member_id],
                    runtime_from_row,
                )
                .optional()?
                .unwrap_or_else(|| MemberRuntime { member_id: member_id.to_string(), ..Default::default() });
            if cur.status == RunStatus::Paused {
                // Only an owner message sent after the pause may start a paused agent.
                let mut newer = tx.prepare(
                    "SELECT 1 FROM messages WHERE id=?1 AND sender=?2 AND created_at>?3",
                )?;
                let mut resumed = false;
                for id in ids {
                    resumed |= newer.exists(params![id, USER, cur.updated_at])?;
                }
                if !resumed {
                    return Ok(false);
                }
            }
            tx.execute(
                &format!("INSERT OR REPLACE INTO runtime({RUNTIME_COLS}) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)"),
                params![
                    member_id,
                    RunStatus::Starting.as_str(),
                    cur.session_id,
                    Some(pid as i64),
                    activity,
                    Option::<String>::None,
                    cur.turns,
                    cur.input_tokens,
                    cur.output_tokens,
                    cur.cost_usd,
                    now
                ],
            )?;
            // A fresh user request supersedes a held retry. If this turn
            // also fails, fail_turn records just this turn's input IDs.
            tx.execute("DELETE FROM meta WHERE key=?1", [format!("interrupted:{member_id}")])?;
            // The turn has reserved the member's only running place in the ledger.
            let run = tx.query_row(
                "SELECT r.id FROM org_runs r JOIN members m ON m.team_id=r.team_id AND m.name=r.member
                 WHERE m.id=?1 AND r.status='running'", [member_id], |r| r.get(0),
            ).optional()?;
            let record = RunningTurn { run, ids: ids.to_vec() };
            self.set_meta(&format!("running_turn:{member_id}"), &serde_json::to_string(&record)?)?;
            if let Some(ident) = pid_identity {
                tx.execute(
                    "INSERT OR REPLACE INTO meta(key,value) VALUES(?1,?2)",
                    params![format!("pid_born:{member_id}"), ident],
                )?;
            }
            tx.commit()?;
            Ok(true)
        })
    }

    /// Attaches a side-channel quick reply to an incoming message so the lead sees
    /// what was already answered when that message is delivered in its inbox.
    pub fn set_quick_reply(&self, message_id: &str, reply: &str) -> Result<()> {
        self.retry_write(|| {
            self.conn.execute(
                "INSERT INTO quick_replies(message_id,reply,created_at) VALUES(?1,?2,?3)
                 ON CONFLICT(message_id) DO UPDATE SET reply=excluded.reply, created_at=excluded.created_at",
                params![message_id, reply.trim(), now_ms()],
            )?;
            Ok(())
        })
    }

    pub fn quick_reply(&self, message_id: &str) -> Option<String> {
        self.conn
            .query_row("SELECT reply FROM quick_replies WHERE message_id=?1", [message_id], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
    }

    pub fn quick_replies_for(&self, ids: &[String]) -> std::collections::HashMap<String, String> {
        let mut out = std::collections::HashMap::new();
        for id in ids {
            if let Some(r) = self.quick_reply(id) {
                out.insert(id.clone(), r);
            }
        }
        out
    }

    // ---------- logs ----------
    pub fn add_log(&self, team_id: &str, member: &str, kind: LogKind, text: &str) -> Result<()> {
        self.retry_write(|| self.add_log_at(team_id, member, kind, text, now_ms()))
    }

    pub(crate) fn add_log_at(&self, team_id: &str, member: &str, kind: LogKind, text: &str, at: i64) -> Result<()> {
        let text: String = text.chars().take(8000).collect();
        self.conn.execute(
            "INSERT INTO logs(team_id,member,kind,text,created_at) VALUES(?1,?2,?3,?4,?5)",
            params![team_id, member, kind.as_str(), text, at],
        )?;
        Ok(())
    }

    pub fn logs_since(&self, team_id: &str, after_id: i64, limit: usize) -> Result<Vec<LogEntry>> {
        let mut st = self.conn.prepare(
            "SELECT id,team_id,member,kind,text,created_at FROM logs WHERE team_id=?1 AND id>?2
             ORDER BY id LIMIT ?3",
        )?;
        let rows = st.query_map(params![team_id, after_id, limit as i64], |r| {
            Ok(LogEntry {
                id: r.get(0)?,
                team_id: r.get(1)?,
                member: r.get(2)?,
                kind: LogKind::parse(&r.get::<_, String>(3)?),
                text: r.get(4)?,
                created_at: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn recent_logs(&self, team_id: &str, limit: usize) -> Result<Vec<LogEntry>> {
        // Other teams write in between, so only the team's own rows can say where to begin.
        let before: Option<i64> = self.conn.query_row(
            "SELECT id FROM logs WHERE team_id=?1 ORDER BY id DESC LIMIT 1 OFFSET ?2",
            params![team_id, limit as i64], |r| r.get(0),
        ).optional()?;
        self.logs_since(team_id, before.unwrap_or(0), limit)
    }

    /// Changes whenever a team's newest activity rows do.
    pub fn last_log_id(&self, team_id: &str) -> Result<i64> {
        Ok(self.conn.query_row("SELECT COALESCE(MAX(id),0) FROM logs WHERE team_id=?1", [team_id], |r| r.get(0))?)
    }

    pub fn clear_logs(&self, team_id: &str) -> Result<()> {
        self.conn.execute("DELETE FROM logs WHERE team_id=?1", [team_id])?;
        Ok(())
    }

    // ---------- permissions ----------
    pub fn create_permission(&self, team_id: &str, member: &str, tool: &str, input: &str) -> Result<PermissionRequest> {
        let p = PermissionRequest {
            id: new_id(),
            team_id: team_id.to_string(),
            member: member.to_string(),
            tool: tool.to_string(),
            input: input.to_string(),
            state: PermissionState::Pending,
            reason: None,
            created_at: now_ms(),
        };
        self.write(|| {
            self.conn.execute(
                "INSERT INTO permissions(id,team_id,member,tool,input,state,reason,created_at) VALUES(?1,?2,?3,?4,?5,?6,NULL,?7)",
                params![p.id, p.team_id, p.member, p.tool, p.input, p.state.as_str(), p.created_at],
            )?;
            Ok(p)
        })
    }

    pub fn permission(&self, id: &str) -> Result<PermissionRequest> {
        self.conn
            .query_row(
                "SELECT id,team_id,member,tool,input,state,reason,created_at FROM permissions WHERE id=?1",
                [id],
                perm_from_row,
            )
            .optional()?
            .ok_or_else(|| anyhow!("Frågan finns inte"))
    }

    pub fn pending_permissions(&self, team_id: Option<&str>) -> Result<Vec<PermissionRequest>> {
        let sql = "SELECT id,team_id,member,tool,input,state,reason,created_at FROM permissions
                   WHERE state='pending' AND (?1 IS NULL OR team_id=?1) ORDER BY created_at";
        let mut st = self.conn.prepare(sql)?;
        let rows = st.query_map([team_id], perm_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn decide_permission(&self, id: &str, allow: bool, reason: Option<&str>) -> Result<()> {
        let state = if allow { PermissionState::Allowed } else { PermissionState::Denied };
        self.write(|| {
            let n = self.conn.execute(
                "UPDATE permissions SET state=?2, reason=?3 WHERE id=?1 AND state='pending'",
                params![id, state.as_str(), reason],
            )?;
            if n == 0 {
                bail!("Frågan är redan besvarad eller har gått ut");
            }
            Ok(())
        })
    }

    pub fn expire_permissions_for(&self, team_id: &str, member: &str) -> Result<()> {
        self.write(|| {
            self.conn.execute(
                "UPDATE permissions SET state='expired' WHERE team_id=?1 AND member=?2 AND state='pending'",
                params![team_id, member],
            )?;
            Ok(())
        })
    }

    // ---------- templates ----------
    pub fn custom_templates(&self) -> Result<Vec<Template>> {
        let mut st = self.conn.prepare(
            "SELECT id,name,description,lead_prompt,members_json FROM templates ORDER BY name",
        )?;
        let rows = st.query_map([], |r| {
            let json: String = r.get(4)?;
            Ok(Template {
                id: r.get(0)?,
                name: r.get(1)?,
                description: r.get(2)?,
                builtin: false,
                lead_prompt: r.get(3)?,
                members: serde_json::from_str(&json).unwrap_or_default(),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn save_template(&self, t: &Template) -> Result<()> {
        if t.name.trim().is_empty() {
            bail!("Mallen behöver ett namn");
        }
        self.conn.execute(
            "INSERT INTO templates(id,name,description,lead_prompt,members_json,created_at) VALUES(?1,?2,?3,?4,?5,?6)
             ON CONFLICT(id) DO UPDATE SET name=excluded.name, description=excluded.description,
             lead_prompt=excluded.lead_prompt, members_json=excluded.members_json",
            params![
                t.id,
                t.name.trim(),
                t.description,
                t.lead_prompt,
                serde_json::to_string(&t.members)?,
                now_ms()
            ],
        )?;
        Ok(())
    }

    pub fn delete_template(&self, id: &str) -> Result<()> {
        self.conn.execute("DELETE FROM templates WHERE id=?1", [id])?;
        Ok(())
    }

    // ---------- secrets (API keys, DPAPI-sealed) ----------
    pub fn secrets(&self) -> Result<Vec<SecretInfo>> {
        let mut st = self.conn.prepare("SELECT id,name,masked,share,source,created_at FROM secrets ORDER BY name")?;
        let rows = st.query_map([], |r| {
            Ok(SecretInfo {
                id: r.get(0)?,
                name: r.get(1)?,
                masked: r.get(2)?,
                share: r.get::<_, i64>(3)? != 0,
                source: r.get(4)?,
                created_at: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Adds or replaces a key. `sealed` must already be encrypted.
    pub fn put_secret(&self, name: &str, sealed: &str, masked: &str, share: bool, source: &str) -> Result<()> {
        crate::secrets::validate_env_name(name)?;
        self.conn.execute(
            "INSERT INTO secrets(id,name,sealed,masked,share,source,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7)
             ON CONFLICT(name) DO UPDATE SET sealed=excluded.sealed, masked=excluded.masked, source=excluded.source",
            params![new_id(), name.trim(), sealed, masked, share as i64, source, now_ms()],
        )?;
        Ok(())
    }

    pub fn set_secret_share(&self, id: &str, share: bool) -> Result<()> {
        self.conn.execute("UPDATE secrets SET share=?2 WHERE id=?1", params![id, share as i64])?;
        Ok(())
    }

    pub fn delete_secret(&self, id: &str) -> Result<()> {
        self.conn.execute("DELETE FROM secrets WHERE id=?1", [id])?;
        Ok(())
    }

    /// Sealed values of keys that should be given to agents.
    pub fn shared_sealed_secrets(&self) -> Result<Vec<(String, String)>> {
        let mut st = self.conn.prepare("SELECT name, sealed FROM secrets WHERE share=1")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// One key, decrypted, by its env name (for Jarvis' own use: voice, mail).
    pub fn secret_value(&self, name: &str) -> Option<String> {
        let sealed: String = self.conn.query_row("SELECT sealed FROM secrets WHERE name=?1", [name], |r| r.get(0)).ok()?;
        crate::secrets::open(&sealed).ok()
    }

    // ---------- spend ----------
    pub fn add_spend(&self, team: &str, provider: &str, model: &str, account: &str, cost: f64, tokens: i64) -> Result<()> {
        self.write(|| {
            self.conn.execute(
                "INSERT INTO spend (month, team, provider, model, account, cost_usd, tokens) VALUES (?1,?2,?3,?4,?5,?6,?7)
                 ON CONFLICT(month, team, provider, model, account) DO UPDATE SET cost_usd=cost_usd+excluded.cost_usd, tokens=tokens+excluded.tokens",
                rusqlite::params![this_month(), team, provider, model, account, cost, tokens],
            )?;
            let day = today();
            self.conn.execute(
                "INSERT INTO spend_day (day, provider, account, team, tokens) VALUES (?1,?2,?3,?4,?5)
                 ON CONFLICT(day, provider, account, team) DO UPDATE SET tokens=tokens+excluded.tokens",
                params![day, provider, account, team, tokens],
            )?;
            self.conn.execute("DELETE FROM spend_day WHERE day<>?1", [day])?;
            Ok(())
        })
    }

    /// What each account was used for today. `account` is empty for the usual sign-in.
    pub fn used_today(&self) -> Result<Vec<UsedToday>> {
        let mut st = self.conn.prepare("SELECT provider, account, team, tokens FROM spend_day WHERE day=?1 ORDER BY tokens DESC")?;
        let rows = st.query_map([today()], |r| Ok(UsedToday { provider: r.get(0)?, account: r.get(1)?, team: r.get(2)?, tokens: r.get(3)? }))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn spend(&self, month: &str) -> Result<Vec<Spend>> {
        let mut st = self.conn.prepare("SELECT team, provider, model, account, cost_usd, tokens FROM spend WHERE month=?1 ORDER BY cost_usd DESC")?;
        let rows = st.query_map([month], |r| Ok(Spend { team: r.get(0)?, provider: r.get(1)?, model: r.get(2)?, account: r.get(3)?, cost_usd: r.get(4)?, tokens: r.get(5)? }))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Records the router's choice and actual token usage for one finished turn,
    /// pruning entries older than 30 days.
    #[allow(clippy::too_many_arguments)]
    pub fn record_turn_usage(
        &self,
        team_id: &str,
        member: &str,
        provider: &str,
        usage_mode: &str,
        tier: u8,
        model: &str,
        effort: &str,
        input_tokens: i64,
        output_tokens: i64,
    ) -> Result<()> {
        self.record_turn_usage_for_run(
            team_id,
            member,
            provider,
            usage_mode,
            tier,
            model,
            effort,
            input_tokens,
            output_tokens,
            None,
        )
    }

    pub fn record_turn_usage_for_run(
        &self,
        team_id: &str,
        member: &str,
        provider: &str,
        usage_mode: &str,
        tier: u8,
        model: &str,
        effort: &str,
        input_tokens: i64,
        output_tokens: i64,
        run_id: Option<&str>,
    ) -> Result<()> {
        let now = now_ms();
        const RETENTION_MS: i64 = 30 * 24 * 60 * 60 * 1000;
        self.write(|| {
            self.conn.execute(
                "INSERT INTO turn_usage (team_id, member, provider, usage_mode, tier, model, effort, input_tokens, output_tokens, created_at, run_id)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
                params![team_id, member, provider, usage_mode, tier as i64, model, effort, input_tokens, output_tokens, now, run_id],
            )?;
            self.conn.execute("DELETE FROM turn_usage WHERE created_at < ?1", [now - RETENTION_MS])?;
            Ok(())
        })
    }

    /// Most recent routed tier recorded for a member (used to preserve tier on bare approvals).
    pub fn last_member_tier(&self, team_id: &str, member: &str) -> Option<u8> {
        self.conn
            .query_row(
                "SELECT tier FROM turn_usage WHERE team_id=?1 AND member=?2 ORDER BY id DESC LIMIT 1",
                params![team_id, member],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .ok()
            .flatten()
            .map(|t| t.clamp(0, 4) as u8)
    }

    /// Model pinned to a member's active CLI session so resumed turns keep the prompt cache.
    pub fn pinned_session_model(&self, member_id: &str, session_id: &str) -> Option<String> {
        let raw = self.get_meta(&format!("session_model:{member_id}"))?;
        let (sid, model) = raw.split_once('|')?;
        (sid == session_id && !model.is_empty()).then(|| model.to_string())
    }

    pub fn set_pinned_session_model(&self, member_id: &str, session_id: &str, model: &str) -> Result<()> {
        self.set_meta(&format!("session_model:{member_id}"), &format!("{session_id}|{model}"))
    }

    /// The provider and model each member's latest turn actually ran on, by member name.
    pub fn last_member_models(&self, team_id: &str) -> Result<std::collections::HashMap<String, LastTurnModel>> {
        let mut st = self.conn.prepare(
            "SELECT member, provider, model FROM turn_usage WHERE id IN (SELECT MAX(id) FROM turn_usage WHERE team_id=?1 GROUP BY member)",
        )?;
        let rows = st.query_map(params![team_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                LastTurnModel { provider: r.get(1)?, model: r.get(2)? },
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Recent routed turns for a team (oldest first, up to `limit`).
    pub fn turn_usage(&self, team_id: &str, limit: usize) -> Result<Vec<TurnUsage>> {
        let mut st = self.conn.prepare(
            "SELECT team_id, member, provider, usage_mode, tier, model, effort, input_tokens, output_tokens, created_at, run_id
             FROM (SELECT id, team_id, member, provider, usage_mode, tier, model, effort, input_tokens, output_tokens, created_at, run_id
                   FROM turn_usage WHERE team_id=?1 ORDER BY id DESC LIMIT ?2)
             ORDER BY id",
        )?;
        let rows = st.query_map(params![team_id, limit as i64], |r| {
            Ok(TurnUsage {
                team_id: r.get(0)?,
                member: r.get(1)?,
                provider: r.get(2)?,
                usage_mode: r.get(3)?,
                tier: r.get::<_, i64>(4)?.clamp(0, 4) as u8,
                model: r.get(5)?,
                effort: r.get(6)?,
                input_tokens: r.get(7)?,
                output_tokens: r.get(8)?,
                created_at: r.get(9)?,
                run_id: r.get(10)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // ---------- projects ----------
    pub fn projects(&self) -> Result<Vec<Project>> {
        let mut st =
            self.conn.prepare("SELECT path,name,last_used FROM projects ORDER BY last_used DESC")?;
        let rows = st.query_map([], |r| {
            Ok(Project { path: r.get(0)?, name: r.get(1)?, last_used: r.get(2)? })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn touch_project(&self, path: &str) -> Result<()> {
        if path.trim().is_empty() {
            return Ok(());
        }
        let name = Path::new(path)
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| path.to_string());
        self.conn.execute(
            "INSERT INTO projects(path,name,last_used) VALUES(?1,?2,?3)
             ON CONFLICT(path) DO UPDATE SET last_used=excluded.last_used",
            params![path, name, now_ms()],
        )?;
        Ok(())
    }

    pub fn forget_project(&self, path: &str) -> Result<()> {
        self.conn.execute("DELETE FROM projects WHERE path=?1", [path])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turn_claim_rejects_already_delivered_and_missing_rows_without_consuming_the_rest() {
        for already_delivered in [true, false] {
            let mut store = Store::open_in_memory().unwrap();
            let team = team_with(&mut store, &[]);
            let lead = store.lead(&team.id).unwrap();
            let first = store.send_owner_message(&team.id, "lead", "Pending").unwrap();
            let stale = if already_delivered {
                let sent = store.send_owner_message(&team.id, "lead", "Already handled").unwrap();
                store.mark_delivered(&lead.id, std::slice::from_ref(&sent.id)).unwrap();
                sent.id
            } else {
                new_id()
            };
            let ids = [first.id.clone(), stale];
            let attempted = store.commit_turn_start(&lead.id, &ids, 123, "stale", Some("stale"));
            let pending = store.pending_inbox(&lead.id).unwrap();
            let pid = store.runtime(&lead.id).pid;
            println!("Previously delivered: {already_delivered}, pending: {}, pid: {pid:?}", pending.len());
            assert!(attempted.is_err(), "a stale batch must not claim any message or PID");
            assert_eq!(pending, [first]);
            assert_eq!(pid, None);
            assert!(store.get_meta(&format!("pid_born:{}", lead.id)).is_none());
            store.commit_turn_start(&lead.id, &ids[..1], 456, "fresh", Some("fresh")).unwrap();
            assert!(store.pending_inbox(&lead.id).unwrap().is_empty());
            assert_eq!(store.runtime(&lead.id).pid, Some(456));
        }
    }

    #[test]
    fn owner_history_binds_page_size_without_unsigned_sql_extensions() {
        let s = Store::open_in_memory().unwrap();
        assert!(s.owner_messages("example", None, 60).unwrap().is_empty());
        if usize::BITS > 63 {
            assert!(s.owner_messages("example", None, usize::MAX).is_err());
        }
    }

    fn team_with(store: &mut Store, names: &[&str]) -> Team {
        let team = Team {
            id: new_id(),
            name: format!("t-{}", new_id()),
            description: String::new(),
            project_path: String::new(),
            permission_mode: PermissionMode::Ask,
            isolate_plugins: true,
            created_at: now_ms(),
        };
        let mut members = vec![Member::new(&team.id, "lead", true)];
        for n in names {
            members.push(Member::new(&team.id, n, false));
        }
        store.create_team(&team, &members).unwrap();
        team
    }

    #[test]
    fn retired_delivery_rejects_late_direct_messages_and_keeps_history() {
        let mut store = Store::open_in_memory().unwrap();
        let team = team_with(&mut store, &["analyst"]);
        let lead = store.lead(&team.id).unwrap();
        let analyst = store.member_by_name(&team.id, "analyst").unwrap().unwrap();
        let args = serde_json::json!({"member":"analyst"});
        crate::control::execute(&store, &lead, "agent_stop", &args).unwrap();
        let queued = store.send_owner_message(&team.id, "analyst", "Keep this request").unwrap();
        assert!(crate::control::execute(&store, &lead, "agent_retire", &args).is_err());
        assert_eq!(store.pending_inbox(&analyst.id).unwrap(), [queued.clone()]);
        store.mark_delivered(&analyst.id, &[queued.id.clone()]).unwrap();
        crate::control::execute(&store, &lead, "agent_retire", &args).unwrap();

        assert!(store.send_owner_message(&team.id, " Analyst ", "From a stale window").is_err());
        assert!(store.send_message(&team.id, "lead", "analyst", "From an old plan").is_err());
        assert!(store.pending_inbox(&analyst.id).unwrap().is_empty());
        assert_eq!(store.messages(&team.id, 10).unwrap(), [queued]);
    }

    #[test]
    fn retired_delivery_keeps_interrupted_work_available_for_deliberate_retry() {
        let mut store = Store::open_in_memory().unwrap();
        let team = team_with(&mut store, &["analyst"]);
        let lead = store.lead(&team.id).unwrap();
        let analyst = store.member_by_name(&team.id, "analyst").unwrap().unwrap();
        let msg = store.send_owner_message(&team.id, "analyst", "Record this once").unwrap();
        store.mark_delivered(&analyst.id, std::slice::from_ref(&msg.id)).unwrap();
        store.fail_turn(&analyst.id, std::slice::from_ref(&msg.id), "Interrupted", true).unwrap();
        assert!(store.pending_inbox(&analyst.id).unwrap().is_empty());
        let args = serde_json::json!({"member":"analyst"});
        assert!(crate::control::execute(&store, &lead, "agent_retire", &args).is_err());
        assert_eq!(crate::control::state(&store, &analyst.id).unwrap(), "active");
        assert_eq!(store.held_inputs(&analyst.id).unwrap(), [msg.id]);
    }

    #[test]
    fn retired_delivery_excludes_retired_members_from_broadcasts_but_keeps_paused_queues() {
        let mut store = Store::open_in_memory().unwrap();
        let team = team_with(&mut store, &["analyst", "paused", "active"]);
        let lead = store.lead(&team.id).unwrap();
        let member = |name| store.member_by_name(&team.id, name).unwrap().unwrap();
        let analyst = member("analyst");
        let paused = member("paused");
        let active = member("active");
        crate::control::execute(&store, &lead, "agent_retire", &serde_json::json!({"member":"analyst"})).unwrap();
        store.set_meta(&crate::control::key(&paused.id), "stopped_by_owner").unwrap();
        let first = store.send_message(&team.id, "lead", "team", "Brief").unwrap();
        let second = store.send_owner_message(&team.id, "all", "Clarification").unwrap();
        assert!(store.pending_inbox(&analyst.id).unwrap().is_empty());
        assert_eq!(store.pending_inbox(&lead.id).unwrap(), [second.clone()]);
        for id in [&paused.id, &active.id] {
            let inbox = store.pending_inbox(id).unwrap();
            assert_eq!(inbox.len(), 2);
            assert!(inbox.contains(&first) && inbox.contains(&second));
        }
        assert_eq!(crate::control::state(&store, &paused.id).unwrap(), "stopped_by_owner");
        assert_eq!(store.messages(&team.id, 10).unwrap().len(), 2);
    }

    #[test]
    fn flash_only_neon_returns_actionable_feedback_to_developer() {
        let mut s = Store::open_in_memory().unwrap();
        let t = team_with(&mut s, &["developer","reviewer"]);
        let mut lead = s.lead(&t.id).unwrap();
        lead.prompt = crate::templates::NEON_GATE.into();
        lead.provider = Provider::Antigravity;
        s.update_member(&lead).unwrap();
        let mut dev = s.member_by_name(&t.id, "developer").unwrap().unwrap();
        dev.provider = Provider::OpenCode;
        dev.model = crate::adaptive::FLASH.into();
        s.update_member(&dev).unwrap();
        let mut reviewer = s.member_by_name(&t.id, "reviewer").unwrap().unwrap();
        reviewer.provider = Provider::Antigravity;
        s.update_member(&reviewer).unwrap();
        let mut task = s.create_task(&t.id, "Fix", "", Some("developer"), "lead").unwrap();
        task.status = TaskStatus::Review;
        s.update_task_checked(&task, "developer", true).unwrap();
        task.status = TaskStatus::Todo;
        assert!(s.update_task_checked(&task, "reviewer", true).is_err());
        s.add_comment(&task.id,"reviewer","Fix the empty list").unwrap();
        s.update_task_checked(&task, "reviewer", true).unwrap();
        let inbox = s.pending_inbox(&dev.id).unwrap();
        assert_eq!(inbox.len(),1);
        assert!(inbox[0].text.contains("Fix the empty list"));
        assert_eq!(s.task(&task.id).unwrap().assignee.as_deref(),Some("developer"));
    }

    #[test]
    fn only_the_current_active_review_service_can_decide() {
        for verdict in [TaskStatus::Todo, TaskStatus::Done] {
            for reason in ["unselected", "paused", "retired"] {
                let mut s = Store::open_in_memory().unwrap();
                let team = team_with(&mut s, &["developer", "reviewer"]);
                let mut lead = s.lead(&team.id).unwrap();
                lead.provider = Provider::Antigravity;
                lead.prompt = crate::templates::NEON_GATE.into();
                s.update_member(&lead).unwrap();
                let mut dev = s.member_by_name(&team.id, "developer").unwrap().unwrap();
                dev.provider = Provider::OpenCode;
                dev.model = crate::adaptive::FLASH.into();
                s.update_member(&dev).unwrap();
                let mut reviewer = s.member_by_name(&team.id, "reviewer").unwrap().unwrap();
                reviewer.provider = lead.provider;
                s.update_member(&reviewer).unwrap();
                let mut task = s.create_task(&team.id, "Coverage", "", Some("developer"), "lead").unwrap();
                task.status = TaskStatus::Review;
                s.update_task_checked(&task, "developer", true).unwrap();
                if reason == "unselected" {
                    reviewer.provider = Provider::Codex;
                    s.update_member(&reviewer).unwrap();
                } else {
                    s.set_meta(&crate::control::key(&reviewer.id), reason).unwrap();
                }
                let comment = if verdict == TaskStatus::Todo { "Add a test" } else { "TEST PASS: cargo test" };
                s.add_comment(&task.id, "reviewer", comment).unwrap();
                task.status = verdict;
                let result = s.update_task_checked(&task, "reviewer", true);
                assert!(result.is_err(), "{reason} reviewer set {verdict:?}");
                assert_eq!(s.task(&task.id).unwrap().status, TaskStatus::Review);
                assert!(s.pending_inbox(&dev.id).unwrap().is_empty());
                reviewer.provider = lead.provider;
                s.update_member(&reviewer).unwrap();
                s.set_meta(&crate::control::key(&reviewer.id), "active").unwrap();
                s.add_comment(&task.id, "reviewer", comment).unwrap();
                s.update_task_checked(&task, "reviewer", true).unwrap();
                assert_eq!(s.task(&task.id).unwrap().status, verdict);
            }
        }
    }

    #[test]
    fn adaptive_review_uses_only_completed_go_runs_and_independent_decisions() {
        use crate::org::{start_run, finish_run, StartRun, RunLedgerStatus};
        let mut s = Store::open_in_memory().unwrap();
        let team = team_with(&mut s, &["developer", "reviewer"]);
        let mut lead = s.lead(&team.id).unwrap();
        lead.prompt = crate::templates::NEON_GATE.into();
        lead.provider = Provider::Antigravity;
        s.update_member(&lead).unwrap();
        let mut dev = s.member_by_name(&team.id, "developer").unwrap().unwrap();
        dev.provider = Provider::OpenCode;
        dev.model = "opencode-go/deepseek-v4.1-flash".into();
        s.update_member(&dev).unwrap();
        let mut reviewer = s.member_by_name(&team.id, "reviewer").unwrap().unwrap();
        reviewer.provider = Provider::Antigravity;
        s.update_member(&reviewer).unwrap();
        for i in 0..7 {
            if i == 6 {
                crate::adaptive::switch(&s, &team.id,Provider::Codex).unwrap();
            }
            let mut task = s.create_task(&team.id, "Rust panic", "", Some("developer"), "lead").unwrap();
            let run = start_run(&s, StartRun {
                team_id: team.id.clone(), member: dev.name.clone(), task_id: Some(task.id.clone()),
                provider: "opencode".into(), provider_session_id: None, reason: "turn".into(),
                head_before: None, owner_identity: None,
            }).unwrap();
            task.status = TaskStatus::Review;
            s.update_task_checked(&task, "developer", true).unwrap();
            s.record_turn_usage_for_run(&team.id, "developer", "opencode", "balanced",
                2, &dev.model, "default", 100, 25, Some(&run.id)).unwrap();
            let status = if i == 0 { RunLedgerStatus::Failed } else { RunLedgerStatus::Completed };
            finish_run(&s, &run.id, status, Some(0), None, None, "").unwrap();
            task.status = if i > 4 { TaskStatus::Done } else { TaskStatus::Todo };
            if i > 4 {
                s.add_comment(&task.id, "reviewer", "TEST PASS: cargo test ok").unwrap();
            } else {
                s.add_comment(&task.id, "reviewer", "Fix missing test").unwrap();
            }
            s.update_task_checked(&task, if i == 1 { "lead" } else { "reviewer" }, true).unwrap();
        }
        let stats = crate::adaptive::history(&s, &team.id, "Rust panic").unwrap();
        assert_eq!((stats.flash.approved, stats.flash.rejected), (2, 3));
        let (_, reports) = crate::adaptive::dashboard(&s).unwrap();
        assert_eq!(reports.len(), 2);
        assert_eq!(reports[0].history.flash.approved, 1);
        assert_eq!(reports[1].history.flash.rejected, 3);
        assert!(stats.promote());
        assert!(!crate::adaptive::history(&s, &team.id, "visual design").unwrap().promote());
        assert!(!crate::adaptive::history(&s, "other-team", "Rust panic").unwrap().promote());
    }

    #[test]
    fn team_requires_one_lead_and_unique_names() {
        let mut s = Store::open_in_memory().unwrap();
        let t = Team {
            id: new_id(),
            name: "x".into(),
            description: String::new(),
            project_path: String::new(),
            permission_mode: PermissionMode::Ask,
            isolate_plugins: true,
            created_at: 0,
        };
        assert!(s.create_team(&t, &[Member::new(&t.id, "a", false)]).is_err());
        assert!(s
            .create_team(&t, &[Member::new(&t.id, "a", true), Member::new(&t.id, "A", false)])
            .is_err());
        s.create_team(&t, &[Member::new(&t.id, "a", true)]).unwrap();
        let t2 = Team { id: new_id(), name: "X".into(), ..t.clone() };
        assert!(s.create_team(&t2, &[Member::new(&t2.id, "a", true)]).is_err(), "name is unique");
    }

    #[test]
    fn group_message_reaches_everyone_but_sender() {
        let mut s = Store::open_in_memory().unwrap();
        let t = team_with(&mut s, &["dev", "qa"]);
        s.send_message(&t.id, "dev", "team", "hello").unwrap();
        let ms = s.members(&t.id).unwrap();
        let by = |n: &str| ms.iter().find(|m| m.name == n).unwrap().id.clone();
        assert_eq!(s.pending_inbox(&by("lead")).unwrap().len(), 1);
        assert_eq!(s.pending_inbox(&by("qa")).unwrap().len(), 1);
        assert_eq!(s.pending_inbox(&by("dev")).unwrap().len(), 0);
    }

    #[test]
    fn direct_message_and_delivery() {
        let mut s = Store::open_in_memory().unwrap();
        let t = team_with(&mut s, &["dev"]);
        let m = s.send_message(&t.id, "user", "LEAD", "do it").unwrap();
        assert_eq!(m.to, "lead");
        let lead = s.lead(&t.id).unwrap();
        let inbox = s.pending_inbox(&lead.id).unwrap();
        assert_eq!(inbox.len(), 1);
        s.mark_delivered(&lead.id, &[inbox[0].id.clone()]).unwrap();
        assert!(s.pending_inbox(&lead.id).unwrap().is_empty());
        assert!(s.send_message(&t.id, "user", "ghost", "x").is_err());
        assert!(s.send_message(&t.id, "user", "dev", "  ").is_err());
        // Messages to the user are not queued for anybody.
        s.send_message(&t.id, "dev", "user", "done").unwrap();
        assert!(s.pending_inbox(&lead.id).unwrap().is_empty());
    }

    #[test]
    fn snapshot_reader_cannot_create_or_mutate_a_profile() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("test.db");
        assert!(Store::open_reader(&db, Duration::ZERO).is_err());
        assert!(!db.exists());
        let writer = Store::open(&db).unwrap();
        writer.set_meta("probe", "old").unwrap();
        let reader = Store::open_reader(&db, Duration::from_millis(50)).unwrap();
        assert_eq!(reader.get_meta("probe").as_deref(), Some("old"));
        assert!(reader.set_meta("probe", "unexpected").is_err());
        reader.read_snapshot(|view| {
            assert_eq!(view.get_meta("probe").as_deref(), Some("old"));
            writer.set_meta("probe", "new")?;
            assert_eq!(view.get_meta("probe").as_deref(), Some("old"));
            Ok(())
        }).unwrap();
        assert_eq!(reader.get_meta("probe").as_deref(), Some("new"));
    }

    #[test]
    fn tasks_number_sequentially() {
        let mut s = Store::open_in_memory().unwrap();
        let t = team_with(&mut s, &[]);
        let a = s.create_task(&t.id, "A", "", None, "user").unwrap();
        let b = s.create_task(&t.id, "B", "", Some("lead"), "lead").unwrap();
        assert_eq!((a.number, b.number), (1, 2));
        s.set_task_status(&b.id, TaskStatus::Review).unwrap();
        assert_eq!(s.task_by_number(&t.id, 2).unwrap().status, TaskStatus::Review);
        assert!(s.create_task(&t.id, " ", "", None, "user").is_err());
        s.add_comment(&a.id, "user", "nice").unwrap();
        assert_eq!(s.comments(&a.id).unwrap().len(), 1);
    }

    #[test]
    fn updated_runtime_returns_the_timestamp_written_to_the_database() {
        let mut store = Store::open_in_memory().unwrap();
        let team = team_with(&mut store, &[]);
        let lead = store.lead(&team.id).unwrap();
        let saved = store.update_runtime(&lead.id, |rt| {
            rt.status = RunStatus::Paused;
            rt.updated_at = -1;
        }).unwrap();
        assert_eq!(saved, store.runtime(&lead.id));
        assert!(saved.updated_at > 0);
    }

    /// Two turns of the same agent can overlap while one is ending. Neither may lose the other's update.
    #[test]
    fn simultaneous_runtime_updates_keep_both_changes() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jarvis.db");
        let mut s = Store::open(&db).unwrap();
        let team = team_with(&mut s, &[]);
        let lead = s.lead(&team.id).unwrap();
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    let own = Store::open(&db).unwrap();
                    for _ in 0..100 {
                        own.update_runtime(&lead.id, |r| r.input_tokens += 1).unwrap();
                    }
                });
            }
        });
        assert_eq!(s.runtime(&lead.id).input_tokens, 200);
    }

    #[test]
    fn stale_runtime_is_reset() {
        let mut s = Store::open_in_memory().unwrap();
        let t = team_with(&mut s, &["dev"]);
        let lead = s.lead(&t.id).unwrap();
        s.update_runtime(&lead.id, |rt| {
            rt.status = RunStatus::Working;
            rt.pid = Some(999_999);
        })
        .unwrap();
        let p = s.create_permission(&t.id, "lead", "Bash", "{}").unwrap();
        assert_eq!(s.reconcile_stale_runtimes(|_| false).unwrap(), 1);
        assert_eq!(s.runtime(&lead.id).status, RunStatus::Offline);
        assert_eq!(s.permission(&p.id).unwrap().state, PermissionState::Expired);
        for status in [RunStatus::Paused, RunStatus::Error] {
            s.update_runtime(&lead.id, |rt| {
                rt.status = status;
                rt.pid = Some(999_999);
                rt.activity = "Stoppad av dig".into();
            }).unwrap();
            assert_eq!(s.reconcile_stale_runtimes(|_| false).unwrap(), 1);
            let rt = s.runtime(&lead.id);
            assert_eq!((rt.status, rt.pid, rt.activity.as_str()), (status, None, "Stoppad av dig"));
            assert_eq!(s.reconcile_stale_runtimes(|_| false).unwrap(), 0);
        }
    }

    #[test]
    fn permission_decided_once() {
        let s = Store::open_in_memory().unwrap();
        let p = s.create_permission("t", "dev", "Bash", "{\"command\":\"ls\"}").unwrap();
        assert_eq!(s.pending_permissions(Some("t")).unwrap().len(), 1);
        s.decide_permission(&p.id, true, None).unwrap();
        assert!(s.decide_permission(&p.id, false, None).is_err());
        assert!(s.pending_permissions(None).unwrap().is_empty());
    }

    #[test]
    fn turn_usage_prunes_rows_older_than_30_days() {
        let s = Store::open_in_memory().unwrap();
        let old_ts = now_ms() - 31 * 24 * 60 * 60 * 1000;
        s.conn
            .execute(
                "INSERT INTO turn_usage (team_id, member, provider, usage_mode, tier, model, effort, input_tokens, output_tokens, created_at)
                 VALUES ('t1', 'lead', 'claude', 'balanced', 1, 'haiku', 'low', 100, 50, ?1)",
                [old_ts],
            )
            .unwrap();
        assert_eq!(s.turn_usage("t1", 10).unwrap().len(), 1);
        s.record_turn_usage("t1", "lead", "claude", "balanced", 2, "sonnet", "medium", 500, 200).unwrap();
        let rows = s.turn_usage("t1", 10).unwrap();
        assert_eq!(rows.len(), 1, "row older than 30 days should be pruned");
        assert_eq!(rows[0].model, "sonnet");
    }

    #[test]
    fn last_member_models_is_the_latest_turn_per_member() {
        let s = Store::open_in_memory().unwrap();
        s.record_turn_usage("t1", "lead", "claude", "balanced", 3, "claude-opus-5-5", "default", 1, 1).unwrap();
        s.record_turn_usage("t1", "lead", "claude", "balanced", 1, "haiku", "low", 1, 1).unwrap();
        s.record_turn_usage("t1", "dev", "gemini", "balanced", 2, "gemini-4", "default", 1, 1).unwrap();
        s.record_turn_usage("t2", "lead", "claude", "balanced", 2, "sonnet", "medium", 1, 1).unwrap();
        let m = s.last_member_models("t1").unwrap();
        assert_eq!(m.len(), 2);
        assert_eq!(m["lead"].model, "haiku");
        assert_eq!(m["lead"].provider, "claude");
        assert_eq!(m["dev"].model, "gemini-4");
        assert_eq!(m["dev"].provider, "gemini");
    }

    #[test]
    fn replace_members_keeps_lead() {
        let mut s = Store::open_in_memory().unwrap();
        let t = team_with(&mut s, &["old"]);
        let incoming = crate::portable::parse_members_json(
            r#"[{"name":"new1"},{"name":"lead","role":"lead"},{"name":"new2","providerId":"codex"}]"#,
        )
        .unwrap();
        let w = s.replace_members(&t.id, &incoming).unwrap();
        assert_eq!(w.len(), 1);
        let names: Vec<_> = s.members(&t.id).unwrap().into_iter().map(|m| m.name).collect();
        assert_eq!(names, vec!["lead", "new1", "new2"]);
    }

    #[test]
    fn a_new_name_keeps_the_members_work_and_history() {
        let mut s = Store::open_in_memory().unwrap();
        let t = team_with(&mut s, &["dev", "other"]);
        let mut dev = s.member_by_name(&t.id, "dev").unwrap().unwrap();
        let task = s.create_task(&t.id, "Mine", "", Some("dev"), "lead").unwrap();
        s.create_task(&t.id, "Not mine", "", Some("other"), "lead").unwrap();
        assert_eq!(s.claim_task(&task.id, "dev", 60_000).unwrap(), ClaimOutcome::Claimed);
        s.add_log(&t.id, "dev", LogKind::System, "Started").unwrap();

        dev.name = "builder".into();
        s.update_runtime(&dev.id, |r| r.status = RunStatus::Working).unwrap();
        assert!(s.update_member(&dev).is_err(), "a running agent knows itself by the old name");
        s.update_runtime(&dev.id, |r| r.status = RunStatus::Idle).unwrap();
        s.update_member(&dev).unwrap();

        let after = s.task(&task.id).unwrap();
        assert_eq!((after.assignee.as_deref(), after.checkout_by.as_deref()), (Some("builder"), Some("builder")));
        let names: Vec<_> = s.tasks(&t.id).unwrap().into_iter().filter_map(|t| t.assignee).collect();
        assert!(names.contains(&"other".to_owned()) && !names.contains(&"dev".to_owned()), "{names:?}");
        assert!(s.recent_logs(&t.id, 10).unwrap().iter().any(|l| l.member == "builder" && l.text == "Started"));
    }

    #[test]
    fn lead_cannot_be_deleted() {
        let mut s = Store::open_in_memory().unwrap();
        let t = team_with(&mut s, &[]);
        let lead = s.lead(&t.id).unwrap();
        assert!(s.delete_member(&lead.id).is_err());
    }

    /// A second connection takes the write lock and returns a handle that releases it
    /// after `ms` milliseconds. The lock is held before this function returns.
    fn hold_write_lock(db: &std::path::Path, ms: u64) -> std::thread::JoinHandle<()> {
        let blocker = Connection::open(db).unwrap();
        blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
        blocker.execute("INSERT OR REPLACE INTO meta(key,value) VALUES('test_hold','1')", []).unwrap();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(ms));
            blocker.execute_batch("COMMIT").unwrap();
        })
    }

    /// Runs `during` while another connection holds the write lock, and then lets it go.
    fn while_locked<T>(db: &std::path::Path, during: impl FnOnce() -> T) -> T {
        let blocker = Connection::open(db).unwrap();
        blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
        let out = during();
        blocker.execute_batch("ROLLBACK").unwrap();
        out
    }

    #[test]
    fn a_write_waits_for_another_program_and_runs_its_steps_once() {
        let root = tempfile::tempdir().unwrap();
        let db = root.path().join("jarvis.db");
        drop(Store::open(&db).unwrap());
        let (done, finished) = std::sync::mpsc::channel();
        let worker = while_locked(&db, || {
            let path = db.clone();
            let worker = std::thread::spawn(move || {
                let s = Store::open(&path).unwrap();
                // SQLite gives up at once, so only the retry can save this write.
                s.conn.busy_timeout(Duration::from_millis(1)).unwrap();
                let mut runs = 0;
                let result = s.write(|| {
                    runs += 1;
                    s.set_meta("one", "1")?;
                    s.set_meta("two", "2")
                });
                done.send(()).unwrap();
                (result.map_err(|e| e.to_string()), runs, busy_timeout_of(&s.conn))
            });
            assert!(finished.recv_timeout(Duration::from_millis(200)).is_err(), "the write gave up while the database was busy");
            worker
        });
        assert_eq!(worker.join().unwrap(), (Ok(()), 1, Duration::from_millis(1)));
        let s = Store::open(&db).unwrap();
        assert_eq!((s.get_meta("one"), s.get_meta("two")), (Some("1".into()), Some("2".into())));
    }

    #[test]
    fn a_failed_write_leaves_nothing_and_a_failed_part_undoes_only_itself() {
        let s = Store::open_in_memory().unwrap();
        let failed: Result<()> = s.write(|| {
            s.set_meta("whole", "1")?;
            bail!("no")
        });
        assert!(failed.is_err() && s.conn.is_autocommit());
        assert!(s.get_meta("whole").is_none());
        s.write(|| {
            s.set_meta("before", "1")?;
            let part: Result<()> = s.write(|| {
                s.set_meta("part", "1")?;
                bail!("no")
            });
            assert!(part.is_err());
            s.with_meta("after", |_| (Some("1".into()), ()))
        }).unwrap();
        assert!(s.conn.is_autocommit());
        assert_eq!(["before", "part", "after"].map(|key| s.get_meta(key).is_some()), [true, false, true]);
    }

    #[test]
    fn stopping_an_agent_never_waits_longer_than_its_own_connection_allows() {
        let root = tempfile::tempdir().unwrap();
        let db = root.path().join("jarvis.db");
        let mut s = Store::open(&db).unwrap();
        let team = team_with(&mut s, &[]);
        let lead = s.lead(&team.id).unwrap();
        let delivery = Store::open_delivery(&db, Arc::default()).unwrap();
        delivery.conn.busy_timeout(Duration::from_millis(100)).unwrap();
        let start = Instant::now();
        let paused = while_locked(&db, || delivery.update_runtime(&lead.id, |r| r.status = RunStatus::Paused));
        assert!(is_busy_anyhow(&paused.unwrap_err()));
        assert!(start.elapsed() < BUSY_DEADLINE / 2);
    }

    #[test]
    fn the_cost_of_a_turn_is_counted_for_the_month_and_the_day_or_not_at_all() {
        let s = Store::open_in_memory().unwrap();
        s.conn.execute_batch("CREATE TRIGGER no_day BEFORE INSERT ON spend_day BEGIN SELECT RAISE(ABORT, 'fixture'); END").unwrap();
        assert!(s.add_spend("alpha", "claude", "opus", "", 1.5, 10).is_err());
        assert!(s.spend(&this_month()).unwrap().is_empty());
        s.conn.execute_batch("DROP TRIGGER no_day").unwrap();
        s.add_spend("alpha", "claude", "opus", "", 1.5, 10).unwrap();
        assert_eq!(s.spend(&this_month()).unwrap()[0].tokens, 10);
        assert_eq!(s.used_today().unwrap()[0].tokens, 10);
    }

    #[test]
    fn a_state_that_cannot_be_read_is_not_replaced_by_an_empty_one() {
        let mut s = Store::open_in_memory().unwrap();
        let team = team_with(&mut s, &[]);
        let lead = s.lead(&team.id).unwrap();
        s.update_runtime(&lead.id, |r| r.session_id = Some("kept".into())).unwrap();
        s.conn.execute("UPDATE runtime SET turns='broken'", []).unwrap();
        assert!(s.update_runtime(&lead.id, |r| r.activity = "Working".into()).is_err());
        s.conn.execute("UPDATE runtime SET turns=3", []).unwrap();
        let state = s.runtime(&lead.id);
        assert_eq!((state.session_id.as_deref(), state.turns), (Some("kept"), 3));
    }

    #[test]
    fn a_start_with_nothing_to_clean_up_does_not_wait_for_another_program() {
        let root = tempfile::tempdir().unwrap();
        let db = root.path().join("jarvis.db");
        let mut s = Store::open(&db).unwrap();
        let team = team_with(&mut s, &["dev"]);
        let lead = s.lead(&team.id).unwrap();
        s.update_runtime(&lead.id, |r| r.status = RunStatus::Paused).unwrap();
        let start = Instant::now();
        while_locked(&db, || {
            assert_eq!(s.reconcile_stale_runtimes(|_| false).unwrap(), 0);
            assert!(crate::org::sweep_indeterminate_runs(&s).unwrap().is_empty());
            assert_eq!(crate::org::expire_stale_decisions(&s, now_ms()).unwrap(), 0);
        });
        assert!(start.elapsed() < Duration::from_secs(5));
        s.update_runtime(&lead.id, |r| (r.status, r.pid) = (RunStatus::Working, Some(7))).unwrap();
        let question = s.create_permission(&team.id, "lead", "Bash", "{}").unwrap();
        assert_eq!(s.reconcile_stale_runtimes(|_| false).unwrap(), 1);
        assert_eq!((s.runtime(&lead.id).status, s.runtime(&lead.id).pid), (RunStatus::Offline, None));
        assert_eq!(s.permission(&question.id).unwrap().state, PermissionState::Expired);
        let left = s.create_permission(&team.id, "lead", "Bash", "{}").unwrap();
        assert_eq!(s.reconcile_stale_runtimes(|_| false).unwrap(), 0);
        assert_eq!(s.permission(&left.id).unwrap().state, PermissionState::Expired);
    }

    #[test]
    fn the_log_file_shrinks_again_after_a_large_write() {
        let root = tempfile::tempdir().unwrap();
        let db = root.path().join("jarvis.db");
        let s = Store::open(&db).unwrap();
        let size = || std::fs::metadata(root.path().join("jarvis.db-wal")).unwrap().len() as i64;
        s.write(|| (0..30).try_for_each(|n| s.set_meta(&format!("big:{n}"), &"x".repeat(1024 * 1024)))).unwrap();
        assert!(size() > WAL_LIMIT);
        s.conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(())).unwrap();
        s.set_meta("small", "1").unwrap();
        assert!(size() <= WAL_LIMIT, "{}", size());
    }

    #[test]
    fn messages_are_marked_together_or_not_at_all() {
        let mut s = Store::open_in_memory().unwrap();
        let team = team_with(&mut s, &[]);
        let lead = s.lead(&team.id).unwrap();
        let ids = ["First", "Second"].map(|text| s.send_owner_message(&team.id, "lead", text).unwrap().id);
        s.conn.execute_batch(&format!(
            "CREATE TRIGGER reject BEFORE UPDATE ON inbox WHEN NEW.message_id='{}' BEGIN SELECT RAISE(ABORT, 'fixture'); END", ids[1],
        )).unwrap();
        assert!(s.mark_delivered(&lead.id, &ids).is_err());
        assert_eq!(s.pending_inbox(&lead.id).unwrap().len(), 2);
        s.conn.execute_batch("DROP TRIGGER reject").unwrap();
        s.mark_delivered(&lead.id, &ids).unwrap();
        s.conn.execute_batch(&format!(
            "CREATE TRIGGER reject BEFORE UPDATE ON inbox WHEN NEW.message_id='{}' BEGIN SELECT RAISE(ABORT, 'fixture'); END", ids[1],
        )).unwrap();
        assert!(s.requeue(&lead.id, &ids).is_err());
        assert!(s.pending_inbox(&lead.id).unwrap().is_empty());
    }

    #[test]
    fn local_chat_rejects_busy_writer_and_rolls_back_partial_replies() {
        let root = tempfile::tempdir().unwrap();
        let db = root.path().join("jarvis.db");
        let mut s = Store::open(&db).unwrap();
        let team = team_with(&mut s, &["dev"]);
        let send = || crate::level0::try_answer_jarvis(&s, &[], &team.id, "Vad är klockan?");
        let owner = hold_write_lock(&db, 750);
        let start = Instant::now();
        let result = send();
        let elapsed = start.elapsed();
        owner.join().unwrap();
        println!("local reply with 750ms writer: {elapsed:?}");
        assert!(elapsed < Duration::from_millis(150));
        assert!(result.is_err());
        assert!(s.messages(&team.id, 10).unwrap().is_empty());
        s.conn().execute_batch("CREATE TRIGGER reject_reply BEFORE INSERT ON messages
            WHEN NEW.recipient='user' BEGIN SELECT RAISE(ABORT, 'fixture'); END").unwrap();
        assert!(send().is_err());
        assert!(s.messages(&team.id, 10).unwrap().is_empty());
        s.conn().execute_batch("DROP TRIGGER reject_reply").unwrap();
        assert!(send().unwrap().is_some());
        assert_eq!(s.messages(&team.id, 10).unwrap().len(),2);
    }

    #[test]
    fn opening_a_current_database_does_not_wait_for_an_unrelated_writer() {
        let root = tempfile::tempdir().unwrap();
        let db = root.path().join("jarvis.db");
        let s = Store::open(&db).unwrap();
        s.set_meta("ready", "yes").unwrap();
        let owner = hold_write_lock(&db, 750);
        let start = Instant::now();
        let reader = Store::open(&db).unwrap();
        assert_eq!(reader.get_meta("ready").as_deref(), Some("yes"));
        let elapsed = start.elapsed();
        owner.join().unwrap();
        println!("open existing WAL database with 750ms writer: {elapsed:?}");
        assert!(elapsed < Duration::from_millis(150));
    }

    #[test]
    fn every_connection_sets_the_busy_timeout() {
        let s = Store::open_in_memory().unwrap();
        let mem: i64 = s.conn.query_row("PRAGMA busy_timeout", [], |r| r.get(0)).unwrap();
        assert!(mem >= 10_000, "in-memory connection timeout was {mem}");
        let tmp = tempfile::tempdir().unwrap();
        let f = Store::open(&tmp.path().join("j.db")).unwrap();
        let file: i64 = f.conn.query_row("PRAGMA busy_timeout", [], |r| r.get(0)).unwrap();
        assert!(file >= 10_000, "file connection timeout was {file}");
    }

    #[test]
    fn message_write_waits_for_another_connection() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("jarvis.db");
        let mut s = Store::open(&db).unwrap();
        let t = team_with(&mut s, &["dev"]);

        let hold = hold_write_lock(&db, 150);
        let start = std::time::Instant::now();
        let msg = s.send_message(&t.id, "lead", "dev", "while locked").unwrap();
        let waited = start.elapsed();
        hold.join().unwrap();
        assert_eq!(msg.text, "while locked");
        assert!(waited >= std::time::Duration::from_millis(100), "send_message did not wait for the lock: {waited:?}");
    }

    #[test]
    fn board_write_waits_for_another_connection() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("jarvis.db");
        let mut s = Store::open(&db).unwrap();
        let t = team_with(&mut s, &["dev"]);
        let task = s.create_task(&t.id, "T", "", Some("dev"), "lead").unwrap();

        // The board write itself starts while the other connection holds the lock.
        let hold = hold_write_lock(&db, 150);
        let start = std::time::Instant::now();
        let comment = s.add_comment(&task.id, "lead", "while locked").unwrap();
        let waited = start.elapsed();
        hold.join().unwrap();
        assert_eq!(comment.text, "while locked");
        assert!(waited >= std::time::Duration::from_millis(100), "add_comment did not wait for the lock: {waited:?}");
        assert_eq!(s.comments(&task.id).unwrap().len(), 1);

        let hold = hold_write_lock(&db, 120);
        let created = s.create_task(&t.id, "Second", "", Some("dev"), "lead").unwrap();
        hold.join().unwrap();
        assert_eq!(created.number, 2);
    }

    #[test]
    fn writes_retry_when_the_busy_timeout_runs_out() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("jarvis.db");
        let mut s = Store::open(&db).unwrap();
        let t = team_with(&mut s, &["dev"]);
        let task = s.create_task(&t.id, "T", "", Some("dev"), "lead").unwrap();
        // Make SQLite give up almost at once, so only the retry loop can save these writes.
        s.conn.busy_timeout(std::time::Duration::from_millis(1)).unwrap();

        let hold = hold_write_lock(&db, 120);
        let msg = s.send_message(&t.id, "lead", "dev", "retried").unwrap();
        hold.join().unwrap();
        assert_eq!(msg.text, "retried");

        let hold = hold_write_lock(&db, 120);
        let comment = s.add_comment(&task.id, "lead", "retried note").unwrap();
        hold.join().unwrap();
        assert_eq!(comment.text, "retried note");

        let hold = hold_write_lock(&db, 120);
        let mut changed = task.clone();
        changed.status = TaskStatus::Review;
        s.update_task(&changed).unwrap();
        hold.join().unwrap();

        let hold = hold_write_lock(&db, 120);
        let created = s.create_task(&t.id, "Second", "", None, "lead").unwrap();
        hold.join().unwrap();
        assert_eq!(created.number, 2);

        let hold = hold_write_lock(&db, 120);
        s.set_task_status(&task.id, TaskStatus::Done).unwrap();
        hold.join().unwrap();
        let hold = hold_write_lock(&db, 120);
        let shown = s.post_display_message(&t.id, "lead", "user", "shown").unwrap();
        hold.join().unwrap();
        assert_eq!(shown.text, "shown");
        assert_eq!(s.task_by_number(&t.id, 1).unwrap().status, TaskStatus::Done);
    }

    #[test]
    fn a_click_gives_up_soon_and_patience_comes_back() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("jarvis.db");
        let mut s = Store::open(&db).unwrap();
        let t = team_with(&mut s, &["dev"]);
        let task = s.create_task(&t.id, "T", "", None, "lead").unwrap();
        assert_eq!(s.wait_at_most(Some(CLICK_WAIT)), None);
        let writer = Connection::open(&db).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        let start = std::time::Instant::now();
        // One write retries by itself and the other uses the timeout of the connection.
        assert!(is_busy_anyhow(&s.set_task_status(&task.id, TaskStatus::Done).unwrap_err()));
        assert!(is_busy_anyhow(&s.set_meta("probe", "1").unwrap_err()));
        assert!(start.elapsed() < std::time::Duration::from_secs(5), "a click waited: {:?}", start.elapsed());
        writer.execute_batch("ROLLBACK").unwrap();
        assert_eq!(s.wait_at_most(None), Some(CLICK_WAIT));
        assert_eq!(busy_timeout_of(&s.conn), BUSY_TIMEOUT);
        s.set_task_status(&task.id, TaskStatus::Done).unwrap();
    }

    #[test]
    fn retry_wait_is_bounded() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("jarvis.db");
        let s = Store::open(&db).unwrap();
        s.conn.busy_timeout(std::time::Duration::from_millis(30)).unwrap();
        let hold = hold_write_lock(&db, 600);
        let start = std::time::Instant::now();
        let r = s.retry_write_for(std::time::Duration::from_millis(120), || {
            s.conn.execute("INSERT OR REPLACE INTO meta(key,value) VALUES('probe','1')", [])?;
            Ok(())
        });
        let took = start.elapsed();
        hold.join().unwrap();
        assert!(r.is_err(), "a write past its deadline must return the busy error");
        assert!(took >= std::time::Duration::from_millis(100), "gave up early: {took:?}");
        assert!(took < std::time::Duration::from_millis(500), "unbounded wait: {took:?}");
    }

    #[test]
    fn concurrent_create_task_allocates_unique_numbers() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("jarvis.db");
        let mut s = Store::open(&db).unwrap();
        let t = team_with(&mut s, &["dev"]);
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));
        let handles: Vec<_> = (0..3usize)
            .map(|k| {
                let db = db.clone();
                let tid = t.id.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let s = Store::open(&db).unwrap();
                    barrier.wait();
                    (0..20)
                        .map(|i| s.create_task(&tid, &format!("T{k}-{i}"), "", None, "lead").unwrap().number)
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let mut all: Vec<i64> = handles.into_iter().flat_map(|h| h.join().unwrap()).collect();
        all.sort_unstable();
        assert_eq!(all, (1..=60).collect::<Vec<_>>(), "concurrent writers must not allocate the same task number");
    }

    #[test]
    fn migration_keeps_one_pre_upgrade_snapshot_including_committed_wal_rows() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("ägare's data.db");
        let before = Connection::open(&db).unwrap();
        before.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;
            CREATE TABLE legacy(text TEXT);
            INSERT INTO legacy(rowid,text) VALUES(9,'saved');").unwrap();
        let path = dir.path().join("ägare's data.db.pre-v1.bak");
        let store = Store::open(&db).unwrap();
        assert!(path.is_file(), "missing migration backup");
        let old = Connection::open(&path).unwrap();
        assert_eq!(old.query_row("SELECT text FROM legacy WHERE rowid=9",[],|r| r.get::<_,String>(0)).unwrap(),"saved");
        assert_eq!(old.query_row("SELECT count(*) FROM sqlite_schema WHERE name='teams'",[],|r| r.get::<_,i64>(0)).unwrap(),0);
        assert_eq!(old.query_row("PRAGMA user_version",[],|r| r.get::<_,i64>(0)).unwrap(),0);
        assert!(store.conn.query_row("PRAGMA user_version",[],|r| r.get::<_,i64>(0)).unwrap() >= 1);
        store.conn.execute("INSERT INTO legacy VALUES('later')", []).unwrap();
        drop(store);
        let _reopened = Store::open(&db).unwrap();
        assert_eq!(old.query_row("SELECT count(*) FROM legacy",[],|r| r.get::<_,i64>(0)).unwrap(),1);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().flatten()
            .filter(|e| e.path().extension().is_some_and(|s| s == "bak")).count(),1);
    }

    #[test]
    fn migration_refuses_future_schema_without_initializing_or_switching_journal() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("future.db");
        Connection::open(&db).unwrap().execute_batch("PRAGMA user_version=99999;").unwrap();
        let error = Store::open(&db).err().expect("newer databases must not be changed");
        assert!(format!("{error:#}").contains("nyare"),"{error:#}");
        let after = Connection::open(&db).unwrap();
        assert_eq!(after.query_row("SELECT count(*) FROM sqlite_schema",[],|r|r.get::<_,i64>(0)).unwrap(),0);
        assert_eq!(after.query_row("PRAGMA journal_mode",[],|r|r.get::<_,String>(0)).unwrap(),"delete");
    }

    #[test]
    fn migration_does_not_overwrite_prior_backups_or_change_a_database_on_backup_failure() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("session.db");
        Connection::open(&db).unwrap().execute("CREATE TABLE legacy(text TEXT)",[]).unwrap();
        let occupied = dir.path().join("session.db.pre-v1.bak");
        std::fs::create_dir(&occupied).unwrap();
        assert!(Store::open(&db).is_err());
        let check = Connection::open(&db).unwrap();
        assert_eq!(check.query_row("SELECT count(*) FROM sqlite_schema",[],|r|r.get::<_,i64>(0)).unwrap(),1);
        std::fs::remove_dir(&occupied).unwrap();
        std::fs::write(&occupied, b"preserve").unwrap();
        Store::open(&db).unwrap();
        assert_eq!(std::fs::read(occupied).unwrap(),b"preserve");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().flatten()
            .filter(|e| e.path().extension().is_some_and(|s| s == "bak")).count(),2);
    }

    #[test]
    fn startup_migration_clears_isolate_plugins_on_existing_teams() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("jarvis.db");
        let team_id = {
            let mut s = Store::open(&db).unwrap();
            let t = team_with(&mut s, &["dev"]);
            assert!(t.isolate_plugins);
            // Simulate a pre-migration database where the one-time flag was never written.
            s.conn.execute("DELETE FROM meta WHERE key='migrated_all_plugins_v1'", []).unwrap();
            t.id
        };
        let s = Store::open(&db).unwrap();
        assert!(!s.team(&team_id).unwrap().isolate_plugins, "existing isolated teams must be migrated to false");
        assert_eq!(s.get_meta("migrated_all_plugins_v1").as_deref(), Some("1"));
    }

    #[test]
    fn d1_two_claimers_only_one_wins() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("claim-race.db");
        let mut s = Store::open(&db).unwrap();
        let t = team_with(&mut s, &["dev1", "dev2"]);
        let task = s.create_task(&t.id, "Implement lock", "", None, "lead").unwrap();

        let s1 = Store::open(&db).unwrap();
        let s2 = Store::open(&db).unwrap();
        let tid = task.id.clone();
        let h1 = std::thread::spawn(move || s1.claim_task(&tid, "dev1", DEFAULT_CHECKOUT_STALE_MS).unwrap());
        let tid2 = task.id.clone();
        let h2 = std::thread::spawn(move || s2.claim_task(&tid2, "dev2", DEFAULT_CHECKOUT_STALE_MS).unwrap());

        let r1 = h1.join().unwrap();
        let r2 = h2.join().unwrap();
        let winners = [r1 == ClaimOutcome::Claimed, r2 == ClaimOutcome::Claimed]
            .into_iter()
            .filter(|b| *b)
            .count();
        let losers = [
            matches!(r1, ClaimOutcome::Busy { .. }),
            matches!(r2, ClaimOutcome::Busy { .. }),
        ]
        .into_iter()
        .filter(|b| *b)
        .count();
        assert_eq!(winners, 1, "r1={r1:?} r2={r2:?}");
        assert_eq!(losers, 1, "r1={r1:?} r2={r2:?}");
    }

    #[test]
    fn d1_stale_lock_adopted_only_without_live_runtime_and_logs_event() {
        let mut s = Store::open_in_memory().unwrap();
        let t = team_with(&mut s, &["dev1", "dev2"]);
        let dev1 = s.member_by_name(&t.id, "dev1").unwrap().unwrap();
        let task = s.create_task(&t.id, "Stale lock task", "", Some("dev1"), "lead").unwrap();

        assert_eq!(s.claim_task(&task.id, "dev1", 60_000).unwrap(), ClaimOutcome::Claimed);
        // Backdate checkout_at so lock is stale.
        let old = now_ms() - 120_000;
        s.conn
            .execute("UPDATE tasks SET checkout_at=?2 WHERE id=?1", params![task.id, old])
            .unwrap();

        // While dev1 works, or waits for the owner's answer, dev2 must NOT adopt the lock.
        for status in [RunStatus::Working, RunStatus::NeedsApproval] {
            s.update_runtime(&dev1.id, |r| r.status = status).unwrap();
            assert_eq!(
                s.claim_task(&task.id, "dev2", 60_000).unwrap(),
                ClaimOutcome::Busy { holder: "dev1".into() }
            );
        }

        // Once dev1 is offline, dev2 adopts the stale lock and logs task.checkout_adopted.
        s.update_runtime(&dev1.id, |r| r.status = RunStatus::Offline).unwrap();
        assert_eq!(
            s.claim_task(&task.id, "dev2", 60_000).unwrap(),
            ClaimOutcome::Adopted { previous_holder: "dev1".into() }
        );
        let updated = s.task_by_number(&t.id, task.number).unwrap();
        assert_eq!(updated.checkout_by.as_deref(), Some("dev2"));
        let events = crate::org::events_for_team(&s, &t.id, 10).unwrap();
        assert!(events.iter().any(|e| e.event_type == "task.checkout_adopted"));
    }

    #[test]
    fn d1_holder_releases_lock_on_done() {
        let mut s = Store::open_in_memory().unwrap();
        let t = team_with(&mut s, &["dev1", "dev2"]);
        let mut task = s.create_task(&t.id, "Finish me", "", Some("dev1"), "lead").unwrap();
        assert_eq!(s.claim_task(&task.id, "dev1", DEFAULT_CHECKOUT_STALE_MS).unwrap(), ClaimOutcome::Claimed);
        task.status = TaskStatus::Done;
        s.update_task(&task).unwrap();
        let after = s.task_by_number(&t.id, task.number).unwrap();
        assert!(after.checkout_by.is_none());
        assert!(after.checkout_at.is_none());
        // Another agent can now claim it if reopened.
        assert_eq!(s.claim_task(&task.id, "dev2", DEFAULT_CHECKOUT_STALE_MS).unwrap(), ClaimOutcome::Claimed);
    }

    #[test]
    fn d1_holder_releases_lock_on_review_so_reviewer_can_comment_and_claim() {
        let mut s = Store::open_in_memory().unwrap();
        let t = team_with(&mut s, &["dev1", "dev2"]);
        let mut task = s.create_task(&t.id, "Review me", "", Some("dev1"), "lead").unwrap();
        assert_eq!(s.claim_task(&task.id, "dev1", DEFAULT_CHECKOUT_STALE_MS).unwrap(), ClaimOutcome::Claimed);
        task.status = TaskStatus::Review;
        s.update_task_checked(&task, "dev1", true).unwrap();
        let after = s.task_by_number(&t.id, task.number).unwrap();
        assert_eq!(after.status, TaskStatus::Review);
        assert!(after.checkout_by.is_none(), "moving to review must release the checkout lock");
        assert!(after.checkout_at.is_none());
        // Another member (the reviewer) can now comment and claim the task.
        assert!(s.add_comment_checked(&task.id, task.number, "dev2", "Tittar på den nu").is_ok());
        assert_eq!(s.claim_task(&task.id, "dev2", DEFAULT_CHECKOUT_STALE_MS).unwrap(), ClaimOutcome::Claimed);
    }

    #[test]
    fn d1_set_task_status_to_review_releases_lock() {
        let mut s = Store::open_in_memory().unwrap();
        let t = team_with(&mut s, &["dev1", "dev2"]);
        let task = s.create_task(&t.id, "Board review", "", Some("dev1"), "lead").unwrap();
        assert_eq!(s.claim_task(&task.id, "dev1", DEFAULT_CHECKOUT_STALE_MS).unwrap(), ClaimOutcome::Claimed);
        // Only Review/Done release the checkout lock; moving to InProgress keeps it.
        s.set_task_status(&task.id, TaskStatus::InProgress).unwrap();
        let in_progress = s.task_by_number(&t.id, task.number).unwrap();
        assert_eq!(in_progress.status, TaskStatus::InProgress);
        assert_eq!(in_progress.checkout_by.as_deref(), Some("dev1"), "InProgress must keep the holder's checkout lock");
        assert!(in_progress.checkout_at.is_some());
        s.set_task_status(&task.id, TaskStatus::Review).unwrap();
        let after = s.task_by_number(&t.id, task.number).unwrap();
        assert_eq!(after.status, TaskStatus::Review);
        assert!(after.checkout_by.is_none(), "board move to review must release the checkout lock");
        assert!(after.checkout_at.is_none());
        assert_eq!(s.claim_task(&task.id, "dev2", DEFAULT_CHECKOUT_STALE_MS).unwrap(), ClaimOutcome::Claimed);
    }

    #[test]
    fn d1_reassign_releases_checkout_lock() {
        let mut s = Store::open_in_memory().unwrap();
        let t = team_with(&mut s, &["dev1", "dev2"]);
        let task = s.create_task(&t.id, "Reassign", "", Some("dev1"), "lead").unwrap();
        assert_eq!(s.claim_task(&task.id, "dev1", DEFAULT_CHECKOUT_STALE_MS).unwrap(), ClaimOutcome::Claimed);
        let mut moved = task.clone();
        moved.assignee = Some("dev2".into());
        s.update_task_checked(&moved, "dev1", true).unwrap();
        let after = s.task_by_number(&t.id, task.number).unwrap();
        assert!(after.checkout_by.is_none(), "reassign must release the checkout lock");
        assert!(after.checkout_at.is_none());
        assert!(s.add_comment_checked(&task.id, task.number, "dev2", "new owner").is_ok());

        // A lead can reassign a task held by someone else.
        let task2 = s.create_task(&t.id, "Reassign from lead", "", Some("dev1"), "lead").unwrap();
        assert_eq!(s.claim_task(&task2.id, "dev1", DEFAULT_CHECKOUT_STALE_MS).unwrap(), ClaimOutcome::Claimed);
        let mut moved2 = task2.clone();
        moved2.assignee = Some("dev2".into());
        s.update_task_checked(&moved2, "lead", false).unwrap();
        assert!(s.task_by_number(&t.id, task2.number).unwrap().checkout_by.is_none());

        // A non-lead non-holder cannot take a locked task by reassigning it.
        let task3 = s.create_task(&t.id, "Steal", "", Some("dev1"), "lead").unwrap();
        assert_eq!(s.claim_task(&task3.id, "dev1", DEFAULT_CHECKOUT_STALE_MS).unwrap(), ClaimOutcome::Claimed);
        let mut moved3 = task3.clone();
        moved3.assignee = Some("dev2".into());
        assert!(s.update_task_checked(&moved3, "dev2", true).is_err());

        // The direct update path (board dialog) also releases on reassign.
        let task4 = s.create_task(&t.id, "UI reassign", "", Some("dev1"), "lead").unwrap();
        assert_eq!(s.claim_task(&task4.id, "dev1", DEFAULT_CHECKOUT_STALE_MS).unwrap(), ClaimOutcome::Claimed);
        let mut moved4 = task4.clone();
        moved4.assignee = Some("dev2".into());
        s.update_task(&moved4).unwrap();
        assert!(s.task_by_number(&t.id, task4.number).unwrap().checkout_by.is_none());
    }

    #[test]
    fn d1_checked_update_and_comment_see_concurrent_claim_under_immediate_tx() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("checked-update.db");
        let mut s1 = Store::open(&db).unwrap();
        let t = team_with(&mut s1, &["dev1", "dev2"]);
        let mut stale_task = s1.create_task(&t.id, "Race task", "", None, "lead").unwrap();
        assert!(stale_task.checkout_by.is_none());

        // Another connection claims the task after s1 read `stale_task`.
        let s2 = Store::open(&db).unwrap();
        assert_eq!(
            s2.claim_task(&stale_task.id, "dev2", DEFAULT_CHECKOUT_STALE_MS).unwrap(),
            ClaimOutcome::Claimed
        );

        // s1 tries to update & comment using the stale Task snapshot: must be refused inside BEGIN IMMEDIATE.
        stale_task.status = TaskStatus::InProgress;
        assert!(s1.update_task_checked(&stale_task, "dev1", true).is_err());
        assert!(s1.add_comment_checked(&stale_task.id, stale_task.number, "dev1", "stale comment").is_err());

        let current = s1.task_by_number(&t.id, stale_task.number).unwrap();
        assert_eq!(current.status, TaskStatus::Todo);
        assert_eq!(current.checkout_by.as_deref(), Some("dev2"));
        assert!(s1.comments(&stale_task.id).unwrap().is_empty());
    }
}

/// Local date and time for agent-facing text, like 2026-12-16 09:41.
pub fn short_time(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default()
}
