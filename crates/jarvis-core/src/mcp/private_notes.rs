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

    fn open_turn(store: &Store, ctx: &McpContext, member: &Member) -> String {
        let run = crate::org::start_run(store, crate::org::StartRun {
            team_id: ID.into(), member: NAME.into(), task_id: None, provider: "test".into(),
            provider_session_id: None, reason: "turn".into(), head_before: None, owner_identity: None,
        }).unwrap();
        let token = crate::mcp::issue_session(store, &run.id, member).unwrap();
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
