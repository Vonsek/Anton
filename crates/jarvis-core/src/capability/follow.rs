//! Publish a single terminal result. Expensive repository reads happen before
//! the short transaction that records the outcome and the owner's message.
use crate::{
    assistant, delegation,
    model::{TaskStatus, USER},
    org, selfbuild, status,
    store::Store,
};
use anyhow::Result;
use rusqlite::{params, Transaction, TransactionBehavior};
use serde_json::json;

fn open_blocker(s: &Store, team: &str, task: &str) -> Result<bool> {
    Ok(s.conn().query_row(
        "SELECT EXISTS(SELECT 1 FROM org_blockers WHERE team_id=?1 AND task_id=?2 AND status='open')",
        params![team,task], |row| row.get(0))?)
}

pub(crate) fn due(s: &Store) -> Result<bool> {
    Ok(s.conn().query_row(
        "SELECT EXISTS(SELECT 1 FROM org_capability_requests WHERE notified IS NULL)",
        [],
        |row| row.get(0),
    )?)
}

pub(crate) fn check(s: &Store) -> Result<()> {
    let Some(team) = selfbuild::find_team(s)? else {
        return Ok(());
    };
    if !delegation::can_auto_start(s, &team.id)?
        || selfbuild::find_source(s).as_deref() != Some(std::path::Path::new(&team.project_path))
        || s.workspace(assistant::ID)?.is_none()
    {
        return Ok(());
    }
    let pending = {
        let mut query = s.conn().prepare(
            "SELECT task_id FROM org_capability_requests
             WHERE team_id=?1 AND notified IS NULL ORDER BY requested_at,task_id",
        )?;
        let rows = query.query_map([&team.id], |r| r.get::<_, String>(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for id in pending {
        let t = s.task(&id)?;
        if t.team_id != team.id {
            continue;
        }
        let blocked = open_blocker(s, &team.id, &id)?;
        let evidence = if blocked {
            None
        } else {
            if t.status != TaskStatus::Done || status::running_release_commit(s).is_none() {
                continue;
            }
            let Some(proof) = org::latest_runner_test(s, &team.id, Some(&id))?
                .filter(|v| v.status == org::VerificationStatus::Pass)
            else {
                continue;
            };
            let Some(info) = status::status_of(s, Some(&team.id), &format!("#{}", t.number))?
                .filter(|v| {
                    v.state == status::State::Active
                        && v.task_id.as_deref() == Some(id.as_str())
                        && v.tested_commit
                            .as_ref()
                            .is_some_and(|sha| sha.eq_ignore_ascii_case(&proof.commit_sha))
                })
            else {
                continue;
            };
            let Some(release) = info.release_commit else {
                continue;
            };
            Some((release, proof.id))
        };

        let tx = Transaction::new_unchecked(s.conn(), TransactionBehavior::Immediate)?;
        if !delegation::can_auto_start(s, &team.id)?
            || s.team(&team.id)?.project_path != team.project_path
            || open_blocker(s, &team.id, &id)? != blocked
        {
            continue;
        }
        let current = s.task(&id)?;
        if current.team_id != team.id
            || current.number != t.number
            || current.status != t.status
            || current.title != t.title
            || current.updated_at != t.updated_at
        {
            continue;
        }
        let outcome = if blocked { "blocked" } else { "active" };
        let mut payload = json!({"task_id": id, "outcome": outcome});
        if let Some((release, proof)) = evidence {
            if status::running_release_commit(s).as_deref() != Some(release.as_str())
                || !org::latest_runner_test(s, &team.id, Some(&id))?
                    .is_some_and(|v| v.id == proof && v.status == org::VerificationStatus::Pass)
            {
                continue;
            }
            // Keep the basis of this notification even after a rollback or retest.
            payload["release_commit"] = release.into();
            payload["result_id"] = proof.into();
        }
        if tx.execute(
            "UPDATE org_capability_requests SET notified=?3
             WHERE team_id=?1 AND task_id=?2 AND notified IS NULL",
            params![team.id, id, outcome],
        )? != 1
        {
            continue;
        }
        let title: String = t
            .title
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .take(90)
            .collect();
        let text = if blocked {
            format!("Funktionen ”{title}” är blockerad. Jag följer uppgiften #{} i utvecklingsprojektet.", t.number)
        } else {
            format!("Funktionen ”{title}” är testad och aktiv i den version du kör.")
        };
        s.post_display_message(&crate::threads::origin(s, &id)?, assistant::NAME, USER, &text)?;
        org::append_event(
            s,
            org::NewEvent::new("capability.notified", assistant::ID, &payload)
                .with_team(Some(team.id.clone())),
        )?;
        tx.commit()?;
    }
    Ok(())
}
