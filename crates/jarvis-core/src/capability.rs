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
use anyhow::{ensure, Result};
use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::{json, Value};
use std::path::Path;

pub(crate) fn schema() -> Value {
    json!({
        "name":"request_capability",
        "description":"Record a change to Anton himself once. Add the goal without private data and a measurable acceptance test. It always becomes a proposal. The owner sees the exact text and approves it with a click or by its number. Never say that it is approved or being built because the owner asked for it. This cannot install, publish or enable anything.",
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

pub(crate) fn request(s: &Store, chat: &str, args: &Value) -> Result<String> {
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
    let connected = selfbuild::find_team(s)?.zip(selfbuild::find_source(s));
    let Some((team, source)) = connected else {
        // Keep the wish. It can be built once the owner has chosen the source folder.
        let change = selfbuild::changes::from_request(s, &key, name, goal, acceptance, None)?;
        return Ok(format!(
            "{} Anton cannot build yet: the owner has to choose his source folder in Settings.", standing(&change)
        ));
    };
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
        let task = s.task_by_number(&team.id, number)?.id;
        let change = selfbuild::changes::from_request(s, &key, name, goal, acceptance, Some(&task))?;
        tx.commit()?;
        return Ok(format!(
            "Already tracked as #{number}. {} Check status_of before relying on it.", standing(&change)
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
    crate::threads::set_origin(s, &task.id, chat)?;
    s.set_meta(&delegation::start_key(&team.id), &team.id)?;
    let change = selfbuild::changes::from_request(s, &key, name, goal, acceptance, Some(&task.id))?;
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
    Ok(format!("Task #{} is prepared. {}", task.number, standing(&change)))
}

/// Where the change stands, so that nobody promises more to the owner.
fn standing(c: &selfbuild::changes::Change) -> String {
    use selfbuild::changes::State;
    let id = c.id;
    match c.state {
        State::Never => format!("The owner has declined change {id} for good. Nothing is planned."),
        State::Installed => format!("Change {id} is installed."),
        State::Joined => format!("Change {id} is part of an approved change."),
        state if state.open() => format!("Change {id} is approved by the owner. Wait for verified activation."),
        _ => format!("It is proposal {id}. Nothing is built before the owner approves it. Give the owner this text word for word, and say that he can answer \"Bygg {id}\" or use Settings:\n{}", selfbuild::changes::describe(c)),
    }
}

pub(crate) mod follow;

#[cfg(test)]
mod tests;
