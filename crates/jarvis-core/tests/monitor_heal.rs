//! Tests for Anton monitoring/self-healing (task #74): test DB, fake teams, fake provider.
//! No real agent, process, worktree or file is touched.

use jarvis_core::model::*;
use jarvis_core::monitor::*;
use jarvis_core::org;
use jarvis_core::store::{ClaimOutcome, Store, DEFAULT_CHECKOUT_STALE_MS};
use std::path::Path;

#[derive(Default)]
struct FakeProvider {
    restart_ok: bool,
    running: bool,
    pause_ok: bool,
    notify_ok: bool,
    restarts: Vec<(String, String)>,
    paused: Vec<String>,
    notices: Vec<String>,
}

impl FakeProvider {
    fn working() -> Self {
        FakeProvider { restart_ok: true, running: true, pause_ok: true, notify_ok: true, ..Default::default() }
    }
}

impl HealProvider for FakeProvider {
    fn restart_member(&mut self, store: &mut Store, _team: &Team, member: &Member) -> anyhow::Result<bool> {
        self.restarts.push((member.name.clone(), member.model.clone()));
        if self.restart_ok {
            let status = if self.running { RunStatus::Working } else { RunStatus::Error };
            store.update_runtime(&member.id, |r| {
                r.status = status;
                r.last_error = if self.running { None } else { Some("model overloaded".into()) };
                r.updated_at = now_ms();
            })?;
        }
        Ok(self.restart_ok)
    }

    fn verify_running(&mut self, store: &Store, member: &Member) -> bool {
        self.running && store.runtime(&member.id).status == RunStatus::Working
    }

    fn pause_member(&mut self, store: &mut Store, _team: &Team, member: &Member, reason: &str) -> anyhow::Result<()> {
        self.paused.push(member.name.clone());
        if self.pause_ok {
            store.update_runtime(&member.id, |r| {
                r.status = RunStatus::Paused;
                r.activity = format!("pausad: {reason}");
            })?;
        }
        Ok(())
    }

    fn notify_owner(&mut self, _store: &mut Store, text: &str) -> anyhow::Result<()> {
        self.notices.push(text.to_string());
        if self.notify_ok {
            Ok(())
        } else {
            Err(anyhow::anyhow!("no owner channel"))
        }
    }

    fn verify_lock_free(&self, store: &Store, task: &Task) -> bool {
        store.task(&task.id).map(|t| t.checkout_by.is_none()).unwrap_or(false)
    }

    fn verify_task_moving(&self, store: &Store, task: &Task, new_assignee: &str) -> bool {
        store
            .task(&task.id)
            .map(|t| t.assignee.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(new_assignee)))
            .unwrap_or(false)
    }
}

struct Env {
    _tmp: tempfile::TempDir,
    db: std::path::PathBuf,
    store: Store,
    team: Team,
    lead: Member,
    dev: Member,
    dev2: Member,
    now: i64,
}

fn env(team_name: &str, dev_provider: Provider, dev_model: &str) -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("jarvis.db");
    let mut store = Store::open(&db).unwrap();
    let team = Team {
        id: format!("team-{}", team_name.to_lowercase()),
        name: team_name.into(),
        description: String::new(),
        project_path: tmp.path().join("project").display().to_string(),
        permission_mode: PermissionMode::Auto,
        isolate_plugins: true,
        created_at: now_ms(),
    };
    let mut lead = Member::new(&team.id, "lead", true);
    lead.provider = Provider::Claude;
    lead.model = "claude-opus-5-5".into();
    let mut dev = Member::new(&team.id, "dev", false);
    dev.provider = dev_provider;
    dev.model = dev_model.into();
    dev.position = 1;
    let mut dev2 = Member::new(&team.id, "dev2", false);
    dev2.provider = dev_provider;
    dev2.model = dev_model.into();
    dev2.position = 2;
    store.create_team(&team, &[lead.clone(), dev.clone(), dev2.clone()]).unwrap();
    Env { _tmp: tmp, db, store, team, lead, dev, dev2, now: now_ms() }
}

fn set_error(env: &Env, member: &Member, why: &str) {
    env.store
        .update_runtime(&member.id, |r| {
            r.status = RunStatus::Error;
            r.last_error = Some(why.into());
            r.pid = None;
            r.updated_at = env.now;
        })
        .unwrap();
}

fn sql(db: &Path, statement: &str) {
    let conn = rusqlite::Connection::open(db).unwrap();
    conn.execute_batch(statement).unwrap();
}

fn event_types(store: &Store, team_id: &str) -> Vec<String> {
    let mut v: Vec<String> = org::events_for_team(store, team_id, 50).unwrap().into_iter().map(|e| e.event_type).collect();
    v.reverse();
    v
}

fn last_event_payload(store: &Store, team_id: &str, event_type: &str) -> serde_json::Value {
    org::events_for_team(store, team_id, 50)
        .unwrap()
        .into_iter()
        .find(|e| e.event_type == event_type)
        .map(|e| {
            assert_eq!(e.actor, "anton");
            serde_json::from_str(&e.payload_json).unwrap()
        })
        .expect("audit event")
}

#[test]
fn error_member_restarts_once_then_switches_model_then_pauses_and_notifies() {
    let mut e = env("alpha", Provider::Codex, "gpt-6.3");
    let mut fake = FakeProvider::working();
    let cfg = MonitorConfig::at(e.now);
    set_error(&e, &e.dev, "model overloaded");

    // Attempt 1: restart once with the same model.
    let r1 = tick(&mut e.store, &mut fake, &cfg).unwrap();
    assert_eq!(r1.actions.len(), 1);
    assert_eq!(r1.actions[0].kind, ActionKind::MemberRestarted);
    assert!(r1.actions[0].verified);
    assert_eq!(r1.actions[0].attempt, 1);
    assert_eq!(fake.restarts, vec![("dev".to_string(), "gpt-6.3".to_string())]);
    let p = last_event_payload(&e.store, &e.team.id, "orchestration.recovered");
    assert_eq!(p["verified"], true);
    assert_eq!(p["attempt"], 1);

    // Attempt 2: fails again with the same error -> next model in the same provider, pinned.
    set_error(&e, &e.dev, "model overloaded");
    let r2 = tick(&mut e.store, &mut fake, &cfg).unwrap();
    assert_eq!(r2.actions.len(), 1);
    assert_eq!(r2.actions[0].kind, ActionKind::ModelSwitched);
    assert!(r2.actions[0].verified);
    assert_eq!(r2.actions[0].attempt, 2);
    assert_eq!(e.store.member(&e.dev.id).unwrap().model, "gpt-6.3-astra");
    assert_eq!(fake.restarts.last().unwrap(), &("dev".to_string(), "gpt-6.3-astra".to_string()));
    assert!(last_event_payload(&e.store, &e.team.id, "orchestration.model_switched")["verified"].as_bool().unwrap());

    // Attempt 3: fails again -> paused and one Swedish owner line.
    set_error(&e, &e.dev, "model overloaded");
    let r3 = tick(&mut e.store, &mut fake, &cfg).unwrap();
    assert_eq!(r3.actions.len(), 1);
    assert_eq!(r3.actions[0].kind, ActionKind::MemberPaused);
    assert!(r3.actions[0].verified);
    assert_eq!(r3.actions[0].attempt, 3);
    assert_eq!(e.store.runtime(&e.dev.id).status, RunStatus::Paused);
    assert_eq!(fake.paused, vec!["dev".to_string()]);
    assert_eq!(fake.notices.len(), 1);
    assert!(fake.notices[0].contains("dev") && fake.notices[0].contains("alpha") && fake.notices[0].contains("model overloaded"));
    assert_eq!(last_event_payload(&e.store, &e.team.id, "orchestration.recovery_failed")["attempt"], 3);

    // Fourth failure in the same hour: max 3 attempts per issue, no further action or notice.
    set_error(&e, &e.dev, "model overloaded");
    let r4 = tick(&mut e.store, &mut fake, &cfg).unwrap();
    assert!(r4.actions.is_empty(), "attempt cap must hold");
    assert_eq!(fake.notices.len(), 1);
    let types = event_types(&e.store, &e.team.id);
    assert_eq!(types.iter().filter(|t| t.starts_with("orchestration.")).count(), 3, "{types:?}");
}

#[test]
fn am_lc_member_is_never_switched_to_claude_and_next_model_tiers_are_ordered() {
    // Pure tier mapping.
    assert_eq!(next_model_for("alpha", Provider::Claude, "haiku").as_deref(), Some("sonnet"));
    assert_eq!(next_model_for("alpha", Provider::Claude, "claude-haiku-5-5").as_deref(), Some("claude-sonnet-5-5"));
    assert_eq!(next_model_for("alpha", Provider::Claude, "sonnet").as_deref(), Some("opus"));
    assert_eq!(next_model_for("alpha", Provider::Claude, "opus"), None);
    assert_eq!(next_model_for("alpha", Provider::Codex, "gpt-6.3-mini").as_deref(), Some("gpt-6.3"));
    assert_eq!(next_model_for("alpha", Provider::Codex, "gpt-6.3").as_deref(), Some("gpt-6.3-astra"));
    assert_eq!(next_model_for("alpha", Provider::Codex, "gpt-6.3-astra"), None);
    assert_eq!(next_model_for("QA-A1", Provider::Claude, "haiku"), None, "QA-A1 never gets Claude");
    assert_eq!(next_model_for("alpha", Provider::OpenCode, "deepseek/deepseek-flash"), None);

    // QA-A1: first restart (same provider), second failure cannot switch -> pause + notice.
    let mut e = env("QA-A1", Provider::Claude, "haiku");
    let mut fake = FakeProvider::working();
    let cfg = MonitorConfig::at(e.now);
    set_error(&e, &e.dev, "boom");
    let r1 = tick(&mut e.store, &mut fake, &cfg).unwrap();
    assert_eq!(r1.actions[0].kind, ActionKind::MemberRestarted);
    set_error(&e, &e.dev, "boom");
    let r2 = tick(&mut e.store, &mut fake, &cfg).unwrap();
    assert_eq!(r2.actions[0].kind, ActionKind::MemberPaused);
    assert_eq!(e.store.member(&e.dev.id).unwrap().model, "haiku", "no Claude switch");
    assert_eq!(fake.restarts.len(), 1, "no second restart without an allowed model");
    assert_eq!(fake.notices.len(), 1);
}

#[test]
fn pause_anton_owner_stop_and_corrupt_state_fail_closed() {
    let mut e = env("alpha", Provider::Codex, "gpt-6.3");
    let mut fake = FakeProvider::working();
    let cfg = MonitorConfig::at(e.now);
    set_error(&e, &e.dev, "boom");

    // "Pausa Anton" wins over everything.
    set_anton_paused(&e.store, true).unwrap();
    let paused = tick(&mut e.store, &mut fake, &cfg).unwrap();
    assert!(paused.paused);
    assert!(paused.actions.is_empty());
    assert!(fake.restarts.is_empty());
    assert_eq!(e.store.runtime(&e.dev.id).status, RunStatus::Error);
    set_anton_paused(&e.store, false).unwrap();

    // Owner-stopped / paused members are never recovered.
    e.store.update_runtime(&e.dev.id, |r| r.status = RunStatus::Paused).unwrap();
    let stop = tick(&mut e.store, &mut fake, &cfg).unwrap();
    assert!(stop.actions.is_empty(), "a paused/owner-stopped member must not be restarted");
    assert_eq!(e.store.runtime(&e.dev.id).status, RunStatus::Paused);

    // Corrupt persisted state blocks actions instead of guessing (fail closed).
    set_error(&e, &e.dev, "boom");
    e.store.set_meta(MONITOR_STATE_KEY, "not json").unwrap();
    let blocked = tick(&mut e.store, &mut fake, &cfg).unwrap();
    assert!(blocked.actions.is_empty());
    assert!(blocked.blocked.is_some());
    assert!(fake.restarts.is_empty());
}

#[test]
fn global_hourly_action_cap_and_issue_cap_are_enforced() {
    let mut e = env("alpha", Provider::Codex, "gpt-6.3");
    set_error(&e, &e.dev, "boom");
    set_error(&e, &e.dev2, "boom");
    let mut cfg = MonitorConfig::at(e.now);
    cfg.max_actions_per_hour = 1;
    let mut fake = FakeProvider::working();
    let r = tick(&mut e.store, &mut fake, &cfg).unwrap();
    assert_eq!(r.actions.len(), 1, "only one action per hour when cap is 1");
    assert_eq!(fake.restarts.len(), 1);
    let other = if fake.restarts[0].0 == "dev" { &e.dev2 } else { &e.dev };
    assert_eq!(e.store.runtime(&other.id).status, RunStatus::Error, "other error member waits");
}

#[test]
fn unverified_action_is_still_audited_with_false() {
    let mut e = env("alpha", Provider::Codex, "gpt-6.3");
    let mut fake = FakeProvider { restart_ok: false, running: false, pause_ok: true, notify_ok: true, ..Default::default() };
    let cfg = MonitorConfig::at(e.now);
    set_error(&e, &e.dev, "boom");
    let r = tick(&mut e.store, &mut fake, &cfg).unwrap();
    assert_eq!(r.actions.len(), 1);
    assert_eq!(r.actions[0].kind, ActionKind::MemberRestarted);
    assert!(!r.actions[0].verified, "failed start must not verify as running");
    assert_eq!(last_event_payload(&e.store, &e.team.id, "orchestration.recovered")["verified"], false);
}

#[test]
fn abandoned_lock_is_released_when_holder_is_idle_over_30_minutes() {
    let mut e = env("alpha", Provider::Codex, "gpt-6.3");
    let mut fake = FakeProvider::working();
    let task = e.store.create_task(&e.team.id, "Fix bug", "", Some("dev"), "lead").unwrap();
    let mut t = task.clone();
    t.status = TaskStatus::InProgress;
    e.store.update_task(&t).unwrap();
    assert_eq!(e.store.claim_task(&task.id, "dev", DEFAULT_CHECKOUT_STALE_MS).unwrap(), ClaimOutcome::Claimed);
    e.store.update_runtime(&e.dev.id, |r| r.status = RunStatus::Idle).unwrap();
    let old = e.now - DEFAULT_LOCK_IDLE_MS - 5_000;
    sql(&e.db, &format!("UPDATE tasks SET checkout_at={old}, updated_at={} WHERE id='{}'", e.now, task.id));

    let cfg = MonitorConfig::at(e.now);
    let r = tick(&mut e.store, &mut fake, &cfg).unwrap();
    assert_eq!(r.actions.len(), 1);
    assert_eq!(r.actions[0].kind, ActionKind::LockReleased);
    assert!(r.actions[0].verified);
    assert_eq!(r.actions[0].task_number, Some(task.number));
    assert!(e.store.task(&task.id).unwrap().checkout_by.is_none(), "lock is free");
    let p = last_event_payload(&e.store, &e.team.id, "monitor.lock_released");
    assert_eq!(p["verified"], true);
    assert_eq!(p["attempt"], 1);
}

#[test]
fn lock_is_released_immediately_when_task_is_reassigned() {
    let mut e = env("alpha", Provider::Codex, "gpt-6.3");
    let mut fake = FakeProvider::working();
    let task = e.store.create_task(&e.team.id, "Fix bug", "", Some("dev2"), "lead").unwrap();
    let mut t = task.clone();
    t.status = TaskStatus::InProgress;
    e.store.update_task(&t).unwrap();
    // dev holds the checkout even though the task is now assigned to dev2.
    assert_eq!(e.store.claim_task(&task.id, "dev", DEFAULT_CHECKOUT_STALE_MS).unwrap(), ClaimOutcome::Claimed);
    e.store.update_runtime(&e.dev.id, |r| r.status = RunStatus::Working).unwrap();
    let cfg = MonitorConfig::at(e.now);
    let r = tick(&mut e.store, &mut fake, &cfg).unwrap();
    assert_eq!(r.actions.len(), 1);
    assert_eq!(r.actions[0].kind, ActionKind::LockReleased);
    assert!(r.actions[0].verified);
    assert!(r.actions[0].detail.contains("omtilldelad"), "{}", r.actions[0].detail);
    assert!(e.store.task(&task.id).unwrap().checkout_by.is_none());
}

#[test]
fn active_holder_keeps_the_lock() {
    let mut e = env("alpha", Provider::Codex, "gpt-6.3");
    let mut fake = FakeProvider::working();
    let task = e.store.create_task(&e.team.id, "Fix bug", "", Some("dev"), "lead").unwrap();
    let mut t = task.clone();
    t.status = TaskStatus::InProgress;
    e.store.update_task(&t).unwrap();
    assert_eq!(e.store.claim_task(&task.id, "dev", DEFAULT_CHECKOUT_STALE_MS).unwrap(), ClaimOutcome::Claimed);
    e.store.update_runtime(&e.dev.id, |r| r.status = RunStatus::Working).unwrap();
    let old = e.now - DEFAULT_LOCK_IDLE_MS - 5_000;
    sql(&e.db, &format!("UPDATE tasks SET checkout_at={old} WHERE id='{}'", task.id));
    let cfg = MonitorConfig::at(e.now);
    let r = tick(&mut e.store, &mut fake, &cfg).unwrap();
    assert!(r.actions.is_empty(), "working holder keeps the lock");
    assert_eq!(e.store.task(&task.id).unwrap().checkout_by.as_deref(), Some("dev"));
}

#[test]
fn stuck_task_is_reassigned_to_another_team_member_and_verified() {
    let mut e = env("alpha", Provider::Codex, "gpt-6.3");
    let mut fake = FakeProvider::working();
    let task = e.store.create_task(&e.team.id, "Stuck work", "", Some("dev"), "lead").unwrap();
    let mut t = task.clone();
    t.status = TaskStatus::InProgress;
    e.store.update_task(&t).unwrap();
    let old = e.now - DEFAULT_STUCK_TASK_MS - 5_000;
    sql(&e.db, &format!("UPDATE tasks SET updated_at={old} WHERE id='{}'", task.id));

    let cfg = MonitorConfig::at(e.now);
    let r = tick(&mut e.store, &mut fake, &cfg).unwrap();
    assert_eq!(r.actions.len(), 1);
    assert_eq!(r.actions[0].kind, ActionKind::TaskReassigned);
    assert!(r.actions[0].verified);
    assert_eq!(r.actions[0].member.as_deref(), Some("dev"));
    assert_eq!(e.store.task(&task.id).unwrap().assignee.as_deref(), Some("dev2"));
    let p = last_event_payload(&e.store, &e.team.id, "monitor.task_reassigned");
    assert_eq!(p["verified"], true);
    assert_eq!(p["attempt"], 1);

    // Moving task: the next tick does nothing more and never bounces it back.
    let r2 = tick(&mut e.store, &mut fake, &cfg).unwrap();
    assert!(r2.actions.is_empty());
    assert_eq!(e.store.task(&task.id).unwrap().assignee.as_deref(), Some("dev2"));
}

#[test]
fn stuck_task_without_another_member_is_left_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("jarvis.db");
    let mut store = Store::open(&db).unwrap();
    let team = Team {
        id: "solo".into(),
        name: "solo".into(),
        description: String::new(),
        project_path: tmp.path().join("p").display().to_string(),
        permission_mode: PermissionMode::Auto,
        isolate_plugins: true,
        created_at: now_ms(),
    };
    let lead = Member::new(&team.id, "lead", true);
    let mut dev = Member::new(&team.id, "dev", false);
    dev.provider = Provider::Codex;
    dev.model = "gpt-6.3".into();
    store.create_team(&team, &[lead, dev.clone()]).unwrap();
    let task = store.create_task(&team.id, "Stuck solo", "", Some("dev"), "lead").unwrap();
    let mut t = task.clone();
    t.status = TaskStatus::InProgress;
    store.update_task(&t).unwrap();
    let now = now_ms();
    let old = now - DEFAULT_STUCK_TASK_MS - 5000;
    sql(&db, &format!("UPDATE tasks SET updated_at={old} WHERE id='{}'", task.id));
    let mut fake = FakeProvider::working();
    let r = tick(&mut store, &mut fake, &MonitorConfig::at(now)).unwrap();
    assert!(r.actions.is_empty(), "only the lead remains; leads never get code tasks");
    assert_eq!(store.task(&task.id).unwrap().assignee.as_deref(), Some("dev"));
}

#[test]
fn monitoring_never_deletes_teams_members_tasks_or_messages() {
    let mut e = env("alpha", Provider::Codex, "gpt-6.3");
    let mut fake = FakeProvider::working();
    let task = e.store.create_task(&e.team.id, "Keep me", "", Some("dev"), "lead").unwrap();
    let mut t = task.clone();
    t.status = TaskStatus::InProgress;
    e.store.update_task(&t).unwrap();
    set_error(&e, &e.dev, "boom");
    let before_teams = e.store.teams().unwrap().len();
    let before_members = e.store.members(&e.team.id).unwrap().len();
    let before_tasks = e.store.tasks(&e.team.id).unwrap().len();
    let cfg = MonitorConfig::at(e.now);
    tick(&mut e.store, &mut fake, &cfg).unwrap();
    tick(&mut e.store, &mut fake, &cfg).unwrap();
    assert_eq!(e.store.teams().unwrap().len(), before_teams);
    assert_eq!(e.store.members(&e.team.id).unwrap().len(), before_members);
    assert_eq!(e.store.tasks(&e.team.id).unwrap().len(), before_tasks);
    assert!(e.store.task(&task.id).is_ok());
    assert!(e.store.member(&e.lead.id).is_ok());
}
