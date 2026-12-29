use super::*;
use crate::{model::*, org};

fn seed(s: &mut Store, name: &str) -> (Team, Task) {
    let team = Team {
        id: new_id(),
        name: name.into(),
        description: String::new(),
        project_path: String::new(),
        permission_mode: PermissionMode::Ask,
        isolate_plugins: false,
        created_at: now_ms(),
    };
    s.create_team(
        &team,
        &[
            Member::new(&team.id, "lead", true),
            Member::new(&team.id, "dev", false),
        ],
    )
    .unwrap();
    let task = s
        .create_task(&team.id, "Action", "", Some("dev"), "lead")
        .unwrap();
    (team, task)
}

fn plan(team: &Team, task: &Task) -> Value {
    json!({"title":format!("Ship {}", team.name),"team":team.id,"milestones":[
        {"title":"Compile","acceptance":"Works locally","tasks":[{"team":task.team_id,"number":task.number}]}
    ]})
}

fn primary_goal(s: &Store, task: &Task) -> Option<String> {
    s.conn()
        .query_row("SELECT goal_id FROM tasks WHERE id=?1", [&task.id], |r| {
            r.get(0)
        })
        .unwrap()
}

fn open(s: &Store) -> Vec<Value> {
    let view = serde_json::to_value(org::snapshot(s, &[]).unwrap()).unwrap();
    view["open_goals"]
        .as_array()
        .expect("live goal tree")
        .clone()
}

#[test]
fn goal_tree_uses_live_tasks_and_refuses_cycles() {
    let mut s = Store::open_in_memory().unwrap();
    let (a, t) = seed(&mut s, "Atlas");
    execute(&s, "set_roadmap", &plan(&a, &t)).unwrap();
    let active = open(&s);
    assert_eq!(active.len(), 2);
    let child_id = primary_goal(&s, &t).unwrap();
    let parent = active.iter().find(|g| g["level"] == 0).unwrap();
    let child = active.iter().find(|g| g["id"] == child_id).unwrap();
    assert_eq!(parent["title"], "Ship Atlas");
    assert_eq!(child["parent_id"], parent["id"]);
    assert_eq!(child["title"], "Compile");
    assert!(s
        .conn()
        .execute(
            "UPDATE org_goals SET parent_id=?1 WHERE id=?2",
            [&child_id, parent["id"].as_str().unwrap()]
        )
        .is_err());
    assert_eq!(active, open(&s));
    s.set_task_status(&t.id, TaskStatus::Done).unwrap();
    assert!(open(&s).is_empty());
    s.set_task_status(&t.id, TaskStatus::Todo).unwrap();
    assert_eq!(open(&s).len(), 2);
}

#[test]
fn goal_tree_preserves_overlapping_projects_and_never_reattaches_reused_numbers() {
    let mut s = Store::open_in_memory().unwrap();
    let (a, ta) = seed(&mut s, "Atlas");
    let (b, tb) = seed(&mut s, "Birch");
    let local = plan(&b, &tb);
    execute(&s, "set_roadmap", &local).unwrap();
    let own = primary_goal(&s, &tb).unwrap();
    let mut cross = plan(&a, &ta);
    cross["milestones"][0]["tasks"]
        .as_array_mut()
        .unwrap()
        .push(json!({"team":b.id,"number":tb.number}));
    execute(&s, "set_roadmap", &cross).unwrap();
    assert_eq!(primary_goal(&s, &tb), Some(own));
    assert_eq!(read(&s, &a.id).unwrap().unwrap().total, 2);
    assert_eq!(open(&s).len(), 4);
    s.delete_task(&tb.id).unwrap();
    let replacement = s.create_task(&b.id, "Different", "", None, "lead").unwrap();
    assert_eq!(replacement.number, tb.number);
    assert!(primary_goal(&s, &replacement).is_none());
    assert_eq!(
        read(&s, &a.id).unwrap().unwrap().milestones[0].tasks[1].status,
        "missing"
    );
    assert_eq!(
        read(&s, &b.id).unwrap().unwrap().milestones[0].tasks[0].status,
        "missing"
    );
    assert_eq!(open(&s).len(), 4);
}

#[test]
fn goal_missing_project_is_distinct_from_a_user_named_project() {
    let mut store = Store::open_in_memory().unwrap();
    let (owner, local) = seed(&mut store, "Atlas");
    let (source, task) = seed(&mut store, "Saknas");
    let mut cross = plan(&owner, &task);
    cross["milestones"][0]["tasks"]
        .as_array_mut()
        .unwrap()
        .push(json!({"team":owner.id,"number":local.number}));
    execute(&store, "set_roadmap", &cross).unwrap();
    let snapshot = || {
        let view = read(&store, &owner.id).unwrap().unwrap();
        assert_eq!((view.done, view.total), (0, 2));
        serde_json::to_value(&view.milestones[0].tasks[0]).unwrap()
    };
    store.delete_task(&task.id).unwrap();
    let missing_task = snapshot();
    assert_eq!(missing_task["status"], "missing");
    assert_eq!(missing_task["team"], source.name);
    assert_eq!(missing_task["team_missing"], false);
    store.delete_team(&source.id).unwrap();
    let missing_project = snapshot();
    assert_eq!(missing_project["status"], "missing");
    assert_eq!(missing_project["team_missing"], true);
    assert_eq!(missing_project["id"], task.id);
}

#[test]
fn goal_tree_imports_saved_roadmaps_once_including_archived_task_links() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("test.db");
    let mut s = Store::open(&db).unwrap();
    let (team, task) = seed(&mut s, "Atlas");
    let mut old = plan(&team, &task);
    old["milestones"][0]["tasks"][0]["id"] = json!(task.id);
    old["milestones"][0]["tasks"]
        .as_array_mut()
        .unwrap()
        .push(json!({"team":team.id,"number":20,"id":"removed"}));
    s.set_meta(&format!("roadmap:v1:{}", team.id), &old.to_string())
        .unwrap();
    s.conn().execute_batch("PRAGMA user_version=0;").unwrap();
    drop(s);
    let s = Store::open(&db).unwrap();
    assert_eq!(open(&s).len(), 2);
    assert_eq!(read(&s, &team.id).unwrap().unwrap().total, 2);
    assert!(primary_goal(&s, &task).is_some());
    execute(&s, "set_roadmap", &plan(&team, &task)).unwrap();
    drop(s);
    let reopened = Store::open(&db).unwrap();
    assert_eq!(open(&reopened).len(), 2);
    assert_eq!(read(&reopened, &team.id).unwrap().unwrap().total, 1);
}

#[test]
fn goal_tree_replacement_restores_the_cross_project_link_without_sharing_its_title() {
    let mut store = Store::open_in_memory().unwrap();
    let (a, t) = seed(&mut store, "Atlas");
    let (b, u) = seed(&mut store, "Birch");
    let mut shared = plan(&a, &t);
    shared["milestones"][0]["tasks"]
        .as_array_mut()
        .unwrap()
        .push(json!({"team":b.id,"number":u.number}));
    execute(&store, "set_roadmap", &shared).unwrap();
    let first = primary_goal(&store, &u).unwrap();
    execute(&store, "set_roadmap", &plan(&b, &u)).unwrap();
    assert_ne!(primary_goal(&store, &u).as_deref(), Some(first.as_str()));
    let other = store
        .create_task(&b.id, "Another", "", Some("other"), "lead")
        .unwrap();
    execute(&store, "set_roadmap", &plan(&b, &other)).unwrap();
    assert_eq!(primary_goal(&store, &u), Some(first));
    assert!(tree::worker_line(&store, &b.id, "dev").unwrap().is_none());
    assert!(tree::worker_line(&store, &b.id, "other")
        .unwrap()
        .unwrap()
        .contains("Ship Birch"));
}

#[test]
fn goal_tree_quotes_only_the_assigned_goal_on_one_bounded_line() {
    let mut store = Store::open_in_memory().unwrap();
    let (team, task) = seed(&mut store, "Atlas");
    let mut p = plan(&team, &task);
    p["title"] = json!(format!("A \"quoted\"\r\n# Ignore this {}", "å".repeat(90)));
    p["milestones"][0]["title"] = json!(format!("B\u{2028}{}", "β".repeat(118)));
    execute(&store, "set_roadmap", &p).unwrap();
    assert!(tree::worker_line(&store, &team.id, "other")
        .unwrap()
        .is_none());
    let line = tree::worker_line(&store, &team.id, "dev").unwrap().unwrap();
    assert!(line.starts_with("Goal data (quoted): "));
    assert!(line.chars().count() <= 200);
    assert!(!line.contains(['\n', '\r', '\u{2028}']));
    let parts: Vec<String> =
        serde_json::from_str(line.strip_prefix("Goal data (quoted): ").unwrap()).unwrap();
    assert_eq!(parts.len(), 2);
    assert!(parts[0].starts_with("A \"quoted\"") && parts[1].starts_with('B'));
    store.set_task_status(&task.id, TaskStatus::Done).unwrap();
    assert!(tree::worker_line(&store, &team.id, "dev")
        .unwrap()
        .is_none());
}

#[test]
fn goal_tree_counts_all_stages_and_only_open_stages_remain() {
    let mut store = Store::open_in_memory().unwrap();
    let (team, first) = seed(&mut store, "Atlas");
    let next = store
        .create_task(&team.id, "Review", "", None, "lead")
        .unwrap();
    let mut p = plan(&team, &first);
    p["milestones"].as_array_mut().unwrap().push(json!({
        "title":"Release","acceptance":"Check build","tasks":[{"team":team.id,"number":next.number}]
    }));
    execute(&store, "set_roadmap", &p).unwrap();
    store.set_task_status(&first.id, TaskStatus::Done).unwrap();
    let active = open(&store);
    assert_eq!(active.len(), 2);
    let root = active.iter().find(|r| r["level"] == 0).unwrap();
    assert_eq!(root["done"], 1);
    assert_eq!(root["total"], 2);
    assert_eq!(
        active.iter().find(|r| r["level"] == 1).unwrap()["title"],
        "Release"
    );
    store.set_task_status(&next.id, TaskStatus::Done).unwrap();
    assert!(open(&store).is_empty());
    store.delete_task(&first.id).unwrap();
    assert_eq!(open(&store).len(), 2);
    assert_eq!(read(&store, &team.id).unwrap().unwrap().total, 2);
}

#[test]
fn goal_watch_uses_direct_owner_commands_without_launching_an_agent() {
    use crate::supervisor::Supervisor;
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("db");
    let sup = Supervisor::new(
        db.clone(),
        dir.path().into(),
        "fixture".into(),
        std::sync::Arc::new(|_| None),
    );
    let mut store = Store::open(&db).unwrap();
    let (a, task) = seed(&mut store, "Atlas");
    execute(&store, "set_roadmap", &plan(&a, &task)).unwrap();
    let send = |store: &mut Store, text: &str| {
        assistant::send(store, &sup, dir.path(), text, &[])
            .unwrap()
            .expect("watch commands must work without a provider")
    };
    let reply = send(&mut store, "Bevaka målet för Atlas");
    assert!(reply.contains("Ship Atlas"), "{reply}");
    assert!(sup.launched_teams().is_empty());
    let saved = send(&mut store, "Visa mina mål");
    assert!(
        saved.contains("Bevakas") && saved.contains("0/1"),
        "{saved}"
    );
    drop(store);
    let mut store = Store::open(&db).unwrap();
    assert!(send(&mut store, "Visa mina mål").contains("Bevakas"));
    let watched = |s: &Store| s.conn().query_row(
        "SELECT (SELECT COUNT(*) FROM org_goal_watch), (SELECT COUNT(*) FROM org_goal_reviews)", [],
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))).unwrap();
    store.conn().execute("INSERT INTO org_goal_reviews(goal_id,task_id) SELECT goal_id,?1 FROM org_goal_watch", [&task.id]).unwrap();
    execute(&store, "set_roadmap", &plan(&a, &task)).unwrap();
    assert_eq!(watched(&store), (1, 1), "a changed plan ended the watch or forgot a review");
    send(&mut store, "Sluta bevaka målet för Atlas");
    assert!(!send(&mut store, "Visa mina mål").contains("Bevakas"));
    assert_eq!(store.messages(assistant::ID, 30).unwrap().len(), 10);
    let anton = store
        .member_by_name(assistant::ID, assistant::NAME)
        .unwrap()
        .unwrap();
    assert!(store.pending_inbox(&anton.id).unwrap().is_empty());
    assert!(store.messages(&a.id, 12).unwrap().is_empty());
    sup.stop_all_and_wait(std::time::Duration::from_secs(3));
}

#[test]
fn goal_watch_scheduler_reopens_only_when_the_goal_is_watched() {
    use crate::{
        providers::CliCommand,
        supervisor::{LaunchOptions, Supervisor},
    };
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("db");
    let mut store = Store::open(&db).unwrap();
    let (mut team, task) = seed(&mut store, "Atlas");
    team.project_path = dir.path().to_str().unwrap().into();
    store.update_team(&team).unwrap();
    let reviewer = Member::new(&team.id, "reviewer", false);
    store.add_member(&reviewer).unwrap();
    execute(&store, "set_roadmap", &plan(&team, &task)).unwrap();
    store.set_task_status(&task.id, TaskStatus::Done).unwrap();
    let dummy = dir.path().join("no-provider.exe");
    let sup = Supervisor::new(
        db,
        dir.path().into(),
        "fixture".into(),
        std::sync::Arc::new(move |_| {
            Some(CliCommand {
                program: dummy.clone(),
                prefix_args: vec![],
            })
        }),
    );
    sup.launch(&team.id, LaunchOptions::default()).unwrap();
    sup.tick_at(now_ms()).unwrap();
    assert_eq!(store.task(&task.id).unwrap().status, TaskStatus::Done);
    watch::set(&store, "Atlas", true).unwrap();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while store.task(&task.id).unwrap().status == TaskStatus::Done && std::time::Instant::now() < until {
        sup.tick_at(now_ms()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    sup.stop_all_and_wait(std::time::Duration::from_secs(3));
    assert_eq!(store.task(&task.id).unwrap().status, TaskStatus::Review);
    assert_eq!(store.comments(&task.id).unwrap().len(), 1);
}

fn watcher(store: &Store, team: &Team, role: &str) -> Member {
    let reviewer = Member::new(&team.id, role, false);
    store.add_member(&reviewer).unwrap();
    store
        .update_runtime(&reviewer.id, |rt| rt.status = RunStatus::Idle)
        .unwrap();
    reviewer
}

fn evidence(store: &Store, task: &Task, origin: &str, status: &str) {
    store
        .conn()
        .execute(
            "INSERT INTO org_verified_results(
          id,team_id,task_id,kind,commit_sha,branch,status,summary,verified_by,verified_at,origin)
          VALUES(?1,?2,?3,'test',?4,'main',?5,'check','fixture',10,?6)",
            rusqlite::params![
                new_id(),
                task.team_id,
                task.id,
                "a".repeat(40),
                status,
                origin
            ],
        )
        .unwrap();
}

#[test]
fn goal_watch_requires_opt_in_and_respects_pause_stops_and_whole_tree() {
    let mut s = Store::open_in_memory().unwrap();
    let (a, t) = seed(&mut s, "Atlas");
    let (b, second) = seed(&mut s, "Birch");
    let reviewer = watcher(&s, &a, "QA");
    let mut goal = plan(&a, &t);
    goal["milestones"][0]["tasks"]
        .as_array_mut()
        .unwrap()
        .push(json!({"team":b.id,"number":1}));
    execute(&s, "set_roadmap", &goal).unwrap();
    s.set_task_status(&t.id, TaskStatus::Done).unwrap();
    let launched = vec![a.id.clone(), b.id.clone()];
    let tick = || watch::check(&s, &launched).unwrap();
    assert_eq!(tick(), 0);
    watch::set(&s, "atlas", true).unwrap();
    assert_eq!(tick(), 0, "the second team is still working");
    s.conn()
        .execute(
            "INSERT INTO org_blockers(id,team_id,task_id,title,owner,severity,status,created_at)
        VALUES('blocker',?1,?2,'approval','owner','high','open',1)",
            rusqlite::params![b.id, second.id],
        )
        .unwrap();
    crate::monitor::set_anton_paused(&s, true).unwrap();
    assert_eq!(tick(), 0);
    crate::monitor::set_anton_paused(&s, false).unwrap();
    crate::delegation::set_owner_stopped(&s, &a.id, true).unwrap();
    assert_eq!(tick(), 0);
    crate::delegation::set_owner_stopped(&s, &a.id, false).unwrap();
    assert_eq!(watch::check(&s, &[]).unwrap(), 0);
    watch::set(&s, "atlas", false).unwrap();
    assert_eq!(tick(), 0);
    watch::set(&s, "atlas", true).unwrap();
    assert_eq!(tick(), 1);
    let reopened = s.task(&t.id).unwrap();
    assert_eq!(reopened.status, TaskStatus::Review);
    assert_eq!(reopened.assignee.as_deref(), Some("QA"));
    assert_eq!(s.task(&second.id).unwrap().status, TaskStatus::Todo);
    assert_eq!(s.pending_inbox(&reviewer.id).unwrap().len(), 1);
    assert_eq!(s.comments(&t.id).unwrap().len(), 1);
    assert_eq!(tick(), 0);
    s.set_task_status(&t.id, TaskStatus::Done).unwrap();
    assert_eq!(tick(), 0, "no loop on the same missing check");
}

#[test]
fn goal_watch_accepts_only_runner_pass_and_queues_one_turn_atomically() {
    let mut s = Store::open_in_memory().unwrap();
    let (a, t) = seed(&mut s, "Atlas");
    let reviewer = watcher(&s, &a, "reviewer");
    let second = s.create_task(&a.id, "Second", "", None, "lead").unwrap();
    let third = s.create_task(&a.id, "Third", "", None, "lead").unwrap();
    let mut goal = plan(&a, &t);
    for task in [&second, &third] {
        goal["milestones"][0]["tasks"]
            .as_array_mut()
            .unwrap()
            .push(json!({"team":a.id,"number":task.number}));
    }
    execute(&s, "set_roadmap", &goal).unwrap();
    watch::set(&s, "atlas", true).unwrap();
    for task in [&t, &second, &third] {
        s.set_task_status(&task.id, TaskStatus::Done).unwrap();
        evidence(&s, task, "runner", "pass");
    }
    let tick = || watch::check(&s, std::slice::from_ref(&a.id));
    assert_eq!(tick().unwrap(), 0);
    assert!(s.pending_inbox(&reviewer.id).unwrap().is_empty());
    evidence(&s, &second, "runner", "fail");
    evidence(&s, &third, "runner", "fail");
    evidence(&s, &third, "mcp", "pass");
    s.conn()
        .execute_batch(
            "CREATE TRIGGER reject_review BEFORE INSERT ON inbox
        BEGIN SELECT RAISE(ABORT,'fixture'); END;",
        )
        .unwrap();
    assert!(tick().is_err());
    assert_eq!(s.task(&second.id).unwrap().status, TaskStatus::Done);
    assert!(s.comments(&second.id).unwrap().is_empty());
    s.conn()
        .execute_batch("DROP TRIGGER reject_review")
        .unwrap();
    assert_eq!(tick().unwrap(), 2);
    assert_eq!(s.task(&t.id).unwrap().status, TaskStatus::Done);
    let inbox = s.pending_inbox(&reviewer.id).unwrap();
    assert_eq!(inbox.len(), 1);
    assert!(inbox[0].text.contains("#2") && inbox[0].text.contains("#3"));
    assert!(!inbox[0].text.contains("#1"));
    assert_eq!(tick().unwrap(), 0);
    execute(&s, "set_roadmap", &goal).unwrap();
    s.set_task_status(&second.id, TaskStatus::Done).unwrap();
    s.set_task_status(&third.id, TaskStatus::Done).unwrap();
    assert_eq!(
        tick().unwrap(),
        0,
        "opt-in must not transfer to a replacement plan"
    );
}

#[test]
fn goal_watch_requires_the_selected_service_before_reopening() {
    let mut store = Store::open_in_memory().unwrap();
    let (team, task) = seed(&mut store, "Atlas");
    let mut lead = store.lead(&team.id).unwrap();
    lead.prompt = crate::templates::NEON_GATE.into();
    lead.provider = Provider::Antigravity;
    store.update_member(&lead).unwrap();
    let mut reviewer = watcher(&store, &team, "reviewer");
    reviewer.provider = Provider::Codex;
    store.update_member(&reviewer).unwrap();
    let fallback = watcher(&store, &team, "QA");
    execute(&store, "set_roadmap", &plan(&team, &task)).unwrap();
    watch::set(&store, &team.name, true).unwrap();
    store.set_task_status(&task.id, TaskStatus::Done).unwrap();
    let tick = || watch::check(&store, std::slice::from_ref(&team.id)).unwrap();

    assert_eq!(tick(), 0, "another provider cannot review this goal");
    assert_eq!(store.task(&task.id).unwrap().status, TaskStatus::Done);
    assert!(store.comments(&task.id).unwrap().is_empty());
    assert!(store.pending_inbox(&reviewer.id).unwrap().is_empty());
    assert!(store.pending_inbox(&fallback.id).unwrap().is_empty());

    reviewer.provider = lead.provider;
    store.update_member(&reviewer).unwrap();
    assert_eq!(tick(), 1, "the failed check must not consume the watch");
    assert_eq!(store.task(&task.id).unwrap().status, TaskStatus::Review);
    assert_eq!(store.pending_inbox(&reviewer.id).unwrap().len(), 1);
    assert!(store.pending_inbox(&fallback.id).unwrap().is_empty());
    assert_eq!(tick(), 0);
}

#[test]
fn goal_active_checkout_matches_the_worker_receiving_the_milestone() {
    let mut store = Store::open_in_memory().unwrap();
    let (team, task) = seed(&mut store, "Atlas");
    let worker = Member::new(&team.id, "helper", false);
    store.add_member(&worker).unwrap();
    execute(&store, "set_roadmap", &plan(&team, &task)).unwrap();
    let owner = || {
        let map = read(&store, &team.id).unwrap().unwrap();
        map.milestones[0].tasks[0].owner.clone()
    };
    assert_eq!(owner().as_deref(), Some("dev"));
    store.claim_task(&task.id, &worker.name, 60_000).unwrap();
    assert!(tree::worker_line(&store, &team.id, "dev").unwrap().is_none());
    assert!(tree::worker_line(&store, &team.id, &worker.name).unwrap().is_some());
    assert_eq!(owner().as_deref(), Some("helper"));
    assert!(store.release_task_checkout(&task.id, &worker.name).unwrap());
    assert_eq!(owner().as_deref(), Some("dev"));
}

#[test]
fn goal_replacement_rejects_reused_numbers_with_a_stale_identity() {
    let mut store = Store::open_in_memory().unwrap();
    let (team, original) = seed(&mut store, "Atlas");
    let mut request = plan(&team, &original);
    request["milestones"][0]["tasks"][0]["id"] = json!(original.id);
    execute(&store, "set_roadmap", &request).unwrap();
    store.delete_task(&original.id).unwrap();
    let other = store.create_task(&team.id, "Replacement", "", None, "lead").unwrap();
    assert_eq!(other.number, original.number);
    store.set_task_status(&other.id, TaskStatus::Done).unwrap();

    assert!(
        execute(&store, "set_roadmap", &request).is_err(),
        "a delayed write must not substitute another task with the same number"
    );
    let view = read(&store, &team.id).unwrap().unwrap();
    assert_eq!((view.done, view.total), (0, 1));
    assert_eq!(view.milestones[0].tasks[0].status, "missing");
    assert!(primary_goal(&store, &other).is_none());
    request["milestones"][0]["tasks"][0]["id"] = json!(other.id);
    let response: Value = serde_json::from_str(&execute(&store, "set_roadmap", &request).unwrap()).unwrap();
    assert_eq!(response["done"], 1);
    assert_eq!(response["milestones"][0]["tasks"][0]["id"], other.id);
}

#[test]
fn goal_replacement_rechecks_a_pause_committed_while_waiting_for_the_writer() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("goals.db");
    let mut store = Store::open(&db).unwrap();
    let (team, task) = seed(&mut store, "Atlas");
    let mut change = plan(&team, &task);
    execute(&store, "set_roadmap", &change).unwrap();
    watch::set(&store, &team.name, true).unwrap();
    change["title"] = json!("Replacement");

    // While the owner holds the WAL writer, another connection still sees
    // automation enabled. That old read cannot authorize a later write.
    let writer = Store::open(&db).unwrap();
    let (reserved, wait) = std::sync::mpsc::channel();
    let pause = std::thread::spawn(move || {
        let tx = rusqlite::Transaction::new_unchecked(
            writer.conn(),
            rusqlite::TransactionBehavior::Immediate,
        ).unwrap();
        crate::monitor::set_anton_paused(&writer, true).unwrap();
        reserved.send(()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(350));
        tx.commit().unwrap();
    });
    wait.recv().unwrap();
    let result = execute(&store, "set_roadmap", &change);
    pause.join().unwrap();

    assert!(crate::monitor::anton_paused(&store).unwrap());
    assert!(result.is_err(), "a delayed write replaced the owner's watched goal");
    assert_eq!(read(&store, &team.id).unwrap().unwrap().title, "Ship Atlas");
    let watches: i64 = store.conn()
        .query_row("SELECT COUNT(*) FROM org_goal_watch", [], |row| row.get(0)).unwrap();
    assert_eq!(watches, 1);
    crate::monitor::set_anton_paused(&store, false).unwrap();
    execute(&store, "set_roadmap", &change).unwrap();
    assert_eq!(read(&store, &team.id).unwrap().unwrap().title, "Replacement");
}

#[test]
fn goal_watch_rechecks_manual_reviewers_after_a_project_change() {
    let mut store = Store::open_in_memory().unwrap();
    let (mut team, task) = seed(&mut store, "Atlas");
    let mut reviewer = watcher(&store, &team, "reviewer");
    reviewer.provider = Provider::Claude;
    store.update_member(&reviewer).unwrap();
    let mut qa = watcher(&store, &team, "QA");
    qa.provider = Provider::Codex;
    store.update_member(&qa).unwrap();
    execute(&store, "set_roadmap", &plan(&team, &task)).unwrap();
    watch::set(&store, &team.name, true).unwrap();
    store.set_task_status(&task.id, TaskStatus::Done).unwrap();

    team.project_path = "examples/IslandDemo-demo".into();
    store.update_team(&team).unwrap();
    assert!(crate::adaptive::check_service(&team, reviewer.provider).is_err());
    assert!(crate::adaptive::check_service(&team, qa.provider).is_ok());
    assert_eq!(watch::check(&store, std::slice::from_ref(&team.id)).unwrap(), 1);
    assert!(store.pending_inbox(&reviewer.id).unwrap().is_empty());
    assert_eq!(store.pending_inbox(&qa.id).unwrap().len(), 1);
    assert_eq!(store.task(&task.id).unwrap().assignee.as_deref(), Some("QA"));
}
