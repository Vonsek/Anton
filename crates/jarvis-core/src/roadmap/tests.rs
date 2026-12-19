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
