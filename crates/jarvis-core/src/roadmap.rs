//! Named goals refer to stable task IDs. A removed task stays in the denominator.
use crate::{assistant, model::Team, store::Store};
use anyhow::{ensure, Context, Result};
pub(crate) mod tree;
pub(crate) mod watch;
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
    /// Saved task identity, retained even if the linked task was deleted.
    pub id: String,
    pub team: String,
    /// Localize the fallback only when the linked project no longer exists.
    pub team_missing: bool,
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
    ensure!(!assistant::is_direct(&team.id), "Huvudchatten har ingen tavla");
    Ok(team)
}
fn save(s: &Store, mut plan: Plan) -> Result<String> {
    let tx =
        rusqlite::Transaction::new_unchecked(s.conn(), rusqlite::TransactionBehavior::Immediate)?;
    // The owner may have paused automation while this request waited for a writer.
    ensure!(!crate::monitor::anton_paused(s)?, "Automatiken är pausad");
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
            let current = s.task_by_number(&link.team, link.number)?.id;
            ensure!(
                link.id.is_empty() || link.id == current,
                "The task number was reused. Read the current roadmap before editing."
            );
            link.id = current;
            ensure!(
                ids.insert(link.id.clone()),
                "En uppgift får bara räknas en gång"
            );
            ensure!(ids.len() <= 200, "Högst 200 uppgifter per mål");
        }
    }
    ensure!(local, "Minst en uppgift måste höra till målprojektet");
    tree::write(&tx, &plan)?;
    tx.commit()?;
    Ok(plan.team)
}

pub fn read(s: &Store, team: &str) -> Result<Option<Roadmap>> {
    tree::read(s,team)
}

pub fn schemas() -> [Value; 2] {
    let string = json!({"type":"string"});
    let link = json!({"type":"object","properties":{"team":string,"number":{"type":"integer"},"id":string},"required":["team","number"]});
    let stage = json!({"type":"object","properties":{"title":string,"acceptance":string,"tasks":{"type":"array","items":link}},"required":["title","acceptance","tasks"]});
    [
        json!({"name":"set_roadmap","description":"Replace the named goal of one project. Use existing task numbers across teams, each once. Every milestone needs at least one task that is already on a board. Only the lead creates tasks, so set the milestones that have theirs now, and add the others when the lead reports the numbers. Before editing, read the current roadmap and include the id of each retained task to guard against reused numbers.","inputSchema":{"type":"object","properties":{"team":string,"title":string,"milestones":{"type":"array","items":stage}},"required":["team","title","milestones"]}}),
        json!({"name":"get_roadmap","description":"Read milestones and current board progress. Done does not imply verified or deployed.","inputSchema":{"type":"object","properties":{"team":string},"required":["team"]}}),
    ]
}

/// The board as the service that runs `reader` may read it.
pub(crate) fn execute_for(s: &Store, name: &str, args: &Value, reader: &crate::model::Member) -> Result<String> {
    let access = crate::service_rules::Access::of(s, reader);
    let refused = |team: &Team| access.check(team).err();
    if name == "get_roadmap" {
        if let Some(why) = refused(&project(s, args["team"].as_str().context("Ange projekt")?)?) {
            return Ok(format!("The goal is withheld from the service you run on: {why:#}"));
        }
    }
    let id = plan_of(s, name, args)?;
    let mut map = read(s, &id)?;
    // A goal can include tasks from other projects.
    for step in map.iter_mut().flat_map(|m| &mut m.milestones).flat_map(|m| &mut m.tasks) {
        let team = s.workspace(&step.team)?.or(s.team_by_name(&step.team)?);
        if let Some(why) = team.as_ref().and_then(refused) { step.title = format!("[withheld: {why:#}]"); }
    }
    Ok(serde_json::to_string(&map)?)
}

pub fn execute(s: &Store, name: &str, args: &Value) -> Result<String> {
    Ok(serde_json::to_string(&read(s, &plan_of(s, name, args)?)?)?)
}

fn plan_of(s: &Store, name: &str, args: &Value) -> Result<String> {
    match name {
        "set_roadmap" => save(s, serde_json::from_value(args.clone())?),
        "get_roadmap" => Ok(project(s, args["team"].as_str().context("Ange projekt")?)?.id),
        _ => anyhow::bail!("Okänt verktyg"),
    }
}

#[cfg(test)]
mod tests;
