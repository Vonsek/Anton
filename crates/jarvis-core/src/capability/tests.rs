use super::request;
use crate::{
    assistant, delegation,
    model::{new_id, TaskStatus, USER},
    monitor,
    providers::CliCommand,
    selfbuild,
    store::Store,
    supervisor::{LaunchOptions, Supervisor},
};
use serde_json::json;
use std::{path::Path, process::Command, sync::Arc, time::Duration};

fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(root)
        .args([
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "user.name=Fixture",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "Git fixture failed: {args:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn run_once(db: &Path) {
    let dir = db.parent().unwrap();
    let sup = Supervisor::new(
        db.to_owned(),
        dir.to_owned(),
        dir.join("fixture"),
        Arc::new(|_| Some(CliCommand::plain("fake-cli"))),
    );
    sup.launch(assistant::ID, LaunchOptions::default()).unwrap();
    sup.tick_at(crate::model::now_ms()).unwrap();
    sup.stop_all_and_wait(Duration::from_secs(3));
}

#[test]
fn supervisor_reports_only_an_active_or_blocked_capability_once() {
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("jarvis.db");
    let source = tmp.path().join("code");
    let project = source.join("crates/jarvis-app");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("Cargo.toml"), "").unwrap();
    git(&source, &["init", "-b", "main"]);
    git(
        &source,
        &[
            "commit",
            "--allow-empty",
            "-m",
            "Implement #1 calendar support",
        ],
    );
    let sha = git(&source, &["rev-parse", "HEAD"]);
    let mut store = Store::open(&db).unwrap();
    let team = selfbuild::ensure_team(&mut store, &source).unwrap();
    assistant::ensure(&mut store, tmp.path()).unwrap();
    for title in ["Export calendar", "Convert notes"] {
        request(
            &store,
            crate::assistant::ID,
            &json!({"capability":title,"goal":"Share with my phone","acceptance":"Open and edit"}),
        )
        .unwrap();
    }
    // A real start is tested separately. This fixture has no provider.
    store
        .set_meta(&delegation::start_key(&team.id), "")
        .unwrap();
    let mut task = store.task_by_number(&team.id, 1).unwrap();
    let other = store.task_by_number(&team.id, 2).unwrap();
    let visible = || store.messages(assistant::ID, 99).unwrap();
    task.status = TaskStatus::Done;
    store.update_task(&task).unwrap();
    run_once(&db);
    assert!(visible().is_empty(), "implemented only");
    let record_pass = |revision: &str| {
        let result_id = new_id();
        store.conn().execute("INSERT INTO org_verified_results(id,team_id,task_id,kind,commit_sha,branch,status,summary,verified_by,verified_at,origin)
        VALUES(?1,?2,?3,'test',?4,'main','pass','ok','runner',10,'runner')",
        rusqlite::params![result_id,team.id,task.id,revision]).unwrap();
        result_id
    };
    record_pass(&sha);
    store.set_meta("release_commit", &sha).unwrap();
    run_once(&db);
    assert!(visible().is_empty(), "tested only");
    git(&source, &["commit", "--allow-empty", "-m", "Update unrelated documents"]);
    let candidate = git(&source, &["rev-parse", "HEAD"]);
    crate::status::record_running_build(&store, &candidate).unwrap();
    run_once(&db);
    assert!(visible().is_empty(), "a different running revision consumed the owner notification");
    git(&source, &["commit", "--allow-empty", "-m", "Verify #1 calendar support"]);
    let verified = git(&source, &["rev-parse", "HEAD"]);
    record_pass(&verified);
    let proof_id = record_pass(&verified);
    crate::status::record_running_build(&store, &sha).unwrap();
    run_once(&db);
    assert!(visible().is_empty(), "a rollback consumed the owner notification");
    store
        .conn()
        .execute(
            "INSERT INTO org_blockers(id,team_id,task_id,title,severity,status,created_at)
        VALUES('issue',?1,?2,'private details','high','open',10)",
            rusqlite::params![team.id, other.id],
        )
        .unwrap();
    crate::status::record_running_build(&store, &verified).unwrap();
    monitor::set_anton_paused(&store, true).unwrap();
    run_once(&db);
    assert!(visible().is_empty());
    monitor::set_anton_paused(&store, false).unwrap();
    delegation::set_owner_stopped(&store, &team.id, true).unwrap();
    run_once(&db);
    assert!(visible().is_empty());
    delegation::set_owner_stopped(&store, &team.id, false).unwrap();
    run_once(&db);
    run_once(&db);
    let replies = visible();
    assert_eq!(replies.len(), 2, "{replies:?}");
    assert!(replies
        .iter()
        .all(|m| m.from == assistant::NAME && m.to == USER && !m.text.contains("private details")));
    assert!(replies
        .iter()
        .any(|m| m.text.contains("Export calendar") && m.text.contains("aktiv")));
    assert!(replies
        .iter()
        .any(|m| m.text.contains("Convert notes") && m.text.contains("blockerad")));
    assert!(store.inbox_counts(assistant::ID).unwrap().is_empty());

    // A later failure and rollback must not rewrite which synthetic evidence
    // supported the earlier notification. No actual installation occurs.
    drop(store);
    let reopened = Store::open(&db).unwrap();
    crate::status::record_running_build(&reopened, &sha).unwrap();
    reopened.conn().execute(
        "INSERT INTO org_verified_results(id,team_id,task_id,kind,commit_sha,branch,status,summary,verified_by,verified_at,origin)
         VALUES(?1,?2,?3,'test',?4,'main','fail','later failure','runner',11,'runner')",
        rusqlite::params![new_id(), team.id, task.id, verified],
    ).unwrap();
    run_once(&db);
    assert_eq!(reopened.messages(assistant::ID, 99).unwrap().len(), 2);
    let notifications: Vec<serde_json::Value> = crate::org::events_for_team(&reopened, &team.id, 100)
        .unwrap()
        .into_iter()
        .filter(|event| event.event_type == "capability.notified")
        .map(|event| serde_json::from_str(&event.payload_json).unwrap())
        .collect();
    assert_eq!(notifications.len(), 2);
    let active = notifications.iter().find(|p| p["task_id"] == task.id).unwrap();
    assert_eq!(active["outcome"], "active");
    assert_eq!(active["release_commit"], verified);
    assert_eq!(active["result_id"], proof_id);
    let blocked = notifications.iter().find(|p| p["task_id"] == other.id).unwrap();
    assert_eq!(blocked["outcome"], "blocked");
    assert!(blocked.get("release_commit").is_none());
    assert!(blocked.get("result_id").is_none());
}
