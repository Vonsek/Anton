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
        json!({"name":"set_roadmap","description":"Replace the named goal of one project. Use existing task numbers across teams, each once. Before editing, read the current roadmap and include the id of each retained task to guard against reused numbers.","inputSchema":{"type":"object","properties":{"team":string,"title":string,"milestones":{"type":"array","items":stage}},"required":["team","title","milestones"]}}),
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

#[cfg(test)]
mod tests;
