//! Named goals refer to stable task IDs. A removed task stays in the denominator.
use crate::{assistant, model::Team, store::Store};
use anyhow::{ensure, Context, Result};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    team: String,
    title: String,
    milestones: Vec<Stage>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Stage {
    title: String,
    acceptance: String,
    tasks: Vec<Link>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Link {
    team: String,
    number: i64,
    #[serde(default)]
    id: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Roadmap {
    pub title: String,
    pub done: usize,
    pub total: usize,
    pub milestones: Vec<Milestone>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Milestone {
    pub title: String,
    pub acceptance: String,
    pub done: usize,
    pub tasks: Vec<Step>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Step {
    pub team: String,
    pub number: i64,
    pub title: String,
    pub owner: Option<String>,
    pub status: String,
    /// Last successful runner test, only when the latest result passed.
    pub tested_revision: Option<String>,
    /// Confirmed match to this desktop process, never an update waiting on disk.
    pub running: bool,
}

fn project(s: &Store, target: &str) -> Result<Team> {
    let team = match s.workspace(target)? {
        Some(t) => t,
        None => s.team_by_name(target)?.context("Okänt projekt")?,
    };
    ensure!(team.id != assistant::ID, "Huvudchatten har ingen tavla");
    Ok(team)
}
fn key(team: &str) -> String {
    format!("roadmap:v1:{team}")
}

fn save(s: &Store, mut plan: Plan) -> Result<String> {
    ensure!(!crate::monitor::anton_paused(s)?, "Automatiken är pausad");
    let tx =
        rusqlite::Transaction::new_unchecked(s.conn(), rusqlite::TransactionBehavior::Immediate)?;
    plan.team = project(s, &plan.team)?.id;
    let valid = |text: &str, limit| !text.trim().is_empty() && text.chars().count() <= limit;
    ensure!(
        valid(&plan.title, 120) && (1..=24).contains(&plan.milestones.len()),
        "Ange ett mål och 1–24 milstolpar"
    );
    let mut ids = HashSet::new();
    let mut local = false;
    for stage in &mut plan.milestones {
        ensure!(
            valid(&stage.title, 120) && valid(&stage.acceptance, 500) && !stage.tasks.is_empty(),
            "Ange milstolpe, kriterium och uppgifter"
        );
        for link in &mut stage.tasks {
            link.team = project(s, &link.team)?.id;
            local |= link.team == plan.team;
            link.id = s.task_by_number(&link.team, link.number)?.id;
            ensure!(
                ids.insert(link.id.clone()),
                "En uppgift får bara räknas en gång"
            );
            ensure!(ids.len() <= 200, "Högst 200 uppgifter per mål");
        }
    }
    ensure!(local, "Minst en uppgift måste höra till målprojektet");
    s.set_meta(&key(&plan.team), &serde_json::to_string(&plan)?)?;
    tx.commit()?;
    Ok(plan.team)
}

pub fn read(s: &Store, team: &str) -> Result<Option<Roadmap>> {
    let Some(raw) = s
        .conn()
        .query_row("SELECT value FROM meta WHERE key=?1", [key(team)], |r| {
            r.get::<_, String>(0)
        })
        .optional()?
    else {
        return Ok(None);
    };
    let plan: Plan = serde_json::from_str(&raw)?;
    ensure!(plan.team == team, "Fel målprojekt");
    let mut view = Roadmap {
        title: plan.title,
        done: 0,
        total: 0,
        milestones: vec![],
    };
    let running = s.get_meta("running_build_commit");
    let mut query = s.conn().prepare(
        "SELECT p.name,t.title,t.assignee,t.status,p.project_path,
                (SELECT CASE WHEN v.status='pass' THEN v.commit_sha END
                 FROM org_verified_results v WHERE v.team_id=t.team_id AND v.task_id=t.id
                 AND v.kind='test' AND v.origin='runner'
                 ORDER BY v.verified_at DESC,v.rowid DESC LIMIT 1)
         FROM tasks t JOIN teams p ON p.id=t.team_id WHERE t.id=?1 AND t.team_id=?2 AND t.number=?3"
    )?;
    for stage in plan.milestones {
        let mut milestone = Milestone {
            title: stage.title,
            acceptance: stage.acceptance,
            done: 0,
            tasks: vec![],
        };
        for link in stage.tasks {
            let step = query
                .query_row(rusqlite::params![link.id, link.team, link.number], |r| {
                    let tested_revision = r.get::<_, Option<String>>(5)?.filter(|sha|
                        sha.len() == 40 && sha.bytes().all(|c| c.is_ascii_hexdigit()));
                    let path: String = r.get(4)?;
                    let live = tested_revision.is_some() && tested_revision == running
                        && !path.trim().is_empty()
                        && crate::selfbuild::is_source_cached(std::path::Path::new(&path));
                    Ok(Step {
                        tested_revision,
                        running: live,
                        team: r.get(0)?,
                        number: link.number,
                        title: r.get(1)?,
                        owner: r.get(2)?,
                        status: r.get(3)?,
                    })
                })
                .optional()?
                .unwrap_or_else(|| Step {
                    team: "Saknas".into(),
                    number: link.number,
                    title: "Uppgiften är inte tillgänglig".into(),
                    owner: None,
                    status: "missing".into(),
                    tested_revision: None,
                    running: false,
                });
            milestone.done += usize::from(step.status == "done");
            milestone.tasks.push(step);
        }
        view.total += milestone.tasks.len();
        view.done += milestone.done;
        view.milestones.push(milestone);
    }
    Ok(Some(view))
}

pub fn schemas() -> [Value; 2] {
    let string = json!({"type":"string"});
    let link = json!({"type":"object","properties":{"team":string,"number":{"type":"integer"}},"required":["team","number"]});
    let stage = json!({"type":"object","properties":{"title":string,"acceptance":string,"tasks":{"type":"array","items":link}},"required":["title","acceptance","tasks"]});
    [
        json!({"name":"set_roadmap","description":"Replace the named goal of one project. Use existing task numbers across teams, each once. Read the current roadmap before editing.","inputSchema":{"type":"object","properties":{"team":string,"title":string,"milestones":{"type":"array","items":stage}},"required":["team","title","milestones"]}}),
        json!({"name":"get_roadmap","description":"Read milestones and current board progress. Done does not imply verified or deployed.","inputSchema":{"type":"object","properties":{"team":string},"required":["team"]}}),
    ]
}

pub fn execute(s: &Store, name: &str, args: &Value) -> Result<String> {
    let id = match name {
        "set_roadmap" => save(s, serde_json::from_value(args.clone())?)?,
        "get_roadmap" => project(s, args["team"].as_str().context("Ange projekt")?)?.id,
        _ => anyhow::bail!("Okänt verktyg"),
    };
    Ok(serde_json::to_string(&read(s, &id)?)?)
}
