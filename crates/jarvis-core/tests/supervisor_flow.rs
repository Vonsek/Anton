//! End-to-end runtime tests with a fake agent CLI (no network, no tokens).

use jarvis_core::model::*;
use jarvis_core::providers::CliCommand;
use jarvis_core::store::Store;
use jarvis_core::supervisor::{LaunchOptions, LeadOverride, Supervisor};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn fake() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_jarvis-fake-agent"))
}

struct Env {
    _dir: tempfile::TempDir,
    db: PathBuf,
    sup: Supervisor,
    team: String,
}

impl Drop for Env {
    fn drop(&mut self) {
        // Stop background turns/quick answers and wait for their database handles to close
        // before the temp folder is removed.
        self.sup.stop_all_and_wait(Duration::from_secs(5));
    }
}

fn setup(lead_model: &str, members: &[(&str, &str)]) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("jarvis.db");
    let project = dir.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let mut s = Store::open(&db).unwrap();
    let team = Team {
        id: new_id(),
        name: "alpha".into(),
        description: String::new(),
        project_path: project.to_string_lossy().to_string(),
        permission_mode: PermissionMode::Full,
        isolate_plugins: true,
        created_at: now_ms(),
    };
    let mut ms = vec![];
    let mut lead = Member::new(&team.id, "lead", true);
    lead.model = lead_model.into();
    ms.push(lead);
    for (n, model) in members {
        let mut m = Member::new(&team.id, n, false);
        m.model = model.to_string();
        ms.push(m);
    }
    s.create_team(&team, &ms).unwrap();
    let fake = fake();
    let sup = Supervisor::new(
        db.clone(),
        dir.path().join("data"),
        PathBuf::from("jarvis-mcp-not-used"),
        Arc::new(move |_| Some(CliCommand::plain(fake.clone()))),
    );
    Env { _dir: dir, db, sup, team: team.id }
}

fn wait_for(env: &Env, what: &str, f: impl Fn(&Store) -> bool) {
    let s = Store::open(&env.db).unwrap();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(20) {
        env.sup.tick_at(now_ms()).unwrap();
        if f(&s) {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out waiting for: {what}");
}

#[test]
fn owner_stopped_member_keeps_work_until_explicit_resume() {
    let env = setup("echo", &[("dev","echo")]);
    let mut store = Store::open(&env.db).unwrap();
    let m = store.member_by_name(&env.team, "dev").unwrap().unwrap();
    store.set_meta(&format!("agent_state:{}",m.id),"stopped_by_owner").unwrap();
    env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
    store.send_message(&env.team, "lead", "dev", "queued").unwrap();
    env.sup.tick_at(now_ms()).unwrap();
    assert_eq!(store.runtime(&m.id).status, RunStatus::Paused);
    assert!(!store.pending_inbox(&m.id).unwrap().is_empty());
    env.sup.resume(&m.id).unwrap();
    wait_for(&env, "explicit resume", |s| s.runtime(&m.id).turns == 1);
}

/// Another process commits while the owner's change waits for the database.
fn while_another_process_writes<T>(db: &std::path::Path, ms: u64, change: impl FnOnce() -> T) -> T {
    let other = rusqlite::Connection::open(db).unwrap();
    other.execute_batch("BEGIN IMMEDIATE; INSERT INTO meta(key,value) VALUES('other-writer','1')").unwrap();
    let commit = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(ms));
        other.execute_batch("COMMIT").unwrap();
    });
    let result = change();
    commit.join().unwrap();
    result
}

/// The same with a write so short that a click must get past it. A loaded computer can stretch even
/// that write beyond the time a click waits. Such a round says nothing, so it is done again.
fn while_another_process_writes_briefly<T>(db: &std::path::Path, mut change: impl FnMut() -> anyhow::Result<T>) -> T {
    for _ in 0..20 {
        let held = Instant::now();
        let result = while_another_process_writes(db, 15, &mut change);
        let held = held.elapsed();
        rusqlite::Connection::open(db).unwrap().execute("DELETE FROM meta WHERE key='other-writer'", []).unwrap();
        match result {
            Ok(done) => return done,
            Err(error) => assert!(held > Duration::from_millis(50), "the click gave up after {held:?}: {error:#}"),
        }
    }
    panic!("the computer is too busy to write briefly");
}

#[test]
fn owner_stop_waits_for_another_writer_instead_of_failing() {
    let env = setup("echo", &[("dev", "echo")]);
    let store = Store::open(&env.db).unwrap();
    let dev = store.member_by_name(&env.team, "dev").unwrap().unwrap();
    while_another_process_writes(&env.db, 300, || env.sup.owner_stop(&dev.id)).unwrap();
    assert_eq!(store.get_meta(&format!("agent_state:{}", dev.id)).as_deref(), Some("stopped_by_owner"));
}

#[test]
fn changing_antons_model_waits_for_another_writer_instead_of_failing() {
    let env = setup("echo", &[]);
    let mut store = Store::open(&env.db).unwrap();
    jarvis_core::assistant::ensure(&mut store, env._dir.path()).unwrap();
    let mut anton = store.members(jarvis_core::assistant::ID).unwrap().remove(0);
    anton.model = "claude-sonnet-5-5".into();
    while_another_process_writes(&env.db, 300, || jarvis_core::assistant::configure(&mut store, &anton)).unwrap();
    assert_eq!(store.member(&anton.id).unwrap().model, anton.model);
}

#[test]
fn settings_and_messages_survive_a_brief_write_by_an_agent() {
    let env = setup("echo", &[]);
    let mut store = Store::open(&env.db).unwrap();
    let opened = jarvis_core::prefs::Prefs::load(&store);
    let mut prefs = opened.clone();
    prefs.house_rules = "Keep it short".into();
    while_another_process_writes_briefly(&env.db, || prefs.save_desktop(&opened, &store));
    assert_eq!(jarvis_core::prefs::Prefs::load(&store).house_rules, "Keep it short");
    while_another_process_writes_briefly(&env.db, || store.send_owner_message(&env.team, "lead", "Hello"));
    // A long write must still leave the window responsive.
    let started = Instant::now();
    let failed = while_another_process_writes(&env.db, 900, || {
        let result = prefs.save_desktop(&opened, &store);
        (result.is_err(), started.elapsed())
    });
    assert!(failed.0 && failed.1 < Duration::from_millis(700), "the click waited {:?}", failed.1);
}

#[test]
fn overflow_recovers_once_with_original_request() {
    let env = setup("overflow", &[]);
    let mut store = Store::open(&env.db).unwrap();
    let lead = store.lead(&env.team).unwrap();
    env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
    store.update_runtime(&lead.id, |r| r.session_id = Some("old".into())).unwrap();
    store.send_message(&env.team, USER, "lead", "check this").unwrap();
    wait_for(&env, "retry or terminal error", |s| {
        s.runtime(&lead.id).status == RunStatus::Error ||
        s.messages(&env.team, 10).unwrap().iter().any(|m| m.to == USER)
    });
    let msgs = store.messages(&env.team, 10).unwrap();
    assert_eq!(msgs.iter().filter(|m| m.to == USER && m.text.contains("check this")).count(), 1);
    assert_eq!(store.runtime(&lead.id).session_id.as_deref(), Some("fake-session"));
    assert_eq!(jarvis_core::org::list_runs_for_team(&store, &env.team, 10).unwrap().len(), 2);
}

#[test]
fn direct_anton_has_a_separate_session_and_delegates_only_on_request() {
    use jarvis_core::{assistant, mcp};
    use serde_json::json;
    let env = setup("echo", &[]);
    let mut store = Store::open(&env.db).unwrap();
    let dir = env._dir.path().join("data");
    let builders = jarvis_core::selfbuild::ensure_team(&mut store, env._dir.path()).unwrap();
    let lead = store.lead(&builders.id).unwrap();
    store.update_runtime(&lead.id, |rt| rt.session_id = Some("old-dev".into())).unwrap();
    let id = assistant::ID;
    for (n, text) in ["Välj själv", "Fortsätt där vi slutade"].iter().enumerate() {
        assistant::send(&mut store, &env.sup, &dir, text, &[]).unwrap();
        wait_for(&env, "personal reply", |s| s.messages(id, 10).unwrap().len() == 2 * (n + 1));
        let history = store.messages(id, 10).unwrap();
        assert!(history.iter().any(|m| m.from == "Anton" && m.to == USER && m.text.contains(text)));
        assert!(!env.sup.is_quick_answering(id));
        assert!(store.pending_inbox(&lead.id).unwrap().is_empty());
        env.sup.stop(id).unwrap();
    }
    let me = store.member_by_name(id, "Anton").unwrap().unwrap();
    assert!(!me.is_lead);
    assert_eq!(store.runtime(&me.id).session_id.as_deref(), Some("resumed-session"));
    assert_eq!(store.runtime(&lead.id).session_id.as_deref(), Some("old-dev"));
    assert_ne!(store.team(id).unwrap().project_path, builders.project_path);
    assert!(store.teams().unwrap().iter().all(|t| t.id != id));
    assert!(store.add_member(&Member::new(id, "dev", false)).is_err());
    assert!(store.delete_team(id).is_err());
    let ctx = mcp::McpContext { db: env.db.clone(), team_id: id.into(), member: me.name, approval_timeout: Duration::ZERO };
    let listed = mcp::call_tool(&ctx, &mut store, "list_teams", &json!({}));
    assert!(listed.to_string().contains("alpha") && listed.to_string().contains("Jarvis"), "{listed}");
    let sent = mcp::call_tool(&ctx, &mut store, "send_to_team", &json!({"team":"alpha","text":"Kör min plan"}));
    assert_eq!(sent["isError"], false, "{sent}");
    let target = store.lead(&env.team).unwrap();
    let inbox = store.pending_inbox(&target.id).unwrap();
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].text, "Kör min plan");
    assert_eq!(store.messages(id, 10).unwrap().len(), 4);
}

#[test]
fn direct_anton_keeps_the_handoff_key_after_a_report_and_restart() {
    use jarvis_core::{assistant, delegation, mcp, org};
    use serde_json::json;
    let env = setup("echo", &[]);
    let mut store = Store::open(&env.db).unwrap();
    assistant::ensure(&mut store, &env._dir.path().join("data")).unwrap();
    let lead = store.lead(&env.team).unwrap();
    let ctx = mcp::McpContext {
        db: env.db.clone(), team_id: assistant::ID.into(), member: assistant::NAME.into(), approval_timeout: Duration::ZERO,
    };
    let send = |store: &mut Store, text: &str| mcp::call_tool(&ctx, store, "send_to_team",
        &json!({"team":"alpha","text":text,"idempotency_key":"calendar-check-1"}));
    let brief = "Check the January calendar";
    let first = send(&mut store, brief);
    assert_eq!(first["isError"], false, "{first}");
    let inbox = store.pending_inbox(&lead.id).unwrap();
    assert_eq!(inbox.len(), 1);
    let request = &inbox[0].id;
    store.mark_delivered(&lead.id, std::slice::from_ref(request)).unwrap();
    delegation::report(&store, &env.team, &lead.name, request, "Checked January").unwrap();
    store.set_meta(&delegation::start_key(&env.team), "").unwrap();
    drop(store);

    // Neither an outstanding request nor the short content window should mask a lost key.
    let db = rusqlite::Connection::open(&env.db).unwrap();
    let aged = db.execute(
        "UPDATE org_routed_requests SET created_at=0 WHERE message_id=?1", [request],
    ).unwrap();
    // Both lookups must refer to the same delivery. Only the explicit key survives expiry.
    assert_eq!(aged, 2);
    let content = format!("anton:{}", org::route_key_for_content(&env.team, brief));
    let (keys, aliases): (i64, i64) = db.query_row(
        "SELECT SUM(idempotency_key GLOB 'anton:explicit:*'), SUM(idempotency_key=?2)
         FROM org_routed_requests WHERE message_id=?1 AND created_at=0",
        [request, &content], |row| Ok((row.get(0)?, row.get(1)?)),
    ).unwrap();
    assert_eq!((keys, aliases), (1, 1));
    drop(db);
    let mut reopened = Store::open(&env.db).unwrap();
    let replay = send(&mut reopened, brief);
    let changed = send(&mut reopened, "Check the February calendar");
    let messages = reopened.messages(&env.team, 10).unwrap();
    assert_eq!(messages.len(), 1, "replay {replay}, conflicting reuse {changed}");
    assert_eq!(messages[0].id, *request);
    let events = org::events_for_team(&reopened, &env.team, 20).unwrap();
    assert_eq!(events.iter().filter(|e| e.event_type == "request.routed").count(), 1);
    assert!(reopened.pending_inbox(&lead.id).unwrap().is_empty());
    // The original report wakes Anton. A replay must not wake the project.
    assert_eq!(delegation::requested_starts(&reopened).unwrap(), [assistant::ID]);
    assert_eq!(replay["isError"], false, "{replay}");
    assert!(replay["content"][0]["text"].as_str().unwrap().contains(request), "{replay}");
    assert_eq!(changed["isError"], true, "{changed}");
}

mod direct_handoff_retries {
    use super::*;
    use jarvis_core::{assistant, delegation, mcp, org, threads};
    use serde_json::json;

    const BRIEF: &str = "Check January";
    const KEY: Option<&str> = Some("check-1");

    fn project() -> (Env, Store, Member) {
        let env = setup("echo", &[]);
        let mut store = Store::open(&env.db).unwrap();
        assistant::ensure(&mut store, &env._dir.path().join("data")).unwrap();
        let lead = store.lead(&env.team).unwrap();
        (env, store, lead)
    }

    fn send(store: &mut Store, text: &str, key: Option<&str>) -> Result<String, String> {
        send_from(store, assistant::ID, text, key)
    }

    fn send_from(store: &mut Store, chat: &str, text: &str, key: Option<&str>) -> Result<String, String> {
        let ctx = mcp::McpContext {
            db: store.path().to_owned(), team_id: chat.into(), member: assistant::NAME.into(), approval_timeout: Duration::ZERO,
        };
        let mut args = json!({"team":"alpha","text":text});
        if let Some(key) = key { args["idempotency_key"] = json!(key); }
        let reply = mcp::call_tool(&ctx, store, "send_to_team", &args);
        let text = reply["content"][0]["text"].as_str().unwrap().to_owned();
        if reply["isError"].as_bool().unwrap() { Err(text) } else { Ok(text) }
    }

    fn expire(store: &Store, id: &str) {
        let aged = rusqlite::Connection::open(store.path()).unwrap().execute(
            "UPDATE org_routed_requests SET created_at=0 WHERE message_id=?1", [id],
        ).unwrap();
        assert!(aged > 0);
    }

    fn report(store: &Store, lead: &Member, id: &str) {
        store.mark_delivered(&lead.id, &[id.to_owned()]).unwrap();
        delegation::report(store, &lead.team_id, &lead.name, id, "January checked").unwrap();
    }

    fn deliveries(store: &Store, team: &str, expected: usize) {
        let events = org::events_for_team(store, team, 20).unwrap();
        assert_eq!(events.iter().filter(|e| e.event_type == "request.routed").count(), expected);
        assert_eq!(store.messages(team, 20).unwrap().len(), expected);
    }

    fn pending_ids(store: &Store, lead: &Member) -> Vec<String> {
        store.pending_inbox(&lead.id).unwrap().into_iter().map(|m| m.id).collect()
    }

    // The content lookup points at the last request, even when only older work remains.
    fn newest_closed(keys: &[&str], cancelled: bool) -> (Env, Store, Member, Vec<String>) {
        let (env, mut store, lead) = project();
        for &key in keys {
            send(&mut store, BRIEF, Some(key)).unwrap();
        }
        let ids = pending_ids(&store, &lead);
        assert_eq!(ids.len(), keys.len());
        let latest = ids.last().unwrap();
        if cancelled {
            delegation::follow::end(&store, latest).unwrap();
        } else {
            report(&store, &lead, latest);
        }
        for id in &ids { expire(&store, id); }
        store.set_meta(&delegation::start_key(&env.team), "").unwrap();
        drop(store);
        let reopened = Store::open(&env.db).unwrap();
        assert_eq!(pending_ids(&reopened, &lead), ids[..ids.len() - 1]);
        (env, reopened, lead, ids)
    }

    #[test]
    fn older_handoff_is_reused_when_only_the_newest_closed() {
        for cancelled in [false, true] {
            let (env, mut store, lead, ids) = newest_closed(&["check-1", "check-2"], cancelled);
            let reply = send(&mut store, "  CHECK   January ", None).unwrap();
            assert!(reply.contains(&ids[0]) && !reply.contains(&ids[1]), "{reply}");
            assert_eq!(pending_ids(&store, &lead), ids[..1]);
            assert!(!delegation::requested_starts(&store).unwrap().contains(&env.team));
            let closed = send(&mut store, BRIEF, Some("check-2")).unwrap();
            assert!(closed.contains(&ids[1]) && closed.contains("closed"), "{closed}");
            deliveries(&store, &env.team, 2);
        }
    }

    #[test]
    fn older_handoffs_require_an_explicit_key_if_several_are_still_open() {
        let (env, mut store, lead, ids) = newest_closed(&["check-1", "check-2", "check-3"], true);
        let error = send(&mut store, BRIEF, None).unwrap_err();
        assert!(error.contains("idempotency_key"), "{error}");
        assert_eq!(pending_ids(&store, &lead), ids[..2]);
        assert!(!delegation::requested_starts(&store).unwrap().contains(&env.team));
        assert!(send(&mut store, BRIEF, Some("check-2")).unwrap().contains(&ids[1]));
        deliveries(&store, &env.team, 3);
    }

    #[test]
    fn older_handoffs_in_two_chats_require_a_key_even_when_the_latest_is_open() {
        check_two_chats(Overlap::BothExpired);
    }

    #[test]
    fn two_fresh_handoffs_in_different_chats_require_a_key() {
        check_two_chats(Overlap::BothRecent);
    }

    #[test]
    fn a_fresh_handoff_cannot_hide_an_older_open_request_in_another_chat() {
        check_two_chats(Overlap::FirstExpired);
    }

    #[test]
    fn a_fresh_report_cannot_hide_an_older_open_request_in_another_chat() {
        check_two_chats(Overlap::FirstExpiredLatestReported);
    }

    enum Overlap {
        BothExpired,
        BothRecent,
        FirstExpired,
        FirstExpiredLatestReported,
    }

    fn check_two_chats(overlap: Overlap) {
        let (env, mut store, lead) = project();
        let data = env._dir.path().join("data");
        let a = threads::create(&mut store, &data, "A", None).unwrap();
        let b = threads::create(&mut store, &data, "B", None).unwrap();
        send_from(&mut store, &a.id, BRIEF, KEY).unwrap();
        send_from(&mut store, &b.id, BRIEF, Some("check-2")).unwrap();
        let ids = pending_ids(&store, &lead);
        assert_eq!(ids.len(), 2);
        if !matches!(overlap, Overlap::BothRecent) { expire(&store, &ids[0]); }
        if matches!(overlap, Overlap::BothExpired) { expire(&store, &ids[1]); }
        let open = if matches!(overlap, Overlap::FirstExpiredLatestReported) {
            report(&store, &lead, &ids[1]);
            &ids[..1]
        } else {
            &ids[..]
        };
        store.set_meta(&delegation::start_key(&env.team), "").unwrap();
        drop(store);

        let mut store = Store::open(&env.db).unwrap();
        let error = send_from(&mut store, &a.id, BRIEF, None).unwrap_err();
        assert!(error.contains("idempotency_key"), "{error}");
        for (chat, key, id) in [(&a.id, KEY, &ids[0]), (&b.id, Some("check-2"), &ids[1])] {
            let reply = send_from(&mut store, chat, BRIEF, key).unwrap();
            assert!(reply.contains(id) && !reply.contains("Another conversation"), "{reply}");
        }
        assert_eq!(pending_ids(&store, &lead), open);
        assert!(!delegation::requested_starts(&store).unwrap().contains(&env.team));
        deliveries(&store, &env.team, 2);
        for id in open { report(&store, &lead, id); }
        for (chat, expected) in [(&a.id, &ids[0]), (&b.id, &ids[1])] {
            let reports: Vec<_> = store.messages(chat, 20).unwrap().into_iter()
                .filter(|m| m.from == delegation::RESULT).collect();
            assert_eq!(reports.len(), 1);
            assert!(reports[0].text.contains(expected), "{}", reports[0].text);
        }
    }

    #[test]
    fn older_handoff_does_not_consume_a_distinct_explicit_job() {
        let (env, mut store, lead, ids) = newest_closed(&["check-1", "check-2"], false);
        send(&mut store, BRIEF, Some("check-3")).unwrap();
        let pending = pending_ids(&store, &lead);
        assert_eq!(pending.len(), 2);
        assert_eq!(pending[0], ids[0]);
        assert!(!ids.contains(&pending[1]));
        deliveries(&store, &env.team, 3);
    }

    #[test]
    fn older_handoff_already_picked_up_allows_a_later_owner_instruction() {
        let (env, mut store, lead, ids) = newest_closed(&["check-1", "check-2"], false);
        store.mark_delivered(&lead.id, &ids[..1]).unwrap();
        store.send_message(assistant::ID, USER, assistant::NAME, "Check January again").unwrap();
        send(&mut store, BRIEF, None).unwrap();
        let pending = pending_ids(&store, &lead);
        assert_eq!(pending.len(), 1);
        assert!(!ids.contains(&pending[0]));
        deliveries(&store, &env.team, 3);
    }

    #[test]
    fn adding_a_key_to_an_old_pending_request_preserves_its_thread_and_binds_the_key() {
        let (env, mut store, lead) = project();
        let thread = threads::create(&mut store, &env._dir.path().join("data"), "January", None).unwrap();
        // A pre-upgrade handoff only recorded its content, even when the caller supplied a key.
        delegation::delegate_from(&mut store, &thread.id, "alpha", BRIEF, None).unwrap();
        let original = store.pending_inbox(&lead.id).unwrap()[0].id.clone();
        expire(&store, &original);
        store.set_meta(&delegation::start_key(&env.team), "").unwrap();
        drop(store);
        let mut store = Store::open(&env.db).unwrap();
        let retry = send(&mut store, "  CHECK   January ", KEY).unwrap();
        assert!(retry.contains(&original), "{retry}");
        deliveries(&store, &env.team, 1);
        assert_eq!(store.pending_inbox(&lead.id).unwrap().len(), 1);
        assert!(!delegation::requested_starts(&store).unwrap().contains(&env.team));
        report(&store, &lead, &original);
        let reports = |chat: &str| store.messages(chat, 20).unwrap().iter().filter(|m| m.from == delegation::RESULT).count();
        assert_eq!((reports(&thread.id), reports(assistant::ID)), (1, 0));
        drop(store);
        let mut store = Store::open(&env.db).unwrap();
        assert!(send(&mut store, BRIEF, KEY).unwrap().contains(&original));
        assert!(send(&mut store, "Check February", KEY).is_err());
        deliveries(&store, &env.team, 1);
        // Binding the key did not restart the original content window.
        assert!(!send(&mut store, BRIEF, None).unwrap().contains(&original));
        deliveries(&store, &env.team, 2);
    }

    #[test]
    fn an_unkeyed_retry_finds_outstanding_keyed_work_after_the_content_window() {
        let (env, mut store, lead) = project();
        send(&mut store, BRIEF, KEY).unwrap();
        let original = store.pending_inbox(&lead.id).unwrap()[0].id.clone();
        expire(&store, &original);
        drop(store);
        let mut store = Store::open(&env.db).unwrap();
        let retry = send(&mut store, BRIEF, None).unwrap();
        assert!(retry.contains(&original), "{retry}");
        deliveries(&store, &env.team, 1);
        report(&store, &lead, &original);
        send(&mut store, BRIEF, None).unwrap();
        deliveries(&store, &env.team, 2);
        assert!(send(&mut store, BRIEF, KEY).unwrap().contains(&original));
        assert_eq!(store.pending_inbox(&lead.id).unwrap().len(), 1);
    }

    #[test]
    fn a_recent_report_still_protects_a_retry_with_or_without_the_key() {
        for (first, retry) in [(None, KEY), (KEY, None)] {
            let (env, mut store, lead) = project();
            send(&mut store, BRIEF, first).unwrap();
            let original = store.pending_inbox(&lead.id).unwrap()[0].id.clone();
            report(&store, &lead, &original);
            let reply = send(&mut store, BRIEF, retry).unwrap();
            assert!(reply.contains(&original), "{first:?} to {retry:?}: {reply}");
            assert!(store.pending_inbox(&lead.id).unwrap().is_empty());
            deliveries(&store, &env.team, 1);
        }
    }

    #[test]
    fn an_old_report_does_not_absorb_a_new_explicit_request() {
        let (env, mut store, lead) = project();
        send(&mut store, BRIEF, None).unwrap();
        let original = store.pending_inbox(&lead.id).unwrap()[0].id.clone();
        report(&store, &lead, &original);
        expire(&store, &original);
        send(&mut store, BRIEF, KEY).unwrap();
        let pending = store.pending_inbox(&lead.id).unwrap();
        assert_eq!(pending.len(), 1);
        assert_ne!(pending[0].id, original);
        deliveries(&store, &env.team, 2);
    }

    #[test]
    fn a_replay_after_a_report_or_owner_cancellation_does_not_wait_for_another_report() {
        for cancelled in [false, true] {
            let (env, mut store, lead) = project();
            send(&mut store, BRIEF, KEY).unwrap();
            let original = store.pending_inbox(&lead.id).unwrap()[0].id.clone();
            store.set_meta(&delegation::start_key(&env.team), "").unwrap();
            if cancelled {
                delegation::follow::end(&store, &original).unwrap();
            } else {
                report(&store, &lead, &original);
            }
            let replay = send(&mut store, BRIEF, KEY).unwrap();
            assert!(replay.contains(&original), "{replay}");
            assert!(!replay.contains("Wait for its report"), "cancelled {cancelled}: {replay}");
            assert!(replay.contains("closed") && replay.contains("Do not claim completion"), "{replay}");
            assert!(store.pending_inbox(&lead.id).unwrap().is_empty());
            assert!(!delegation::requested_starts(&store).unwrap().contains(&env.team));
            deliveries(&store, &env.team, 1);
        }
    }

    #[test]
    fn simultaneous_keyed_and_unkeyed_sends_share_one_delivery() {
        let (env, mut store, lead) = project();
        let db = &env.db;
        let ready = std::sync::Barrier::new(2);
        let (keyed, plain) = std::thread::scope(|scope| {
            let other = scope.spawn(|| {
                let connection = Store::open(db);
                ready.wait();
                send(&mut connection.unwrap(), BRIEF, KEY)
            });
            ready.wait();
            let plain = send(&mut store, BRIEF, None);
            (other.join().unwrap().unwrap(), plain.unwrap())
        });
        let pending = store.pending_inbox(&lead.id).unwrap();
        assert_eq!(pending.len(), 1, "{keyed} / {plain}");
        assert!(keyed.contains(&pending[0].id) && plain.contains(&pending[0].id));
        assert!(send(&mut store, "Check February", KEY).is_err());
        deliveries(&store, &env.team, 1);
    }

    #[test]
    fn distinct_explicit_keys_can_request_the_same_work_twice() {
        let (env, mut store, lead) = project();
        for key in [KEY, Some("check-2")] {
            send(&mut store, BRIEF, key).unwrap();
        }
        let pending = store.pending_inbox(&lead.id).unwrap();
        assert_eq!(pending.len(), 2);
        for (key, request) in [KEY, Some("check-2")].into_iter().zip(&pending) {
            assert!(send(&mut store, BRIEF, key).unwrap().contains(&request.id));
        }
        deliveries(&store, &env.team, 2);
    }
}

#[test]
fn direct_anton_provisions_workers_runs_the_lead_and_receives_one_private_report() {
    use jarvis_core::{assistant, mcp};
    use serde_json::json;
    let env = setup("echo", &[]);
    let mut store = Store::open(&env.db).unwrap();
    let dir = env._dir.path().join("data");
    assistant::ensure(&mut store, &dir).unwrap();
    let id = assistant::ID;
    let ctx = mcp::McpContext { db: env.db.clone(), team_id: id.into(), member: "Anton".into(), approval_timeout: Duration::ZERO };
    let other = mcp::McpContext { db: env.db.clone(), team_id: env.team.clone(), member: "lead".into(), approval_timeout: Duration::ZERO };
    let mut anton = store.member_by_name(id, "Anton").unwrap().unwrap();
    anton.provider = Provider::Claude;
    anton.model = "echo".into();
    assistant::configure(&mut store, &anton).unwrap();
    env.sup.launch(id, LaunchOptions::default()).unwrap();
    let args = json!({"team":"Orion","text":"Sammanställ anteckningarna","roles":["researcher","writer"]});
    assert_eq!(mcp::call_tool(&other, &mut store, "start_team", &args)["isError"], true);
    for invalid in [json!({"team":"..","text":"X","roles":["writer"]}),json!({"team":"Orion","text":"X","roles":[]}),json!({"team":"Orion","text":"X","roles":["a","b","c","d","e","f"]})] {
        assert_eq!(mcp::call_tool(&ctx, &mut store, "start_team", &invalid)["isError"], true);
    }
    let started = mcp::call_tool(&ctx, &mut store, "start_team", &args);
    assert_eq!(started["isError"], false, "{started}");
    let project = store.team_by_name("Orion").unwrap().unwrap();
    let members = store.members(&project.id).unwrap();
    assert_eq!(members.len(), 3);
    assert_eq!(project.permission_mode, PermissionMode::Auto);
    let lead = store.lead(&project.id).unwrap();
    let inbox = store.pending_inbox(&lead.id).unwrap();
    assert_eq!(inbox.len(), 1);
    let report = json!({"request":inbox[0].id,"text":"Texten är kontrollerad."});
    let lead_ctx = mcp::McpContext { db: env.db.clone(), team_id: project.id.clone(), member: lead.name.clone(), approval_timeout: Duration::ZERO };
    assert_eq!(mcp::call_tool(&other, &mut store, "report_to_anton", &report)["isError"], true);
    wait_for(&env, "the project to start", |_| env.sup.is_launched(&project.id));
    let reply = mcp::call_tool(&lead_ctx, &mut store, "report_to_anton", &report);
    assert_eq!(reply["isError"], false, "{reply}");
    assert_eq!(mcp::call_tool(&lead_ctx, &mut store, "report_to_anton", &report)["isError"], true);
    assert!(store.messages(id, 20).unwrap().iter().all(|m| m.to != USER && m.from != USER));
    wait_for(&env, "Anton's summary", |s| s.messages(id, 20).unwrap().iter().any(|m| m.from == "Anton" && m.to == USER));
    let more = json!({"team":"orion","text":"Följ upp","roles":["developer"]});
    assert_eq!(mcp::call_tool(&ctx, &mut store, "start_team", &more)["isError"], false);
    assert_eq!(store.members(&project.id).unwrap().len(), 3, "reused, no duplicates");
    env.sup.stop(&project.id).unwrap();
    env.sup.tick_at(now_ms()).unwrap();
    assert!(!env.sup.is_launched(&project.id), "owner stop wins over a queued start");
}

#[test]
fn brief_runs_a_turn_and_reply_reaches_user() {
    let env = setup("echo", &[]);
    env.sup
        .launch(&env.team, LaunchOptions { brief: Some("Build the CSV export".into()), ..Default::default() })
        .unwrap();
    wait_for(&env, "reply in chat", |s| {
        s.messages(&env.team, 50).unwrap().iter().any(|m| m.from == "lead" && m.to == "user")
    });
    let s = Store::open(&env.db).unwrap();
    let lead = s.lead(&env.team).unwrap();
    let reply = s.messages(&env.team, 50).unwrap().into_iter().find(|m| m.from == "lead").unwrap();
    assert!(reply.text.contains("Build the CSV export"), "{}", reply.text);
    wait_for(&env, "idle", |s| s.runtime(&lead.id).status == RunStatus::Idle);
    let rt = s.runtime(&lead.id);
    assert_eq!(rt.session_id.as_deref(), Some("fake-session"));
    assert_eq!(rt.turns, 1);
    assert!(rt.cost_usd > 0.0);
    assert!(s.recent_logs(&env.team, 50).unwrap().iter().any(|l| l.kind == LogKind::Tool));
    // Second message resumes the same session.
    {
        let mut s2 = Store::open(&env.db).unwrap();
        s2.send_message(&env.team, "user", "lead", "status?").unwrap();
    }
    wait_for(&env, "resumed", |s| s.runtime(&lead.id).session_id.as_deref() == Some("resumed-session"));
    env.sup.stop(&env.team).unwrap();
    assert_eq!(s.runtime(&lead.id).status, RunStatus::Offline);
}

#[test]
fn anton_releases_only_abandoned_managed_checkouts() {
    let env = setup("ok", &[("dev", "ok"), ("other", "ok")]);
    let s = Store::open(&env.db).unwrap();
    env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
    let stale = s.create_task(&env.team, "First", "", Some("dev"), "lead").unwrap();
    let recent = s.create_task(&env.team, "Second", "", Some("other"), "lead").unwrap();
    let dev = s.member_by_name(&env.team, "dev").unwrap().unwrap();
    s.update_runtime(&dev.id, |r| r.status=RunStatus::Idle).unwrap();
    s.claim_task(&stale.id, "dev", 0).unwrap();
    s.claim_task(&recent.id, "other", 0).unwrap();
    let old = now_ms() - jarvis_core::monitor::HOUR_MS;
    let conn = rusqlite::Connection::open(&env.db).unwrap();
    conn.execute("UPDATE tasks SET checkout_at=?1,updated_at=?1 WHERE id=?2", rusqlite::params![old,stale.id]).unwrap();
    conn.execute("UPDATE runtime SET updated_at=?1 WHERE member_id=?2", rusqlite::params![old,dev.id]).unwrap();
    env.sup.tick_at(now_ms()).unwrap();
    assert!(s.task(&stale.id).unwrap().checkout_by.is_some(), "unmanaged");
    s.set_meta(&format!("anton_managed:{}",env.team),"1").unwrap();
    jarvis_core::monitor::set_anton_paused(&s,true).unwrap();
    env.sup.tick_at(now_ms()).unwrap();
    assert!(s.task(&stale.id).unwrap().checkout_by.is_some(), "paused");
    jarvis_core::monitor::set_anton_paused(&s,false).unwrap();
    env.sup.tick_at(now_ms()).unwrap();
    assert!(s.task(&stale.id).unwrap().checkout_by.is_none(), "stale managed lock remained");
    assert_eq!(s.task(&stale.id).unwrap().assignee.as_deref(),Some("dev"));
    assert!(s.task(&recent.id).unwrap().checkout_by.is_some(), "recent");
    assert!(s.pending_inbox(&dev.id).unwrap().is_empty());
    assert!(!env.sup.is_running(&dev.id));
}

fn managed_routing_fixture(name: &str) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("jarvis.db");
    let mut store = Store::open(&db).unwrap();
    jarvis_core::adaptive::set_default_service(&store, Provider::Claude).unwrap();
    jarvis_core::delegation::delegate(
        &mut store, name, "Fix the typo", Some(&["developer".into()]),
    ).unwrap();
    let team = store.team_by_name(name).unwrap().unwrap().id;
    let program = fake();
    let sup = Supervisor::new(db.clone(), dir.path().join("data"), "fixture".into(), Arc::new(move |_| {
        // The fake CLI reads the first --model. Keep real adaptive routing enabled.
        Some(CliCommand { program: program.clone(), prefix_args: vec!["--model".into(), "quota-before-work".into()] })
    }));
    sup.use_single_voice();
    sup.launch(&team, LaunchOptions::default()).unwrap();
    Env { _dir: dir, db, sup, team }
}

fn run_managed_refusal(env: &Env, member: &str) {
    // Let the watcher finish its first refusal without dispatching the next attempt.
    env.sup.tick_at(now_ms()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    while env.sup.is_running(member) {
        assert!(Instant::now() < deadline, "the fake refusal never settled");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn check_managed_rotation(all_blocked: bool) -> Env {
    use jarvis_core::quota::{self, AccountQuota, QuotaWindow};
    let env = managed_routing_fixture("Product");
    let store = Store::open(&env.db).unwrap();
    let lead = store.lead(&env.team).unwrap();
    let original = store.pending_inbox(&lead.id).unwrap()[0].id.clone();
    let now = now_ms();
    for (id, provider, blocked) in [
        ("A", Provider::Claude, true), ("B", Provider::Claude, all_blocked),
        ("C", Provider::Codex, false),
    ] {
        store.add_account(&Account {
            id: id.into(), name: id.into(), provider, config_dir: String::new(), created_at: now,
        }).unwrap();
        quota::save(&store, &AccountQuota {
            provider, account_id: Some(id.into()), plan: None, note: None, checked_at_ms: now,
            windows: vec![QuotaWindow {
                label: "Veckogräns".into(), remaining_pct: Some(0), status: "rate-limited".into(),
                resets_at_ms: Some(if blocked { now + 3_600_000 } else { now - 1 }),
            }],
        });
        assert_eq!(quota::exhausted(&quota::load(&store, provider, Some(id)).unwrap(), now), blocked);
    }

    run_managed_refusal(&env, &lead.id);
    let saved = store.lead(&env.team).unwrap();
    assert_eq!(saved.provider, Provider::Claude);
    let queued = store.pending_inbox(&saved.id).unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].id, original);
    let rt = store.runtime(&saved.id);
    if all_blocked {
        assert_eq!(saved.account_id, None, "rotation selected a known exhausted account");
        assert!(matches!(rt.status, RunStatus::Paused | RunStatus::Error));
        assert!(!jarvis_core::supervisor::humanize_error(rt.last_error.as_deref().unwrap()).contains("byter konto"));
        env.sup.tick_at(now_ms()).unwrap();
    } else {
        assert_eq!(saved.account_id.as_deref(), Some("B"), "skipped the available backup");
        assert_eq!(rt.status, RunStatus::Idle);
        assert!(rt.session_id.is_none());
    }
    assert_eq!(jarvis_core::org::list_runs_for_team(&store, &env.team, 8).unwrap().len(), 1);
    env
}

#[test]
fn managed_routing_skips_an_exhausted_backup_on_the_selected_service() {
    check_managed_rotation(false);
}

#[test]
fn managed_routing_keeps_the_request_when_all_backups_are_exhausted() {
    check_managed_rotation(true);
}

#[test]
fn managed_routing_relaunch_resets_the_backup_search() {
    // B was selected but has never received the request. Change services before dispatch.
    let env = check_managed_rotation(false);
    let store = Store::open(&env.db).unwrap();
    let lead = store.lead(&env.team).unwrap();
    let request = store.pending_inbox(&lead.id).unwrap()[0].id.clone();
    for provider in [Provider::Codex, Provider::Claude] {
        env.sup.relaunch(&env.team, managed_override(provider, None)).unwrap();
        let current = store.lead(&env.team).unwrap();
        assert_eq!(current.provider, provider);
        assert_eq!(current.account_id, None);
    }
    run_managed_refusal(&env, &lead.id);
    assert_eq!(store.lead(&env.team).unwrap().account_id.as_deref(), Some("B"),
        "a prior launch consumed the new service's fallback attempts");
    let queued = store.pending_inbox(&lead.id).unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].id, request);
    assert_eq!(jarvis_core::org::list_runs_for_team(&store, &env.team, 8).unwrap().len(), 2);
}

#[test]
fn managed_routing_checks_legacy_go_limits_before_dispatch_and_resumes_after_reset() {
    use jarvis_core::quota::{self, AccountQuota, QuotaWindow};
    for (model, uses_go) in [
        ("deepseek/deepseek-flash", false),
        ("opencode/deepseek-v4.1-flash-free", false),
        (jarvis_core::adaptive::FLASH, true),
        ("  OPENCODE-GO/DeepSeek-V4-Pro ", true),
    ] {
        let env = setup("echo", &[("developer", model)]);
        let mut store = Store::open(&env.db).unwrap();
        let mut worker = store.member_by_name(&env.team, "developer").unwrap().unwrap();
        worker.provider = Provider::OpenCode;
        store.update_member(&worker).unwrap();
        let now = now_ms();
        let mut limit = AccountQuota {
            provider: worker.provider, account_id: None, plan: None, note: None, checked_at_ms: now,
            windows: vec![QuotaWindow {
                label: "Veckogräns".into(), remaining_pct: Some(0), status: "rate-limited".into(),
                resets_at_ms: Some(now + 3_600_000),
            }],
        };
        quota::save(&store, &limit);
        env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
        let request = store.send_message(&env.team, "lead", "developer", "Check the fixture").unwrap();
        if uses_go {
            env.sup.tick_at(now_ms()).unwrap();
            assert!(jarvis_core::org::list_runs_for_team(&store, &env.team, 8).unwrap().is_empty(),
                "{model} started with no Go quota");
            let queued = store.pending_inbox(&worker.id).unwrap();
            assert_eq!(queued.len(), 1);
            assert_eq!(queued[0].id, request.id);
            limit.windows[0].resets_at_ms = Some(now - 1);
            quota::save(&store, &limit);
        }
        env.sup.tick_at(now_ms()).unwrap();
        assert_eq!(jarvis_core::org::list_runs_for_team(&store, &env.team, 8).unwrap().len(), 1,
            "{model} should be available");
    }
}

#[test]
fn quota_rotation_tries_every_account_once_and_never_replays_partial_work() {
    for model in ["quota-before-work", "quota-after-tool", "quota-after-reply"] {
        let env = setup(model, &[]);
        let s = Store::open(&env.db).unwrap();
        let lead = s.lead(&env.team).unwrap();
        let backup = Account {
            id: new_id(),
            name: "test account".into(),
            provider: lead.provider,
            config_dir: String::new(),
            created_at: now_ms(),
        };
        s.add_account(&backup).unwrap();
        env.sup.use_single_voice();
        env.sup.launch(&env.team, LaunchOptions {
            brief: Some("Test the calendar once".into()),
            ..Default::default()
        }).unwrap();
        let ledger = || jarvis_core::org::list_runs_for_team(&s, &env.team, 8).unwrap();
        wait_for(&env, "quota stop", |s| {
            s.runtime(&lead.id).status == RunStatus::Error && !env.sup.is_running(&lead.id)
        });
        let attempted = ledger().len();
        let safe = model == "quota-before-work";
        eprintln!("{model} attempts {attempted}");
        assert_eq!(attempted, 2, "both accounts get one attempt for {model}");
        let after = s.member(&lead.id).unwrap();
        assert_eq!(after.account_id, Some(backup.id));
        let rt = s.runtime(&lead.id);
        assert!(rt.last_error.unwrap().contains("usage limit"));
        let inbox = s.pending_inbox(&lead.id).unwrap();
        if safe {
            assert_eq!(inbox.len(), 1);
            assert!(inbox[0].text.contains("Test the calendar once"));
        } else {
            assert!(inbox.is_empty(), "work with uncertain effects was queued as if it had never started");
        }
        env.sup.tick_at(now_ms()).unwrap();
        assert_eq!(ledger().len(), attempted);
    }
}

#[test]
fn quota_after_progress_is_not_replayed_when_the_team_restarts() {
    for model in ["quota-after-tool", "quota-after-reply"] {
        let env = setup(model, &[]);
        let s = Store::open(&env.db).unwrap();
        let lead = s.lead(&env.team).unwrap();
        env.sup.use_single_voice();
        env.sup.launch(&env.team, LaunchOptions {
            brief: Some("Add one calendar entry".into()),
            ..Default::default()
        }).unwrap();
        wait_for(&env, "interrupted after work", |s| {
            s.runtime(&lead.id).status == RunStatus::Error && !env.sup.is_running(&lead.id)
        });
        let saved = s.messages(&env.team, 10).unwrap().into_iter()
            .find(|m| m.text == "Add one calendar entry").unwrap();
        env.sup.stop(&env.team).unwrap();
        env.sup.recover().unwrap();
        env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
        env.sup.tick_at(now_ms()).unwrap();
        let runs = jarvis_core::org::list_runs_for_team(&s, &env.team, 10).unwrap();
        assert_eq!(runs.len(), 1, "{model}: restarted work with uncertain effects");
        assert_eq!(s.message(&saved.id).unwrap().unwrap().text, saved.text);
        assert!(s.pending_inbox(&lead.id).unwrap().is_empty());
    }
}

#[test]
fn retry_after_partial_work_checks_state_before_continuing_once() {
    check_interrupted_retry(false);
}

#[test]
fn retry_after_relaunch_still_allows_the_owner_to_check_interrupted_work() {
    check_interrupted_retry(true);
}

fn check_interrupted_retry(relaunch: bool) {
    let env = setup("quota-after-tool", &[]);
    let s = Store::open(&env.db).unwrap();
    let mut lead = s.lead(&env.team).unwrap();
    env.sup.use_single_voice();
    env.sup.launch(&env.team, LaunchOptions {
        brief: Some("Add one calendar entry".into()),
        ..Default::default()
    }).unwrap();
    wait_for(&env, "interrupted after work", |s| {
        s.runtime(&lead.id).status == RunStatus::Error && !env.sup.is_running(&lead.id)
    });
    let why = s.runtime(&lead.id).last_error.unwrap();
    let notice = jarvis_core::supervisor::humanize_error(&why);
    assert!(!notice.contains("byter konto"), "false account switch: {notice}");
    assert!(s.pending_inbox(&lead.id).unwrap().is_empty());
    if relaunch {
        env.sup.relaunch(&env.team, LaunchOptions::default()).unwrap();
        env.sup.tick_at(now_ms()).unwrap();
        assert_eq!(jarvis_core::org::list_runs_for_team(&s, &env.team, 10).unwrap().len(), 1);
        assert_eq!(s.runtime(&lead.id).status, RunStatus::Error, "the interruption lost its retry control");
        assert!(s.pending_inbox(&lead.id).unwrap().is_empty());
    }
    lead.model = "check-continuation".into();
    s.update_member(&lead).unwrap();
    env.sup.resume(&lead.id).unwrap();
    env.sup.resume(&lead.id).unwrap();
    assert_eq!(s.pending_inbox(&lead.id).unwrap().len(), 1);
    wait_for(&env, "explicit recovery completed", |s| {
        s.runtime(&lead.id).turns == 1 && !env.sup.is_running(&lead.id)
    });
    let answers = s.messages(&env.team, 10).unwrap().into_iter()
        .filter(|m| m.to == USER).collect::<Vec<_>>();
    assert_eq!(answers.len(), 1);
    assert!(answers[0].text.contains("[checked-resume]"), "unguarded replay: {}", answers[0].text);
    env.sup.resume(&lead.id).unwrap();
    env.sup.tick_at(now_ms()).unwrap();
    let runs = jarvis_core::org::list_runs_for_team(&s, &env.team, 10).unwrap();
    assert_eq!(runs.len(), 2);
    assert!(s.pending_inbox(&lead.id).unwrap().is_empty());
}

/// Lets three seconds pass since the member's failure, longer than the two before a retry.
fn age_failure(env: &Env, member: &str) {
    let db = rusqlite::Connection::open(&env.db).unwrap();
    db.busy_timeout(Duration::from_secs(10)).unwrap();
    db.execute("UPDATE runtime SET updated_at=updated_at-3000 WHERE member_id=?1", [member]).unwrap();
    // Otherwise the request looks newer than the failure, which starts it at once.
    db.execute("UPDATE messages SET created_at=created_at-3000", []).unwrap();
    // The permission to retry names the failure it belongs to: "<time>:<messages>".
    db.execute(
        "UPDATE meta SET value=(SELECT updated_at FROM runtime WHERE member_id=?1)||substr(value,instr(value,':'))
         WHERE key='anton_retry:'||?1", [member],
    ).unwrap();
}

#[test]
fn anton_project_retries_overload_once_and_respects_the_pause() {
    let env=setup("fail",&[]);
    let s=Store::open(&env.db).unwrap();
    s.set_meta(&format!("anton_managed:{}",env.team),"1").unwrap();
    let lead=s.lead(&env.team).unwrap();
    env.sup.launch(&env.team,LaunchOptions{brief:Some("one".into()),..Default::default()}).unwrap();
    wait_for(&env,"first rejection",|s|s.runtime(&lead.id).status==RunStatus::Error && !env.sup.is_running(&lead.id));
    jarvis_core::monitor::set_anton_paused(&s,true).unwrap();
    age_failure(&env,&lead.id);
    env.sup.tick_at(now_ms()).unwrap();
    assert_eq!(jarvis_core::org::list_runs_for_team(&s,&env.team,10).unwrap().len(),1);
    jarvis_core::monitor::set_anton_paused(&s,false).unwrap();
    env.sup.tick_at(now_ms()).unwrap();
    assert_eq!(jarvis_core::org::list_runs_for_team(&s,&env.team,10).unwrap().len(),2,"the pause was not what held the retry");
    wait_for(&env,"one retry after resume",|s|jarvis_core::org::list_runs_for_team(s,&env.team,10).unwrap().len()==2 && !env.sup.is_running(&lead.id));
    age_failure(&env,&lead.id);
    env.sup.tick_at(now_ms()).unwrap();
    assert_eq!(jarvis_core::org::list_runs_for_team(&s,&env.team,10).unwrap().len(),2);
    assert_eq!(s.runtime(&lead.id).status,RunStatus::Error);
    assert_eq!(s.pending_inbox(&lead.id).unwrap().len(),1);
    assert_eq!(s.member(&lead.id).unwrap().model,"fail");
}

#[test]
fn failed_turn_keeps_messages_and_shows_error() {
    let env = setup("fail", &[]);
    env.sup.launch(&env.team, LaunchOptions { brief: Some("go".into()), ..Default::default() }).unwrap();
    let s = Store::open(&env.db).unwrap();
    let lead = s.lead(&env.team).unwrap();
    wait_for(&env, "error state", |s| s.runtime(&lead.id).status == RunStatus::Error);
    let rt = s.runtime(&lead.id);
    assert!(rt.last_error.unwrap().contains("model overloaded"));
    // The brief is back in the inbox, not lost, and no retry loop started.
    std::thread::sleep(Duration::from_millis(300));
    env.sup.tick_at(now_ms()).unwrap();
    assert_eq!(s.pending_inbox(&lead.id).unwrap().len(), 1);
    assert_eq!(s.runtime(&lead.id).status, RunStatus::Error);
    env.sup.stop(&env.team).unwrap();
}

#[test]
fn retry_for_one_failure_never_unpauses_a_later_interruption() {
    let env = setup("echo", &[]);
    env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
    let db = Store::open(&env.db).unwrap();
    let lead = db.lead(&env.team).unwrap();
    let error = db.update_runtime(&lead.id, |rt| rt.status = RunStatus::Error).unwrap();
    let paused = db.update_runtime(&lead.id, |rt| rt.status = RunStatus::Paused).unwrap();
    env.sup.resume_if_current(&lead.id, Some((error.status, error.updated_at))).unwrap();
    assert_eq!(db.runtime(&lead.id), paused);
    env.sup.resume_if_current(&lead.id, Some((paused.status, paused.updated_at))).unwrap();
    assert_eq!(db.runtime(&lead.id).status, RunStatus::Idle);
}

#[test]
fn retry_waits_for_a_writer_instead_of_losing_the_action() {
    let env = setup("echo", &[]);
    env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
    let writer = Store::open(&env.db).unwrap();
    let member = writer.lead(&env.team).unwrap();
    writer.update_runtime(&member.id, |rt| {
        rt.status = RunStatus::Error;
        rt.last_error = Some("pre-work refusal".into());
    }).unwrap();
    let (ready, wait) = std::sync::mpsc::channel();
    let other = std::thread::spawn(move || {
        writer.with_meta("checkpoint", |old| {
            ready.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(650));
            (old, ())
        }).unwrap();
        writer
    });
    wait.recv().unwrap();
    let result = env.sup.resume(&member.id);
    let s = other.join().unwrap();
    assert!(result.is_ok(), "lost retry under a concurrent writer: {result:?}");
    assert_eq!(s.runtime(&member.id).status, RunStatus::Idle);
}

#[test]
fn repeated_retry_cannot_reset_a_running_or_stopped_turn() {
    let env = setup("slow", &[]);
    env.sup.use_single_voice();
    env.sup.launch(&env.team, LaunchOptions {
        brief: Some("pause for the test".into()), ..Default::default()
    }).unwrap();
    let s = Store::open(&env.db).unwrap();
    let lead = s.lead(&env.team).unwrap();
    wait_for(&env, "active turn", |db| {
        db.runtime(&lead.id).status == RunStatus::Working && env.sup.is_running(&lead.id)
    });
    let started = s.runtime(&lead.id);
    env.sup.resume(&lead.id).unwrap();
    let running = s.runtime(&lead.id);
    assert_eq!(running.pid, started.pid);
    assert!(running.status.is_busy(), "retry made a running task appear idle");
    env.sup.stop(&env.team).unwrap();
    // The cancelled turn touches its row once more while it ends.
    env.sup.stop_all_and_wait(Duration::from_secs(5));
    let stopped = s.runtime(&lead.id);
    assert_eq!(stopped.status, RunStatus::Offline);
    env.sup.resume(&lead.id).unwrap();
    assert_eq!(s.runtime(&lead.id), stopped, "stale retry reversed a newer stop");
}

#[test]
fn desktop_shutdown_waits_for_twelve_real_fixture_workers_and_keeps_later_messages() {
    use jarvis_core::org::{list_runs_for_team, RunLedgerStatus};
    use jarvis_core::supervisor::process_alive;

    let env = setup("slow", &[]);
    env.sup.use_single_voice();
    let mut store = Store::open(&env.db).unwrap();
    let original = store.team(&env.team).unwrap();
    let mut leads = vec![store.lead(&env.team).unwrap()];
    for n in 1..12 {
        let team = Team { id: new_id(), name: format!("Stop fixture {n}"), ..original.clone() };
        let mut lead = Member::new(&team.id, "lead", true);
        lead.model = "slow".into();
        store.create_team(&team, std::slice::from_ref(&lead)).unwrap();
        leads.push(lead);
    }
    for lead in &leads {
        env.sup.launch(&lead.team_id, LaunchOptions {
            brief: Some("Observe the shutdown fixture".into()), ..Default::default()
        }).unwrap();
    }
    wait_for(&env, "twelve fixture processes", |db| {
        leads.iter().all(|lead| env.sup.is_running(&lead.id) && db.runtime(&lead.id).pid.is_some())
    });

    let mut expected = Vec::new();
    for lead in &leads {
        let pid = store.runtime(&lead.id).pid.unwrap();
        assert!(process_alive(pid));
        assert!(store.pending_inbox(&lead.id).unwrap().is_empty());
        // The app delivers through this store, which waits while the workers write.
        let next = Store::open_delivery(&env.db, Default::default()).unwrap()
            .send_owner_message(&lead.team_id, "lead", "Keep this run separate").unwrap();
        expected.push((pid, next.id));
    }
    let writer = rusqlite::Connection::open(&env.db).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    let (begin, wait) = std::sync::mpsc::sync_channel(0);
    let release = std::thread::spawn(move || {
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
        std::thread::sleep(Duration::from_millis(750));
        writer.execute_batch("ROLLBACK").unwrap();
    });
    let started = Instant::now();
    begin.send(()).unwrap();
    // Use the same wait as closing the desktop. Measure the complete call,
    // including termination and persistence before the background-worker wait.
    env.sup.shutdown(Duration::from_millis(750));
    let elapsed = started.elapsed();
    release.join().unwrap();
    assert!(env.sup.launched_teams().is_empty());
    let reopened = Store::open(&env.db).unwrap();
    for (lead, (pid, next_id)) in leads.iter().zip(expected) {
        assert!(!process_alive(pid), "fixture process {pid} survived shutdown");
        assert!(!env.sup.is_running(&lead.id));
        let rt = reopened.runtime(&lead.id);
        assert_eq!((rt.status, rt.pid), (RunStatus::Offline, None));
        let runs = list_runs_for_team(&reopened, &lead.team_id, 2).unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].status, RunLedgerStatus::Cancelled);
        let pending = reopened.pending_inbox(&lead.id).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, next_id);
    }
    eprintln!("Desktop shutdown, 12 fixture processes and a 750ms writer: {elapsed:?}; 12 cancelled, 12 queued messages retained");
}

#[test]
fn stop_kills_a_running_turn() {
    let env = setup("slow", &[]);
    env.sup.launch(&env.team, LaunchOptions { brief: Some("take your time".into()), ..Default::default() }).unwrap();
    let s = Store::open(&env.db).unwrap();
    let lead = s.lead(&env.team).unwrap();
    wait_for(&env, "running", |_| env.sup.is_running(&lead.id));
    let pid = s.runtime(&lead.id).pid.unwrap();
    env.sup.stop(&env.team).unwrap();
    assert!(!env.sup.is_running(&lead.id));
    assert_eq!(s.runtime(&lead.id).status, RunStatus::Offline);
    std::thread::sleep(Duration::from_millis(500));
    assert!(!jarvis_core::supervisor::process_alive(pid), "process still alive");
}

fn managed_override(provider: Provider, account: Option<&str>) -> LaunchOptions {
    let (model, effort) = jarvis_core::adaptive::ceiling(provider);
    LaunchOptions {
        lead: Some(LeadOverride { provider, model: model.into(), effort, account_id: account.map(str::to_owned) }),
        ..Default::default()
    }
}

#[test]
fn managed_routing_relaunch_moves_both_roles_and_preserves_flash() {
    let env = managed_routing_fixture("Product");
    let store = Store::open(&env.db).unwrap();
    let lead = store.lead(&env.team).unwrap();
    let reviewer = store.member_by_name(&env.team, "reviewer").unwrap().unwrap();
    let request = store.pending_inbox(&lead.id).unwrap()[0].id.clone();
    for m in [&lead, &reviewer] {
        store.update_runtime(&m.id, |rt| rt.session_id = Some("old-service".into())).unwrap();
    }
    env.sup.relaunch(&env.team, managed_override(Provider::Codex, None)).unwrap();
    for m in [&lead, &reviewer] {
        let current = store.member(&m.id).unwrap();
        assert_eq!(current.provider, Provider::Codex, "stale service on {}", m.name);
        assert_eq!(current.model, jarvis_core::adaptive::ceiling(Provider::Codex).0);
        assert!(store.runtime(&m.id).session_id.is_none());
    }
    let developer = store.member_by_name(&env.team, "developer").unwrap().unwrap();
    assert_eq!(developer.provider, Provider::OpenCode);
    assert_eq!(developer.model, jarvis_core::adaptive::FLASH);
    assert_eq!(store.pending_inbox(&lead.id).unwrap()[0].id, request);
    assert_eq!(jarvis_core::adaptive::default_service(&store), Provider::Claude);
}

#[test]
fn managed_routing_rejects_missing_accounts_and_forbidden_project_changes_without_edits() {
    for (name, provider, account) in [
        ("Product", Provider::Codex, Some("missing")),
        ("QA-A1", Provider::Claude, None),
        ("Product", Provider::OpenCode, None),
    ] {
        let env = managed_routing_fixture(name);
        let store = Store::open(&env.db).unwrap();
        let before = store.members(&env.team).unwrap();
        assert!(env.sup.relaunch(&env.team, managed_override(provider, account)).is_err(), "{name}: {provider:?}");
        assert_eq!(store.members(&env.team).unwrap(), before, "failed service change edited the roster");
    }
}

#[test]
fn relaunch_can_change_lead_model() {
    let env = setup("echo", &[("dev", "echo")]);
    env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
    env.sup
        .relaunch(
            &env.team,
            LaunchOptions {
                lead: Some(LeadOverride {
                    provider: Provider::Claude,
                    model: "claude-opus-5-5".into(),
                    effort: Effort::Max,
                    account_id: None,
                }),
                ..Default::default()
            },
        )
        .unwrap();
    let s = Store::open(&env.db).unwrap();
    let lead = s.lead(&env.team).unwrap();
    assert_eq!(lead.model, "claude-opus-5-5");
    assert_eq!(lead.effort, Effort::Max);
    assert!(env.sup.is_launched(&env.team));
    env.sup.stop(&env.team).unwrap();
}

#[test]
fn agent_message_loop_is_paused() {
    let env = setup("echo", &[("dev", "echo")]);
    env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
    let s = Store::open(&env.db).unwrap();
    let dev = s.member_by_name(&env.team, "dev").unwrap().unwrap();
    // Simulate another agent pinging dev over and over.
    for i in 0..(jarvis_core::supervisor::WAKE_LIMIT + 3) {
        let mut s2 = Store::open(&env.db).unwrap();
        s2.send_message(&env.team, "lead", "dev", &format!("ping {i}")).unwrap();
        wait_for(&env, "dev processed or paused", |s| {
            let st = s.runtime(&dev.id).status;
            (st == RunStatus::Idle && s.pending_inbox(&dev.id).unwrap().is_empty()) || st == RunStatus::Paused
        });
        if s.runtime(&dev.id).status == RunStatus::Paused {
            break;
        }
    }
    assert_eq!(s.runtime(&dev.id).status, RunStatus::Paused);
    // A message from the user always gets through.
    {
        let mut s2 = Store::open(&env.db).unwrap();
        s2.send_message(&env.team, "user", "dev", "carry on").unwrap();
    }
    wait_for(&env, "user wakes paused agent", |s| s.pending_inbox(&dev.id).unwrap().is_empty());
    env.sup.stop(&env.team).unwrap();
}

#[test]
fn preflight_reports_missing_project_and_cli() {
    let env = setup("echo", &[]);
    let s = Store::open(&env.db).unwrap();
    let mut t = s.team(&env.team).unwrap();
    t.project_path = String::new();
    s.update_team(&t).unwrap();
    let none = Supervisor::new(env.db.clone(), PathBuf::from("x"), PathBuf::from("y"), Arc::new(|_| None));
    let problems = none.preflight(&env.team).unwrap();
    assert!(problems.iter().any(|p| p.contains("projektmapp")));
    assert!(problems.iter().any(|p| p.contains("inte installerat")));
    assert!(none.launch(&env.team, LaunchOptions::default()).is_err());
}

#[test]
fn startup_recovery_clears_stale_state() {
    let env = setup("echo", &[]);
    let s = Store::open(&env.db).unwrap();
    let lead = s.lead(&env.team).unwrap();
    s.update_runtime(&lead.id, |r| {
        r.status = RunStatus::Working;
        r.pid = Some(4_000_000);
    })
    .unwrap();
    assert_eq!(env.sup.recover().unwrap(), 1);
    assert_eq!(s.runtime(&lead.id).status, RunStatus::Offline);
}

#[test]
fn quick_answer_replies_in_parallel_while_lead_is_busy_and_attaches_to_inbox() {
    // Lead's configured model is "slow" (30 s sleep), so its main turn stays busy while
    // the side-channel quick answer runs Claude's cheapest tier ("haiku") in parallel.
    let env = setup("slow", &[("dev", "echo")]);
    env.sup
        .launch(&env.team, LaunchOptions { brief: Some("Build the audio engine".into()), ..Default::default() })
        .unwrap();
    let s = Store::open(&env.db).unwrap();
    let lead = s.lead(&env.team).unwrap();
    wait_for(&env, "lead busy on slow turn", |_| env.sup.is_running(&lead.id));

    // 1. A quick question from user to lead gets answered immediately in parallel.
    let q_msg = {
        let mut s2 = Store::open(&env.db).unwrap();
        s2.send_message(&env.team, "user", "lead", "Vad jobbar developer på?").unwrap()
    };
    wait_for(&env, "quick reply posted while lead still busy", |s| {
        s.messages(&env.team, 50)
            .unwrap()
            .iter()
            .any(|m| m.from == "lead" && m.to == "user" && m.text.starts_with(jarvis_core::quick::QUICK_PREFIX))
    });
    assert!(env.sup.is_running(&lead.id), "lead's live turn must NOT be interrupted");
    assert_eq!(s.runtime(&lead.id).turns, 0, "quick answer must NOT touch lead's runtime turns");

    // Verify the quick reply is posted AND attached to the lead's pending inbox entry.
    let qr = s.quick_reply(&q_msg.id).expect("quick reply stored for inbox message");
    assert!(qr.contains("Vad jobbar developer på?"), "{qr}");
    let pending = s.pending_inbox(&lead.id).unwrap();
    assert!(pending.iter().any(|m| m.id == q_msg.id), "question must still be in lead's inbox");
    let map = s.quick_replies_for(&[q_msg.id.clone()]);
    let prompt = jarvis_core::supervisor::compose_turn_prompt_with_replies(&lead, &pending, &map);
    assert!(prompt.contains("[Quick reply already sent to user:"), "{prompt}");

    // 2. Non-questions and non-user senders must NOT trigger quick answers.
    let before_count = s
        .messages(&env.team, 50)
        .unwrap()
        .iter()
        .filter(|m| m.text.starts_with(jarvis_core::quick::QUICK_PREFIX))
        .count();
    let cmd_msg = {
        let mut s2 = Store::open(&env.db).unwrap();
        s2.send_message(&env.team, "user", "lead", "Fixa kraschen i ljudet").unwrap()
    };
    let agent_msg = {
        let mut s2 = Store::open(&env.db).unwrap();
        s2.send_message(&env.team, "dev", "lead", "Vad ska jag jobba med nu?").unwrap()
    };
    env.sup.tick_at(now_ms()).unwrap();
    std::thread::sleep(Duration::from_millis(350));
    env.sup.tick_at(now_ms()).unwrap();
    let after_count = s
        .messages(&env.team, 50)
        .unwrap()
        .iter()
        .filter(|m| m.text.starts_with(jarvis_core::quick::QUICK_PREFIX))
        .count();
    assert_eq!(after_count, before_count, "commands and agent messages must not trigger quick answers");
    assert!(s.quick_reply(&cmd_msg.id).is_none());
    assert!(s.quick_reply(&agent_msg.id).is_none());

    // 3. Level-0 question is answered directly from the store without running any model.
    let l0_msg = {
        let mut s2 = Store::open(&env.db).unwrap();
        s2.send_message(&env.team, "user", "lead", "status?").unwrap()
    };
    env.sup.tick_at(now_ms()).unwrap();
    let l0_qr = s.quick_reply(&l0_msg.id).expect("level-0 answers synchronously without a model");
    assert!(l0_qr.contains("alpha:"), "expected local team status, got: {l0_qr}");
    assert!(!env.sup.is_quick_answering(&env.team), "level-0 must not spawn a model process");

    env.sup.stop(&env.team).unwrap();
}

#[test]
fn quick_answer_skips_model_when_budget_exceeded_but_keeps_level0() {
    let env = setup("slow", &[]);
    env.sup
        .launch(&env.team, LaunchOptions { brief: Some("Build the audio engine".into()), ..Default::default() })
        .unwrap();
    let s = Store::open(&env.db).unwrap();
    let lead = s.lead(&env.team).unwrap();
    wait_for(&env, "lead busy on slow turn", |_| env.sup.is_running(&lead.id));

    // Exceed the monthly budget.
    let mut prefs = jarvis_core::prefs::Prefs::load(&s);
    prefs.budget_month_usd = 10.0;
    prefs.save(&s).unwrap();
    s.add_spend("alpha", "claude", "opus", "", 12.0, 50_000).unwrap();
    assert_eq!(jarvis_core::supervisor::budget_state(&s, &prefs), jarvis_core::supervisor::Budget::Out);

    // Model quick question is skipped when budget is exceeded.
    let q_msg = {
        let mut s2 = Store::open(&env.db).unwrap();
        s2.send_message(&env.team, "user", "lead", "Vad jobbar developer på?").unwrap()
    };
    env.sup.tick_at(now_ms()).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    env.sup.tick_at(now_ms()).unwrap();
    assert!(!env.sup.is_quick_answering(&env.team));
    assert!(s.quick_reply(&q_msg.id).is_none(), "model quick answer must be skipped when budget is exceeded");

    // Level-0 still answers locally without a model even when budget is exceeded.
    let l0_msg = {
        let mut s2 = Store::open(&env.db).unwrap();
        s2.send_message(&env.team, "user", "lead", "status?").unwrap()
    };
    env.sup.tick_at(now_ms()).unwrap();
    let l0_qr = s.quick_reply(&l0_msg.id).expect("level-0 must still answer when budget is exceeded");
    assert!(l0_qr.contains("alpha:"), "{l0_qr}");

    env.sup.stop(&env.team).unwrap();
}

#[test]
fn quick_answer_skips_opencode_by_default_and_runs_when_opted_in() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("jarvis.db");
    let project = dir.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let mut s = Store::open(&db).unwrap();
    let team = Team {
        id: new_id(),
        name: "paid".into(),
        description: String::new(),
        project_path: project.to_string_lossy().to_string(),
        permission_mode: PermissionMode::Full,
        isolate_plugins: true,
        created_at: now_ms(),
    };
    let mut lead = Member::new(&team.id, "lead", true);
    lead.provider = Provider::OpenCode;
    lead.model = "deepseek/deepseek-v4-pro".into();
    s.create_team(&team, std::slice::from_ref(&lead)).unwrap();

    let calls = Arc::new(AtomicUsize::new(0));
    let calls_cl = calls.clone();
    let fake_exe = fake();
    let sup = Supervisor::new(
        db.clone(),
        dir.path().join("data"),
        PathBuf::from("jarvis-mcp-not-used"),
        Arc::new(move |_| {
            calls_cl.fetch_add(1, Ordering::SeqCst);
            Some(CliCommand::plain(fake_exe.clone()))
        }),
    );
    drop(s);
    let env = Env { _dir: dir, db: db.clone(), sup, team: team.id.clone() };
    // Launch with a slow brief so lead is busy on its main turn; default prefs keep OpenCode quick answers off.
    env.sup
        .launch(&env.team, LaunchOptions { brief: Some("Build the renderer".into()), ..Default::default() })
        .unwrap();
    let s = Store::open(&env.db).unwrap();
    // Wait until lead's main turn finishes (fake-agent exits quickly since model != "slow"),
    // then reset call counter so we count only quick-answer invocations cleanly.
    wait_for(&env, "lead finished brief", |s| s.runtime(&lead.id).turns >= 1);
    let after_brief = calls.load(Ordering::SeqCst);

    // 1. Default prefs: quick_answer_opencode is false -> OpenCode does NOT run a model quick answer.
    // Keep lead busy? Even with idle lead, a quick answer would invoke the resolver before lead's turn;
    // verify by checking quick_reply stays None and resolver is only called once (for lead's own turn, not quick + lead).
    {
        let mut s2 = Store::open(&env.db).unwrap();
        let m1 = s2.send_message(&env.team, "user", "lead", "Vad jobbar developer på?").unwrap();
        env.sup.tick_at(now_ms()).unwrap();
        assert!(!env.sup.is_quick_answering(&env.team), "OpenCode quick answer must stay off by default");
        wait_for(&env, "lead processed m1 without quick answer", |s| s.runtime(&lead.id).turns >= 2);
        assert!(s.quick_reply(&m1.id).is_none());
        assert_eq!(
            calls.load(Ordering::SeqCst),
            after_brief + 1,
            "only lead's regular turn should invoke CLI when quick_answer_opencode is false"
        );
    }

    // 2. Opt in: quick_answer_opencode = true -> OpenCode DOES invoke the side-channel quick answer.
    let before_opt_in = calls.load(Ordering::SeqCst);
    let mut prefs = jarvis_core::prefs::Prefs::load(&s);
    prefs.quick_answer_opencode = true;
    prefs.save(&s).unwrap();
    {
        let mut s2 = Store::open(&env.db).unwrap();
        s2.send_message(&env.team, "user", "lead", "Vad tycker du om färgen?").unwrap();
    }
    // One tick triggers the quick-answer side channel (1st call) while holding lead's idle turn;
    // then after quick finishes, lead's regular turn runs (2nd call).
    wait_for(&env, "lead processed m2 after opt-in quick answer", |s| s.runtime(&lead.id).turns >= 3);
    assert!(
        calls.load(Ordering::SeqCst) >= before_opt_in + 2,
        "opted-in OpenCode should run both quick answer and lead turn (got {} vs {})",
        calls.load(Ordering::SeqCst),
        before_opt_in
    );

    env.sup.stop(&env.team).unwrap();
}

#[test]
fn quick_answer_fires_for_jarvis_team_on_pings_and_statements_while_busy() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("jarvis.db");
    let mut s = Store::open(&db).unwrap();
    let team = Team {
        id: new_id(),
        name: jarvis_core::selfbuild::TEAM_NAME.into(),
        description: String::new(),
        project_path: dir.path().display().to_string(),
        permission_mode: PermissionMode::Full,
        isolate_plugins: false,
        created_at: now_ms(),
    };
    let mut lead = Member::new(&team.id, "lead", true);
    lead.model = "slow".into();
    let dev = Member::new(&team.id, "developer", false);
    s.create_team(&team, &[lead.clone(), dev]).unwrap();

    let fake_exe = fake();
    let sup = Supervisor::new(
        db.clone(),
        dir.path().join("data"),
        PathBuf::from("jarvis-mcp-not-used"),
        Arc::new(move |_| Some(CliCommand::plain(fake_exe.clone()))),
    );
    let env = Env { _dir: dir, db: db.clone(), sup, team: team.id.clone() };
    env.sup
        .launch(&env.team, LaunchOptions { brief: Some("Run long self-build".into()), ..Default::default() })
        .unwrap();
    wait_for(&env, "Jarvis lead busy on slow turn", |_| env.sup.is_running(&lead.id));

    // 1. Stretched greeting/ping while Jarvis lead is busy fires a quick reply immediately.
    let ping = {
        let mut s2 = Store::open(&env.db).unwrap();
        s2.send_message(&env.team, "user", "lead", "Hall├Ñ├Ñ├Ñ").unwrap()
    };
    wait_for(&env, "quick reply to Hall├Ñ├Ñ├Ñ", |s| s.quick_reply(&ping.id).is_some());
    assert!(env.sup.is_running(&lead.id));

    // 2. Non-action statement/complaint without '?' while Jarvis lead is busy also gets a quick reply.
    let complaint = {
        let mut s2 = Store::open(&env.db).unwrap();
        s2.send_message(&env.team, "user", "lead", "du har ju inte bytt modeller").unwrap()
    };
    wait_for(&env, "quick reply to busy-lead statement", |s| s.quick_reply(&complaint.id).is_some());
    assert!(env.sup.is_running(&lead.id));

    // 3. Explicit action command still waits for the real lead turn.
    let cmd = {
        let mut s2 = Store::open(&env.db).unwrap();
        s2.send_message(&env.team, "user", "lead", "Fixa kraschen i ljudet").unwrap()
    };
    env.sup.tick_at(now_ms()).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    env.sup.tick_at(now_ms()).unwrap();
    assert!(s.quick_reply(&cmd.id).is_none());

    drop(s);
    env.sup.stop(&env.team).unwrap();
}

#[test]
fn status_quick_replies_use_verified_state_and_never_claim_klart() {
    let env = setup("slow", &[("dev", "echo")]);
    let s = Store::open(&env.db).unwrap();
    let task = s.create_task(&env.team, "Fix voice glossary", "glossary work", Some("dev"), "lead").unwrap();
    s.set_task_status(&task.id, TaskStatus::Review).unwrap();
    env.sup
        .launch(&env.team, LaunchOptions { brief: Some("Build the audio engine".into()), ..Default::default() })
        .unwrap();
    let lead = s.lead(&env.team).unwrap();
    wait_for(&env, "lead busy on slow turn", |_| env.sup.is_running(&lead.id));

    // A task in review must be reported with the state word, never as "klart"/"klar".
    let q_msg = {
        let mut s2 = Store::open(&env.db).unwrap();
        s2.send_message(&env.team, "user", "lead", "Är uppgift #1 klar?").unwrap()
    };
    wait_for(&env, "status quick reply posted", |st| st.quick_reply(&q_msg.id).is_some());
    let qr = s.quick_reply(&q_msg.id).expect("status reply stored");
    let lower = qr.to_lowercase();
    assert!(qr.contains("in_progress"), "must quote the verified state word: {qr}");
    assert!(!lower.contains("klart") && !lower.contains("klar"), "review task must not be called klart: {qr}");
    assert!(!env.sup.is_quick_answering(&env.team), "status reply must not spawn a model");

    // A status question without a verified answer says "jag kollar" and leaves it to the lead.
    let unknown = {
        let mut s2 = Store::open(&env.db).unwrap();
        s2.send_message(&env.team, "user", "lead", "Är röstläget klart?").unwrap()
    };
    wait_for(&env, "looking reply posted", |st| {
        st.messages(&env.team, 60)
            .unwrap()
            .iter()
            .any(|m| m.from == "lead" && m.to == USER && m.text.contains(jarvis_core::quick::LOOKING_REPLY))
    });
    let posted = s
        .messages(&env.team, 60)
        .unwrap()
        .into_iter()
        .find(|m| m.from == "lead" && m.to == USER && m.text.contains(jarvis_core::quick::LOOKING_REPLY))
        .expect("looking reply");
    assert!(posted.text.starts_with(jarvis_core::quick::QUICK_PREFIX));
    assert!(s.quick_reply(&unknown.id).is_none(), "unverified status reply must not be attached as answered");
    assert!(s.pending_inbox(&lead.id).unwrap().iter().any(|m| m.id == unknown.id), "lead still answers it");
    assert!(!env.sup.is_quick_answering(&env.team));

    drop(s);
    env.sup.stop(&env.team).unwrap();
}

#[test]
fn concurrent_ticks_never_spawn_two_sessions_for_same_member() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("jarvis.db");
    let mut s = Store::open(&db).unwrap();
    let team = Team {
        id: new_id(),
        name: "demoatlas".into(),
        description: String::new(),
        project_path: dir.path().display().to_string(),
        permission_mode: PermissionMode::Auto,
        isolate_plugins: false,
        created_at: now_ms(),
    };
    let mut dev = Member::new(&team.id, "senior-developer", true);
    dev.model = "slow".into();
    s.create_team(&team, std::slice::from_ref(&dev)).unwrap();

    let spawns = Arc::new(AtomicUsize::new(0));
    let spawns_cl = spawns.clone();
    let fake_exe = fake();
    let sup = Supervisor::new(
        db.clone(),
        dir.path().join("data"),
        PathBuf::from("jarvis-mcp-not-used"),
        Arc::new(move |_| {
            spawns_cl.fetch_add(1, Ordering::SeqCst);
            Some(CliCommand::plain(fake_exe.clone()))
        }),
    );
    sup.launch(&team.id, LaunchOptions { brief: Some("Work on release 3.2".into()), ..Default::default() })
        .unwrap();
    // Reset after launch() preflight so we count only actual start_turn() spawns.
    spawns.store(0, Ordering::SeqCst);

    // Fire 8 concurrent tick() calls simultaneously; only ONE session may spawn.
    let barrier = Arc::new(std::sync::Barrier::new(8));
    let mut handles = Vec::new();
    for _ in 0..8 {
        let sup = sup.clone();
        let b = barrier.clone();
        handles.push(std::thread::spawn(move || {
            b.wait();
            let _ = sup.tick_at(now_ms());
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
    // A busy disk can make every simultaneous tick give up. The next one must still start only one.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !sup.is_running(&dev.id) && spawns.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
        let _ = sup.tick_at(now_ms());
    }
    assert!(sup.is_running(&dev.id), "member should be running its single turn");
    assert_eq!(spawns.load(Ordering::SeqCst), 1, "concurrent ticks must spawn strictly one session");

    // Relaunch immediately and ensure exiting old turn cannot evict the new turn's slot.
    sup.relaunch(&team.id, LaunchOptions { brief: Some("Second turn".into()), ..Default::default() })
        .unwrap();
    spawns.store(0, Ordering::SeqCst);
    // The old process may still be ending, which makes a tick leave the message queued.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !sup.is_running(&dev.id) && spawns.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
        sup.tick_at(now_ms()).unwrap();
    }
    assert!(sup.is_running(&dev.id), "not running after relaunch, starts {}, runtime {:?}, log {:#?}",
        spawns.load(Ordering::SeqCst), s.runtime(&dev.id),
        s.recent_logs(&team.id, 30).unwrap().iter().map(|l| format!("{} {}", l.created_at, l.text)).collect::<Vec<_>>());
    std::thread::sleep(Duration::from_millis(300));
    // Queue another message (from a teammate, so no quick-answer side channel) while Turn 2
    // is still running; tick must NOT spawn a 3rd session.
    {
        let mut s2 = Store::open(&db).unwrap();
        s2.send_message(&team.id, "reviewer", "senior-developer", "Extra message while busy").unwrap();
    }
    sup.tick_at(now_ms()).unwrap();
    assert!(sup.is_running(&dev.id), "old turn exit must not evict new turn from running map");
    assert_eq!(spawns.load(Ordering::SeqCst), 1, "must not spawn a duplicate session after relaunch");

    sup.stop(&team.id).unwrap();
}

/// Stopping a turn frees its slot at once, but its run record closes a moment later.
#[test]
fn a_new_turn_waits_for_the_stopped_turns_record_instead_of_failing() {
    let env = setup("slow", &[]);
    env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
    let mut s = Store::open(&env.db).unwrap();
    let lead = s.lead(&env.team).unwrap();
    let closing = jarvis_core::org::start_run(&s, jarvis_core::org::StartRun {
        team_id: env.team.clone(),
        member: lead.name.clone(),
        task_id: None,
        provider: "claude".into(),
        provider_session_id: None,
        reason: "turn".into(),
        head_before: None,
        owner_identity: None,
    }).unwrap();
    s.update_runtime(&lead.id, |r| r.status = RunStatus::Offline).unwrap();
    s.send_owner_message(&env.team, "lead", "Continue").unwrap();

    // More ticks than the wake limit allows, so waiting must not use up any wakes.
    for _ in 0..40 {
        env.sup.tick_at(now_ms()).unwrap();
    }
    let rt = s.runtime(&lead.id);
    assert_eq!(rt.last_error, None);
    assert!(!matches!(rt.status, RunStatus::Error | RunStatus::Paused), "{rt:?}");
    assert_eq!(s.pending_inbox(&lead.id).unwrap().len(), 1, "the message stays queued");

    assert!(jarvis_core::org::finish_run(&s, &closing.id, jarvis_core::org::RunLedgerStatus::Cancelled, None, None, None, "").unwrap());
    env.sup.tick_at(now_ms()).unwrap();
    assert!(env.sup.is_running(&lead.id));
    env.sup.stop(&env.team).unwrap();
}

#[test]
fn orphan_pid_from_previous_run_is_killed_on_recover_and_before_new_turn() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("jarvis.db");
    let mut s = Store::open(&db).unwrap();
    let team = Team {
        id: new_id(),
        name: "demoatlas".into(),
        description: String::new(),
        project_path: dir.path().display().to_string(),
        permission_mode: PermissionMode::Auto,
        isolate_plugins: false,
        created_at: now_ms(),
    };
    let mut dev = Member::new(&team.id, "senior-developer", true);
    dev.model = "echo".into();
    s.create_team(&team, std::slice::from_ref(&dev)).unwrap();

    // 1. Simulate a lingering child left alive by a previous Jarvis run, recorded in runtime.pid.
    let mut orphan = std::process::Command::new(fake())
        .args(["--model", "slow"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let orphan_pid = orphan.id();
    assert!(jarvis_core::supervisor::process_alive(orphan_pid), "orphan process must start alive");
    s.update_runtime(&dev.id, |rt| {
        rt.status = RunStatus::Working;
        rt.pid = Some(orphan_pid);
    })
    .unwrap();
    jarvis_core::supervisor::record_pid_identity(&s, &dev.id, orphan_pid);
    // A real interrupted turn also holds the member's unique run reservation.
    use jarvis_core::org::{self, RunLedgerStatus, StartRun};
    let previous = org::start_run(&s, StartRun {
        team_id: team.id.clone(),
        member: dev.name.clone(),
        task_id: None,
        provider: dev.provider.as_str().into(),
        provider_session_id: None,
        reason: "Interrupted turn".into(),
        head_before: None,
        owner_identity: None,
    }).unwrap();
    let ledger = || org::list_runs_for_team(&s, &team.id, 10).unwrap();

    let fake_exe = fake();
    let sup = Supervisor::new(
        db.clone(),
        dir.path().join("data"),
        PathBuf::from("jarvis-mcp-not-used"),
        Arc::new(move |_| Some(CliCommand::plain(fake_exe.clone()))),
    );

    assert_eq!(ledger()[0].status, RunLedgerStatus::Running, "live child must be protected");
    // recover() kills the surviving orphan process and clears stale runtime state.
    sup.recover().unwrap();
    let _ = orphan.wait();
    assert!(
        !jarvis_core::supervisor::process_alive(orphan_pid),
        "recover() must terminate orphaned member processes from earlier runs"
    );

    let swept = ledger();
    assert_eq!(swept.len(), 1);
    assert_eq!(swept[0].id, previous.id);
    assert_eq!(swept[0].status, RunLedgerStatus::Indeterminate,
        "an exited child must not keep the member busy until a second restart");
    assert!(s.pending_inbox(&dev.id).unwrap().is_empty(), "never replay the abandoned work");
    assert!(sup.sweep_orphan_runs().unwrap().is_empty(), "startup already reconciled the ledger");

    // 2. Even without recover(), start_turn / launch must kill an alive runtime.pid before spawning.
    let mut orphan2 = std::process::Command::new(fake())
        .args(["--model", "slow"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let orphan2_pid = orphan2.id();
    assert!(jarvis_core::supervisor::process_alive(orphan2_pid));
    s.update_runtime(&dev.id, |rt| {
        rt.status = RunStatus::Working;
        rt.pid = Some(orphan2_pid);
    })
    .unwrap();
    jarvis_core::supervisor::record_pid_identity(&s, &dev.id, orphan2_pid);

    sup.launch(&team.id, LaunchOptions { brief: Some("Start fresh turn".into()), ..Default::default() })
        .unwrap();
    let _ = orphan2.wait();
    assert!(
        !jarvis_core::supervisor::process_alive(orphan2_pid),
        "launch() must terminate any live persisted PID before clearing runtime.pid"
    );
    sup.tick_at(now_ms()).unwrap();
    let runs = ledger();
    assert_eq!(runs.len(), 2, "one fresh command must run on the first restart");
    assert_ne!(runs[0].id, previous.id);

    sup.stop(&team.id).unwrap();
}

#[test]
fn unrelated_process_with_reused_pid_survives_recover_launch_and_start_turn() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("jarvis.db");
    let mut s = Store::open(&db).unwrap();
    let team = Team {
        id: new_id(),
        name: "demoatlas".into(),
        description: String::new(),
        project_path: dir.path().display().to_string(),
        permission_mode: PermissionMode::Auto,
        isolate_plugins: false,
        created_at: now_ms(),
    };
    let mut dev = Member::new(&team.id, "senior-developer", true);
    dev.model = "echo".into();
    s.create_team(&team, std::slice::from_ref(&dev)).unwrap();

    // 1. Unrelated live process (simulating Windows PID reuse by another program).
    #[cfg(windows)]
    let mut bystander = std::process::Command::new("ping")
        .args(["-n", "30", "127.0.0.1"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    #[cfg(not(windows))]
    let mut bystander = std::process::Command::new("sleep")
        .arg("30")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let bystander_pid = bystander.id();
    assert!(jarvis_core::supervisor::process_alive(bystander_pid));

    s.update_runtime(&dev.id, |rt| {
        rt.status = RunStatus::Working;
        rt.pid = Some(bystander_pid);
    })
    .unwrap();

    let fake_exe = fake();
    let sup = Supervisor::new(
        db.clone(),
        dir.path().join("data"),
        PathBuf::from("jarvis-mcp-not-used"),
        Arc::new(move |_| Some(CliCommand::plain(fake_exe.clone()))),
    );

    // Neither recover(), launch(), nor start_turn() may kill an unrelated process.
    sup.recover().unwrap();
    assert!(
        jarvis_core::supervisor::process_alive(bystander_pid),
        "recover() must NEVER kill an unrelated process whose PID was reused"
    );

    s.update_runtime(&dev.id, |rt| {
        rt.status = RunStatus::Working;
        rt.pid = Some(bystander_pid);
    })
    .unwrap();
    sup.launch(&team.id, LaunchOptions { brief: Some("Run after PID reuse".into()), ..Default::default() })
        .unwrap();
    assert!(
        jarvis_core::supervisor::process_alive(bystander_pid),
        "launch() must NEVER kill an unrelated process whose PID was reused"
    );

    // Even if runtime.pid is set right before start_turn() runs, start_turn() must spare it.
    s.update_runtime(&dev.id, |rt| {
        rt.status = RunStatus::Idle;
        rt.pid = Some(bystander_pid);
    })
    .unwrap();
    sup.tick_at(now_ms()).unwrap();
    assert!(
        jarvis_core::supervisor::process_alive(bystander_pid),
        "start_turn() must NEVER kill an unrelated process whose PID was reused"
    );

    // Each recover() represents a new startup. Finish the preceding fake
    // turn before replacing its runtime with a simulated PID from a crash.
    let finish_turn = || {
        let until = Instant::now() + Duration::from_secs(10);
        while sup.is_running(&dev.id) {
            assert!(Instant::now() < until, "the previous test turn did not finish");
            std::thread::sleep(Duration::from_millis(10));
        }
        let rt = s.runtime(&dev.id);
        assert!(rt.pid.is_none(), "test turn left its own process behind");
        assert_eq!(rt.status, RunStatus::Idle, "{:?}", rt.last_error);
    };
    finish_turn();
    assert!(jarvis_core::supervisor::process_alive(bystander_pid));

    // 2. A live agent-named process in runtime.pid with NO pid_born record must survive recover,
    // launch, and tick, and recover() must clear the stale busy state instead of keeping it busy.
    let mut other_agent = std::process::Command::new(fake())
        .args(["--model", "slow"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let other_pid = other_agent.id();
    s.set_meta(&format!("pid_born:{}", dev.id), "").unwrap();
    assert!(
        !jarvis_core::supervisor::is_owned_agent_process(&s, &dev.id, other_pid),
        "missing pid_born record must never pass ownership check, even for an agent-named image"
    );
    s.update_runtime(&dev.id, |rt| {
        rt.status = RunStatus::Working;
        rt.pid = Some(other_pid);
    })
    .unwrap();
    sup.recover().unwrap();
    assert!(
        jarvis_core::supervisor::process_alive(other_pid),
        "recover() must NOT kill an agent-named process with no pid_born record"
    );
    assert_eq!(
        s.runtime(&dev.id).status,
        RunStatus::Offline,
        "recover() must clear stale busy state when runtime.pid has no matching pid_born record"
    );
    assert_eq!(s.runtime(&dev.id).pid, None);

    s.update_runtime(&dev.id, |rt| {
        rt.status = RunStatus::Working;
        rt.pid = Some(other_pid);
    })
    .unwrap();
    sup.launch(&team.id, LaunchOptions { brief: Some("Run without pid_born".into()), ..Default::default() })
        .unwrap();
    assert!(
        jarvis_core::supervisor::process_alive(other_pid),
        "launch() must NOT kill an agent-named process with no pid_born record"
    );

    s.update_runtime(&dev.id, |rt| {
        rt.status = RunStatus::Idle;
        rt.pid = Some(other_pid);
    })
    .unwrap();
    sup.tick_at(now_ms()).unwrap();
    assert!(
        jarvis_core::supervisor::process_alive(other_pid),
        "tick() must NOT kill an agent-named process with no pid_born record"
    );

    finish_turn();
    assert!(jarvis_core::supervisor::process_alive(other_pid));

    // 3. Creation-time mismatch with a stored pid:born:stem record must also spare the process.
    s.set_meta(&format!("pid_born:{}", dev.id), &format!("{other_pid}:1:jarvis-fake-agent")).unwrap();
    assert!(
        !jarvis_core::supervisor::is_owned_agent_process(&s, &dev.id, other_pid),
        "mismatched process creation time must fail ownership check"
    );
    s.update_runtime(&dev.id, |rt| {
        rt.status = RunStatus::Working;
        rt.pid = Some(other_pid);
    })
    .unwrap();
    sup.recover().unwrap();
    assert!(
        jarvis_core::supervisor::process_alive(other_pid),
        "recover() must NOT kill an agent process whose creation time does not match"
    );

    assert_eq!(s.runtime(&dev.id).status, RunStatus::Offline);
    assert_eq!(s.runtime(&dev.id).pid, None);
    assert!(jarvis_core::supervisor::process_alive(bystander_pid));

    // Clean up both test helper processes.
    let _ = bystander.kill();
    let _ = bystander.wait();
    let _ = other_agent.kill();
    let _ = other_agent.wait();
    sup.stop(&team.id).unwrap();
}

#[test]
fn unwritable_scratch_fails_closed_before_spawn_and_keeps_inbox() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("jarvis.db");
    let project = dir.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let mut s = Store::open(&db).unwrap();
    let team = Team {
        id: new_id(),
        name: "alpha".into(),
        description: String::new(),
        project_path: project.display().to_string(),
        permission_mode: PermissionMode::Full,
        isolate_plugins: true,
        created_at: now_ms(),
    };
    let mut lead = Member::new(&team.id, "lead", true);
    lead.provider = Provider::OpenCode;
    lead.model = "deepseek/deepseek-v4-pro".into();
    s.create_team(&team, std::slice::from_ref(&lead)).unwrap();

    let data = dir.path().join("data");
    // A file where the member's scratch folder must be makes OpenCode's config write fail.
    let scratch = data.join("runtime").join(&team.id).join("lead");
    std::fs::create_dir_all(scratch.parent().unwrap()).unwrap();
    std::fs::write(&scratch, "not a folder").unwrap();

    let fake_exe = fake();
    let sup = Supervisor::new(
        db.clone(),
        data,
        PathBuf::from("jarvis-mcp-not-used"),
        Arc::new(move |_| Some(CliCommand::plain(fake_exe.clone()))),
    );
    sup.launch(&team.id, LaunchOptions { brief: Some("Build the renderer".into()), ..Default::default() })
        .unwrap();
    sup.tick_at(now_ms()).unwrap();

    let rt = s.runtime(&lead.id);
    assert_eq!(rt.status, RunStatus::Error, "turn must fail closed: {:?}", rt.last_error);
    assert!(rt.last_error.as_deref().unwrap_or("").contains("Kunde inte"), "{:?}", rt.last_error);
    assert_eq!(rt.pid, None, "no child may be spawned");
    assert_eq!(rt.turns, 0);
    assert_eq!(s.pending_inbox(&lead.id).unwrap().len(), 1, "the brief must stay queued, not consumed");
    let logs = s.recent_logs(&team.id, 50).unwrap();
    assert!(logs.iter().all(|l| !l.text.contains("Ny tur")), "no turn may start");
    sup.stop(&team.id).unwrap();
}

#[test]
fn two_teams_workers_leads_and_quick_answer_all_run_while_heavy_lease_is_held() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("jarvis.db");
    let project = dir.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let mut s = Store::open(&db).unwrap();

    let make_team = |s: &mut Store, name: &str, lead_model: &str, worker_models: &[(&str, &str)]| -> String {
        let team = Team {
            id: new_id(),
            name: name.into(),
            description: String::new(),
            project_path: project.to_string_lossy().to_string(),
            permission_mode: PermissionMode::Full,
            isolate_plugins: true,
            created_at: now_ms(),
        };
        let mut ms = vec![];
        let mut lead = Member::new(&team.id, "lead", true);
        lead.model = lead_model.into();
        ms.push(lead);
        for (n, model) in worker_models {
            let mut m = Member::new(&team.id, n, false);
            m.model = model.to_string();
            ms.push(m);
        }
        s.create_team(&team, &ms).unwrap();
        team.id
    };

    // Two teams, each with a lead + 2 workers; alpha's lead is "slow" so we can also fire a
    // parallel quick answer while BOTH leads and all 4 workers are active at the same time.
    let alpha = make_team(&mut s, "alpha", "slow", &[("dev1", "slow"), ("dev2", "slow")]);
    let beta = make_team(&mut s, "beta", "slow", &[("dev3", "slow"), ("dev4", "slow")]);

    let fake_exe = fake();
    let sup = Supervisor::new(
        db.clone(),
        dir.path().join("data"),
        PathBuf::from("jarvis-mcp-not-used"),
        Arc::new(move |_| Some(CliCommand::plain(fake_exe.clone()))),
    );
    assert_eq!(sup.resource_status().mode, jarvis_core::resources::ResourceMode::Balanced);

    // Hold the single heavy slot (simulating an external/other-team cargo build) AND verify a
    // second heavy request (Whisper) queues behind it — yet ZERO agent turns are blocked!
    let heavy_lease = match sup.request_resource(
        "demoatlas",
        "cargo",
        jarvis_core::resources::JobClass::CompileLink,
        "cargo test --workspace",
    ) {
        jarvis_core::resources::AcquireOutcome::Granted(l) => l,
        other => panic!("expected heavy slot granted, got {other:?}"),
    };

    sup.launch(&alpha, LaunchOptions { brief: Some("Plan alpha".into()), ..Default::default() }).unwrap();
    sup.launch(&beta, LaunchOptions { brief: Some("Plan beta".into()), ..Default::default() }).unwrap();

    for (tid, worker) in [(&alpha, "dev1"), (&alpha, "dev2"), (&beta, "dev3"), (&beta, "dev4")] {
        s.send_message(tid, "lead", worker, "Check the code and write a summary").unwrap();
    }

    // All 6 turns (2 leads + 4 workers across 2 teams) must start concurrently, with 0 queued.
    let alpha_lead = s.lead(&alpha).unwrap();
    let beta_lead = s.lead(&beta).unwrap();
    let worker_ids: Vec<String> = [(&alpha, "dev1"), (&alpha, "dev2"), (&beta, "dev3"), (&beta, "dev4")]
        .into_iter()
        .map(|(t, n)| s.member_by_name(t, n).unwrap().unwrap().id)
        .collect();

    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(15) {
        sup.tick_at(now_ms()).unwrap();
        let all_running = sup.is_running(&alpha_lead.id)
            && sup.is_running(&beta_lead.id)
            && worker_ids.iter().all(|id| sup.is_running(id));
        if all_running {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(sup.is_running(&alpha_lead.id), "alpha lead must run while heavy lease is held");
    assert!(sup.is_running(&beta_lead.id), "beta lead must run concurrently with alpha lead");
    for id in &worker_ids {
        assert!(sup.is_running(id), "worker {id} must run concurrently while heavy lease is held");
    }
    let st = sup.resource_status();
    assert!(st.queued.is_empty(), "no agent turn may queue behind heavy work: {:?}", st.queued);
    assert!(
        st.active.iter().filter(|l| l.class == jarvis_core::resources::JobClass::NetworkWait).count() == 4,
        "all 4 workers must be tracked as NetworkWait (light) leases"
    );
    assert!(
        st.active.iter().filter(|l| l.class == jarvis_core::resources::JobClass::Chat).count() >= 2,
        "both leads must be tracked as Chat leases"
    );

    // Now send an owner quick question to alpha's busy lead while BOTH leads and all 4 workers are
    // running and the heavy slot is held: quick answer must NEVER bail or queue, and must reply!
    s.send_message(&alpha, USER, "lead", "Är ni i mål med ljudet snart?").unwrap();
    let q_start = Instant::now();
    while q_start.elapsed() < Duration::from_secs(15) {
        sup.tick_at(now_ms()).unwrap();
        if s.messages(&alpha, 50)
            .unwrap()
            .iter()
            .any(|m| m.from == "lead" && m.to == USER && m.text.starts_with(jarvis_core::quick::QUICK_PREFIX))
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        s.messages(&alpha, 50)
            .unwrap()
            .iter()
            .any(|m| m.from == "lead" && m.to == USER && m.text.starts_with(jarvis_core::quick::QUICK_PREFIX)),
        "quick answer must succeed while both leads think, 4 workers run, and a heavy lease is held"
    );

    sup.release_resource(&heavy_lease.id);
    sup.stop(&alpha).unwrap();
    sup.stop(&beta).unwrap();
}

#[test]
fn night_assignment_waits_while_heavy_work_is_paused() {
    use jarvis_core::{assistant, night};
    use jarvis_core::quota::{self, AccountQuota, QuotaWindow};

    let env = setup("ok", &[]);
    let mut s = Store::open(&env.db).unwrap();
    assistant::ensure(&mut s, &env._dir.path().join("data")).unwrap();
    env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
    env.sup.launch(assistant::ID, LaunchOptions::default()).unwrap();
    env.sup.pause_heavy();
    let now = now_ms();
    quota::save(&s, &AccountQuota {
        provider: Provider::Claude, account_id: None, plan: None, note: None, checked_at_ms: now,
        windows: vec![QuotaWindow { label: "Veckogräns".into(), remaining_pct: Some(80),
            resets_at_ms: Some(now + 86_400_000), status: "allowed".into() }],
    });
    let id = night::add(&s, "night check", &s.team(&env.team).unwrap().project_path, now).unwrap();
    night::begin(&s, now).unwrap();
    env.sup.tick_at(now_ms()).unwrap();
    let job = night::job(&s, &id).unwrap().unwrap();
    assert_eq!((job.state, job.thread, job.tries), (night::State::Waiting, None, 0));
    assert!(s.messages(&env.team, 10).unwrap().iter().all(|m| !m.text.contains("night check")));
}

#[test]
fn pause_heavy_throttles_cpu_cap_and_holds_heavy_work_without_blocking_turns() {
    let env = setup("echo", &[("builder", "echo")]);
    env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
    let mut s = Store::open(&env.db).unwrap();
    let builder = s.member_by_name(&env.team, "builder").unwrap().unwrap();

    // Default mode is Balanserat (70% CPU cap, 4 build threads).
    assert_eq!(env.sup.resource_status().mode, jarvis_core::resources::ResourceMode::Balanced);

    // Owner clicks "Pausa allt tungt": drops threads to 1/1 and lowers live Job Object CPU cap.
    env.sup.pause_heavy();
    let paused_st = env.sup.resource_status();
    assert!(paused_st.paused_heavy);
    assert_eq!(paused_st.effective_build_threads, 1);
    assert_eq!(paused_st.effective_test_threads, 1);
    #[cfg(windows)]
    assert_eq!(env.sup.job_cpu_cap_pct(), Some(jarvis_core::resources::PAUSED_CPU_CAP_PCT));

    // A real heavy local job MUST queue while paused.
    let queued_model = env.sup.request_resource(
        "jarvis",
        "model",
        jarvis_core::resources::JobClass::LocalModel,
        "Local model",
    );
    assert!(
        matches!(queued_model, jarvis_core::resources::AcquireOutcome::Queued { .. }),
        "heavy job must queue while paused, got: {queued_model:?}"
    );

    // Meanwhile, agent model turns (both lead and worker) are NOT blocked by heavy pause.
    s.send_message(&env.team, "lead", "builder", "Summarize the last diff").unwrap();
    s.send_message(&env.team, "user", "lead", "Hej lead, läget?").unwrap();
    wait_for(&env, "both lead and worker turns complete while heavy work is paused", |st| {
        st.messages(&env.team, 50).unwrap().iter().any(|m| m.from == "lead" && m.to == "user")
            && st.pending_inbox(&builder.id).unwrap().is_empty()
            && st.runtime(&builder.id).turns >= 1
    });

    // Owner clicks "Återuppta": restores mode threads + CPU cap and promotes the queued heavy job.
    env.sup.resume_heavy();
    assert_eq!(env.sup.resource_status().effective_build_threads, 4);
    #[cfg(windows)]
    assert_eq!(env.sup.job_cpu_cap_pct(), Some(70));
    let after = env.sup.resource_status();
    assert!(after.queued.is_empty(), "queued heavy job must promote on resume");
    assert!(
        after.active.iter().any(|l| l.class == jarvis_core::resources::JobClass::LocalModel),
        "promoted lease should be active until released"
    );
    for l in &after.active {
        env.sup.release_resource(&l.id);
    }
    env.sup.stop(&env.team).unwrap();
}

fn learning_db(env: &Env) -> PathBuf {
    env._dir.path().join("data").join("learning").join("learn.db")
}

#[test]
fn learning_records_turn_outcome_with_only_numbers_and_enums() {
    let env = setup("echo", &[]);
    env.sup
        .launch(&env.team, LaunchOptions { brief: Some("Build the audio engine".into()), ..Default::default() })
        .unwrap();
    let s = Store::open(&env.db).unwrap();
    let lead = s.lead(&env.team).unwrap();
    wait_for(&env, "lead turn finished", |s| s.runtime(&lead.id).turns >= 1);
    let path = learning_db(&env);
    // The turn counter and running slot are released before telemetry is written.
    // Wait for the committed event; never create an empty DB from the reader.
    wait_for(&env, "committed learning turn", |_| {
        if !path.is_file() { return false; }
        let db = rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let ready: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='learn_events')", [], |r|r.get(0)).unwrap();
        ready && db.query_row("SELECT EXISTS(SELECT 1 FROM learn_events WHERE kind='turn')", [], |r|r.get::<_,bool>(0)).unwrap()
    });
    let conn = rusqlite::Connection::open(&path).expect("learning db written beside temp data dir");
    let cols: Vec<String> = conn
        .prepare("PRAGMA table_info(learn_events)")
        .unwrap()
        .query_map([], |r| r.get::<_, String>(1))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    assert_eq!(cols, jarvis_learning::COLUMNS);
    for forbidden in ["prompt", "output", "text", "message", "path", "title", "description", "comment", "content"] {
        assert!(!cols.iter().any(|c| c == forbidden), "learning schema must not store free text: {forbidden}");
    }
    let row = conn
        .query_row(
            "SELECT kind, outcome, role, provider, model, effort, tier, mode, input_tokens, output_tokens, cost_usd, latency_ms
             FROM learn_events WHERE kind='turn' ORDER BY id DESC LIMIT 1",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, i64>(8)?,
                    r.get::<_, i64>(9)?,
                    r.get::<_, f64>(10)?,
                    r.get::<_, i64>(11)?,
                ))
            },
        )
        .expect("turn event recorded");
    assert_eq!(row.0, "turn");
    assert_eq!(row.1, "ok");
    assert_eq!(row.2, "lead");
    assert_eq!(row.3, "claude");
    assert_eq!(row.4, "echo");
    assert_eq!(row.7, "balanced");
    assert_eq!((row.8, row.9), (10, 5));
    assert!(row.10 > 0.0);
    assert!(row.11 >= 0);
    // The prompt text is never stored in any learning column.
    let mut st = conn.prepare("SELECT * FROM learn_events").unwrap();
    let mut rows = st.query([]).unwrap();
    while let Some(r) = rows.next().unwrap() {
        for i in 0..r.as_ref().column_count() {
            if let Ok(v) = r.get::<_, String>(i) {
                assert!(!v.contains("Build the audio engine"), "prompt content leaked into learning db: {v}");
                assert!(!v.contains(env._dir.path().to_string_lossy().as_ref()), "path leaked into learning db: {v}");
            }
        }
    }
    env.sup.stop(&env.team).unwrap();
}

#[test]
fn a_repeated_review_finding_reaches_the_next_worker_unless_advice_is_off() {
    for enabled in [true, false] {
        let env = setup("echo", &[("dev", "check-lessons")]);
        let mut s = Store::open(&env.db).unwrap();
        let mut prefs = jarvis_core::prefs::Prefs::load(&s);
        prefs.project_advice = enabled;
        prefs.save(&s).unwrap();
        for _ in 0..2 {
            let mut task = s.create_task(&env.team, "Export", "", Some("dev"), "lead").unwrap();
            task.status = TaskStatus::Review;
            s.update_task_checked(&task, "dev", false).unwrap();
            s.add_comment(&task.id, "lead", "There is no test for this").unwrap();
            task.status = TaskStatus::Todo;
            s.update_task_checked(&task, "lead", false).unwrap();
            s.delete_task(&task.id).unwrap();
        }
        let task = s.create_task(&env.team, "Import", "", Some("dev"), "lead").unwrap();
        env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
        s.send_message(&env.team, "lead", "dev", &format!("Build #{}", task.number)).unwrap();
        let dev = s.member_by_name(&env.team, "dev").unwrap().unwrap();
        wait_for(&env, "the worker's turn", |s| s.runtime(&dev.id).turns == 1);
        let warned = s.recent_logs(&env.team, 100).unwrap().iter().any(|l| l.text.contains("[warned]"));
        assert_eq!(warned, enabled);
        // Most services ignore the system prompt when a session continues, so the warning
        // has to be part of the message itself.
        assert!(s.runtime(&dev.id).session_id.is_some());
        let task = s.create_task(&env.team, "Print", "", Some("dev"), "lead").unwrap();
        s.send_message(&env.team, "lead", "dev", &format!("Build #{}", task.number)).unwrap();
        wait_for(&env, "the resumed turn", |s| s.runtime(&dev.id).turns == 2);
        let warnings = s.recent_logs(&env.team, 100).unwrap().iter().filter(|l| l.text.contains("[warned]")).count();
        assert_eq!(warnings >= 2, enabled, "{warnings}");
        // A failing learner must not stop the work.
        rusqlite::Connection::open(&env.db).unwrap().execute_batch(
            "CREATE TRIGGER broken_lessons BEFORE INSERT ON lessons_given BEGIN SELECT RAISE(ABORT,'broken'); END").unwrap();
        let task = s.create_task(&env.team, "Share", "", Some("dev"), "lead").unwrap();
        s.send_message(&env.team, "lead", "dev", &format!("Build #{}", task.number)).unwrap();
        wait_for(&env, "a turn without lessons", |s| s.runtime(&dev.id).turns == 3);
    }
}

#[test]
fn learning_task_events_record_review_verdict_and_retries() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("jarvis.db");
    let mut s = Store::open(&db).unwrap();
    let team = Team {
        id: new_id(),
        name: "alpha".into(),
        description: String::new(),
        project_path: dir.path().display().to_string(),
        permission_mode: PermissionMode::Auto,
        isolate_plugins: true,
        created_at: now_ms(),
    };
    let lead = Member::new(&team.id, "lead", true);
    s.create_team(&team, std::slice::from_ref(&lead)).unwrap();
    let task = s.create_task(&team.id, "Secret title must not leak", "Secret description", Some("lead"), "lead").unwrap();
    s.set_task_status(&task.id, TaskStatus::InProgress).unwrap();
    s.set_task_status(&task.id, TaskStatus::Review).unwrap();
    s.set_task_status(&task.id, TaskStatus::InProgress).unwrap(); // rejected review
    s.set_task_status(&task.id, TaskStatus::Review).unwrap();
    s.set_task_status(&task.id, TaskStatus::Done).unwrap(); // approved review

    // Task learning writes are asynchronous (background thread); wait for them to land.
    let learn_path = dir.path().join("learning").join("learn.db");
    let deadline = Instant::now() + Duration::from_secs(5);
    let conn = loop {
        if let Ok(c) = rusqlite::Connection::open(&learn_path) {
            let n: i64 = c
                .query_row("SELECT COUNT(*) FROM learn_events WHERE kind='task'", [], |r| r.get(0))
                .unwrap_or(0);
            if n >= 5 {
                break c;
            }
        }
        if Instant::now() >= deadline {
            panic!("timed out waiting for async task learning events at {learn_path:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let rows: Vec<(String, Option<String>, Option<String>, Option<String>, Option<i64>)> = conn
        .prepare("SELECT outcome, to_status, reviewer_verdict, from_status, retries FROM learn_events WHERE kind='task' ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    assert!(rows.iter().any(|r| r.0 == "review_rejected" && r.2.as_deref() == Some("changes_requested") && r.4 == Some(1)), "{rows:?}");
    assert!(rows.iter().any(|r| r.0 == "done" && r.1.as_deref() == Some("done") && r.2.as_deref() == Some("approved") && r.4 == Some(1)), "{rows:?}");
    let leaked: i64 = conn
        .query_row("SELECT COUNT(*) FROM learn_events WHERE outcome LIKE '%Secret%' OR from_status LIKE '%Secret%' OR reviewer_verdict LIKE '%Secret%'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(leaked, 0, "task titles/descriptions must never enter the learning db");
}

#[test]
fn learning_non_temp_non_production_data_dir_stays_local() {
    let nonprod = std::path::PathBuf::from(r"R:\Jarvis-build\nonprod-learning-test-data");
    let (path, fallback) = jarvis_core::supervisor::learning_db_path_for(&nonprod);
    assert!(!fallback);
    assert_eq!(path, nonprod.join("learning").join("learn.db"));
    let shared = jarvis_core::paths::Paths::from_env();
    assert!(!path.starts_with(shared.root()), "dev/test dirs must never use the shared storage root: {path:?}");
}

#[test]
fn learning_write_failure_never_breaks_a_turn() {
    let env = setup("echo", &[]);
    // Make the fallback learning path unusable: data/learning is a file, not a directory.
    std::fs::create_dir_all(env._dir.path().join("data")).unwrap();
    std::fs::write(env._dir.path().join("data").join("learning"), b"blocker").unwrap();
    env.sup
        .launch(&env.team, LaunchOptions { brief: Some("Ship it".into()), ..Default::default() })
        .unwrap();
    wait_for(&env, "turn still completes despite learning write failure", |s| {
        s.messages(&env.team, 50).unwrap().iter().any(|m| m.from == "lead" && m.to == "user")
    });
    let s = Store::open(&env.db).unwrap();
    let lead = s.lead(&env.team).unwrap();
    assert_eq!(s.runtime(&lead.id).status, RunStatus::Idle);
    env.sup.stop(&env.team).unwrap();
}

#[test]
fn learning_sys_sample_is_throttled_to_one_per_minute() {
    let env = setup("echo", &[]);
    let snap = jarvis_core::syswatch::Snapshot {
        drives: vec![jarvis_core::syswatch::Drive { letter: "K:".into(), free_gb: 50.0, total_gb: 100.0 }],
        ram_used_gb: 8.0,
        ram_total_gb: 16.0,
        gpus: vec![jarvis_core::syswatch::Gpu {
            name: "Test GPU".into(),
            util_pct: 12.0,
            mem_used_mb: 100.0,
            mem_total_mb: 1000.0,
            temp_c: 55.0,
        }],
        top: vec![],
        hung: vec![],
        notices: vec![],
        taken_ms: now_ms(),
    };
    env.sup.record_learning_sys_sample(&snap);
    env.sup.record_learning_sys_sample(&snap);
    let conn = rusqlite::Connection::open(learning_db(&env)).unwrap();
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM learn_events WHERE kind='sys'", [], |r| r.get(0)).unwrap();
    assert_eq!(count, 1, "syswatch samples are throttled to one per minute");
    let row: (Option<i64>, Option<i64>, Option<f64>, Option<f64>, Option<f64>) = conn
        .query_row("SELECT ram_used_mb, ram_total_mb, disk_free_gb, gpu_util_pct, gpu_temp_c FROM learn_events WHERE kind='sys'", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .unwrap();
    assert_eq!((row.0, row.1), (Some(8192), Some(16384)));
    assert_eq!(row.2, Some(50.0));
    assert_eq!(row.3, Some(12.0));
    assert_eq!(row.4, Some(55.0));
}

#[test]
fn every_reason_to_wait_is_shown_and_ends_with_its_button() {
    use jarvis_core::supervisor::{Help, Waiting};
    // Nothing asks Codex here, because Anton's server is not there. `engine_tests` has that reason.
    for why in Waiting::ALL.into_iter().filter(|why| *why != Waiting::Codex) {
        let env = setup("echo", &[("dev", "echo")]);
        env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
        let mut s = Store::open(&env.db).unwrap();
        let dev = s.member_by_name(&env.team, "dev").unwrap().unwrap();
        let mut prefs = jarvis_core::prefs::Prefs::load(&s);
        match why {
            Waiting::Codex => unreachable!(),
            Waiting::MonthBudget => {
                prefs.budget_month_usd = 10.0;
                prefs.save(&s).unwrap();
                s.add_spend("alpha", "claude", "opus", "", 12.0, 50_000).unwrap();
            }
            Waiting::Failures => {
                for _ in 0..jarvis_core::org::DEFAULT_BRAKE_THRESHOLD {
                    jarvis_core::org::record_run_brake_failure(&s, &env.team, None,
                        jarvis_core::org::DEFAULT_BRAKE_THRESHOLD, 600_000, now_ms()).unwrap();
                }
            }
        }
        s.send_message(&env.team, "lead", "dev", "Go on").unwrap();
        env.sup.tick_at(now_ms()).unwrap();
        assert_eq!(Waiting::of(&s.runtime(&dev.id)), Some(why));
        assert!(!why.goes_on().is_empty());
        match why.help() {
            Help::OpenBudget => {
                prefs.budget_month_usd = 100.0;
                prefs.save(&s).unwrap();
            }
            Help::TryNow => env.sup.try_now(&env.team).unwrap(),
        }
        wait_for(&env, "the work that waited", |s| {
            s.pending_inbox(&dev.id).unwrap().is_empty() && s.runtime(&dev.id).status == RunStatus::Idle
        });
        assert_eq!(Waiting::of(&s.runtime(&dev.id)), None, "{why:?} is shown although the work is done");
    }
}

#[test]
fn open_circuit_breaker_does_not_pause_worker_and_runs_probe_after_backoff() {
    let env = setup("echo", &[("dev", "echo")]);
    env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
    let mut s = Store::open(&env.db).unwrap();
    let dev = s.member_by_name(&env.team, "dev").unwrap().unwrap();

    // Trip the team circuit breaker with a future next_probe_at.
    let now = now_ms();
    for _ in 0..jarvis_core::org::DEFAULT_BRAKE_THRESHOLD {
        jarvis_core::org::record_run_brake_failure(
            &s,
            &env.team,
            None,
            jarvis_core::org::DEFAULT_BRAKE_THRESHOLD,
            60_000,
            now,
        )
        .unwrap();
    }
    assert_eq!(
        jarvis_core::org::get_run_brake(&s, &env.team).unwrap().state,
        jarvis_core::org::BrakeState::Open
    );

    // Queue a worker message from lead and run more ticks than WAKE_LIMIT.
    s.send_message(&env.team, "lead", "dev", "Implementera funktionen").unwrap();
    for _ in 0..(jarvis_core::supervisor::WAKE_LIMIT + 5) {
        env.sup.tick_at(now_ms()).unwrap();
    }

    assert_ne!(
        s.runtime(&dev.id).status,
        RunStatus::Paused,
        "an open circuit breaker must not auto-pause a healthy worker"
    );
    assert_eq!(s.pending_inbox(&dev.id).unwrap().len(), 1, "worker message must remain pending while brake is open");
    let logs = s.recent_logs(&env.team, 100).unwrap();
    let brake_logs = logs.iter().filter(|l| l.member == "dev" && l.text.contains("Kretsbrytare öppen")).count();
    assert_eq!(brake_logs, 1, "open breaker deferral must be logged at most once per state change");
    assert!(
        !logs.iter().any(|l| l.member == "dev" && l.text.contains("väckningsloop")),
        "worker must not trigger a wake-loop pause while deferred"
    );

    // Once next_probe_at has passed, a half-open probe turn runs and closes the breaker on success.
    rusqlite::Connection::open(&env.db)
        .unwrap()
        .execute("UPDATE org_run_brakes SET next_probe_at = 1 WHERE team_id = ?1", [&env.team])
        .unwrap();
    wait_for(&env, "probe turn completes and closes breaker", |st| {
        st.pending_inbox(&dev.id).unwrap().is_empty()
            && st.runtime(&dev.id).status == RunStatus::Idle
            && st.runtime(&dev.id).turns == 1
            && jarvis_core::org::get_run_brake(st, &env.team).unwrap().state == jarvis_core::org::BrakeState::Closed
    });
    assert_eq!(s.runtime(&dev.id).turns, 1);
    env.sup.stop(&env.team).unwrap();
}

#[test]
fn rejected_delivery_never_releases_the_prompt_to_the_worker() {
    check_rejected_delivery(false);
}

#[test]
fn rejected_delivery_never_exposes_the_prompt_in_process_arguments() {
    check_rejected_delivery(true);
}

fn check_rejected_delivery(argument_prompt: bool) {
    let env = setup("echo", &[("dev", "receipt")]);
    let mut store = Store::open(&env.db).unwrap();
    let mut worker = store.member_by_name(&env.team, "dev").unwrap().unwrap();
    if argument_prompt {
        worker.provider = Provider::OpenCode;
        store.update_member(&worker).unwrap();
    }
    let receipts = env._dir.path().join("project/fixture-receipts");
    env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
    store.send_message(&env.team, "lead", "dev", "dispatch the fixture").unwrap();
    // Give the real child time to consume a premature prompt before the
    // database rejects delivery. No provider, network or owner data is used.
    let writer = rusqlite::Connection::open(&env.db).unwrap();
    writer.execute_batch(
        "CREATE TRIGGER reject_delivery BEFORE UPDATE OF delivered_at ON inbox
         WHEN NEW.delivered_at IS NOT NULL BEGIN
            WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i+1 FROM n WHERE i<1500000)
            SELECT sum(i) FROM n;
            SELECT RAISE(ABORT, 'fixture delivery rejected');
         END;"
    ).unwrap();
    env.sup.tick_at(now_ms()).unwrap();
    let failure = store.runtime(&worker.id);
    assert_eq!(failure.status, RunStatus::Error);
    assert!(failure.last_error.unwrap().contains("fixture delivery rejected"));
    assert_eq!(store.pending_inbox(&worker.id).unwrap().len(), 1);
    assert!(!receipts.exists(), "a rolled-back delivery reached the child");
    writer.execute_batch("DROP TRIGGER reject_delivery").unwrap();
    env.sup.resume(&worker.id).unwrap();
    wait_for(&env, "one committed worker action", |s| {
        receipts.exists() && !env.sup.is_running(&worker.id)
            && s.pending_inbox(&worker.id).unwrap().is_empty()
    });
    assert_eq!(std::fs::read_to_string(&receipts).unwrap(), "ran\n");
}

#[test]
fn argument_worker_with_failed_pid_storage_is_held_for_explicit_retry() {
    let env = setup("echo", &[("dev", "receipt")]);
    let mut store = Store::open(&env.db).unwrap();
    let mut worker = store.member_by_name(&env.team, "dev").unwrap().unwrap();
    worker.provider = Provider::OpenCode;
    store.update_member(&worker).unwrap();
    env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
    let msg = store.send_message(&env.team, "lead", "dev", "dispatch the fixture").unwrap();
    let writer = rusqlite::Connection::open(&env.db).unwrap();
    writer.execute_batch(
        "CREATE TRIGGER reject_pid BEFORE INSERT ON runtime WHEN NEW.pid IS NOT NULL
         BEGIN SELECT RAISE(ABORT, 'fixture PID rejected'); END;"
    ).unwrap();
    env.sup.tick_at(now_ms()).unwrap();
    let rt = store.runtime(&worker.id);
    assert_eq!(rt.status, RunStatus::Error);
    assert!(rt.last_error.unwrap().contains("fixture PID rejected"));
    assert!(rt.pid.is_none());
    assert!(store.pending_inbox(&worker.id).unwrap().is_empty(), "a launched worker may have acted");
    writer.execute_batch("DROP TRIGGER reject_pid").unwrap();
    env.sup.resume(&worker.id).unwrap();
    env.sup.resume(&worker.id).unwrap();
    let retry = store.pending_inbox(&worker.id).unwrap();
    assert_eq!(retry.len(), 1);
    assert_eq!(retry[0].id, msg.id);
}

#[test]
fn missing_argument_worker_leaves_the_original_request_pending() {
    let mut env = setup("echo", &[("dev", "receipt")]);
    let mut store = Store::open(&env.db).unwrap();
    let mut worker = store.member_by_name(&env.team, "dev").unwrap().unwrap();
    worker.provider = Provider::OpenCode;
    store.update_member(&worker).unwrap();
    let missing = env._dir.path().join("not-an-installed-test-worker");
    env.sup = Supervisor::new(
        env.db.clone(), env._dir.path().join("data"), PathBuf::from("mcp-not-used"),
        Arc::new(move |_| Some(CliCommand::plain(missing.clone()))),
    );
    env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
    let msg = store.send_message(&env.team, "lead", "dev", "dispatch the fixture").unwrap();
    env.sup.tick_at(now_ms()).unwrap();
    let rt = store.runtime(&worker.id);
    assert_eq!(rt.status, RunStatus::Error);
    assert!(rt.pid.is_none());
    let pending = store.pending_inbox(&worker.id).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, msg.id);
}

#[test]
fn managed_retry_waits_for_budget_then_verifies_one_real_turn() {
    use jarvis_core::org::{self, OrgBudget, RunLedgerStatus};
    let env = setup("echo", &[("dev", "overload-once")]);
    let mut store = Store::open(&env.db).unwrap();
    let dev = store.member_by_name(&env.team, "dev").unwrap().unwrap();
    store.set_meta(&format!("anton_managed:{}", env.team), "1").unwrap();
    env.sup.use_single_voice();
    env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
    store.send_message(&env.team, "lead", "dev", "Run one check").unwrap();
    wait_for(&env, "first rejection", |s| {
        s.runtime(&dev.id).status == RunStatus::Error && !env.sup.is_running(&dev.id)
    });
    let count = || org::list_runs_for_team(&store, &env.team, 10).unwrap();
    let key = format!("anton_retry:{}", dev.id);
    age_failure(&env, &dev.id);
    let marker = store.get_meta(&key).expect("pre-work refusal was not marked");
    let now = now_ms();
    let mut budget = OrgBudget {
        id: "retry-budget".into(),
        scope_type: "team".into(),
        scope_id: env.team.clone(),
        metric: "tokens_daily".into(),
        limit_val: 100.0,
        used_val: 100.0,
        window_start: now - 10_000,
        window_end: now + 60_000,
        updated_at: now,
    };
    org::upsert_budget(&store, &budget, "system").unwrap();
    for _ in 0..3 {
        env.sup.tick_at(now_ms()).unwrap();
    }
    assert_eq!(count().len(), 1);
    assert_eq!(store.pending_inbox(&dev.id).unwrap().len(), 1);
    assert_eq!(store.get_meta(&key), Some(marker), "an unavailable budget consumed the retry");
    budget.limit_val = 500.0;
    org::upsert_budget(&store, &budget, "system").unwrap();
    env.sup.tick_at(now_ms()).unwrap();
    assert_eq!(count().len(), 2, "the budget was not what held the retry");
    wait_for(&env, "one successful retry", |s| {
        s.runtime(&dev.id).turns == 1 && !env.sup.is_running(&dev.id)
    });
    env.sup.tick_at(now_ms()).unwrap();
    let runs = count();
    assert_eq!(runs.len(), 2);
    assert_eq!(runs.iter().filter(|r| r.status == RunLedgerStatus::Completed).count(), 1);
    assert_eq!(runs.iter().filter(|r| r.status == RunLedgerStatus::Failed).count(), 1);
    assert!(store.pending_inbox(&dev.id).unwrap().is_empty());
    let retried = runs.iter().find(|r| r.reason == "retry:overload").unwrap();
    assert_eq!(retried.status, RunLedgerStatus::Completed);
    assert!(store.get_meta(&key).is_none());
}

#[test]
fn budget_stop_does_not_pause_worker_or_spam_logs() {
    let env = setup("echo", &[("dev", "echo")]);
    env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
    let mut s = Store::open(&env.db).unwrap();
    let dev = s.member_by_name(&env.team, "dev").unwrap().unwrap();

    let now = now_ms();
    jarvis_core::org::upsert_budget(
        &s,
        &jarvis_core::org::OrgBudget {
            id: "b-stop".into(),
            scope_type: "team".into(),
            scope_id: env.team.clone(),
            metric: "tokens_daily".into(),
            limit_val: 100.0,
            used_val: 100.0,
            window_start: now - 10_000,
            window_end: now + 60_000,
            updated_at: now,
        },
        "system",
    )
    .unwrap();

    s.send_message(&env.team, "lead", "dev", "Fortsätt när budgeten räcker").unwrap();
    for _ in 0..(jarvis_core::supervisor::WAKE_LIMIT + 5) {
        env.sup.tick_at(now_ms()).unwrap();
    }

    assert_ne!(s.runtime(&dev.id).status, RunStatus::Paused);
    assert_eq!(s.pending_inbox(&dev.id).unwrap().len(), 1);
    let logs = s.recent_logs(&env.team, 100).unwrap();
    let stop_logs = logs.iter().filter(|l| l.member == "dev" && l.text.contains("Budgetgräns nådd")).count();
    assert_eq!(stop_logs, 1, "budget stop deferral must be logged once per state change");

    // Raising the budget lets the pending worker turn proceed without manual resume.
    jarvis_core::org::upsert_budget(
        &s,
        &jarvis_core::org::OrgBudget {
            id: "b-stop".into(),
            scope_type: "team".into(),
            scope_id: env.team.clone(),
            metric: "tokens_daily".into(),
            limit_val: 500.0,
            used_val: 100.0,
            window_start: now - 10_000,
            window_end: now + 60_000,
            updated_at: now + 1,
        },
        "system",
    )
    .unwrap();
    wait_for(&env, "worker runs once budget is raised", |st| {
        st.pending_inbox(&dev.id).unwrap().is_empty()
            && st.runtime(&dev.id).status == RunStatus::Idle
            && st.runtime(&dev.id).turns == 1
    });
    assert_eq!(s.runtime(&dev.id).turns, 1);
    env.sup.stop(&env.team).unwrap();
}

#[test]
fn relaunch_preserves_the_new_services_single_safe_model_retry() {
    let env = setup("quota-before-work", &[]);
    let store = Store::open(&env.db).unwrap();
    env.sup.use_single_voice();
    env.sup.launch(&env.team, LaunchOptions {
        brief: Some("Check the fixture".into()), ..Default::default()
    }).unwrap();
    let lead = store.lead(&env.team).unwrap();
    let request = store.pending_inbox(&lead.id).unwrap()[0].id.clone();
    run_managed_refusal(&env, &lead.id);
    let first = store.runtime(&lead.id);
    assert_eq!(first.status, RunStatus::Error);
    assert!(first.last_error.unwrap().contains("usage limit"));

    env.sup.relaunch(&env.team, LaunchOptions {
        lead: Some(LeadOverride {
            provider: Provider::Codex, model: "gpt-6.3-unsupported".into(), ..Default::default()
        }),
        ..Default::default()
    }).unwrap();
    run_managed_refusal(&env, &lead.id);
    let queued = store.pending_inbox(&lead.id).unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].id, request);
    assert_eq!(store.runtime(&lead.id).status, RunStatus::Idle,
        "the old service's refusal consumed the new account's one safe retry");
    wait_for(&env, "Codex account default", |s| s.runtime(&lead.id).turns == 1);
    assert!(store.pending_inbox(&lead.id).unwrap().is_empty());
    assert_eq!(store.lead(&env.team).unwrap().model, "gpt-6.3-unsupported");
    assert_eq!(jarvis_core::org::list_runs_for_team(&store, &env.team, 8).unwrap().len(), 3);
}

#[test]
fn unsupported_codex_model_retries_with_account_default_without_editing_config() {
    let env = setup("gpt-6.3-unsupported", &[]);
    let s = Store::open(&env.db).unwrap();
    let mut lead = s.lead(&env.team).unwrap();
    lead.provider = Provider::Codex;
    lead.model = "gpt-6.3-unsupported".into();
    s.update_member(&lead).unwrap();

    env.sup
        .launch(&env.team, LaunchOptions { brief: Some("Kör uppgiften".into()), ..Default::default() })
        .unwrap();

    wait_for(&env, "fallback turn with default model completes", |st| {
        st.runtime(&lead.id).status == RunStatus::Idle
            && st.runtime(&lead.id).turns == 1
            && st.messages(&env.team, 50)
                .unwrap()
                .iter()
                .any(|m| m.from == "lead" && m.to == "user" && m.text.contains("echo-default:"))
    });
    let rt = s.runtime(&lead.id);
    assert!(rt.last_error.is_none(), "expected no lingering error: {:?}", rt.last_error);
    assert_eq!(
        s.member(&lead.id).unwrap().model,
        "gpt-6.3-unsupported",
        "saved member config must not be mutated"
    );
    assert!(
        s.recent_logs(&env.team, 50)
            .unwrap()
            .iter()
            .any(|l| l.kind == LogKind::System && l.text.contains("Modellen stöds inte av kontot, använder standardmodell")),
        "expected clear Swedish system line about default model fallback"
    );
    env.sup.stop(&env.team).unwrap();
}

#[test]
fn handoff_does_not_relaunch_owner_stopped_team() {
    use jarvis_core::{assistant, delegation};
    let env = setup("echo", &[]);
    let mut s = Store::open(&env.db).unwrap();
    let dir = env._dir.path().join("data");
    assistant::ensure(&mut s, &dir).unwrap();
    env.sup.launch(assistant::ID, LaunchOptions::default()).unwrap();
    env.sup.launch(&env.team, LaunchOptions::default()).unwrap();

    // Owner stops the project team manually.
    env.sup.stop(&env.team).unwrap();
    assert!(!env.sup.is_launched(&env.team));
    assert!(delegation::is_owner_stopped(&s, &env.team));

    // Anton delegates work to the stopped team: message is queued, team stays stopped.
    let res = delegation::delegate(&mut s, "alpha", "Kör steg 2 när du startar", None).unwrap();
    assert!(res.contains("stopped"), "Anton must be told the team is stopped: {res}");
    assert!(delegation::requested_starts(&s).unwrap().is_empty(), "must not queue an auto-start");
    env.sup.tick_at(now_ms()).unwrap();
    assert!(!env.sup.is_launched(&env.team), "handoff must never relaunch a manually stopped team");
    let lead = s.lead(&env.team).unwrap();
    assert_eq!(s.pending_inbox(&lead.id).unwrap().len(), 1, "request stays queued for when owner starts the team");

    // Once the owner launches the team again, the manual-stop flag clears and the queued request runs.
    env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
    assert!(!delegation::is_owner_stopped(&s, &env.team));
    wait_for(&env, "queued request runs after owner relaunch", |st| {
        st.pending_inbox(&lead.id).unwrap().is_empty() && st.runtime(&lead.id).turns == 1
    });
    env.sup.stop_all();
}

#[test]
fn context_overflow_starts_fresh_session_with_handoff_and_completes() {
    let env = setup("overflow-on-resume", &[]);
    env.sup
        .launch(&env.team, LaunchOptions { brief: Some("Step 1: initial setup".into()), ..Default::default() })
        .unwrap();
    let s = Store::open(&env.db).unwrap();
    let lead = s.lead(&env.team).unwrap();
    wait_for(&env, "turn 1 completes with session", |st| {
        st.runtime(&lead.id).status == RunStatus::Idle
            && st.runtime(&lead.id).turns == 1
            && st.runtime(&lead.id).session_id.as_deref() == Some("fake-session")
    });

    // Add an active task assigned to lead so the overflow handoff carries real board context.
    {
        let mut s2 = Store::open(&env.db).unwrap();
        let mut t = s2.create_task(&env.team, "Finish routing", "", Some("lead"), "user").unwrap();
        t.status = TaskStatus::InProgress;
        s2.update_task(&t).unwrap();
        s2.send_message(&env.team, "user", "lead", "Step 2: finish after overflow").unwrap();
    }

    // Turn 2 resumes the old session, hits the 1M token context overflow, and must auto-recover
    // into a fresh session with the handoff summary instead of stalling in Error.
    wait_for(&env, "recovered turn 2 replies to user", |st| {
        st.messages(&env.team, 50)
            .unwrap()
            .iter()
            .any(|m| m.from == "lead" && m.to == "user" && m.text.contains("Step 2: finish after overflow"))
    });
    wait_for(&env, "idle after recovery", |st| st.runtime(&lead.id).status == RunStatus::Idle);
    let rt = s.runtime(&lead.id);
    assert!(rt.last_error.is_none(), "expected no lingering error: {:?}", rt.last_error);
    assert_eq!(rt.turns, 2);
    assert_eq!(rt.session_id.as_deref(), Some("fake-session"), "fresh session should have started without --resume");
    let reply = s
        .messages(&env.team, 50)
        .unwrap()
        .into_iter()
        .find(|m| m.from == "lead" && m.text.contains("Step 2: finish after overflow"))
        .unwrap();
    assert!(reply.text.contains("[handoff-ok]"), "fresh session must receive the handoff summary: {}", reply.text);
    assert!(
        s.recent_logs(&env.team, 50).unwrap().iter().any(|l| l.kind == LogKind::System && l.text.contains("Kontextfönstret blev fullt")),
        "expected system log explaining the fresh session reset"
    );
    env.sup.stop(&env.team).unwrap();
}

#[test]
fn context_overflow_on_fresh_session_stops_with_error_without_looping() {
    let env = setup("overflow-always", &[]);
    env.sup
        .launch(&env.team, LaunchOptions { brief: Some("Oversized fresh request".into()), ..Default::default() })
        .unwrap();
    let s = Store::open(&env.db).unwrap();
    let lead = s.lead(&env.team).unwrap();
    wait_for(&env, "fresh-session overflow fails cleanly to Error", |st| {
        st.runtime(&lead.id).status == RunStatus::Error && st.pending_inbox(&lead.id).unwrap().len() == 1
    });
    assert!(s.runtime(&lead.id).last_error.unwrap().contains("maximum context length"));
    // Another tick must not restart or loop on the errored fresh session.
    std::thread::sleep(Duration::from_millis(200));
    env.sup.tick_at(now_ms()).unwrap();
    assert_eq!(s.runtime(&lead.id).status, RunStatus::Error);
    assert_eq!(s.runtime(&lead.id).turns, 0);
    assert_eq!(s.pending_inbox(&lead.id).unwrap().len(), 1, "message stays queued for manual retry");
    env.sup.stop(&env.team).unwrap();
}

#[test]
fn rejected_codex_models_are_remembered_as_a_set_across_variants() {
    let env = setup("gpt-6.3-a-unsupported", &[]);
    let mut s = Store::open(&env.db).unwrap();
    let mut lead = s.lead(&env.team).unwrap();
    lead.provider = Provider::Codex;
    lead.model = "gpt-6.3-a-unsupported".into();
    s.update_member(&lead).unwrap();

    // Turn 1: variant A fails once, recovers to account default, and is remembered.
    env.sup
        .launch(&env.team, LaunchOptions { brief: Some("Kör steg 1".into()), ..Default::default() })
        .unwrap();
    wait_for(&env, "turn 1 completes on default model", |st| {
        st.runtime(&lead.id).status == RunStatus::Idle
            && st.runtime(&lead.id).turns == 1
            && st.messages(&env.team, 50)
                .unwrap()
                .iter()
                .any(|m| m.from == "lead" && m.to == "user" && m.text.contains("echo-default: Kör steg 1"))
    });
    let fallback_count = |st: &Store| {
        st.recent_logs(&env.team, 100)
            .unwrap()
            .iter()
            .filter(|l| l.kind == LogKind::System && l.text.contains("Modellen stöds inte av kontot, använder standardmodell"))
            .count()
    };
    assert_eq!(fallback_count(&s), 1);

    // Turn 2: switch to variant B -> fails once, recovers to account default, and is also remembered.
    lead.model = "gpt-6.3-b-unsupported".into();
    s.update_member(&lead).unwrap();
    s.send_message(&env.team, "user", "lead", "Kör steg 2").unwrap();
    wait_for(&env, "turn 2 completes on default model", |st| {
        st.runtime(&lead.id).status == RunStatus::Idle
            && st.runtime(&lead.id).turns == 2
            && st.messages(&env.team, 50)
                .unwrap()
                .iter()
                .any(|m| m.from == "lead" && m.to == "user" && m.text.contains("echo-default: Kör steg 2"))
    });
    assert_eq!(fallback_count(&s), 2);

    // Turn 3: switch back to variant A -> must still be in the rejected set so NO third failed turn occurs.
    lead.model = "gpt-6.3-a-unsupported".into();
    s.update_member(&lead).unwrap();
    s.send_message(&env.team, "user", "lead", "Kör steg 3").unwrap();
    wait_for(&env, "turn 3 uses default model directly without another failure", |st| {
        st.runtime(&lead.id).status == RunStatus::Idle
            && st.runtime(&lead.id).turns == 3
            && st.messages(&env.team, 50)
                .unwrap()
                .iter()
                .any(|m| m.from == "lead" && m.to == "user" && m.text.contains("echo-default: Kör steg 3"))
    });
    assert_eq!(
        fallback_count(&s),
        2,
        "switching back to an already-rejected variant must not cost another failed turn"
    );
    env.sup.stop(&env.team).unwrap();
}

#[test]
fn private_notes_reach_direct_stdin_on_resume_and_never_the_team() {
    use jarvis_core::{assistant, memory::private};

    let env = setup("check-private-context", &[]);
    let mut store = Store::open(&env.db).unwrap();
    let dir = env._dir.path().join("data");
    assistant::ensure(&mut store, &dir).unwrap();
    let mut anton = store.member_by_name(assistant::ID, assistant::NAME).unwrap().unwrap();
    anton.provider = Provider::Claude;
    anton.model = "check-private-context".into();
    assistant::configure(&mut store, &anton).unwrap();
    let mut note = private::add(&store, "private-fixture-window").unwrap();

    let lead = store.lead(&env.team).unwrap();
    env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
    store.send_message(&env.team, USER, &lead.name, "Read my project request").unwrap();
    wait_for(&env, "project reply", |s| {
        !env.sup.is_running(&lead.id)
            && s.messages(&env.team, 10).unwrap().iter().any(|m| m.from == lead.name && m.to == USER)
    });
    let project = store.messages(&env.team, 10).unwrap();
    assert!(project.iter().any(|m| m.from == lead.name && m.text.contains("[no-note]")));
    env.sup.stop(&env.team).unwrap();

    for (step, (request, expected)) in [
        ("Read my first request", "[original-note]"),
        ("Read my second request", "[corrected-note]"),
        ("Read my third request", "[no-note]"),
    ].into_iter().enumerate() {
        if step == 1 {
            note = private::correct(&store, &note, "private-fixture-aisle").unwrap();
        } else if step == 2 {
            private::forget(&store, &note).unwrap();
        }
        assistant::send(&mut store, &env.sup, &dir, request, &[]).unwrap();
        let reply = |m: &Message| m.from == assistant::NAME && m.to == USER && m.text.contains(request);
        wait_for(&env, "direct reply", |s| {
            !env.sup.is_running(&anton.id)
                && s.messages(assistant::ID, 10).unwrap().iter().any(reply)
        });
        let messages = store.messages(assistant::ID, 10).unwrap();
        let result = messages.iter().find(|m| reply(m)).unwrap();
        assert!(result.text.contains(expected), "expected {expected}, got {}", result.text);
        let session = if step == 0 { "fake-session" } else { "resumed-session" };
        assert_eq!(store.runtime(&anton.id).session_id.as_deref(), Some(session));
    }
    assert!(private::all(&store).unwrap().is_empty());
}

#[test]
fn a_direct_turn_gets_earlier_answers_corrections_and_a_summary_in_a_new_session() {
    use jarvis_core::{assistant, brain::taught};
    let env = setup("echo", &[]);
    let mut store = Store::open(&env.db).unwrap();
    let dir = env._dir.path().join("data");
    assistant::ensure(&mut store, &dir).unwrap();
    let mut anton = store.member_by_name(assistant::ID, assistant::NAME).unwrap().unwrap();
    anton.provider = Provider::Claude;
    anton.model = "check-brain".into();
    assistant::configure(&mut store, &anton).unwrap();
    store.post_display_message(&env.team, USER, "lead", "Vilken lampa passar observatoriet?").unwrap();
    store.post_display_message(&env.team, "lead", USER, "Modellen fixture-lantern passar bäst.").unwrap();

    let mut turn = |request: &str| {
        assistant::send(&mut store, &env.sup, &dir, request, &[]).unwrap();
        let reply = |m: &Message| m.from == assistant::NAME && m.to == USER && m.text.contains(request);
        wait_for(&env, "direct reply", |s| {
            !env.sup.is_running(&anton.id) && s.messages(assistant::ID, 20).unwrap().iter().any(reply)
        });
        let text = store.messages(assistant::ID, 20).unwrap().iter().find(|m| reply(m)).unwrap().text.clone();
        text.split(request).nth(1).unwrap().trim().to_owned()
    };
    assert_eq!(turn("Beställ lampan till observatoriet"), "[recall]");
    assert_eq!(turn("Skriv aldrig långa svar till mig"), "[rule]");
    assert_eq!(turn("Räkna antalet stolar"), "", "a continued session already has the rule");
    let mut changed = anton.clone();
    changed.prompt = "Be brief".into();
    assistant::configure(&mut Store::open(&env.db).unwrap(), &changed).unwrap();
    assert_eq!(turn("Räkna antalet bord"), "[rule] [summary]", "a new session starts with what matters");

    taught::reset(&Store::open(&env.db).unwrap()).unwrap();
    assert!(taught::all(&Store::open(&env.db).unwrap()).unwrap().is_empty());
}

#[test]
fn a_resumed_session_gets_matching_memory_once_in_the_message() {
    use jarvis_core::{assistant, memory};
    for (provider, first, resumed) in [
        (Provider::Claude, "fake-session", "resumed-session"),
        (Provider::Codex, "fake-thread", "resumed-thread"),
    ] {
        let env = setup("echo", &[]);
        let mut store = Store::open(&env.db).unwrap();
        let dir = env._dir.path().join("data");
        memory::remember(&store, "The observatory uses fixture-lantern cables", "user").unwrap();
        for n in 0..90 {
            memory::remember(&store, &format!("filler {n} {}", "x".repeat(90)), "user").unwrap();
        }
        assistant::ensure(&mut store, &dir).unwrap();
        let mut anton = store.member_by_name(assistant::ID, assistant::NAME).unwrap().unwrap();
        anton.provider = provider;
        anton.model = "check-memory".into();
        assistant::configure(&mut store, &anton).unwrap();
        for (request, seen, session) in [
            ("Read my first request", 0, first),
            ("Plan the observatory visit", 1, resumed),
            ("Plan the observatory lunch", 0, resumed),
        ] {
            assistant::send(&mut store, &env.sup, &dir, request, &[]).unwrap();
            let reply = |m: &Message| m.from == assistant::NAME && m.to == USER && m.text.contains(request);
            wait_for(&env, "direct reply", |s| {
                !env.sup.is_running(&anton.id) && s.messages(assistant::ID, 10).unwrap().iter().any(reply)
            });
            let messages = store.messages(assistant::ID, 10).unwrap();
            let text = &messages.iter().find(|m| reply(m)).unwrap().text;
            assert!(text.contains(&format!("[notes:{seen}]")), "{provider:?}, {request}: {text}");
            assert_eq!(store.runtime(&anton.id).session_id.as_deref(), Some(session));
        }
    }
}

#[test]
fn cancelled_opencode_turn_counts_reported_steps_in_the_budget_once() {
    use jarvis_core::org::{self, OrgBudget, RunLedgerStatus};
    let env = setup("billed-steps", &[]);
    let store = Store::open(&env.db).unwrap();
    let mut lead = store.lead(&env.team).unwrap();
    lead.provider = Provider::OpenCode;
    store.update_member(&lead).unwrap();
    let now = now_ms();
    let budget = OrgBudget {
        id: "partial-usage".into(),
        scope_type: "team".into(),
        scope_id: env.team.clone(),
        metric: "tokens_daily".into(),
        limit_val: 100.0,
        used_val: 0.0,
        window_start: now - 10_000,
        window_end: now + 60_000,
        updated_at: now,
    };
    org::upsert_budget(&store, &budget, "system").unwrap();
    env.sup.use_single_voice();
    env.sup.launch(&env.team, LaunchOptions {
        brief: Some("Check the export".into()),
        ..Default::default()
    }).unwrap();
    wait_for(&env, "both usage reports before cancellation", |s| {
        let runtime = s.runtime(&lead.id);
        (runtime.input_tokens, runtime.output_tokens) == (14, 7) && env.sup.is_running(&lead.id)
    });
    env.sup.stop(&env.team).unwrap();
    env.sup.stop_all_and_wait(Duration::from_secs(5));
    let runs = org::list_runs_for_team(&store, &env.team, 10).unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].status, RunLedgerStatus::Cancelled);
    assert_eq!(store.runtime(&lead.id).turns, 0);
    for _ in 0..2 {
        env.sup.stop(&env.team).unwrap();
        org::refresh_budget_usage(&store, now_ms()).unwrap();
        let usage = store.turn_usage(&env.team, 10).unwrap();
        assert_eq!(usage.len(), 1, "the cancelled turn reported 14 input and 7 output tokens");
        assert_eq!(usage[0].run_id.as_deref(), Some(runs[0].id.as_str()));
        assert_eq!((usage[0].input_tokens, usage[0].output_tokens), (14, 7));
        assert_eq!(org::list_budgets(&store).unwrap()[0].used_val, 21.0);
    }
}

#[test]
fn monthly_spend_survives_a_rejected_runtime_counter_write() {
    let env = setup("echo", &[]);
    let store = Store::open(&env.db).unwrap();
    let lead = store.lead(&env.team).unwrap();
    let db = rusqlite::Connection::open(&env.db).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_runtime_usage BEFORE UPDATE OF input_tokens ON runtime
         WHEN NEW.input_tokens > OLD.input_tokens BEGIN
           SELECT RAISE(ABORT, 'fixture rejected the runtime counter');
         END;"
    ).unwrap();
    env.sup.use_single_voice();
    env.sup.launch(&env.team, LaunchOptions {
        brief: Some("Check the export".into()),
        ..Default::default()
    }).unwrap();
    wait_for(&env, "completed echo turn", |s| {
        s.runtime(&lead.id).turns == 1 && !env.sup.is_running(&lead.id)
    });
    let usage = store.turn_usage(&env.team, 10).unwrap();
    assert_eq!(usage.len(), 1);
    assert_eq!((usage[0].input_tokens, usage[0].output_tokens), (10, 5));
    // Query across months so a run spanning local midnight is deterministic.
    let spend: (i64, f64) = db.query_row(
        "SELECT COALESCE(SUM(tokens),0), COALESCE(SUM(cost_usd),0.0) FROM spend",
        [], |row| Ok((row.get(0)?, row.get(1)?)),
    ).unwrap();
    assert_eq!(spend, (15, 0.001));
}

#[test]
fn damaged_stdout_keeps_one_valid_charge_without_applying_partial_events() {
    use jarvis_core::org::{self, RunLedgerStatus};
    let env = setup("damaged-stream", &[]);
    let store = Store::open(&env.db).unwrap();
    let lead = store.lead(&env.team).unwrap();
    let permission = store.create_permission(&env.team, &lead.name, "Read", "{}").unwrap();
    env.sup.use_single_voice();
    env.sup.launch(&env.team, LaunchOptions {
        brief: Some(permission.id.clone()),
        ..Default::default()
    }).unwrap();
    wait_for(&env, "worker finished after the malformed bytes", |s| {
        !env.sup.is_running(&lead.id) && s.runtime(&lead.id).turns == 1
    });
    let runs = org::list_runs_for_team(&store, &env.team, 10).unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].status, RunLedgerStatus::Completed);
    assert_eq!(store.permission(&permission.id).unwrap().state, PermissionState::Pending);
    let logs = store.recent_logs(&env.team, 50).unwrap();
    assert!(!logs.iter().any(|log| log.kind == LogKind::Tool || log.text.contains("damaged-frame")));
    let usage = store.turn_usage(&env.team, 10).unwrap();
    assert_eq!(usage.len(), 1);
    assert_eq!((usage[0].input_tokens, usage[0].output_tokens), (10, 5));
    let db = rusqlite::Connection::open(&env.db).unwrap();
    let spend: (i64, f64) = db.query_row(
        "SELECT COALESCE(SUM(tokens),0), COALESCE(SUM(cost_usd),0.0) FROM spend",
        [], |row| Ok((row.get(0)?, row.get(1)?)),
    ).unwrap();
    assert_eq!(spend, (15, 0.001));
    let messages = store.owner_messages(&env.team, None, 10).unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[1].to, USER);
    assert_eq!(messages[1].text, "Export checked");
}

#[test]
fn damaged_stdout_before_an_error_blocks_automatic_replay_of_uncertain_work() {
    use jarvis_core::org::{self, RunLedgerStatus};
    let env = setup("damaged-stream", &[]);
    let store = Store::open(&env.db).unwrap();
    let lead = store.lead(&env.team).unwrap();
    env.sup.use_single_voice();
    env.sup.launch(&env.team, LaunchOptions {
        brief: Some("damaged-before-error".into()),
        ..Default::default()
    }).unwrap();
    wait_for(&env, "worker stopped after damaged output", |s| {
        !env.sup.is_running(&lead.id) && !s.turn_usage(&env.team, 1).unwrap().is_empty()
    });
    env.sup.tick_at(now_ms()).unwrap();
    let runs = org::list_runs_for_team(&store, &env.team, 10).unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].status, RunLedgerStatus::Failed);
    assert_eq!(store.runtime(&lead.id).status, RunStatus::Error);
    assert!(store.pending_inbox(&lead.id).unwrap().is_empty());
}

#[test]
fn damaged_stdout_with_only_a_session_header_waits_for_explicit_recovery() {
    use jarvis_core::org::{self, RunLedgerStatus};
    let env = setup("damaged-only", &[]);
    let store = Store::open(&env.db).unwrap();
    let lead = store.lead(&env.team).unwrap();
    env.sup.use_single_voice();
    env.sup.launch(&env.team, LaunchOptions {
        brief: Some("Check the export".into()),
        ..Default::default()
    }).unwrap();
    wait_for(&env, "worker exited without readable work", |s| {
        let runtime = s.runtime(&lead.id);
        !env.sup.is_running(&lead.id) && (runtime.status == RunStatus::Error || runtime.turns > 0)
    });
    env.sup.tick_at(now_ms()).unwrap();
    let runs = org::list_runs_for_team(&store, &env.team, 10).unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].exit_code, Some(0));
    assert_eq!(runs[0].status, RunLedgerStatus::Failed);
    let stopped = store.runtime(&lead.id);
    assert_eq!((stopped.status, stopped.turns), (RunStatus::Error, 0));
    assert!(store.pending_inbox(&lead.id).unwrap().is_empty());
    assert!(env.sup.try_resume_current(&lead.id, Some((stopped.status, stopped.updated_at))).unwrap());
    assert_eq!(store.pending_inbox(&lead.id).unwrap().len(), 1);
}

#[test]
fn work_refused_by_a_limit_starts_by_itself_after_the_reset() {
    use jarvis_core::quota::{self, AccountQuota, QuotaWindow};
    let env = setup("quota-before-work", &[]);
    let s = Store::open(&env.db).unwrap();
    let mut lead = s.lead(&env.team).unwrap();
    env.sup.use_single_voice();
    env.sup.launch(&env.team, LaunchOptions { brief: Some("Check the calendar".into()), ..Default::default() }).unwrap();
    wait_for(&env, "quota stop", |s| s.runtime(&lead.id).status == RunStatus::Error && !env.sup.is_running(&lead.id));
    let runs = || jarvis_core::org::list_runs_for_team(&s, &env.team, 8).unwrap().len();
    let hit = s.runtime(&lead.id).updated_at;
    let limit = |reset| quota::save(&s, &AccountQuota {
        provider: lead.provider, account_id: None, plan: None, note: None, checked_at_ms: hit,
        windows: vec![QuotaWindow {
            label: "Veckogräns".into(), remaining_pct: Some(0), resets_at_ms: Some(reset), status: "rejected".into(),
        }],
    });
    limit(hit + 3_600_000);
    env.sup.tick_at(now_ms()).unwrap();
    assert_eq!(runs(), 1, "work started before the reset");
    lead.model = "echo".into();
    s.update_member(&lead).unwrap();
    limit(hit + 1);
    wait_for(&env, "start after the reset", |s| s.runtime(&lead.id).turns == 1 && !env.sup.is_running(&lead.id));
    assert_eq!(runs(), 2);
    assert!(s.pending_inbox(&lead.id).unwrap().is_empty());
}

#[test]
fn a_reset_never_restarts_work_the_owner_stopped() {
    let env = setup("quota-before-work", &[]);
    let s = Store::open(&env.db).unwrap();
    let lead = s.lead(&env.team).unwrap();
    env.sup.use_single_voice();
    env.sup.launch(&env.team, LaunchOptions { brief: Some("Check the calendar".into()), ..Default::default() }).unwrap();
    wait_for(&env, "quota stop", |s| s.runtime(&lead.id).status == RunStatus::Error && !env.sup.is_running(&lead.id));
    env.sup.owner_stop(&lead.id).unwrap();
    // The account is open again, so only the stop holds the work.
    jarvis_core::supervisor::accounts::reopened(&s, lead.provider, None);
    for _ in 0..5 {
        env.sup.tick_at(now_ms()).unwrap();
    }
    assert_eq!(jarvis_core::org::list_runs_for_team(&s, &env.team, 8).unwrap().len(), 1);
}

#[test]
fn agents_waiting_for_the_same_reset_start_one_at_a_time() {
    use jarvis_core::quota::{self, AccountQuota, QuotaWindow};
    let flash = jarvis_core::adaptive::FLASH;
    let env = setup("echo", &[("one", flash), ("two", flash), ("three", flash)]);
    let mut s = Store::open(&env.db).unwrap();
    for name in ["one", "two", "three"] {
        let mut m = s.member_by_name(&env.team, name).unwrap().unwrap();
        m.provider = Provider::OpenCode;
        s.update_member(&m).unwrap();
    }
    let limit = |s: &Store, reset| quota::save(s, &AccountQuota {
        provider: Provider::OpenCode, account_id: None, plan: None, note: None, checked_at_ms: now_ms(),
        windows: vec![QuotaWindow {
            label: "Veckogräns".into(), remaining_pct: Some(0), resets_at_ms: Some(reset), status: "rate-limited".into(),
        }],
    });
    limit(&s, now_ms() + 3_600_000);
    env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
    for name in ["one", "two", "three"] {
        s.send_message(&env.team, "lead", name, "Check the fixture").unwrap();
    }
    let runs = |s: &Store| jarvis_core::org::list_runs_for_team(s, &env.team, 8).unwrap().len();
    // The limit resets a moment after the agents were held back by it.
    let reset = now_ms() + 700;
    limit(&s, reset);
    env.sup.tick_at(now_ms()).unwrap();
    assert_eq!(runs(&s), 0);
    std::thread::sleep(Duration::from_millis((reset - now_ms()).max(0) as u64 + 5));
    for expected in 1..=3 {
        env.sup.tick_at(now_ms()).unwrap();
        env.sup.tick_at(now_ms()).unwrap();
        assert_eq!(runs(&s), expected, "the agents did not take turns");
        // Let the pause between two starts pass.
        s.set_meta("limit_wake_slot", &(now_ms() - jarvis_core::resets::WAKE_GAP_MS).to_string()).unwrap();
    }
}

fn echo_anton(store: &mut Store, chat: &str, model: &str) {
    let mut anton = store.member_by_name(chat, "Anton").unwrap().unwrap();
    anton.provider = Provider::Claude;
    anton.model = model.into();
    anton.account_id = None;
    jarvis_core::assistant::configure(store, &anton).unwrap();
}

#[test]
fn threads_answer_while_another_thread_is_still_working() {
    use jarvis_core::{assistant, threads};
    let env = setup("echo", &[]);
    let mut store = Store::open(&env.db).unwrap();
    let dir = env._dir.path().join("data");
    assistant::ensure(&mut store, &dir).unwrap();
    echo_anton(&mut store, assistant::ID, "echo");
    let busy = threads::create(&mut store, &dir, "", None).unwrap().id;
    let quick: Vec<_> = (0..4).map(|_| threads::create(&mut store, &dir, "", None).unwrap().id).collect();
    echo_anton(&mut store, &busy, "slow");
    assistant::send_to(&mut store, &env.sup, &dir, &busy, "Bygg hela sidan", &[]).unwrap();
    let worker = store.member_by_name(&busy, "Anton").unwrap().unwrap().id;
    wait_for(&env, "slow thread", |s| s.runtime(&worker).status.is_busy());
    for (n, id) in quick.iter().enumerate() {
        assistant::send_to(&mut store, &env.sup, &dir, id, &format!("Skriv text {n}"), &[]).unwrap();
    }
    assistant::send(&mut store, &env.sup, &dir, "Skriv i huvudchatten", &[]).unwrap();
    wait_for(&env, "all other conversations", |s| {
        quick.iter().map(String::as_str).chain([assistant::ID]).all(|id| s.messages(id, 10).unwrap().iter().any(|m| m.to == USER))
    });
    assert!(store.runtime(&worker).status.is_busy(), "the other threads waited for the slow one");
    for (n, id) in quick.iter().enumerate() {
        let messages = store.messages(id, 10).unwrap();
        assert_eq!(messages.len(), 2, "messages crossed between threads");
        assert!(messages.iter().all(|m| m.text.contains(&format!("Skriv text {n}"))));
    }
    // Stopping one conversation leaves the others running.
    env.sup.stop(&busy).unwrap();
    assert!(quick.iter().all(|id| env.sup.is_launched(id)));
    env.sup.stop_all();
}

#[test]
fn a_thread_started_by_the_main_chat_returns_its_answer_there() {
    use jarvis_core::{assistant, mcp, threads};
    use serde_json::json;
    let env = setup("echo", &[]);
    let mut store = Store::open(&env.db).unwrap();
    let dir = env._dir.path().join("data");
    assistant::ensure(&mut store, &dir).unwrap();
    echo_anton(&mut store, assistant::ID, "echo");
    env.sup.launch(assistant::ID, LaunchOptions::default()).unwrap();
    let ctx = mcp::McpContext { db: env.db.clone(), team_id: assistant::ID.into(), member: "Anton".into(), approval_timeout: Duration::ZERO };
    for part in ["Undersök priser", "Undersök leveranstider"] {
        let started = mcp::call_tool(&ctx, &mut store, "start_thread", &json!({"title":part,"text":part}));
        assert_eq!(started["isError"], false, "{started}");
    }
    wait_for(&env, "both answers in the main chat", |s| {
        let seen: String = s.messages(assistant::ID, 20).unwrap().iter().filter(|m| m.from == "@result").map(|m| m.text.clone()).collect();
        seen.contains("echo: Undersök priser") && seen.contains("echo: Undersök leveranstider")
    });
    assert_eq!(threads::list(&store).unwrap().len(), 2);
    wait_for(&env, "summary for the owner", |s| s.messages(assistant::ID, 20).unwrap().iter().any(|m| m.from == "Anton" && m.to == USER));
    env.sup.stop_all();
}

#[test]
fn a_chat_from_claude_reaches_the_first_turn_and_only_a_new_session() {
    use jarvis_core::{assistant, claude_import};
    let env = setup("echo", &[]);
    let mut store = Store::open(&env.db).unwrap();
    let dir = env._dir.path().join("data");
    let places = claude_import::Places { claude: env._dir.path().join("claude"), desktop: env._dir.path().join("app/sessions") };
    let chats = places.claude.join("projects/p");
    std::fs::create_dir_all(&chats).unwrap();
    let row = serde_json::json!({"type":"user","cwd":env._dir.path().join("gone"),"message":{"content":"Bygg en kassa"}});
    std::fs::write(chats.join("one.jsonl"), format!("{row}\n")).unwrap();
    let found = claude_import::scan(&store, &places);
    let project = &found.projects[0];
    let chat = claude_import::bring(&mut store, &dir, project, &project.chats, &[]).unwrap().open.unwrap();
    echo_anton(&mut store, &chat, "check-history");
    assert!(!env.sup.is_launched(&chat), "bringing in a chat started an agent");
    let answer = |text: &str| {
        let mut s = Store::open(&env.db).unwrap();
        assistant::send_to(&mut s, &env.sup, &dir, &chat, text, &[]).unwrap();
        wait_for(&env, "the answer", |s| s.messages(&chat, 10).unwrap().iter().any(|m| m.from == "Anton" && m.text.contains(text)));
        store.messages(&chat, 10).unwrap().into_iter().rfind(|m| m.from == "Anton").unwrap().text
    };
    assert!(answer("Hur gick det").ends_with("[history]"));
    assert!(!answer("Och sedan").contains("[history]"), "a continued session got the history again");
    // More was said in Claude. The session that goes on hears it once.
    let more = serde_json::json!({"type":"user","cwd":env._dir.path().join("gone"),"timestamp":"2026-03-01T10:00:00Z","message":{"content":"Med kvitto"}});
    std::fs::write(chats.join("one.jsonl"), format!("{row}\n{more}\n")).unwrap();
    let s = Store::open(&env.db).unwrap();
    let found = claude_import::scan(&s, &places);
    assert!(found.projects[0].chats[0].more);
    assert_eq!(claude_import::refresh(&s, &found.projects[0], &found.projects[0].chats[0]).unwrap(), 1);
    assert!(answer("Fortsätt").contains("[history]"), "the new messages never reached the session");
    assert!(!answer("Bra").contains("[history]"), "the new messages came twice");
    env.sup.stop_all();
}

/// The lead only writes an ordinary answer. Anton must still get it.
#[test]
fn a_project_that_never_reports_still_answers_anton() {
    use jarvis_core::{assistant, delegation};
    let env = setup("echo", &[]);
    let mut store = Store::open(&env.db).unwrap();
    assistant::ensure(&mut store, &env._dir.path().join("data")).unwrap();
    delegation::delegate(&mut store, "alpha", "Build the export", None).unwrap();
    env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
    wait_for(&env, "the lead's answer", |s| {
        s.messages(assistant::ID, 20).unwrap().iter().any(|m| m.from == delegation::RESULT && m.text.contains("did not report") && m.text.contains("echo: "))
    });
}

/// The owner asks again. That also reaches a lead that is paused or was cut off.
#[test]
fn asking_again_gets_an_answer_from_a_lead_that_stands_still() {
    use jarvis_core::{assistant, delegation};
    for cut_off in [false, true] {
        let env = setup("echo", &[]);
        let mut store = Store::open(&env.db).unwrap();
        assistant::ensure(&mut store, &env._dir.path().join("data")).unwrap();
        env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
        let lead = store.lead(&env.team).unwrap();
        store.update_runtime(&lead.id, |r| r.status = RunStatus::Paused).unwrap();
        let reply = delegation::delegate(&mut store, "alpha", "Build the export", None).unwrap();
        assert!(reply.contains("paused"), "{reply}");
        let request = store.pending_inbox(&lead.id).unwrap()[0].id.clone();
        if cut_off {
            store.mark_delivered(&lead.id, &[request.clone()]).unwrap();
            store.set_meta(&format!("interrupted:{}", lead.id), &serde_json::json!([request]).to_string()).unwrap();
            store.update_runtime(&lead.id, |r| r.status = RunStatus::Error).unwrap();
        }
        env.sup.ask_again(&request).unwrap();
        // The lead checks what was already done instead of starting over.
        let said = if cut_off { "Never repeat an uncertain action" } else { "echo: " };
        wait_for(&env, "the lead's answer", |s| {
            s.messages(assistant::ID, 20).unwrap().iter().any(|m| m.from == delegation::RESULT && m.text.contains(said))
        });
        assert!(env.sup.ask_again(&request).is_err(), "asked again about work that has an answer");
    }
}

#[test]
fn work_waits_for_the_monthly_budget_and_goes_on_when_it_is_raised() {
    let env = setup("echo", &[]);
    let mut s = Store::open(&env.db).unwrap();
    let lead = s.lead(&env.team).unwrap();
    let mut prefs = jarvis_core::prefs::Prefs::load(&s);
    prefs.budget_month_usd = 10.0;
    prefs.save(&s).unwrap();
    s.add_spend("alpha", "claude", "opus", "", 12.0, 50_000).unwrap();
    env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
    s.send_message(&env.team, USER, "lead", "Build it").unwrap();
    // An earlier version left the agent with this error.
    s.update_runtime(&lead.id, |r| {
        r.status = RunStatus::Error;
        r.last_error = Some("Månadsbudgeten på $10 är slut. Höj den under Inställningar › Budget.".into());
    }).unwrap();
    for _ in 0..3 {
        env.sup.tick_at(now_ms()).unwrap();
    }
    let rt = s.runtime(&lead.id);
    assert_eq!((rt.status, rt.activity.as_str(), rt.last_error), (RunStatus::Idle, jarvis_core::supervisor::Waiting::MonthBudget.text(), None));
    assert_eq!(s.pending_inbox(&lead.id).unwrap().len(), 1);
    let logs = s.recent_logs(&env.team, 50).unwrap();
    assert_eq!(logs.iter().filter(|l| l.text.contains("Månadsbudgeten")).count(), 1, "logged on every pass");
    prefs.budget_month_usd = 100.0;
    prefs.save(&s).unwrap();
    wait_for(&env, "the work after the budget was raised", |s| {
        s.messages(&env.team, 10).unwrap().iter().any(|m| m.to == USER && m.text.contains("Build it"))
    });
}
