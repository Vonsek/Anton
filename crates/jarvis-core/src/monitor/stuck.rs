//! Recover only quiet work in launched projects created by Anton.
//! Leave a task with its owner on any sign of recent work or uncertain state.
//! This module does not run providers. The normal inbox, budget and quota gates
//! admit the next turn, just as for a handoff made by the project lead.
mod follow_up;

use super::*;
use crate::model::{Member, TaskStatus};
use crate::{adaptive, control, delegation};
use rusqlite::{params, Transaction, TransactionBehavior};

/// A local commit outside Anton may not be in the run ledger. Only probe Git
/// after an actionable candidate exists, once per project, without a DB lock.
fn recent_project_work(team: &Team, cutoff: i64) -> Result<bool> {
    let dir = std::path::Path::new(&team.project_path);
    anyhow::ensure!(dir.is_dir(), "Project folder is unavailable");
    match std::fs::symlink_metadata(dir.join(".git")) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
        Ok(_) => {}
    }
    let stamp = crate::storage::git_text(
        dir,
        &["--no-lazy-fetch", "log", "-1", "--no-show-signature", "--format=%ct", "HEAD", "--"],
    )?;
    // Commit dates have one-second resolution. Treat the whole boundary
    // second as recent rather than transferring work slightly too early.
    Ok(stamp.parse::<i64>()? >= cutoff.div_euclid(1_000))
}

fn managed(s: &Store, team: &str) -> Result<bool> {
    Ok(!crate::assistant::is_direct(team)
        && s.get_meta(&format!("anton_managed:{team}")).as_deref() == Some("1")
        && delegation::can_auto_start(s, team)?)
}

/// Keep the key from the bounded query, even when a task changes while it is inspected.
pub(crate) struct Cursor {
    at: i64,
    id: String,
}

pub(crate) fn check_team(
    s: &Store,
    team: &Team,
    now: i64,
    cursor: &mut Option<Cursor>,
    busy: impl Fn(&str) -> bool,
) -> Result<()> {
    let previous = cursor.take();
    if !managed(s, &team.id)? {
        return Ok(());
    }
    let Some(threshold) = crate::prefs::Prefs::recovery_threshold(s)? else {
        return Ok(());
    };
    let cfg = MonitorConfig {
        stuck_task_ms: threshold,
        ..MonitorConfig::at(now)
    };
    follow_up::check(s, &team.id, &cfg)?;
    let cutoff = now.saturating_sub(cfg.stuck_task_ms);
    let due = {
        let (at, id) = previous.as_ref().map_or((i64::MIN, ""), |c| (c.at, c.id.as_str()));
        let mut stmt = s.conn().prepare(
            "SELECT id, updated_at FROM tasks WHERE team_id=?1 AND status='in_progress'
             AND checkout_by IS NULL AND updated_at<?2 AND assignee IS NOT NULL
             AND (updated_at,id)>(?3,?4) ORDER BY updated_at,id LIMIT 32",
        )?;
        let rows = stmt.query_map(params![team.id, cutoff, at, id], |r| {
            Ok(Cursor { id: r.get(0)?, at: r.get(1)? })
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let count = due.len();
    let mut checked_project = false;
    for (index, row) in due.into_iter().enumerate() {
        let task = s.task(&row.id)?;
        // Advance over recent comments and busy members as well as successful
        // handoffs. A short last page wraps on the next scheduled check.
        if index + 1 < count || count == 32 {
            *cursor = Some(row);
        } else {
            *cursor = None;
        }
        if task.team_id != team.id
            || task.status != TaskStatus::InProgress
            || task.updated_at >= cutoff
        {
            continue;
        }
        let mut report = TickReport::default();
        // Cheap early exit before taking a write lock, then check every condition again.
        if current_owner(s, &task, cutoff, &busy)?.is_none() {
            continue;
        }
        if !checked_project {
            if recent_project_work(team, cutoff)? {
                return Ok(());
            }
            checked_project = true;
        }
        handle(
            s,
            &cfg,
            team,
            &task,
            &mut report,
            &busy,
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

#[test]
fn coding_staffing_skips_advisers_during_stalled_work_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("test.db")).unwrap();
    delegation::delegate(&mut store, "Product", "Build", Some(&["developer".into()])).unwrap();
    let team = store.team_by_name("Product").unwrap().unwrap();
    let owner = store.member_by_name(&team.id, "developer").unwrap().unwrap();
    let mut adviser = Member::new(&team.id, "adviser-1", false);
    adviser.provider = crate::model::Provider::OpenCode;
    adviser.model = adaptive::FLASH.into();
    adviser.prompt = "[advice-only] Accessibility".into();
    store.add_member(&adviser).unwrap();
    assert!(spare(&store, &team, &owner, &|_| false).unwrap().is_none());

    let mut worker = Member::new(&team.id, "backup", false);
    worker.provider = crate::model::Provider::OpenCode;
    worker.model = adaptive::FLASH.into();
    store.add_member(&worker).unwrap();
    let selected = spare(&store, &team, &owner, &|_| false).unwrap().unwrap();
    assert_eq!(selected.id, worker.id);

    // A coding team without OpenCode has developers at another service.
    let mut owner = owner;
    for member in [&mut owner, &mut worker] {
        member.provider = crate::model::Provider::Codex;
        member.model = "fixture".into();
        store.update_member(member).unwrap();
    }
    assert_eq!(spare(&store, &team, &owner, &|_| false).unwrap().unwrap().id, worker.id);
}

fn spare(
    s: &Store,
    team: &Team,
    owner: &Member,
    busy: &dyn Fn(&str) -> bool,
) -> Result<Option<Member>> {
    let mut members = s.members(&team.id)?;
    members.sort_by_key(|m| (m.position, m.name.to_ascii_lowercase()));
    for candidate in members {
        if candidate.is_lead
            || candidate.id == owner.id
            || candidate.name.eq_ignore_ascii_case("reviewer")
            || delegation::advice_only(&candidate)
            || candidate.provider != owner.provider
            || candidate.model != owner.model
            || !adaptive::service_allowed(&team.name, &team.project_path, candidate.provider)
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
fn handle(
    s: &Store,
    cfg: &MonitorConfig,
    team: &Team,
    before: &Task,
    report: &mut TickReport,
    busy: &dyn Fn(&str) -> bool,
) -> Result<()> {
    let cutoff = cfg.now_ms.saturating_sub(cfg.stuck_task_ms);
    if before.status != TaskStatus::InProgress || before.updated_at >= cutoff {
        return Ok(());
    }
    let tx = Transaction::new_unchecked(s.conn(), TransactionBehavior::Immediate)?;
    let current = s.team(&team.id)?;
    if current.project_path != team.project_path {
        return Ok(());
    }
    let team = &current;
    if !managed(s, &team.id)? || crate::prefs::Prefs::recovery_threshold(s)? != Some(cfg.stuck_task_ms) {
        return Ok(());
    }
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
        spare(s, team, &owner, busy)?
    };
    let (kind, event, detail) = if let Some(next) = spare {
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
        follow_up::remember(s, &task, &next)?;
        (
            ActionKind::TaskReassigned,
            "monitor.task_reassigned",
            detail,
        )
    } else {
        // Only one notice per unchanged task, also across process restarts.
        let key = format!("monitor:blocked:{}", task.id);
        let marker = format!("{}:{}", owner.id, task.updated_at);
        let detail=format!("No automatic handoff for #{n} assigned to {}. Check existing work and available specialists before resuming.",owner.name);
        notify(s, &lead, &detail)?;
        s.set_meta(&key, &marker)?;
        (
            ActionKind::TaskBlocked,
            "monitor.task_blocked",
            detail,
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
        // The board has changed. `follow_up` confirms later that somebody works.
        false,
        issue,
        attempts + 1,
    )?;
    tx.commit()?;
    Ok(())
}

/// Holds the member that lost the task to an error.
fn moved_key(task: &str) -> String {
    format!("monitor:moved:{task}")
}

/// Tasks that somebody else got while the member stood still, for the turn that goes on.
pub(crate) fn moved_note(s: &Store, member: &Member) -> Result<String> {
    let mut note = String::new();
    for task in s.tasks(&member.team_id)? {
        let Some(owner) = task.assignee.as_deref().filter(|name| !name.eq_ignore_ascii_case(&member.name)) else { continue };
        if s.get_meta(&moved_key(&task.id)).as_deref() == Some(member.id.as_str()) {
            note.push_str(&format!("\n#{} now belongs to {owner}. Do not continue it.", task.number));
        }
    }
    Ok(note)
}

/// A member stopped with an error that it cannot get past. Its started tasks go to a free member with
/// the same model, once per task, and the lead hears about everything that needs a new owner.
/// `shared`: the error would stop the other members too, so only the lead is asked.
pub(crate) fn hand_over(
    s: &Store,
    team: &Team,
    member: &Member,
    shared: bool,
    why: &str,
    busy: &dyn Fn(&str) -> bool,
) -> Result<()> {
    let tx = Transaction::new_unchecked(s.conn(), TransactionBehavior::Immediate)?;
    if s.runtime(&member.id).status != RunStatus::Error {
        return Ok(());
    }
    let lead = s.lead(&team.id)?;
    // Moving work follows the same rules as for quiet work: only in Anton's own projects, not when
    // the owner turned it off, and within the hourly limit.
    let cfg = MonitorConfig::at(crate::model::now_ms());
    let may_move = !shared && managed(s, &team.id)? && crate::prefs::Prefs::recovery_threshold(s)?.is_some();
    let mut state = load_state(s)?;
    prune_history(&mut state, &cfg);
    let mut report = TickReport::default();
    let mut lines = vec![format!(
        "{} stopped with an error and cannot continue by itself: {}. The owner has been told.",
        member.name,
        crate::supervisor::one_line(why, 200)
    )];
    let mine = |name: &Option<String>| name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(&member.name));
    for task in s.tasks(&team.id)? {
        if !mine(&task.assignee) || task.status == TaskStatus::Done || task.status == TaskStatus::Review {
            continue;
        }
        // Somebody else already works on it.
        if task.checkout_by.is_some() && !mine(&task.checkout_by) {
            continue;
        }
        let n = task.number;
        let moved = moved_key(&task.id);
        let issue = format!("stuck:{}", task.id);
        // A separate checkout can hold work that nobody else sees.
        let next = if !may_move || member.worktree || task.status != TaskStatus::InProgress || s.get_meta(&moved).is_some()
            || !can_act(&state, &cfg, &issue) {
            None
        } else {
            spare(s, team, member, busy)?
        };
        if mine(&task.checkout_by) {
            s.release_task_checkout(&task.id, &member.name)?;
        }
        let Some(next) = next else {
            lines.push(format!("#{n} needs a new owner. Check what is already done before anyone continues."));
            continue;
        };
        let mut t = s.task(&task.id)?;
        t.assignee = Some(next.name.clone());
        s.update_task(&t)?;
        s.set_meta(&moved, &member.id)?;
        s.add_comment(&task.id, ACTOR, &format!("Moved from {} to {} after an error.", member.name, next.name))?;
        notify(s, &next, &format!(
            "Resume #{n} from {}, who stopped with an error. Read the task, previous work, comments and changes first. \
             Do not repeat completed actions. Report progress to {}.", member.name, lead.name))?;
        // The member may be started again later. A guarded retry already checks the state first.
        if s.held_inputs(&member.id)?.is_empty() {
            notify(s, member, &format!("#{n} now belongs to {}. Do not continue it.", next.name))?;
        }
        follow_up::remember(s, &task, &next)?;
        let attempt = state.issues.get(&issue).map_or(0, Vec::len) + 1;
        record_action(s, &mut state, &cfg, team, &mut report, ActionKind::TaskReassigned, "monitor.task_reassigned",
            Some(member.name.clone()), Some(task.id.clone()), Some(n),
            format!("Reassigned #{n} from {} to {} after an error.", member.name, next.name),
            // `follow_up` confirms later that somebody works.
            false, issue, attempt)?;
        lines.push(format!("#{n} now belongs to {}.", next.name));
    }
    if control::state(s, &lead.id)? == "active" {
        notify(s, &lead, &lines.join("\n"))?;
    }
    let payload = serde_json::json!({ "member": member.name, "detail": lines.join("\n") });
    org::append_event(s, NewEvent::new("orchestration.recovery_failed", ACTOR, &payload).with_team(Some(team.id.clone())))?;
    tx.commit()?;
    Ok(())
}
