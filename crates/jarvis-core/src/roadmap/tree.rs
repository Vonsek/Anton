//! Only the primary, local goal is eligible for a worker's prompt. A roadmap
//! can still report shared progress across multiple independent projects.
use super::{Milestone, Plan, Roadmap, Step};
use crate::{model::new_id, store::Store};
use anyhow::{ensure, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct GoalSummary {
    pub id: String,
    pub parent_id: Option<String>,
    pub owner: String,
    pub level: i64,
    pub title: String,
    pub status: String,
    pub done: i64,
    pub total: i64,
}

pub(crate) fn open(store: &Store) -> Result<Vec<GoalSummary>> {
    let mut query = store.conn().prepare(
        "SELECT g.id,g.parent_id,g.owner,g.level,g.title,g.status,p.done,p.total
         FROM org_goals g JOIN org_goal_progress p ON p.goal_id=g.id
         WHERE p.done < p.total ORDER BY g.owner,g.level,g.position",
    )?;
    let rows = query.query_map([], |r| {
        Ok(GoalSummary {
            id: r.get(0)?,
            parent_id: r.get(1)?,
            owner: r.get(2)?,
            level: r.get(3)?,
            title: r.get(4)?,
            status: r.get(5)?,
            done: r.get(6)?,
            total: r.get(7)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

// Caller owns the transaction. Replacing a plan cannot leave half a tree.
pub(super) fn write(db: &Connection, plan: &Plan) -> Result<()> {
    let owner = &plan.team;
    let watched: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM org_goal_watch w JOIN org_goals g ON g.id=w.goal_id WHERE g.owner=?1)",
        [owner], |r| r.get(0))?;
    let reviewed = db.prepare("SELECT r.task_id FROM org_goal_reviews r JOIN org_goals g ON g.id=r.goal_id WHERE g.owner=?1")?
        .query_map([owner], |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
    db.execute("DELETE FROM org_goals WHERE owner=?1 AND level=0", [owner])?;
    let root = new_id();
    db.execute(
        "INSERT INTO org_goals(id,owner,level,position,title) VALUES(?1,?2,0,0,?3)",
        params![root, owner, plan.title],
    )?;
    if watched {
        // The owner asked to follow the project's goal, not one version of its plan.
        db.execute("INSERT INTO org_goal_watch(goal_id) VALUES(?1)", [&root])?;
        for task in reviewed {
            db.execute("INSERT INTO org_goal_reviews(goal_id,task_id) VALUES(?1,?2)", [&root, &task])?;
        }
    }
    let mut stage = db.prepare(
        "INSERT INTO org_goals(id,owner,parent_id,level,position,title,acceptance)
                              VALUES(?1,?2,?3,1,?4,?5,?6)",
    )?;
    let mut attach = db.prepare(
        "INSERT INTO org_goal_tasks(goal_id,task_id,team_id,number,position)
                               VALUES(?1,?2,?3,?4,?5)",
    )?;
    for (index, milestone) in (0_i64..).zip(&plan.milestones) {
        let id = new_id();
        stage.execute(params![
            id,
            owner,
            root,
            index,
            milestone.title,
            milestone.acceptance
        ])?;
        for (position, link) in (0_i64..).zip(&milestone.tasks) {
            attach.execute(params![id, link.id, link.team, link.number, position])?;
        }
    }
    // Every new stage has at least one link. Stop at the first missing or
    // unfinished task instead of grouping every project's tasks under the lock.
    db.execute(
        "UPDATE org_goals SET status='done' WHERE owner=?1 AND NOT EXISTS (
            SELECT 1 FROM org_goal_members link
            LEFT JOIN tasks t ON t.id=link.task_id AND t.team_id=link.team_id AND t.number=link.number
            WHERE link.goal_id=org_goals.id AND t.status IS NOT 'done'
        )",
        [owner],
    )?;
    db.execute(
        "DELETE FROM meta WHERE key=?1",
        [format!("goal_import_error:{owner}")],
    )?;
    Ok(())
}

pub(crate) fn import_legacy(db: &Connection) -> Result<()> {
    let mut plans = db.prepare(
        "SELECT t.id,m.value FROM teams t JOIN meta m ON m.key='roadmap:v1:'||t.id
        WHERE NOT EXISTS (SELECT 1 FROM org_goals g WHERE g.owner=t.id)",
    )?;
    let saved = plans
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, raw) in saved {
        let parsed = (|| -> Result<Plan> {
            let plan: Plan = serde_json::from_str(&raw)?;
            ensure!(
                plan.team == id && (1..=24).contains(&plan.milestones.len()),
                "Malformed legacy roadmap"
            );
            let mut ids = HashSet::new();
            for stage in &plan.milestones {
                ensure!(!stage.tasks.is_empty(), "Empty legacy milestone");
                for link in &stage.tasks {
                    ensure!(
                        !link.id.is_empty() && ids.insert(&link.id) && ids.len() <= 200,
                        "Unknown or duplicate legacy task identity"
                    );
                }
            }
            Ok(plan)
        })();
        match parsed {
            Ok(plan) => write(db, &plan)?,
            Err(error) => {
                // Keep the original value untouched. Never guess a task by a reused number.
                db.execute(
                    "INSERT OR REPLACE INTO meta(key,value) VALUES(?1,?2)",
                    params![format!("goal_import_error:{id}"), error.to_string()],
                )?;
            }
        }
    }
    Ok(())
}

pub(crate) fn worker_line(store: &Store, team: &str, member: &str) -> Result<Option<String>> {
    let found = store
        .conn()
        .query_row(
            "SELECT parent.title,stage.title FROM tasks t
        JOIN org_goals stage ON stage.id=t.goal_id AND stage.owner=t.team_id
        JOIN org_goals parent ON parent.id=stage.parent_id
        WHERE t.team_id=?1 AND t.status<>'done'
          AND COALESCE(t.checkout_by,t.assignee)=?2 COLLATE NOCASE
        ORDER BY (t.checkout_by IS NOT NULL) DESC,(t.status='in_progress') DESC,t.number LIMIT 1",
            [team, member],
            |r| Ok([r.get::<_, String>(0)?, r.get::<_, String>(1)?]),
        )
        .optional()?;
    let Some(titles) = found else { return Ok(None) };
    let clean = titles.map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "));
    let mut parts = clean.map(|s| {
        s.chars()
            .filter(|c| !c.is_control())
            .take(120)
            .collect::<String>()
    });
    loop {
        let line = format!("Goal data (quoted): {}", serde_json::to_string(&parts)?);
        if line.chars().count() <= 200 {
            return Ok(Some(line));
        }
        let i = usize::from(parts[1].chars().count() > parts[0].chars().count());
        parts[i].pop();
    }
}

pub(super) fn read(store: &Store, owner: &str) -> Result<Option<Roadmap>> {
    let running = crate::status::running_release_commit(store);
    let mut query=store.conn().prepare(
        "SELECT root.title,g.id,g.title,g.acceptance,l.number,p.name,t.title,
                COALESCE(t.checkout_by,t.assignee),t.status,p.project_path,
                (SELECT tested_revision FROM org_task_test WHERE task_id=t.id AND team_id=t.team_id),
                l.task_id
         FROM org_goals root JOIN org_goals g ON g.owner=root.owner AND g.level=1 AND g.parent_id=root.id
         JOIN org_goal_tasks l ON l.goal_id=g.id
         LEFT JOIN tasks t ON t.id=l.task_id AND t.team_id=l.team_id AND t.number=l.number
         LEFT JOIN teams p ON p.id=l.team_id
         WHERE root.owner=?1 AND root.level=0
         ORDER BY g.position,l.position")?;
    let mut rows = query.query([owner])?;
    let mut view = Roadmap {
        title: String::new(),
        done: 0,
        total: 0,
        milestones: Vec::new(),
    };
    let mut previous = String::new();
    while let Some(row) = rows.next()? {
        let stage_id: String = row.get(1)?;
        if previous != stage_id {
            view.title = row.get(0)?;
            view.milestones.push(Milestone {
                title: row.get(2)?,
                acceptance: row.get(3)?,
                done: 0,
                tasks: vec![],
            });
            previous = stage_id;
        }
        let tested_revision = row.get::<_, Option<String>>(10)?;
        let path: Option<String> = row.get(9)?;
        let live = crate::status::commits_match(tested_revision.as_deref(), running.as_deref())
            && crate::status::is_release_project(path.as_deref());
        let team: Option<String> = row.get(5)?;
        let step = Step {
            id: row.get(11)?,
            team_missing: team.is_none(),
            team: team.unwrap_or_else(|| "Saknas".to_owned()),
            number: row.get(4)?,
            title: row
                .get::<_, Option<_>>(6)?
                .unwrap_or_else(|| "Uppgiften är inte tillgänglig".to_owned()),
            owner: row.get(7)?,
            status: row
                .get::<_, Option<_>>(8)?
                .unwrap_or_else(|| "missing".to_owned()),
            tested_revision,
            running: live,
        };
        let done = usize::from(step.status == "done");
        let stage = view.milestones.last_mut().expect("a link has a milestone");
        stage.done += done;
        stage.tasks.push(step);
        view.done += done;
        view.total += 1;
    }
    if view.total == 0 {
        ensure!(
            store
                .get_meta(&format!("goal_import_error:{owner}"))
                .is_none(),
            "Saved roadmap could not be imported. The original is preserved."
        );
        return Ok(None);
    }
    Ok(Some(view))
}
