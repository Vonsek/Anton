//! Owner-controlled follow-up. A new roadmap always needs its own opt-in.
use crate::{
    assistant, control, delegation, level0,
    model::{now_ms, Member, RunStatus, USER},
    monitor, org, store::Store,
};
use anyhow::Result;
use rusqlite::{params, OptionalExtension};
use std::collections::{BTreeMap, HashSet};

pub(super) fn set(store: &Store, name: &str, enabled: bool) -> Result<String> {
    let name = name.trim().to_lowercase();
    let teams = store.teams()?;
    let matches: Vec<_> = teams
        .iter()
        .filter(|t| {
            !assistant::is_direct(&t.id)
                && (t.name.to_lowercase() == name || assistant::chat_name(store, t).to_lowercase() == name)
        })
        .collect();
    let [team] = matches.as_slice() else {
        return Ok("Bevakningen är oförändrad. Ange ett entydigt projektnamn.".into());
    };
    let root: Option<(String, String)> = store
        .conn()
        .query_row(
            "SELECT id,title FROM org_goals WHERE owner=?1 AND level=0",
            [&team.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((id, title)) = root else {
        return Ok(format!("{} har inget sparat mål än.", team.name));
    };
    if enabled {
        store
            .conn()
            .execute("INSERT OR IGNORE INTO org_goal_watch(goal_id) VALUES(?1)", [id])?;
        Ok(format!("Jag bevakar ”{title}”. När bara avslutade eller blockerade uppgifter återstår skickar jag de avslutade som saknar godkänt test till granskning i respektive aktivt team."))
    } else {
        store
            .conn()
            .execute("DELETE FROM org_goal_watch WHERE goal_id=?1", [id])?;
        Ok(format!("Jag har slutat bevaka ”{title}”."))
    }
}

fn goals(store: &Store) -> Result<String> {
    let mut statement = store.conn().prepare(
        "SELECT g.owner,t.name,w.goal_id IS NOT NULL FROM org_goals g
         JOIN teams t ON t.id=g.owner LEFT JOIN org_goal_watch w ON g.id=w.goal_id
         WHERE g.level=0 ORDER BY t.name COLLATE NOCASE",
    )?;
    let mut lines = Vec::new();
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let project: String = row.get(0)?;
        let name: String = row.get(1)?;
        let watching: bool = row.get(2)?;
        let Some(map) = super::read(store, &project)? else {
            continue;
        };
        let items = || map.milestones.iter().flat_map(|m| &m.tasks);
        let tested = items().filter(|t| t.tested_revision.is_some()).count();
        let live = items().filter(|t| t.running).count();
        let missing = items().filter(|t| t.status == "missing").count();
        let mut line = format!(
            "{} · {name}\n{}/{} på tavlan · {} testade · {} i körande Anton",
            map.title, map.done, map.total, tested, live
        );
        if missing > 0 {
            line.push_str(&format!(" · {missing} saknas"));
        }
        if watching {
            line.push_str(" · Bevakas");
        }
        lines.push(line);
    }
    if lines.is_empty() {
        return Ok("Du har inga sparade mål än.".into());
    }
    Ok(lines.join("\n\n"))
}

pub(crate) fn handle(store: &Store, chat: &str, text: &str) -> Result<Option<String>> {
    let lower = text.trim().trim_end_matches(['?', '.']).to_lowercase();
    let summary = match lower.as_str() {
        "visa mina mål" | "hur går det med mina mål" | "show my goals" => Some(goals(store)?),
        _ => None,
    };
    let start = lower
        .strip_prefix("bevaka målet för ")
        .or_else(|| lower.strip_prefix("watch goal for "));
    let stop = lower
        .strip_prefix("sluta bevaka målet för ")
        .or_else(|| lower.strip_prefix("stop watching goal for "));
    if summary.is_none() && start.is_none() && stop.is_none() {
        return Ok(None);
    }
    store.try_interactive_write(|| {
        let reply = if let Some(report) = summary {
            report
        } else {
            set(store, start.or(stop).unwrap_or_default(), start.is_some())?
        };
        store.post_display_message(chat, USER, assistant::NAME, text.trim())?;
        store.post_display_message(chat, level0::SENDER, USER, &reply)?;
        Ok(Some(reply))
    })
}

struct Candidate {
    goal: String,
    owner: String,
    team: String,
    id: String,
    number: i64,
}

fn stopped(store: &Store, team: &str) -> Result<bool> {
    Ok(store.conn().query_row(
        "SELECT EXISTS(SELECT 1 FROM meta WHERE key=?1 AND value='1')",
        [delegation::owner_stopped_key(team)],
        |r| r.get(0),
    )?)
}

fn reviewer(store: &Store, team: &str) -> Result<Option<Member>> {
    let members = store.members(team)?;
    let managed = crate::adaptive::managed(&store.lead(team)?.prompt);
    for role in ["reviewer", "QA"] {
        let Some(m) = members
            .iter()
            .find(|m| !m.is_lead && m.name.eq_ignore_ascii_case(role))
        else {
            continue;
        };
        let eligible = if managed {
            crate::review_proof::automatic::selected(store, m)?
        } else {
            let project = store.team(team)?;
            crate::adaptive::service_allowed(&project.name, &project.project_path, m.provider)
                && control::state(store, &m.id)? == "active"
        };
        if eligible && store.runtime(&m.id).status == RunStatus::Idle {
            return Ok(Some(m.clone()));
        }
    }
    Ok(None)
}

// Run once without a write lock, then recheck the complete condition inside
// the transaction. No review turn or write is needed for a fully tested goal.
fn candidates(store: &Store, launched: &[String]) -> Result<Vec<(Member, Vec<Candidate>)>> {
    if monitor::anton_paused(store)? {
        return Ok(Vec::new());
    }
    let mut groups = BTreeMap::<String, Vec<Candidate>>::new();
    let mut query = store.conn().prepare(include_str!("candidates.sql"))?;
    let rows = query.query_map([], |r| {
        Ok(Candidate {
            goal: r.get(0)?,
            owner: r.get(1)?,
            team: r.get(2)?,
            id: r.get(3)?,
            number: r.get(4)?,
        })
    })?;
    let mut eligible = HashSet::new();
    for team in launched {
        if !assistant::is_direct(team) && !stopped(store, team)? {
            eligible.insert(team.as_str());
        }
    }
    for row in rows {
        let task = row?;
        if eligible.contains(task.team.as_str()) && eligible.contains(task.owner.as_str()) {
            groups.entry(task.team.clone()).or_default().push(task);
        }
    }
    let mut out = vec![];
    for (team, tasks) in groups {
        if let Some(member) = reviewer(store, &team)? {
            out.push((member, tasks));
        }
    }
    Ok(out)
}

pub(crate) fn check(store: &Store, launched: &[String]) -> Result<usize> {
    let db = store.conn();
    if launched.is_empty()
        || !db.query_row("SELECT EXISTS(SELECT 1 FROM org_goal_watch)", [], |r| {
            r.get::<_, bool>(0)
        })?
        || candidates(store, launched)?.is_empty()
    {
        return Ok(0);
    }
    let count = store.try_interactive_write(|| {
        let mut count=0;
        for (reviewer,tasks) in candidates(store,launched)? {
            let mut numbers=Vec::new();
            let mut seen=HashSet::new();
            for task in tasks {
                db.execute(
                    "INSERT INTO org_goal_reviews(goal_id,task_id) VALUES(?1,?2)",
                    params![task.goal,task.id],
                )?;
                if !seen.insert(task.id.clone()) {
                    continue;
                }
                let changed = db.execute(
                    "UPDATE tasks SET status='review',assignee=?1,updated_at=?2
                     WHERE id=?3 AND team_id=?4 AND status='done' AND checkout_by IS NULL",
                    params![reviewer.name,now_ms(),task.id,reviewer.team_id],
                )?;
                anyhow::ensure!(changed==1,"Uppgiften ändrades under kontrollen.");
                store.add_comment(&task.id,"[review]",
                    "Anton öppnade uppgiften igen. Ett godkänt test av rätt version saknas.")?;
                numbers.push(format!("#{}",task.number));
            }
            let message = store.post_display_message(&reviewer.team_id, assistant::NAME, &reviewer.name,
                &format!("Review {}. Verify the current changes and run the relevant tests. Report any missing proof or required fixes. Do not mark unverified work done.", numbers.join(", ")))?;
            db.execute("INSERT INTO inbox(message_id,member_id,delivered_at) VALUES(?1,?2,NULL)",
                params![message.id,reviewer.id])?;
            org::append_event(store,org::NewEvent::new("goal.review_requested", assistant::ID,
                &serde_json::json!({"reviewer":reviewer.id,"tasks":numbers,"message":message.id}))
                .with_team(Some(reviewer.team_id)))?;
            count+=numbers.len();
        }
        Ok(count)
    })?;
    if count > 0 {
        crate::supervisor::learning::wake(store);
    }
    Ok(count)
}
