//! Use the actual scheduler and a private database, with no executable provider.
use super::*;
use crate::{adaptive, control, delegation, monitor};
use rusqlite::params;

struct QuietProject {
    s: Store,
    sup: Supervisor,
    lead: Member,
    owner: Member,
    spare: Member,
    task: Task,
    _tmp: tempfile::TempDir,
}

impl QuietProject {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("jarvis.db");
        let mut s = Store::open(&db).unwrap();
        let team = Team {
            id: new_id(),
            name: "Recovery fixture".to_owned(),
            project_path: tmp.path().display().to_string(),
            description: String::new(),
            permission_mode: PermissionMode::Ask,
            isolate_plugins: true,
            created_at: now_ms(),
        };
        let mut lead = Member::new(&team.id, "lead", true);
        lead.provider = Provider::Antigravity;
        lead.prompt = crate::templates::NEON_GATE.into();
        let mut reviewer = Member::new(&team.id, "reviewer", false);
        reviewer.provider = lead.provider;
        let mut owner = Member::new(&team.id, "developer", false);
        let mut spare = Member::new(&team.id, "spare", false);
        for m in [&mut owner, &mut spare] {
            m.provider = Provider::OpenCode;
            m.model = adaptive::FLASH.into();
        }
        let members = [lead.clone(), reviewer, owner.clone(), spare.clone()];
        s.create_team(&team, &members).unwrap();
        s.set_meta(&format!("anton_managed:{}", team.id), "1")
            .unwrap();
        let mut task = s
            .create_task(
                &team.id,
                "Resume the analysis",
                "Do not repeat work",
                Some(&owner.name),
                "lead",
            )
            .unwrap();
        task.status = TaskStatus::InProgress;
        s.update_task(&task).unwrap();
        for m in &members {
            s.update_runtime(&m.id, |r| r.status = RunStatus::Idle)
                .unwrap();
        }
        let old = now_ms() - monitor::DEFAULT_STUCK_TASK_MS - 300_000;
        s.conn()
            .execute("UPDATE tasks SET updated_at=?1, created_at=?1", [old])
            .unwrap();
        s.conn()
            .execute("UPDATE runtime SET updated_at=?1", [old])
            .unwrap();
        let sup = Supervisor::new(
            db,
            tmp.path().to_owned(),
            "unused".into(),
            Arc::new(|_| None),
        );
        sup.use_single_voice();
        sup.inner.lock().unwrap().launched.insert(team.id);
        Self {
            s,
            sup,
            lead,
            owner,
            spare,
            task,
            _tmp: tmp,
        }
    }
    fn occupy(&self, member: &Member) {
        self.s
            .update_runtime(&member.id, |r| r.status = RunStatus::Working)
            .unwrap();
        self.sup.inner.lock().unwrap().running.insert(
            member.id.clone(),
            Running {
                team: member.team_id.clone(),
                pid: None,
                token: 1,
                cancelled: Arc::new(AtomicBool::new(false)),
            },
        );
    }
    fn assigned(&self) -> String {
        self.s.task(&self.task.id).unwrap().assignee.unwrap()
    }
    fn messages(&self, m: &Member) -> Vec<Message> {
        self.s.pending_inbox(&m.id).unwrap()
    }
    fn events(&self, name: &str) -> i64 {
        self.s
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM org_events WHERE event_type=?1 AND team_id=?2",
                params![name, self.task.team_id],
                |r| r.get(0),
            )
            .unwrap()
    }
}
impl Drop for QuietProject {
    fn drop(&mut self) {
        // The test owns the simulated busy slots, which have no child process.
        self.sup
            .inner
            .lock()
            .unwrap()
            .running
            .retain(|_, r| r.pid.is_some());
        self.sup.stop_all_and_wait(Duration::from_secs(3));
    }
}

#[test]
fn quiet_work_checks_later_tasks_when_the_first_page_has_recent_comments() {
    let q = QuietProject::new();
    let db = q.s.conn();
    let old = now_ms() - 6 * monitor::HOUR_MS;
    db.execute("UPDATE tasks SET updated_at=?1", [old]).unwrap();
    // Work imported in one batch can share a timestamp. Every early task
    // has a recent comment, so none may be moved just to advance the page.
    for i in 0..32 {
        let id = format!("!early-{i:02}");
        db.execute(
            "INSERT INTO tasks(id,team_id,number,title,description,status,assignee,created_by,created_at,updated_at)
             VALUES(?1,?2,?3,'active','','in_progress','developer','lead',?4,?4)",
            params![id,q.task.team_id,100+i,old],
        ).unwrap();
        db.execute("INSERT INTO task_comments VALUES(?1,?1,'lead','progress',?2)", params![id,now_ms()]).unwrap();
    }
    q.sup.tick_at(now_ms()).unwrap();
    assert_eq!(q.assigned(), "developer");
    q.sup.inner.lock().unwrap().quiet_checked.remove(&q.task.team_id);
    q.sup.tick_at(now_ms()).unwrap();
    assert_eq!(q.assigned(), "spare", "the first 32 tasks starved a quiet task");
    assert_eq!(q.messages(&q.spare).len(), 1);
    let unchanged: i64 = db.query_row(
        "SELECT COUNT(*) FROM tasks WHERE id LIKE '!early-%' AND assignee='developer'",
        [], |row| row.get(0),
    ).unwrap();
    assert_eq!(unchanged, 32);
}

#[test]
fn quiet_work_uses_the_owners_saved_threshold_and_respects_disabled_recovery() {
    for (hours, age, expected) in [(0, 7, "developer"), (6, 5, "developer"), (1, 2, "spare")] {
        let q = QuietProject::new();
        let mut settings = serde_json::to_value(crate::prefs::Prefs::default()).unwrap();
        settings["stuck_task_hours"] = hours.into();
        q.s.set_meta("prefs", &settings.to_string()).unwrap();
        let loaded = crate::prefs::Prefs::load(&q.s);
        loaded.save(&q.s).unwrap();
        q.s.conn().execute("UPDATE tasks SET updated_at=?1",
            [now_ms()-age*monitor::HOUR_MS]).unwrap();
        q.sup.tick_at(now_ms()).unwrap();
        assert_eq!(q.assigned(), expected, "configured {hours} h, quiet for {age} h");
    }
}

#[test]
fn quiet_work_requires_real_progress_from_the_new_owner_before_verification() {
    let q = QuietProject::new();
    q.sup.tick_at(now_ms()).unwrap();
    let audit = |key: &str| {
        crate::org::events_for_team(&q.s, &q.task.team_id, 50).unwrap()
            .into_iter().find(|e| e.event_type == key)
            .map(|e| serde_json::from_str::<serde_json::Value>(&e.payload_json).unwrap())
    };
    let handoff = audit("monitor.task_reassigned").unwrap();
    assert_eq!(handoff["verified"], false, "an assignment is not work");
    q.occupy(&q.spare);
    q.occupy(&q.lead);
    let next = || {
        q.sup.inner.lock().unwrap().quiet_checked.remove(&q.task.team_id);
        q.sup.tick_at(now_ms()).unwrap();
    };
    q.s.add_comment(&q.task.id, &q.owner.name, "Old owner").unwrap();
    next();
    assert!(audit("monitor.task_progress").is_none());
    q.s.add_comment(&q.task.id, &q.spare.name, "Started work").unwrap();
    monitor::set_anton_paused(&q.s, true).unwrap();
    next();
    assert!(audit("monitor.task_progress").is_none());
    monitor::set_anton_paused(&q.s, false).unwrap();
    next();
    let result = audit("monitor.task_progress").unwrap();
    assert_eq!(result["verified"], true);
    assert_eq!(result["task_id"], q.task.id);
    assert_eq!(result["member"], q.spare.name);
    next();
    assert_eq!(q.events("monitor.task_progress"), 1);
    assert_eq!(q.events("monitor.task_reassigned"), 1);
    assert_eq!(q.messages(&q.spare).len(), 1);
}

#[test]
fn quiet_work_does_not_verify_a_replaced_or_expired_handoff() {
    for expired in [false, true] {
        let q = QuietProject::new();
        q.sup.tick_at(now_ms()).unwrap();
        assert_eq!(q.assigned(), "spare");
        q.occupy(&q.spare);
        q.occupy(&q.lead);
        if !expired {
            let mut task = q.s.task(&q.task.id).unwrap();
            task.assignee = Some(q.owner.name.clone());
            q.s.update_task(&task).unwrap();
            q.s.add_comment(&task.id, &q.spare.name, "Late update").unwrap();
        }
        let team = q.s.team(&q.task.team_id).unwrap();
        for _ in 0..2 {
            monitor::stuck::check_team(&q.s, &team, now_ms() + 6 * monitor::HOUR_MS, &mut None, |_| true).unwrap();
        }
        assert_eq!(q.events("monitor.task_progress"), 0);
        assert_eq!(q.events("monitor.task_unconfirmed"), 1);
        assert_eq!(q.events("monitor.task_reassigned"), 1);
    }
}

/// Git did not answer in time after the turn, so nobody knows whether it made a commit.
#[test]
fn a_turn_with_an_unknown_commit_is_not_taken_for_no_work() {
    let q = QuietProject::new();
    q.sup.tick_at(now_ms()).unwrap();
    assert_eq!(q.assigned(), "spare");
    q.occupy(&q.spare);
    q.occupy(&q.lead);
    let later = now_ms() + 6 * monitor::HOUR_MS;
    q.s.conn().execute("INSERT INTO org_runs(id,team_id,member,task_id,provider,reason,status,exit_code,started_at,ended_at,head_before)
                        VALUES('work',?1,'spare',?2,'opencode','work','completed',0,?3,?3,'revision')",params![q.task.team_id,q.task.id,later-1000]).unwrap();
    let team = q.s.team(&q.task.team_id).unwrap();
    // At most as much time again as after the handoff, whenever the turn ended.
    for (now, said) in [(later, 0), (later + 3 * monitor::HOUR_MS, 1)] {
        monitor::stuck::check_team(&q.s, &team, now, &mut None, |_| true).unwrap();
        assert_eq!(q.events("monitor.task_unconfirmed"), said);
        assert_eq!((q.events("monitor.task_progress"), q.events("monitor.task_reassigned")), (0, 1));
    }
}

#[test]
fn quiet_work_stays_with_its_owner_after_a_local_commit_or_an_unreadable_checkout() {
    for state in ["fresh", "old", "unreadable"] {
        let q = QuietProject::new();
        let dir = q._tmp.path();
        if state == "unreadable" {
            std::fs::write(dir.join(".git"), "invalid metadata").unwrap();
        } else {
            crate::storage::git_text(dir, &["init", "-q"]).unwrap();
            let mut commit = std::process::Command::new("git");
            commit.current_dir(dir).args([
                "-c", "user.name=Fixture", "-c", "user.email=fixture@localhost",
                "-c", "commit.gpgSign=false", "-c", "core.hooksPath=empty-hooks",
                "commit", "-q", "--allow-empty", "-m", "Local work",
            ]);
            if state == "old" {
                commit.env("GIT_COMMITTER_DATE", "2001-01-01T00:00:00Z");
            }
            assert!(commit.output().unwrap().status.success());
        }
        q.sup.tick_at(now_ms()).unwrap();
        let expected = if state == "old" { "spare" } else { "developer" };
        assert_eq!(q.assigned(), expected, "repository {state}");
    }
}

#[test]
fn quiet_work_goes_to_an_idle_implementer_with_a_single_lead_notice() {
    let q = QuietProject::new();
    q.sup.tick_at(now_ms()).unwrap();
    assert_eq!(
        q.assigned(),
        "spare",
        "managed work never left its silent owner"
    );
    assert_eq!(q.events("monitor.task_reassigned"), 1);
    for m in [&q.lead, &q.spare] {
        let messages = q.messages(m);
        assert_eq!(messages.len(), 1);
        assert!(messages[0].text.contains("#1"));
        assert_ne!(messages[0].to, USER);
    }
    assert!(q.messages(&q.owner).is_empty());
    assert!(q.s.task(&q.task.id).unwrap().checkout_by.is_none());
}

#[test]
fn quiet_work_without_a_free_implementer_only_notifies_the_lead_once() {
    for case in ["busy", "stopped", "assigned", "other_model"] {
        let q = QuietProject::new();
        let s = &q.s;
        match case {
            "busy" => {
                q.occupy(&q.spare);
            }
            "stopped" => s
                .set_meta(&control::key(&q.spare.id), "stopped_by_owner")
                .unwrap(),
            "assigned" => {
                let mut other = s
                    .create_task(&q.task.team_id, "Other", "", Some("spare"), "lead")
                    .unwrap();
                other.status = TaskStatus::InProgress;
                s.update_task(&other).unwrap();
            }
            _ => {
                let mut other = q.spare.clone();
                other.provider = Provider::Claude;
                other.model = "claude-sonnet".into();
                s.update_member(&other).unwrap();
            }
        };
        q.sup.tick_at(now_ms()).unwrap();
        assert_eq!(q.assigned(), "developer", "{case}");
        let msg = q.messages(&q.lead);
        assert_eq!(msg.len(), 1, "{case}");
        assert!(q.messages(&q.spare).is_empty());
        s.mark_delivered(&q.lead.id, &[msg[0].id.clone()]).unwrap();
        let next = Supervisor::new(
            q.sup.db.clone(),
            q.sup.data_dir.clone(),
            "unused".into(),
            Arc::new(|_| None),
        );
        next.use_single_voice();
        next.inner
            .lock()
            .unwrap()
            .launched
            .insert(q.task.team_id.clone());
        next.tick_at(now_ms()).unwrap();
        next.stop_all_and_wait(Duration::from_secs(3));
        assert!(
            q.messages(&q.lead).is_empty(),
            "lead notification repeated for {case}"
        );
        assert_eq!(
            q.assigned(),
            "developer",
            "duplicated work on restart for {case}"
        );
        assert!(q.messages(&q.spare).is_empty());
        assert_eq!(q.events("monitor.task_blocked"), 1);
    }
}

#[test]
fn quiet_work_respects_evidence_of_progress_owner_stops_and_delivery_failures() {
    for case in [
        "comment",
        "message",
        "run",
        "busy",
        "lock",
        "permission",
        "stopped",
        "paused",
        "unmanaged",
        "delivery",
    ] {
        let q = QuietProject::new();
        let s = &q.s;
        let t = &q.task;
        match case {
            "comment"=>{s.add_comment(&t.id,"developer","Running tests").unwrap();}
            "message"=>{s.post_display_message(&t.team_id,"developer","lead","Preparing #1").unwrap();}
            "run"=>{s.conn().execute("INSERT INTO org_runs(id,team_id,member,task_id,provider,reason,status,started_at,ended_at,head_after)
                                VALUES('work',?1,'developer',?2,'opencode','work','completed',?3,?3,'revision')",params![t.team_id,t.id,now_ms()]).unwrap();}
            "busy"=>{q.occupy(&q.owner);}
            "lock"=>{s.claim_task(&t.id,"developer",0).unwrap();}
            "permission"=>{s.create_permission(&t.team_id,"developer","test","{}").unwrap();}
            "stopped"=>s.set_meta(&control::key(&q.owner.id),"stopped_by_owner").unwrap(),
            "paused"=>monitor::set_anton_paused(s,true).unwrap(),
            "unmanaged"=>s.set_meta(&format!("anton_managed:{}",t.team_id),"0").unwrap(),
            _=>s.conn().execute_batch("CREATE TRIGGER reject_handoff BEFORE INSERT ON inbox BEGIN SELECT RAISE(ABORT,'no inbox'); END;").unwrap()
        }
        q.sup.tick_at(now_ms()).unwrap();
        assert_eq!(q.assigned(), "developer", "{case}");
        assert!(q.messages(&q.lead).is_empty(), "{case}");
        assert!(q.messages(&q.spare).is_empty(), "{case}");
        assert_eq!(q.events("monitor.task_reassigned"), 0);
        assert!(!delegation::is_owner_stopped(s, &t.team_id));
    }
}
