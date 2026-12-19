//! Missing tools are work items for the existing app builders. The main
//! conversation cannot select a destination, edit code or grant permissions.
use crate::{
    assistant, delegation,
    model::now_ms,
    org,
    prefs::Prefs,
    selfbuild,
    store::Store,
    supervisor::{budget_state, Budget},
};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::{json, Value};
use std::path::Path;

pub(crate) fn schema() -> Value {
    json!({
        "name":"request_capability",
        "description":"Queue a missing Anton capability once. Use a short stable name, the owner's goal without private data, and a measurable acceptance test. This cannot install, publish or enable anything.",
        "inputSchema":{"type":"object","additionalProperties":false,
          "properties":{
            "capability":{"type":"string","maxLength":90},
            "goal":{"type":"string","maxLength":1600},
            "acceptance":{"type":"string","maxLength":1600}
          },"required":["capability","goal","acceptance"]}
    })
}

fn field<'a>(args: &'a Value, name: &str, max: usize) -> Result<&'a str> {
    let value = args
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    ensure!(
        !value.is_empty()
            && value.chars().count() <= max
            && !value.chars().any(|c| c.is_control() && c != '\n'),
        "Invalid or missing {name}"
    );
    Ok(value)
}

pub(crate) fn request(s: &Store, args: &Value) -> Result<String> {
    ensure!(
        args.as_object().is_some_and(|obj| obj.len() == 3),
        "Unexpected arguments"
    );
    let name = field(args, "capability", 90)?;
    ensure!(
        !name.contains('\n') && name.chars().any(char::is_alphanumeric),
        "Invalid capability"
    );
    let key = name
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let goal = field(args, "goal", 1600)?;
    let acceptance = field(args, "acceptance", 1600)?;
    let team = selfbuild::find_team(s)?.context("No app development team is connected.")?;
    let source = selfbuild::find_source(s).context("The app source is not available.")?;
    ensure!(
        source == Path::new(&team.project_path),
        "Reconnect the app development team."
    );
    let tx = Transaction::new_unchecked(s.conn(), TransactionBehavior::Immediate)?;
    ensure!(
        delegation::can_auto_start(s, &team.id)?,
        "App development is paused or stopped."
    );
    ensure!(
        s.team(&team.id)?.project_path == team.project_path,
        "Checkout changed."
    );
    let existing: Option<i64> = tx.query_row(
        "SELECT t.number FROM org_capability_requests c JOIN tasks t ON t.id=c.task_id AND t.team_id=c.team_id
         WHERE c.team_id=?1 AND c.name_key=?2",
        params![team.id, key], |row| row.get(0),
    ).optional()?;
    if let Some(number) = existing {
        return Ok(format!(
            "Already tracked as #{number}. Check status_of before relying on it."
        ));
    }
    ensure!(
        budget_state(s, &Prefs::load(s)) != Budget::Out,
        "The monthly budget is exhausted."
    );
    let lead = s.lead(&team.id)?;
    let description = format!(
        "Goal\n{goal}\n\nAcceptance\n{acceptance}\n\nRun independent review and QA. Record a blocker against this task if work cannot proceed. No deployment or permission changes."
    );
    let task = Store::insert_task(&tx, &team.id, name, &description, None, assistant::NAME)?;
    tx.execute(
        "INSERT INTO org_capability_requests(team_id,task_id,name_key,requested_at) VALUES(?1,?2,?3,?4)",
        params![team.id,task.id,key,now_ms()])?;
    let message = s.post_display_message(&team.id, "@capability", &lead.name, &format!(
        "Plan task #{}. Read the goal and acceptance criteria from the board. Keep review and QA in this project. The supervisor reports the verified state to the owner.",task.number
    ))?;
    tx.execute(
        "INSERT INTO inbox(message_id,member_id,delivered_at) VALUES(?1,?2,NULL)",
        params![message.id, lead.id],
    )?;
    s.set_meta(&delegation::start_key(&team.id), &team.id)?;
    org::append_event(
        s,
        org::NewEvent::new(
            "capability.requested",
            assistant::ID,
            &json!({"task_id":task.id}),
        )
        .with_team(Some(team.id)),
    )?;
    tx.commit()?;
    Ok(format!(
        "Queued #{} for the app development team. Wait for verified activation.",
        task.number
    ))
}

pub(crate) mod follow;

#[cfg(test)]
mod tests;
