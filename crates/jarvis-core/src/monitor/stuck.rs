//! Recover only quiet work in launched projects created by Anton.
//! Leave a task with its owner on any sign of recent work or uncertain state.
//! This module does not run providers. The normal inbox, budget and quota gates
//! admit the next turn, just as for a handoff made by the project lead.
use super::*;
use crate::{adaptive, control, delegation};
use rusqlite::{params, Transaction, TransactionBehavior};

fn managed(s: &Store, team: &str) -> Result<bool> {
    Ok(team != crate::assistant::ID
        && s.get_meta(&format!("anton_managed:{team}")).as_deref() == Some("1")
        && delegation::can_auto_start(s, team)?)
}

pub(crate) fn check_team(
    s: &Store,
    team: &Team,
    now: i64,
    busy: impl Fn(&str) -> bool,
) -> Result<()> {
    if !managed(s, &team.id)? {
        return Ok(());
    }
    let cfg = MonitorConfig::at(now);
    let cutoff = now.saturating_sub(cfg.stuck_task_ms);
    let due = {
        let mut stmt = s.conn().prepare(
            "SELECT id FROM tasks WHERE team_id=?1 AND status='in_progress'
             AND checkout_by IS NULL AND updated_at<?2 AND assignee IS NOT NULL
             ORDER BY updated_at,id LIMIT 32",
        )?;
        let ids = stmt.query_map(params![team.id, cutoff], |r| r.get::<_, String>(0))?;
        ids.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for id in due {
        let task = s.task(&id)?;
        if task.team_id != team.id
            || task.status != TaskStatus::InProgress
            || task.updated_at >= cutoff
        {
            continue;
        }
        let mut report = TickReport {
            paused: false,
            actions: Vec::new(),
            blocked: None,
        };
        // Cheap early exit before taking a write lock, then check every condition again.
        if current_owner(s, &task, cutoff, &busy)?.is_none() {
            continue;
        }
        handle(
            s,
            &StoreActions,
            &cfg,
            team,
            &task,
            &mut report,
            Some(&busy),
        )?;
        if !report.actions.is_empty() {
            break;
        }
    }
    Ok(())
}

fn available(s: &Store, member: &Member, busy: &dyn Fn(&str) -> bool) -> Result<bool> {
    if busy(&member.id) || control::state(s, &member.id)? != "active" {
        return Ok(false);
    }
    // Freshly created members have no runtime until first launch. A live or indeterminate turn blocks reassignment.
    Ok(s.conn().query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM runtime WHERE member_id=?1 AND (pid IS NOT NULL OR status NOT IN ('idle','offline')))
         AND NOT EXISTS(SELECT 1 FROM inbox WHERE member_id=?1 AND delivered_at IS NULL)
         AND NOT EXISTS(SELECT 1 FROM permissions WHERE team_id=?2 AND member=?3 AND state='pending')
         AND NOT EXISTS(SELECT 1 FROM org_runs WHERE team_id=?2 AND member=?3
                        AND (status='running' OR (status='indeterminate' AND started_at=(SELECT MAX(started_at) FROM org_runs WHERE team_id=?2 AND member=?3))))",
        params![member.id,member.team_id,member.name],|r|r.get(0))?)
}

fn current_owner(
    s: &Store,
    t: &Task,
    cutoff: i64,
    busy: &dyn Fn(&str) -> bool,
) -> Result<Option<Member>> {
    if t.checkout_by.is_some()
        || t.checkout_at.is_some_and(|at| at >= cutoff)
        || t.updated_at >= cutoff
    {
        return Ok(None);
    }
    let Some(name) = &t.assignee else {
        return Ok(None);
    };
    let Some(owner) = s.member_by_name(&t.team_id, name)? else {
        return Ok(None);
    };
    if owner.is_lead || owner.name.eq_ignore_ascii_case("reviewer") || !available(s, &owner, busy)?
    {
        return Ok(None);
    }
    // Once the lead has been asked to resolve this assignment, do not
    // simultaneously give the same task to an apparently free worker after restart.
    let marker = format!("{}:{}", owner.id, t.updated_at);
    let blocked: bool = s.conn().query_row(
        "SELECT EXISTS(SELECT 1 FROM meta WHERE key=?1 AND value=?2)",
        params![format!("monitor:blocked:{}", t.id), marker],
        |r| r.get(0),
    )?;
    if blocked {
        return Ok(None);
    }
    let recent:bool=s.conn().query_row(
        "SELECT EXISTS(SELECT 1 FROM task_comments WHERE task_id=?1 AND created_at>=?2)
          OR EXISTS(SELECT 1 FROM messages WHERE team_id=?3 AND created_at>=?2
                    AND (sender=?4 COLLATE NOCASE OR recipient=?4 COLLATE NOCASE))
          OR EXISTS(SELECT 1 FROM org_runs WHERE task_id=?1
                    AND (started_at>=?2 OR ended_at>=?2 OR status='running'))
          OR EXISTS(SELECT 1 FROM org_verified_results WHERE team_id=?3 AND task_id=?1 AND verified_at>=?2)",
        params![t.id,cutoff,t.team_id,owner.name],|r|r.get(0))?;
    Ok((!recent).then_some(owner))
}

fn spare(
    s: &Store,
    team: &Team,
    owner: &Member,
    coding: bool,
    busy: &dyn Fn(&str) -> bool,
) -> Result<Option<Member>> {
    let mut members = s.members(&team.id)?;
    members.sort_by_key(|m| (m.position, m.name.to_ascii_lowercase()));
    for candidate in members {
        if candidate.is_lead
            || candidate.id == owner.id
            || candidate.name.eq_ignore_ascii_case("reviewer")
            || candidate.provider != owner.provider
            || candidate.model != owner.model
            || !super::provider_allowed_for_team(&team.name, candidate.provider)
            || (coding
                && (candidate.provider != Provider::OpenCode || candidate.model != adaptive::FLASH))
            || !available(s, &candidate, busy)?
        {
            continue;
        }
        let occupied:bool=s.conn().query_row(
            "SELECT EXISTS(SELECT 1 FROM tasks WHERE team_id=?1 AND
             ((status='in_progress' AND assignee=?2 COLLATE NOCASE) OR checkout_by=?2 COLLATE NOCASE))",
            params![team.id,candidate.name],|r|r.get(0))?;
        if !occupied {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

fn notify(s: &Store, member: &Member, text: &str) -> Result<()> {
    let msg = s.post_display_message(&member.team_id, ACTOR, &member.name, text)?;
    s.conn().execute(
        "INSERT INTO inbox(message_id,member_id,delivered_at) VALUES(?1,?2,NULL)",
        params![msg.id, member.id],
    )?;
    Ok(())
}

/// A handoff is one database operation. No worker can see the new assignment
/// without a corresponding inbox row, a lead notice and a recorded decision.
pub(super) fn handle(
    s: &Store,
    provider: &dyn HealProvider,
    cfg: &MonitorConfig,
    team: &Team,
    before: &Task,
    report: &mut TickReport,
    live: Option<&dyn Fn(&str) -> bool>,
) -> Result<()> {
    let cutoff = cfg.now_ms.saturating_sub(cfg.stuck_task_ms);
    if before.status != TaskStatus::InProgress || before.updated_at >= cutoff {
        return Ok(());
    }
    let tx = Transaction::new_unchecked(s.conn(), TransactionBehavior::Immediate)?;
    let team = &s.team(&team.id)?;
    if !delegation::can_auto_start(s, &team.id)? || (live.is_some() && !managed(s, &team.id)?) {
        return Ok(());
    }
    let busy = live.unwrap_or(&|_| false);
    let task = s.task(&before.id)?;
    if task.team_id != team.id
        || task.status != TaskStatus::InProgress
        || task.updated_at != before.updated_at
        || task.assignee != before.assignee
    {
        return Ok(());
    }
    let Some(owner) = current_owner(s, &task, cutoff, busy)? else {
        return Ok(());
    };
    let lead = s.lead(&team.id)?;
    if control::state(s, &lead.id)? != "active" {
        return Ok(());
    }
    let issue = format!("stuck:{}", task.id);
    let mut state = load_state(s)?;
    prune_history(&mut state, cfg);
    if !can_act(&state, cfg, &issue) {
        return Ok(());
    }
    let n = task.number;
    let attempts = state.issues.get(&issue).map_or(0, Vec::len);
    let spare = if owner.worktree {
        None
    } else {
        spare(s, team, &owner, adaptive::managed(&lead.prompt), busy)?
    };
    let (kind, event, detail, verified) = if let Some(next) = spare {
        let mut t = task.clone();
        t.assignee = Some(next.name.clone());
        s.update_task(&t)?;
        notify(s,&next,&format!("Resume #{n} from {}. Read the task, previous work, comments and changes first. Do not repeat completed actions. Report progress to {}.",owner.name,lead.name))?;
        let detail = format!(
            "Reassigned #{n} from {} to {} after {} minutes without recorded activity.",
            owner.name,
            next.name,
            cfg.stuck_task_ms / 60_000
        );
        notify(s, &lead, &detail)?;
        let verified = provider.verify_task_moving(s, &task, &next.name);
        (
            ActionKind::TaskReassigned,
            "monitor.task_reassigned",
            detail,
            verified,
        )
    } else {
        // Only one notice per unchanged task, also across process restarts.
        let key = format!("monitor:blocked:{}", task.id);
        let marker = format!("{}:{}", owner.id, task.updated_at);
        if live.is_none() {
            return Ok(());
        }
        let detail=format!("No automatic handoff for #{n} assigned to {}. Check existing work and available specialists before resuming.",owner.name);
        notify(s, &lead, &detail)?;
        s.set_meta(&key, &marker)?;
        (
            ActionKind::TaskBlocked,
            "monitor.task_blocked",
            detail,
            false,
        )
    };
    record_action(
        s,
        &mut state,
        cfg,
        team,
        report,
        kind,
        event,
        Some(owner.name),
        Some(task.id),
        Some(n),
        detail,
        verified,
        issue,
        attempts + 1,
    )?;
    tx.commit()?;
    Ok(())
}
