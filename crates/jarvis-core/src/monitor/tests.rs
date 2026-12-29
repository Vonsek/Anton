use super::*;
use crate::model::{new_id, now_ms, Member, PermissionMode};

struct Fixture {
    s: Store,
    team: Team,
    dev: Member,
    task: Task,
}

/// `dev` took the lock an hour ago. Nothing has happened since.
fn fixture(assignee: &str) -> Fixture {
    let mut s = Store::open_in_memory().unwrap();
    let team = Team { id: new_id(), name: "Locks".into(), description: String::new(), project_path: String::new(),
        permission_mode: PermissionMode::Auto, isolate_plugins: true, created_at: now_ms() };
    let dev = Member::new(&team.id, "dev", false);
    let members = [Member::new(&team.id, "lead", true), dev.clone(), Member::new(&team.id, "other", false)];
    s.create_team(&team, &members).unwrap();
    s.set_meta(&format!("anton_managed:{}", team.id), "1").unwrap();
    let task = s.create_task(&team.id, "Fix it", "", Some(assignee), "lead").unwrap();
    s.claim_task(&task.id, "dev", 0).unwrap();
    s.update_runtime(&dev.id, |r| r.status = RunStatus::Idle).unwrap();
    let old = now_ms() - HOUR_MS;
    s.conn().execute("UPDATE tasks SET checkout_at=?1, updated_at=?1", [old]).unwrap();
    s.conn().execute("UPDATE runtime SET updated_at=?1", [old]).unwrap();
    Fixture { s, team, dev, task }
}

impl Fixture {
    fn check(&self) -> Result<()> {
        release_inactive_checkout(&self.s, &self.team, now_ms(), |_| false)
    }
    fn holder(&self) -> Option<String> {
        self.s.task(&self.task.id).unwrap().checkout_by
    }
    fn released(&self) -> Option<serde_json::Value> {
        org::events_for_team(&self.s, &self.team.id, 50).unwrap().into_iter()
            .find(|e| e.event_type == "monitor.lock_released").map(|e| {
                assert_eq!(e.actor, "anton");
                serde_json::from_str(&e.payload_json).unwrap()
            })
    }
}

#[test]
fn an_abandoned_lock_is_released_and_audited() {
    for (assignee, reason) in [("dev", "inaktiv"), ("other", "omtilldelad")] {
        let f = fixture(assignee);
        f.check().unwrap();
        assert_eq!(f.holder(), None);
        let event = f.released().expect("audit event");
        assert_eq!((event["verified"].as_bool(), event["attempt"].as_i64()), (Some(true), Some(1)));
        assert_eq!(event["task_number"].as_i64(), Some(f.task.number));
        assert!(event["detail"].as_str().unwrap().contains(reason), "{event}");
    }
}

#[test]
fn a_working_holder_keeps_the_lock() {
    let f = fixture("dev");
    f.s.conn().execute("UPDATE runtime SET status='working'", []).unwrap();
    f.check().unwrap();
    assert_eq!(f.holder().as_deref(), Some("dev"));
}

#[test]
fn a_damaged_history_and_the_hourly_limits_stop_every_action() {
    let f = fixture("dev");
    f.s.set_meta(MONITOR_STATE_KEY, "not json").unwrap();
    assert!(f.check().is_err());
    assert_eq!(f.holder().as_deref(), Some("dev"));
    let now = now_ms();
    let lock = format!("lock:{}:dev", f.task.id);
    for state in [
        serde_json::json!({"actions": vec![now; DEFAULT_MAX_ACTIONS_PER_HOUR]}),
        serde_json::json!({"issues": {lock.as_str(): vec![now; DEFAULT_MAX_ATTEMPTS_PER_ISSUE_HOUR]}}),
    ] {
        f.s.set_meta(MONITOR_STATE_KEY, &state.to_string()).unwrap();
        f.check().unwrap();
        assert_eq!(f.holder().as_deref(), Some("dev"), "{state}");
    }
    // An hour later the same history no longer counts.
    let old = serde_json::json!({"actions": vec![now - HOUR_MS - 60_000; DEFAULT_MAX_ACTIONS_PER_HOUR]});
    f.s.set_meta(MONITOR_STATE_KEY, &old.to_string()).unwrap();
    f.check().unwrap();
    assert_eq!(f.holder(), None, "{}", f.dev.name);
}
