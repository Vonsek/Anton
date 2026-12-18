//! Anton's monitoring and bounded self-healing loop (task #74, epic #68).
//!
//! Rule-based, no model calls. One [`tick`] does three things on the supervisor tick:
//! 1. a member whose runtime status is `Error` is restarted once; if it fails again the next
//!    model in the same provider (and allowed for the team) is pinned and tried; if that fails
//!    too the member is paused and the owner gets one short Swedish line;
//! 2. an abandoned task checkout lock (task reassigned, or holder idle/error/offline for more
//!    than 30 minutes) is released;
//! 3. a stuck `in_progress` task (no activity for more than N hours) is reassigned to another
//!    non-lead member of the same team.
//!
//! Every action is verified, audited in `org_events` with actor `anton`, and bounded: at most
//! 3 attempts per issue per hour and at most 30 actions per hour. `Pausa Anton` (meta key
//! [`ANTON_PAUSED_KEY`]) and owner stops always win. The loop only changes rows through
//! [`Store`] and Anton's own provider hooks: it never touches files, worktrees or external
//! processes and never deletes anything.
//!
//! Some prerequisites from the #67/#69 designs (member `state`, the orchestration MCP tools and
//! the status-source read model) are still being built; see `HealProvider` for the seam where
//! the supervisor/Anton tools plug in.

use crate::model::{Member, Provider, RunStatus, Task, TaskStatus, Team, USER};
use crate::org::{self, NewEvent};
use crate::store::Store;
use anyhow::{anyhow, Result};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// Meta key with the persisted attempt/action timestamps (survives a restart).
pub const MONITOR_STATE_KEY: &str = "anton_monitor_state_v1";
/// Meta key for the owner's "Pausa Anton" kill switch ("1" = paused).
pub const ANTON_PAUSED_KEY: &str = "anton_paused";
pub const ACTOR: &str = "anton";

pub const HOUR_MS: i64 = 60 * 60 * 1000;
pub const DEFAULT_LOCK_IDLE_MS: i64 = 30 * 60 * 1000;
pub const DEFAULT_STUCK_TASK_MS: i64 = 4 * HOUR_MS;
pub const DEFAULT_MAX_ATTEMPTS_PER_ISSUE_HOUR: usize = 3;
pub const DEFAULT_MAX_ACTIONS_PER_HOUR: usize = 30;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MonitorConfig {
    pub now_ms: i64,
    pub lock_idle_ms: i64,
    pub stuck_task_ms: i64,
    pub max_attempts_per_issue_per_hour: usize,
    pub max_actions_per_hour: usize,
}

impl MonitorConfig {
    pub fn at(now_ms: i64) -> Self {
        Self {
            now_ms,
            lock_idle_ms: DEFAULT_LOCK_IDLE_MS,
            stuck_task_ms: DEFAULT_STUCK_TASK_MS,
            max_attempts_per_issue_per_hour: DEFAULT_MAX_ATTEMPTS_PER_ISSUE_HOUR,
            max_actions_per_hour: DEFAULT_MAX_ACTIONS_PER_HOUR,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct MonitorState {
    #[serde(default)]
    issues: BTreeMap<String, Vec<i64>>,
    #[serde(default)]
    actions: Vec<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    MemberRestarted,
    RetryQueued,
    ModelSwitched,
    MemberPaused,
    LockReleased,
    TaskReassigned,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MonitorAction {
    pub kind: ActionKind,
    pub team_id: String,
    pub team_name: String,
    pub member: Option<String>,
    pub task_id: Option<String>,
    pub task_number: Option<i64>,
    pub detail: String,
    /// Result of the post-action verification (running / paused / lock free / task moving).
    pub verified: bool,
    pub attempt: usize,
    pub issue_key: String,
    pub audit_event: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TickReport {
    pub paused: bool,
    pub actions: Vec<MonitorAction>,
    /// Set when the loop refused to act (e.g. corrupt state); fail-closed.
    pub blocked: Option<String>,
}

/// What the loop can ask Anton's own actor layer to do. Production wires this to the supervisor
/// and the orchestration tools (start/stop/notify); tests use a fake provider.
pub trait HealProvider {
    /// Start/restart one of Anton's own members under the normal start path (session rules #23,
    /// team/machine limits, D3/run brake and owner stops apply inside). Returns Ok(started).
    fn restart_member(&mut self, store: &mut Store, team: &Team, member: &Member) -> Result<bool>;
    /// Post-action verification: is the member really running (or queued to run)?
    fn verify_running(&mut self, store: &Store, member: &Member) -> bool;
    /// Pause a member after repeated failures. Must never release an owner stop.
    fn pause_member(&mut self, store: &mut Store, team: &Team, member: &Member, reason: &str) -> Result<()>;
    /// Tell the owner one short Swedish line.
    fn notify_owner(&mut self, store: &mut Store, text: &str) -> Result<()>;
    /// Post-action verification: is the task checkout lock free again?
    fn verify_lock_free(&self, store: &Store, task: &Task) -> bool;
    /// Post-action verification: is the task moving with the new assignee?
    fn verify_task_moving(&self, store: &Store, task: &Task, new_assignee: &str) -> bool;
}

/// Best-effort production adapter for the pieces already in main: it only writes store rows
/// (runtime, messages, logs) and never touches processes or files. The supervisor tick and the
/// Anton role/kill switches should wrap this once #69/#64/#67 code lands.
#[derive(Debug, Default)]
pub struct StoreActions;

impl HealProvider for StoreActions {
    fn restart_member(&mut self, store: &mut Store, team: &Team, member: &Member) -> Result<bool> {
        store.update_runtime(&member.id, |r| {
            r.status = RunStatus::Idle;
            r.last_error = None;
            r.activity = "Nystartad av Anton efter fel".into();
        })?;
        store.send_message(
            &team.id,
            ACTOR,
            &member.name,
            "Anton startade om dig efter ett fel. Fortsätt där du var.",
        )?;
        Ok(true)
    }

    fn verify_running(&mut self, store: &Store, member: &Member) -> bool {
        let rt = store.runtime(&member.id);
        let active = !matches!(rt.status, RunStatus::Error | RunStatus::Paused | RunStatus::Offline);
        let queued = store.pending_inbox(&member.id).map(|v| !v.is_empty()).unwrap_or(false);
        active && (rt.status.is_busy() || queued)
    }

    fn pause_member(&mut self, store: &mut Store, team: &Team, member: &Member, reason: &str) -> Result<()> {
        store.update_runtime(&member.id, |r| {
            r.status = RunStatus::Paused;
            r.pid = None;
            r.activity = format!("Pausad av Anton: {}", crate::supervisor::one_line(reason, 120));
        })?;
        let _ = store.add_log(&team.id, ACTOR, crate::model::LogKind::System, &format!("Pausade {} efter upprepade fel", member.name));
        Ok(())
    }

    fn notify_owner(&mut self, store: &mut Store, text: &str) -> Result<()> {
        if let Some(team) = store.team_by_name(crate::selfbuild::TEAM_NAME)? {
            store.send_message(&team.id, ACTOR, USER, text)?;
        } else {
            store.add_log("system", ACTOR, crate::model::LogKind::System, text)?;
        }
        Ok(())
    }

    fn verify_lock_free(&self, store: &Store, task: &Task) -> bool {
        store.task(&task.id).map(|t| t.checkout_by.is_none()).unwrap_or(false)
    }

    fn verify_task_moving(&self, store: &Store, task: &Task, new_assignee: &str) -> bool {
        store
            .task(&task.id)
            .map(|t| t.assignee.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(new_assignee)))
            .unwrap_or(false)
    }
}

/// True when the owner pressed "Pausa Anton". Read directly so a DB error fails closed.
pub fn anton_paused(store: &Store) -> Result<bool> {
    let value: Option<String> = store
        .conn()
        .query_row("SELECT value FROM meta WHERE key=?1", [ANTON_PAUSED_KEY], |r| r.get(0))
        .optional()?;
    Ok(value
        .as_deref()
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
        .unwrap_or(false))
}

/// Sets or clears the owner's kill switch. Only the owner UI should call this.
pub fn set_anton_paused(store: &Store, paused: bool) -> Result<()> {
    store.set_meta(ANTON_PAUSED_KEY, if paused { "1" } else { "0" })
}

/// Next model tier in the same provider that the team is allowed to use.
/// `None` when the member is already on the strongest tier or the provider is forbidden for
/// the team (QA-A1 never gets Claude).
pub fn next_model_for(team_name: &str, provider: Provider, current: &str) -> Option<String> {
    if !provider_allowed_for_team(team_name, provider) {
        return None;
    }
    let cur = current.trim();
    match provider {
        Provider::Claude => claude_next(cur),
        Provider::Codex => ladder_next(&["gpt-6.3-mini", "gpt-6.3", "gpt-6.3-astra"], cur),
        Provider::Antigravity => ladder_next(
            &["gemini-4-neon-low","gemini-4-neon-medium","gemini-4-neon-high","gemini-4-neon-xhigh"],
            crate::adaptive::neon_id(cur, crate::model::Effort::Default),
        ),
        Provider::OpenCode => None,
    }
}

#[test]
fn adaptive_go_healing_never_falls_back_to_direct_billing() {
    assert_eq!(next_model_for("team", Provider::OpenCode, "opencode-go/deepseek-v4.1-flash"), None);
    assert_eq!(next_model_for("team", Provider::OpenCode, "opencode-go/deepseek-v4-pro"), None);
}

fn provider_allowed_for_team(team_name: &str, provider: Provider) -> bool {
    let t = team_name.trim().to_ascii_lowercase();
    if provider == Provider::Claude && (t == "qa-a1" || t.starts_with("qa-a1") || t.contains("qa-a1")) {
        return false;
    }
    true
}

fn ladder_next(ladder: &[&str], current: &str) -> Option<String> {
    let idx = ladder.iter().position(|m| m.eq_ignore_ascii_case(current))?;
    ladder.get(idx + 1).map(|s| s.to_string())
}

fn claude_next(current: &str) -> Option<String> {
    let lower = current.to_ascii_lowercase();
    let full = lower.starts_with("claude-");
    let next = if lower.contains("haiku") {
        "sonnet"
    } else if lower.contains("sonnet") {
        "opus"
    } else {
        return None;
    };
    Some(if full { format!("claude-{next}-5-5") } else { next.to_string() })
}

/// Runs one monitoring pass. Returns the verified actions taken; never panics on bad state.
pub fn tick(store: &mut Store, provider: &mut dyn HealProvider, cfg: &MonitorConfig) -> Result<TickReport> {
    if anton_paused(store)? {
        return Ok(TickReport { paused: true, actions: vec![], blocked: None });
    }
    let mut state = match load_state(store) {
        Ok(s) => s,
        Err(e) => {
            return Ok(TickReport { paused: false, actions: vec![], blocked: Some(e.to_string()) });
        }
    };
    prune_history(&mut state, cfg);
    let mut report = TickReport { paused: false, actions: vec![], blocked: None };
    let mut teams = store.teams()?;
    teams.sort_by(|a, b| {
        a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()).then_with(|| a.id.cmp(&b.id))
    });

    for team in &teams {
        let members = store.members(&team.id)?;
        let mut sorted = members;
        sorted.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
        for member in &sorted {
            handle_error_member(store, provider, cfg, &mut state, team, member, &mut report)?;
        }
    }
    for team in &teams {
        for task in store.tasks(&team.id)? {
            handle_abandoned_lock(store, provider, cfg, &mut state, team, &task, &mut report)?;
        }
    }
    for team in &teams {
        for task in store.tasks(&team.id)? {
            handle_stuck_task(store, provider, cfg, &mut state, team, &task, &mut report)?;
        }
    }
    Ok(report)
}

fn prune_history(state: &mut MonitorState, cfg: &MonitorConfig) {
    let cutoff = cfg.now_ms.saturating_sub(HOUR_MS);
    for stamps in state.issues.values_mut() {
        stamps.retain(|t| *t >= cutoff);
    }
    state.issues.retain(|_, stamps| !stamps.is_empty());
    state.actions.retain(|t| *t >= cutoff);
}

fn batch_key(m: &Member, ids: &[String]) -> Result<String> {
    Ok(short_hash(&serde_json::to_string(&(&m.id, m.provider, &m.model, &m.account_id, ids))?))
}

/// Only a rejected request without tool use or output may opt in.
pub(crate) fn mark_overload(s: &Store, team: &str, m: &Member, ids: &[String]) -> Result<()> {
    if s.get_meta(&format!("anton_managed:{team}")).as_deref() == Some("1") {
        let marker = format!("{}:{}", s.runtime(&m.id).updated_at, batch_key(m, ids)?);
        s.set_meta(&format!("anton_retry:{}", m.id), &marker)?;
    }
    Ok(())
}

pub(crate) fn retry_due(s: &Store, team: &Team, m: &Member, inbox: &[crate::model::Message]) -> Result<bool> {
    let rt = s.runtime(&m.id);
    let cfg = MonitorConfig::at(crate::model::now_ms());
    if rt.status != RunStatus::Error || rt.last_error.as_deref() != Some("model overloaded")
        || !(2_000..600_000).contains(&cfg.now_ms.saturating_sub(rt.updated_at)) {
        return Ok(false);
    }
    let ids: Vec<_> = inbox.iter().map(|message| message.id.clone()).collect();
    let batch = batch_key(m, &ids)?;
    let key = format!("anton_retry:{}", m.id);
    let marker = format!("{}:{batch}", rt.updated_at);
    if s.get_meta(&key).as_ref() != Some(&marker) || anton_paused(s)? {
        return Ok(false);
    }
    let tx = rusqlite::Transaction::new_unchecked(s.conn(), rusqlite::TransactionBehavior::Immediate)?;
    if anton_paused(s)? || crate::delegation::is_owner_stopped(s, &team.id)
        || crate::control::state(s, &m.id)? != "active"
        || s.runtime(&m.id).updated_at != rt.updated_at
        || tx.execute("DELETE FROM meta WHERE key=?1 AND value=?2", [&key, &marker])? != 1 {
        return Ok(false);
    }
    let issue = format!("overload:{batch}");
    let mut state = load_state(s)?;
    prune_history(&mut state, &cfg);
    if state.issues.contains_key(&issue) || !can_act(&state, &cfg, &issue) {
        tx.commit()?;
        return Ok(false);
    }
    let mut report = TickReport { paused: false, actions: vec![], blocked: None };
    record_action(s, &mut state, &cfg, team, &mut report, ActionKind::RetryQueued, "anton.retry_queued",
        Some(m.name.clone()), None, None, "Modellen är överbelastad. Ett omtag med samma modell.".into(),
        false, issue, 1)?;
    tx.commit()?;
    Ok(true)
}

fn load_state(store: &Store) -> Result<MonitorState> {
    let value: Option<String> = store
        .conn()
        .query_row("SELECT value FROM meta WHERE key=?1", [MONITOR_STATE_KEY], |r| r.get(0))
        .optional()?;
    match value {
        None => Ok(MonitorState::default()),
        Some(text) => serde_json::from_str(&text).map_err(|e| anyhow!("anton monitor state is corrupt: {e}")),
    }
}

fn can_act(state: &MonitorState, cfg: &MonitorConfig, issue_key: &str) -> bool {
    let attempts = state.issues.get(issue_key).map_or(0, Vec::len);
    attempts < cfg.max_attempts_per_issue_per_hour && state.actions.len() < cfg.max_actions_per_hour
}

fn short_hash(text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(16);
    for b in &digest[..8] {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn record_action(
    store: &Store,
    state: &mut MonitorState,
    cfg: &MonitorConfig,
    team: &Team,
    report: &mut TickReport,
    kind: ActionKind,
    audit_event: &str,
    member: Option<String>,
    task_id: Option<String>,
    task_number: Option<i64>,
    detail: String,
    verified: bool,
    issue_key: String,
    attempt: usize,
) -> Result<()> {
    let action = MonitorAction {
        kind,
        team_id: team.id.clone(),
        team_name: team.name.clone(),
        member,
        task_id,
        task_number,
        detail,
        verified,
        attempt,
        issue_key: issue_key.clone(),
        audit_event: audit_event.to_string(),
    };
    state.issues.entry(issue_key).or_default().push(cfg.now_ms);
    state.actions.push(cfg.now_ms);
    store.set_meta(MONITOR_STATE_KEY, &serde_json::to_string(state)?)?;
    let payload = serde_json::json!({
        "action": kind,
        "team_id": action.team_id,
        "team_name": action.team_name,
        "member": action.member,
        "task_id": action.task_id,
        "task_number": action.task_number,
        "detail": action.detail,
        "verified": action.verified,
        "attempt": action.attempt,
        "issue_key": action.issue_key,
    });
    org::append_event(
        store,
        NewEvent::new(audit_event, ACTOR, &payload).with_team(Some(team.id.clone())),
    )?;
    report.actions.push(action);
    Ok(())
}

fn handle_error_member(
    store: &mut Store,
    provider: &mut dyn HealProvider,
    cfg: &MonitorConfig,
    state: &mut MonitorState,
    team: &Team,
    member: &Member,
    report: &mut TickReport,
) -> Result<()> {
    let rt = store.runtime(&member.id);
    if rt.status != RunStatus::Error {
        return Ok(());
    }
    // Owner stops (Paused) never match here; unknown/missing states are not Error either.
    let why = rt.last_error.clone().unwrap_or_default();
    let issue = format!("member:{}:{}:{}", team.id, member.id, short_hash(&format!("{}|{}", member.provider.as_str(), why)));
    let attempts = state.issues.get(&issue).map_or(0, Vec::len);
    if !can_act(state, cfg, &issue) {
        return Ok(());
    }
    match attempts {
        0 => {
            // First failure: restart once with the same configuration.
            let (verified, detail) = match provider.restart_member(store, team, member) {
                Ok(started) => {
                    let ok = started && provider.verify_running(store, member);
                    (ok, format!("startade om {} i {} efter fel", member.name, team.name))
                }
                Err(e) => (false, format!("kunde inte starta om {} i {}: {e}", member.name, team.name)),
            };
            record_action(
                store,
                state,
                cfg,
                team,
                report,
                ActionKind::MemberRestarted,
                "orchestration.recovered",
                Some(member.name.clone()),
                None,
                None,
                detail,
                verified,
                issue,
                attempts + 1,
            )?;
        }
        1 => {
            // Second failure: switch to the next allowed model in the same provider and pin it.
            if let Some(next) = next_model_for(&team.name, member.provider, &member.model) {
                let mut updated = member.clone();
                updated.model = next.clone();
                store.update_member(&updated)?;
                let (verified, detail) = match provider.restart_member(store, team, &updated) {
                    Ok(started) => {
                        let ok = started && provider.verify_running(store, &updated);
                        (ok, format!("bytade modell {} -> {} för {} och startade om", member.model, next, member.name))
                    }
                    Err(e) => (false, format!("kunde inte starta om {} med {}: {e}", member.name, next)),
                };
                record_action(
                    store,
                    state,
                    cfg,
                    team,
                    report,
                    ActionKind::ModelSwitched,
                    "orchestration.model_switched",
                    Some(member.name.clone()),
                    None,
                    None,
                    detail,
                    verified,
                    issue,
                    attempts + 1,
                )?;
            } else {
                pause_and_notify(store, provider, cfg, state, team, member, report, issue, attempts + 1)?;
            }
        }
        _ => {
            // Third failure (or no next model was possible): pause and tell the owner once.
            pause_and_notify(store, provider, cfg, state, team, member, report, issue, attempts + 1)?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn pause_and_notify(
    store: &mut Store,
    provider: &mut dyn HealProvider,
    cfg: &MonitorConfig,
    state: &mut MonitorState,
    team: &Team,
    member: &Member,
    report: &mut TickReport,
    issue: String,
    attempt: usize,
) -> Result<()> {
    let why = store.runtime(&member.id).last_error.unwrap_or_default();
    let pause = provider.pause_member(store, team, member, &why);
    let paused = pause.is_ok()
        && matches!(store.runtime(&member.id).status, RunStatus::Paused | RunStatus::Offline);
    let line = format!(
        "{} i {} pausades efter upprepade fel: {}",
        member.name,
        team.name,
        crate::supervisor::one_line(&why, 120)
    );
    let notified = provider.notify_owner(store, &line);
    let detail = match (&pause, &notified) {
        (Err(e), _) => format!("kunde inte pausa {}: {e}", member.name),
        (Ok(()), Err(e)) => format!("pausade {} men kunde inte meddela ägaren: {e}", member.name),
        (Ok(()), Ok(())) => line,
    };
    let verified = paused && notified.is_ok();
    record_action(
        store,
        state,
        cfg,
        team,
        report,
        ActionKind::MemberPaused,
        "orchestration.recovery_failed",
        Some(member.name.clone()),
        None,
        None,
        detail,
        verified,
        issue,
        attempt,
    )
}

/// Consider one old checkout at a time. Never reassign work or spawn a turn here.
pub(crate) fn release_inactive_checkout(
    s: &Store,
    team: &Team,
    now: i64,
    running: impl Fn(&str) -> bool,
) -> Result<()> {
    if s.get_meta(&format!("anton_managed:{}", team.id)).as_deref() != Some("1")
        || anton_paused(s)? || crate::delegation::is_owner_stopped(s, &team.id) {
        return Ok(());
    }
    let cfg = MonitorConfig::at(now);
    let cutoff = now.saturating_sub(cfg.lock_idle_ms);
    let mut query = s.conn().prepare(
        "SELECT t.id, m.id FROM tasks t JOIN members m ON m.team_id=t.team_id
            AND lower(m.name)=lower(t.checkout_by)
         JOIN runtime r ON r.member_id=m.id
         WHERE t.team_id=?1 AND t.checkout_at<?2 AND t.updated_at<?2
            AND r.updated_at<?2 AND r.pid IS NULL AND r.status IN ('idle','offline')
            AND NOT EXISTS (SELECT 1 FROM inbox WHERE member_id=m.id AND delivered_at IS NULL)
         ORDER BY t.checkout_at LIMIT 32"
    )?;
    let candidates = query.query_map(rusqlite::params![team.id,cutoff], |row| {
        Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?))
    })?.collect::<rusqlite::Result<Vec<_>>>()?;
    for (task_id, member_id) in candidates {
        if running(&member_id) || crate::control::state(s, &member_id)? != "active" {
            continue;
        }
        let tx = rusqlite::Transaction::new_unchecked(s.conn(), rusqlite::TransactionBehavior::Immediate)?;
        let task = s.task(&task_id)?;
        let member = s.member(&member_id)?;
        let rt = s.runtime(&member_id);
        if !task.checkout_by.as_deref().is_some_and(|name| name.eq_ignore_ascii_case(&member.name))
            || task.checkout_at.is_none_or(|at| at >= cutoff) || task.updated_at >= cutoff
            || !matches!(rt.status, RunStatus::Idle | RunStatus::Offline) || rt.pid.is_some()
            || rt.updated_at >= cutoff
            || crate::control::state(s, &member_id)? != "active"
            || !s.pending_inbox(&member_id)?.is_empty()
            || s.pending_permissions(Some(&team.id))?.iter().any(|p| p.member.eq_ignore_ascii_case(&member.name))
            || anton_paused(s)? || crate::delegation::is_owner_stopped(s, &team.id) {
            continue;
        }
        let mut state = load_state(s)?;
        prune_history(&mut state, &cfg);
        let mut report = TickReport { paused: false, actions: vec![], blocked: None };
        handle_abandoned_lock(s, &mut StoreActions, &cfg, &mut state, team, &task, &mut report)?;
        tx.commit()?;
        if !report.actions.is_empty() {
            break;
        }
    }
    Ok(())
}

fn handle_abandoned_lock(
    store: &Store,
    provider: &mut dyn HealProvider,
    cfg: &MonitorConfig,
    state: &mut MonitorState,
    team: &Team,
    task: &Task,
    report: &mut TickReport,
) -> Result<()> {
    let (Some(holder), Some(at)) = (task.checkout_by.clone(), task.checkout_at) else {
        return Ok(());
    };
    let issue = format!("lock:{}:{}", task.id, holder.to_ascii_lowercase());
    if !can_act(state, cfg, &issue) {
        return Ok(());
    }
    let holder_member = store.member_by_name(&team.id, &holder)?;
    let holder_status = holder_member
        .as_ref()
        .map(|m| store.runtime(&m.id).status)
        .unwrap_or(RunStatus::Offline);
    let reassigned = match task.assignee.as_deref() {
        Some(assignee) => !assignee.eq_ignore_ascii_case(&holder),
        None => true,
    };
    let inactive = matches!(holder_status, RunStatus::Idle | RunStatus::Error | RunStatus::Offline)
        && cfg.now_ms.saturating_sub(at) > cfg.lock_idle_ms;
    if !(reassigned || inactive) {
        return Ok(());
    }
    let reason = if reassigned {
        "uppgiften är omtilldelad".to_string()
    } else {
        format!("innehavaren {} var inaktiv i mer än {} min", holder, cfg.lock_idle_ms / 60_000)
    };
    let attempts = state.issues.get(&issue).map_or(0, Vec::len);
    let released = store.release_task_checkout(&task.id, &holder);
    let verified = match &released {
        Ok(true) => provider.verify_lock_free(store, task),
        _ => false,
    };
    let detail = match &released {
        Ok(true) => format!("släppte låset på uppgift #{} ({})", task.number, reason),
        Ok(false) => format!("låset på uppgift #{} var redan fritt", task.number),
        Err(e) => format!("kunde inte släppa låset på uppgift #{}: {e}", task.number),
    };
    record_action(
        store,
        state,
        cfg,
        team,
        report,
        ActionKind::LockReleased,
        "monitor.lock_released",
        Some(holder),
        Some(task.id.clone()),
        Some(task.number),
        detail,
        verified,
        issue,
        attempts + 1,
    )
}

fn handle_stuck_task(
    store: &mut Store,
    provider: &mut dyn HealProvider,
    cfg: &MonitorConfig,
    state: &mut MonitorState,
    team: &Team,
    task: &Task,
    report: &mut TickReport,
) -> Result<()> {
    if task.status != TaskStatus::InProgress {
        return Ok(());
    }
    let last_comment = store
        .comments(&task.id)?
        .into_iter()
        .map(|c| c.created_at)
        .max()
        .unwrap_or(0);
    let last_activity = task.updated_at.max(task.checkout_at.unwrap_or(0)).max(last_comment);
    if cfg.now_ms.saturating_sub(last_activity) <= cfg.stuck_task_ms {
        return Ok(());
    }
    // A task with an active checkout holder is moving; do not take it away.
    if let Some(holder) = &task.checkout_by {
        if let Some(m) = store.member_by_name(&team.id, holder)? {
            if store.runtime(&m.id).status.is_busy() {
                return Ok(());
            }
        }
    }
    let issue = format!("stuck:{}", task.id);
    if !can_act(state, cfg, &issue) {
        return Ok(());
    }
    let current = task.assignee.clone().unwrap_or_default();
    let members = store.members(&team.id)?;
    let tasks = store.tasks(&team.id)?;
    let mut candidates: Vec<(usize, String)> = members
        .into_iter()
        .filter(|m| {
            !m.is_lead
                && !m.name.eq_ignore_ascii_case(&current)
                && !matches!(store.runtime(&m.id).status, RunStatus::Paused | RunStatus::Error)
        })
        .map(|m| {
            let load = tasks
                .iter()
                .filter(|t| {
                    t.status == TaskStatus::InProgress
                        && t.assignee.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(&m.name))
                })
                .count();
            (load, m.name)
        })
        .collect();
    candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.to_ascii_lowercase().cmp(&b.1.to_ascii_lowercase())));
    let Some((_, new_assignee)) = candidates.into_iter().next() else {
        return Ok(());
    };
    let attempts = state.issues.get(&issue).map_or(0, Vec::len);
    if let Some(holder) = &task.checkout_by {
        let _ = store.release_task_checkout(&task.id, holder);
    }
    let mut updated = task.clone();
    updated.assignee = Some(new_assignee.clone());
    let updated_ok = store.update_task(&updated);
    let verified = updated_ok.is_ok() && provider.verify_task_moving(store, task, &new_assignee);
    if updated_ok.is_ok() {
        let _ = store.send_message(
            &team.id,
            ACTOR,
            &new_assignee,
            &format!("Anton tilldelade dig uppgift #{}: {}", task.number, task.title),
        );
    }
    let detail = match updated_ok {
        Ok(()) => format!(
            "tilldelade uppgift #{} från {} till {} (ingen aktivitet på {} min)",
            task.number,
            if current.is_empty() { "ingen" } else { current.as_str() },
            new_assignee,
            cfg.stuck_task_ms / 60_000
        ),
        Err(e) => format!("kunde inte tilldela om uppgift #{}: {e}", task.number),
    };
    record_action(
        store,
        state,
        cfg,
        team,
        report,
        ActionKind::TaskReassigned,
        "monitor.task_reassigned",
        if current.is_empty() { None } else { Some(current) },
        Some(task.id.clone()),
        Some(task.number),
        detail,
        verified,
        issue,
        attempts + 1,
    )
}
