//! A reassignment only proves that the board changed. Confirm later activity
//! by the assigned person on that exact task, even across a restart.
use super::*;

#[derive(Serialize, Deserialize)]
struct Handoff {
    member_id: String,
    name: String,
    number: i64,
    at: i64,
    last_comment: i64,
    last_run: i64,
}

type Waiting = BTreeMap<String, Handoff>;

fn key(team: &str) -> String {
    format!("monitor:handoffs:{team}")
}

fn waiting(s: &Store, team: &str) -> Result<Waiting> {
    let json: Option<String> = s
        .conn()
        .query_row("SELECT value FROM meta WHERE key=?1", [key(team)], |row| {
            row.get(0)
        })
        .optional()?;
    match json {
        Some(json) => Ok(serde_json::from_str(&json)?),
        None => Ok(Waiting::new()),
    }
}

pub(super) fn remember(s: &Store, task: &Task, member: &Member) -> Result<()> {
    let mut list = waiting(s, &task.team_id)?;
    let (last_comment, last_run) = s.conn().query_row(
        "SELECT COALESCE((SELECT MAX(rowid) FROM task_comments),0),
                COALESCE((SELECT MAX(rowid) FROM org_runs),0)",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    list.insert(
        task.id.clone(),
        Handoff {
            member_id: member.id.clone(),
            name: member.name.clone(),
            number: task.number,
            at: crate::model::now_ms(),
            last_comment,
            last_run,
        },
    );
    s.set_meta(&key(&task.team_id), &serde_json::to_string(&list)?)
}

struct Outcome {
    evidence: &'static str,
    progress: bool,
    block: Option<i64>,
}

fn inspect(
    s: &Store,
    team: &str,
    task: &str,
    h: &Handoff,
    cfg: &MonitorConfig,
) -> Result<Option<Outcome>> {
    let updated: Option<i64> = s
        .conn()
        .query_row(
            "SELECT t.updated_at FROM tasks t JOIN members m ON m.team_id=t.team_id
            AND m.id=?3 AND m.name=t.assignee COLLATE NOCASE
         WHERE t.team_id=?1 AND t.id=?2 AND m.name=?4 COLLATE NOCASE",
            params![team, task, h.member_id, h.name],
            |r| r.get(0),
        )
        .optional()?;
    let Some(updated) = updated else {
        return Ok(Some(Outcome {
            evidence: "superseded",
            progress: false,
            block: None,
        }));
    };
    let (comment, change): (bool, bool) = s.conn().query_row(
        "SELECT EXISTS(SELECT 1 FROM task_comments WHERE task_id=?1 AND author=?2 COLLATE NOCASE
                        AND created_at>=?3 AND rowid>?4 AND length(trim(text))>0),
                EXISTS(SELECT 1 FROM org_runs WHERE task_id=?1 AND member=?2 COLLATE NOCASE
                        AND team_id=?6 AND started_at>=?3 AND rowid>?5 AND status='completed'
                        AND exit_code=0 AND head_before<>head_after AND length(head_after)>0)",
        params![task, h.name, h.at, h.last_comment, h.last_run, team],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if comment || change {
        let evidence = if change { "commit" } else { "comment" };
        return Ok(Some(Outcome {
            evidence,
            progress: true,
            block: None,
        }));
    }
    // Git did not answer in time after this turn. There can be a commit, so its end gives more time, and in all
    // at most as much again.
    let unknown: Option<i64> = s.conn().query_row(
        "SELECT MAX(ended_at) FROM org_runs WHERE task_id=?1 AND member=?2 COLLATE NOCASE AND team_id=?3
         AND rowid>?4 AND status='completed' AND exit_code=0 AND length(head_before)>0
         AND COALESCE(length(head_after),0)=0",
        params![task, h.name, team, h.last_run],
        |row| row.get(0),
    )?;
    let since = unknown.unwrap_or(h.at).clamp(h.at, h.at.saturating_add(cfg.stuck_task_ms.max(0)));
    Ok(
        (cfg.now_ms.saturating_sub(since) >= cfg.stuck_task_ms).then_some(Outcome {
            evidence: "timeout",
            progress: false,
            block: Some(updated),
        }),
    )
}

pub(super) fn check(s: &Store, team: &str, cfg: &MonitorConfig) -> Result<()> {
    let pending = waiting(s, team)?;
    let mut ready = Vec::new();
    for (task, h) in &pending {
        if inspect(s, team, task, h, cfg)?.is_some() {
            ready.push(task);
        }
    }
    if ready.is_empty() {
        return Ok(());
    }

    let tx = Transaction::new_unchecked(s.conn(), TransactionBehavior::Immediate)?;
    if !managed(s, team)? || crate::prefs::Prefs::recovery_threshold(s)? != Some(cfg.stuck_task_ms)
    {
        return Ok(());
    }
    let mut list = waiting(s, team)?;
    for task in ready {
        let Some(h) = list.get(task) else { continue };
        let Some(result) = inspect(s, team, task, h, cfg)? else {
            continue;
        };
        if let Some(updated) = result.block {
            // A second blind transfer can bounce the task back to its first
            // owner. Leave the existing assignment intact until it changes.
            s.set_meta(
                &format!("monitor:blocked:{task}"),
                &format!("{}:{updated}", h.member_id),
            )?;
        }
        let event = if result.progress {
            "monitor.task_progress"
        } else {
            "monitor.task_unconfirmed"
        };
        let payload = serde_json::json!({
            "task_id": task, "task_number": h.number, "member": h.name,
            "member_id": h.member_id, "handoff_at": h.at,
            "verified": result.progress, "evidence": result.evidence,
        });
        org::append_event(
            s,
            NewEvent::new(event, ACTOR, &payload).with_team(Some(team.to_owned())),
        )?;
        list.remove(task);
    }
    s.set_meta(&key(team), &serde_json::to_string(&list)?)?;
    tx.commit()?;
    Ok(())
}
