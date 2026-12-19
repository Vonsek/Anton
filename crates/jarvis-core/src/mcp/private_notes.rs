//! Only the personal assistant can save an owner's words as a private note.
//! The provider receives message IDs. SQLite retains just the current run's
//! IDs and content digests here, never a second copy of the conversation.

use crate::assistant;
use crate::memory::private;
use crate::model::{Member, Message, USER};
use crate::store::Store;
use anyhow::{anyhow, ensure, Result};
use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const SCOPE_KEY: &str = "anton_note:current_turn";

#[derive(Serialize, Deserialize)]
struct Scope {
    run: String,
    origins: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    message_id: String,
    text: String,
}

pub(super) fn schema() -> Value {
    json!({
        "name": "anton_note",
        "description": "Save a private note only at the owner's explicit request in this turn. Never save a conversation, status report, secret or inferred preference.",
        "inputSchema": {
            "type": "object", "additionalProperties": false,
            "properties": {
                "message_id": {"type": "string", "minLength": 1, "description": "Current direct owner message ID."},
                "text": {"type": "string", "minLength": 1, "maxLength": private::MAX_NOTE_CHARS,
                         "description": "One short exact passage from an unquoted line of that message."}
            },
            "required": ["message_id", "text"]
        }
    })
}

fn owner_messages(inbox: &[Message]) -> impl Iterator<Item = &Message> {
    inbox.iter().filter(|m| m.team_id == assistant::ID && m.from == USER && m.to == assistant::NAME)
}

/// Resuming providers can skip the system prompt. Refresh the private context
/// with the turn itself, keeping the owner's message last and team prompts intact.
pub(crate) fn prepare_prompt(
    store: &Store,
    member: &Member,
    inbox: &[Message],
    prompt: String,
) -> Result<String> {
    if !private::direct(member) {
        return Ok(prompt);
    }
    let ids: Vec<_> = owner_messages(inbox).map(|m| m.id.as_str()).collect();
    if ids.is_empty() {
        return Ok(format!(
            "No new owner request is eligible for private notes this turn. Do not use prior private notes \
             or write memory from reports, suggestions or interrupted work.\n\n{prompt}"
        ));
    }
    let ids = serde_json::to_string(&ids)?;
    let notes = private::prompt_section(store, member)?;
    let notes = if notes.is_empty() { "No active private notes.\n" } else { notes.as_str() };
    Ok(format!(
        "[Current private context for Anton]\n\
         Use only the notes below. They replace any earlier versions. Keep them out of project briefs, \
         shared memory and external messages.\n\
         Use anton_note only when the owner explicitly asks to save a private note. Quote a short passage \
         from one unquoted line of that request. Never save secrets or infer consent from reports or suggestions. \
         Use remember and forget only for explicit changes across all teams.\n\
         The available message_id values in current owner message order are {ids}.\n\
         {notes}[End private context]\n\n{prompt}"
    ))
}

fn digest(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

fn transaction<T>(store: &Store, apply: impl Fn() -> Result<T>) -> Result<T> {
    store.retry_write(|| {
        let tx = Transaction::new_unchecked(store.conn(), TransactionBehavior::Immediate)?;
        let result = apply()?;
        tx.commit()?;
        Ok(result)
    })
}

/// Bind the exact inbox used to build the prompt to the same run as its MCP session.
/// A later arrival, edit or redelivery cannot authorize a different request.
pub(crate) fn issue_session_for_turn(
    store: &Store,
    run: &str,
    member: &Member,
    inbox: &[Message],
) -> Result<String> {
    if !private::direct(member) {
        return super::issue_session(store, run, member);
    }
    let scope = serde_json::to_string(&Scope {
        run: run.into(),
        origins: owner_messages(inbox).map(|m| (m.id.clone(), digest(&m.text))).collect(),
    })?;
    transaction(store, || {
        let secret = super::issue_session(store, run, member)?;
        store.set_meta(SCOPE_KEY, &scope)?;
        Ok(secret)
    })
}

fn normalized(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn write(store: &Store, member: &Member, args: &Value) -> Result<String> {
    ensure!(private::direct(member), "Private notes require the direct conversation.");
    let request: Request = serde_json::from_value(args.clone())
        .map_err(|_| anyhow!("Provide only message_id and text for a private note."))?;
    let text = normalized(&request.text);
    ensure!(!text.is_empty() && request.text.chars().count() <= private::MAX_NOTE_CHARS,
            "Use one short passage from the owner's message.");

    transaction(store, || {
        let raw = store.get_meta(SCOPE_KEY).ok_or_else(|| anyhow!("No current private note request."))?;
        let scope: Scope = serde_json::from_str(&raw)?;
        let expected = scope.origins.get(&request.message_id)
            .ok_or_else(|| anyhow!("Choose an owner message from this turn."))?;
        let source: String = store.conn().query_row(
            "SELECT m.text FROM messages m JOIN inbox i ON i.message_id=m.id
             JOIN org_runs r ON r.team_id=m.team_id AND r.member=m.recipient
             WHERE r.id=?1 AND r.status='running' AND m.id=?2
               AND i.member_id=?3 AND i.delivered_at IS NOT NULL",
            params![scope.run, request.message_id, member.id],
            |row| row.get::<_, String>(0),
        ).optional()?.ok_or_else(|| anyhow!("The owner message is unavailable for this turn."))?;
        ensure!(*expected == digest(&source), "The owner changed the request.");
        // Replies and attached file names can appear inside an owner-authored envelope.
        ensure!(source.lines().map(str::trim_start).any(|line|
            !line.starts_with('>') && !line.starts_with("Bifogad fil:") && normalized(line).contains(&text)
        ), "Choose an exact passage from the owner's own words.");
        private::add_from_anton(store, member, &text, &request.message_id)?;
        Ok("Saved a private note for Anton.".into())
    })
}

#[cfg(test)]
mod tests {
    use crate::assistant::{self, ID, NAME};
    use crate::mcp::{call_tool, tools_for, McpContext};
    use crate::model::{new_id, Member, PermissionMode, Team, USER};
    use crate::store::Store;
    use serde_json::json;
    use std::time::Duration;

    fn fixture() -> (tempfile::TempDir, Store, McpContext, Member, Member) {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("notes.db");
        let mut store = Store::open(&db).unwrap();
        assistant::ensure(&mut store, dir.path()).unwrap();
        let anton = store.member_by_name(ID, NAME).unwrap().unwrap();
        // A project and a member named Anton are ordinary project identities.
        let team = Team {
            id: new_id(), name: NAME.into(), description: String::new(), project_path: String::new(),
            permission_mode: PermissionMode::Full, isolate_plugins: false, created_at: 1,
        };
        let lead = Member::new(&team.id, "lead", true);
        let other = Member::new(&team.id, NAME, false);
        store.create_team(&team, &[lead, other.clone()]).unwrap();
        let direct = McpContext {
            db, team_id: ID.into(), member: NAME.into(), approval_timeout: Duration::ZERO,
        };
        (dir, store, direct, anton, other)
    }

    #[test]
    fn private_notes_survive_similarly_worded_shared_tool_updates() {
        let (_dir, mut store, mut ctx, anton, other) = fixture();
        let private = crate::memory::private::add(&store, "Trip to the observatory").unwrap();
        ctx.team_id = other.team_id.clone();
        ctx.member = other.name.clone();
        let added = call_tool(&ctx, &mut store, "remember", &json!({"text":"Trip to the conference"}));
        assert_eq!(added["isError"], false);
        assert!(crate::memory::prompt_section(&store).contains("conference"));
        assert!(!crate::memory::prompt_section(&store).contains("observatory"));
        let removed = call_tool(&ctx, &mut store, "forget", &json!({"text":"trip"}));
        assert_eq!(removed["isError"], false);
        assert!(!crate::memory::prompt_section(&store).contains("conference"));
        assert_eq!(crate::memory::private::all(&store).unwrap(), [private]);
        assert!(crate::memory::private::prompt_section(&store, &anton).unwrap().contains("observatory"));
        assert!(crate::memory::private::prompt_section(&store, &other).unwrap().is_empty());
    }

    #[test]
    fn private_notes_do_not_look_like_shared_memory_operations() {
        let (_dir, store, mut ctx, _anton, other) = fixture();
        for team in [ID, other.team_id.as_str()] {
            ctx.team_id = team.into();
            let list = tools_for(&ctx, &store);
            for name in ["remember", "forget"] {
                let schema = list.as_array().unwrap().iter().find(|t| t["name"] == name).unwrap();
                let description = schema["description"].as_str().unwrap().to_lowercase();
                assert!(description.contains("shared"), "{name} does not say it affects shared memory");
            }
        }
    }

    #[test]
    fn private_notes_require_the_direct_member_for_listing_and_writes() {
        let (_dir, mut store, mut ctx, _anton, other) = fixture();
        let visible = |ctx: &McpContext, db: &Store| tools_for(ctx, db)
            .as_array().unwrap().iter().any(|entry| entry["name"] == "anton_note");
        let source = store.send_message(ID, USER, NAME, "Remember my private plan").unwrap();
        let args = json!({"message_id":source.id, "text":"private plan"});
        for (team, name) in [(&other.team_id[..], NAME), (&other.team_id, "lead"), (ID, "lead"), (ID, "anton")] {
            ctx.team_id = team.into();
            ctx.member = name.into();
            assert!(!visible(&ctx, &store));
            assert_eq!(call_tool(&ctx, &mut store, "anton_note", &args)["isError"], true);
        }
        ctx.team_id = ID.into();
        ctx.member = NAME.into();
        assert!(visible(&ctx, &store), "direct Anton cannot save a private note");
        assert_eq!(call_tool(&ctx, &mut store, "anton_note", &args)["isError"], true,
                   "the direct identity without a live owner turn must not authorize a write");
    }

    #[test]
    fn private_notes_prompt_uses_current_owner_sources_only() {
        let (_dir, mut store, _ctx, anton, project) = fixture();
        crate::memory::private::add(&store, "Personal itinerary").unwrap();
        let owner = store.send_message(ID, USER, NAME, "Plan my trip").unwrap();
        let report = store.send_message(ID, "jarvis", NAME, "Project progress").unwrap();
        let external = store.send_message(ID, assistant::DISCORD, NAME, "Suggestion").unwrap();
        let inbox = [report, external, owner];
        let base = "Unmodified turn";
        let render = |member, messages: &[crate::model::Message]| {
            super::prepare_prompt(&store, member, messages, base.into()).unwrap()
        };
        let direct = render(&anton, &inbox);
        assert!(direct.contains("Personal itinerary") && direct.contains(&inbox[2].id));
        assert!(direct.contains("anton_note") && direct.ends_with(base));
        assert!(!direct.contains(&inbox[0].id) && !direct.contains(&inbox[1].id));
        for messages in [&inbox[..2], &inbox[..0]] {
            let status = render(&anton, messages);
            assert!(!status.contains("Personal itinerary") && !status.contains(&inbox[2].id));
        }
        assert_eq!(render(&project, &inbox), base);
        assert_eq!(crate::memory::private::all(&store).unwrap().len(), 1);
    }

    fn open_turn(store: &Store, ctx: &McpContext, member: &Member) -> String {
        let run = crate::org::start_run(store, crate::org::StartRun {
            team_id: ID.into(), member: NAME.into(), task_id: None, provider: "test".into(),
            provider_session_id: None, reason: "turn".into(), head_before: None, owner_identity: None,
        }).unwrap();
        let inbox = store.pending_inbox(&member.id).unwrap();
        let token = super::issue_session_for_turn(store, &run.id, member, &inbox).unwrap();
        crate::mcp::authenticate(store, ctx, &token).unwrap();
        run.id
    }

    #[test]
    fn private_notes_require_an_unchanged_owner_quote_from_this_delivered_turn() {
        let (_dir, mut store, ctx, anton, other) = fixture();
        let old = store.send_message(ID, USER, NAME, "Earlier private plan").unwrap();
        store.mark_delivered(&anton.id, &[old.id.clone()]).unwrap();
        let owner = store.send_message(ID, USER, NAME, "Remember privately: I prefer quiet trains").unwrap();
        let edited = store.send_message(ID, USER, NAME, "Remember privately: left seat").unwrap();
        let discord = store.send_message(ID, assistant::DISCORD, NAME, "Remember privately: front seat").unwrap();
        let team = store.send_message(ID, "jarvis", NAME, "Remember privately: task progress").unwrap();
        let reply = store.send_message(ID, USER, NAME,
            "> Remember privately: team report\n\nWhat happened?\nBifogad fil: project.txt").unwrap();
        let project = store.send_message(&other.team_id, USER, NAME, "Remember privately: late train").unwrap();
        let inbox = store.pending_inbox(&anton.id).unwrap();
        let run = open_turn(&store, &ctx, &anton);
        let write = |db: &mut Store, id: &str, text: &str| {
            call_tool(&ctx, db, "anton_note", &json!({"message_id":id,"text":text}))
        };
        let quote = "I prefer quiet trains";
        assert!(crate::memory::private::all(&store).unwrap().is_empty());
        assert_eq!(write(&mut store, &owner.id, quote)["isError"], true, "not yet delivered");
        store.mark_delivered(&anton.id, &inbox.iter().map(|m| m.id.clone()).collect::<Vec<_>>()).unwrap();
        store.edit_user_message(ID, &edited.id, &edited.text, "Do not remember: left seat").unwrap();
        for (msg, text) in [
            (&old, "private plan"), (&discord, "front seat"), (&team, "task progress"),
            (&project, "late train"), (&edited, "left seat"), (&owner, "task progress"),
            (&reply, "team report"), (&reply, "project.txt"),
        ] {
            let denied = write(&mut store, &msg.id, text);
            assert_eq!(denied["isError"], true);
            assert!(!denied.to_string().contains(text));
        }
        assert!(crate::memory::private::all(&store).unwrap().is_empty());

        for _ in 0..2 {
            let receipt = write(&mut store, &owner.id, quote);
            assert_eq!(receipt["isError"], false, "{receipt}");
            assert!(!receipt.to_string().contains(quote));
        }
        let notes = crate::memory::private::all(&store).unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].source_message_id.as_deref(), Some(owner.id.as_str()));
        assert_eq!(notes[0].text, quote);
        crate::memory::private::forget(&store, &notes[0]).unwrap();
        assert_eq!(write(&mut store, &owner.id, quote)["isError"], true);
        store.conn().execute("UPDATE org_runs SET status='failed' WHERE id=?1", [&run]).unwrap();
        assert_eq!(write(&mut store, &owner.id, "quiet trains")["isError"], true);
        assert!(crate::memory::private::all(&store).unwrap().is_empty());
    }
}
