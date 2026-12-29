use crate::{model::*, store::Store};
use tempfile::TempDir;

fn fixture() -> (TempDir, Store, Team, Task) {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source");
    std::fs::create_dir_all(source.join("crates/jarvis-app")).unwrap();
    std::fs::write(source.join("crates/jarvis-app/Cargo.toml"), "[package]").unwrap();
    let mut store = Store::open_in_memory().unwrap();
    let team = Team {
        id: new_id(),
        name: "Anton".into(),
        description: "keep".into(),
        project_path: dir.path().join("missing").to_str().unwrap().into(),
        permission_mode: PermissionMode::Ask,
        isolate_plugins: true,
        created_at: 7,
    };
    let mut members = Vec::new();
    for (pos, role) in ["lead", "developer", "reviewer", "extra"]
        .into_iter()
        .enumerate()
    {
        let mut m = Member::new(&team.id, role, pos == 0);
        m.prompt = format!("original {role}");
        m.effort = Effort::High;
        m.position = pos as i64;
        let (p, model) = if role == "developer" {
            (Provider::Antigravity, "gemini-4-neon-high")
        } else {
            (Provider::Claude, "claude-opus-5-5")
        };
        m.provider = p;
        m.model = model.into();
        members.push(m);
    }
    store.create_team(&team, &members).unwrap();
    store
        .set_meta(super::SOURCE_KEY, &team.project_path)
        .unwrap();
    for m in members {
        store
            .update_runtime(&m.id, |r| r.session_id = Some("previous".into()))
            .unwrap();
    }
    let task = store
        .create_task(
            &team.id,
            "Keep ticket",
            "Acceptance",
            Some("developer"),
            "lead",
        )
        .unwrap();
    store.set_task_status(&task.id, TaskStatus::Review).unwrap();
    store
        .add_comment(&task.id, "reviewer", "TEST PASS: stale")
        .unwrap();
    (dir, store, team, task)
}

#[test]
fn moving_a_source_must_not_clone_the_development_team() {
    let (dir, mut store, _, _) = fixture();
    let result = super::ensure_team(&mut store, &dir.path().join("source"));
    assert!(
        result.is_err(),
        "unrecognized roles must require a deliberate rebind"
    );
    assert_eq!(store.teams().unwrap().len(), 1);
}

fn repair(store: &Store, dir: &TempDir) -> anyhow::Result<bool> {
    let hashes = ["lead", "developer", "reviewer"]
        .map(|role| crate::archive::sha256_hex(format!("original {role}").as_bytes()));
    let hashes = hashes.each_ref().map(String::as_str);
    super::repair::apply(store, &dir.path().join("source"), &[hashes])
}

#[test]
fn repair_preserves_ids_access_history_and_extra_members_and_only_queues_one_review() {
    let (dir, store, team, task) = fixture();
    crate::adaptive::set_default_service(&store, Provider::Codex).unwrap();
    let before = store.members(&team.id).unwrap();
    crate::delegation::set_owner_stopped(&store, &team.id, true).unwrap();
    let prior = store.comments(&task.id).unwrap();
    assert!(repair(&store, &dir).unwrap());
    assert!(!repair(&store, &dir).unwrap());
    let saved = store.team(&team.id).unwrap();
    assert_eq!(
        saved.project_path,
        dir.path().join("source").to_str().unwrap()
    );
    assert_eq!(saved.permission_mode, team.permission_mode);
    assert!(saved.isolate_plugins);
    assert_eq!(saved.description, "keep");
    assert_eq!(store.teams().unwrap().len(), 1);
    assert_eq!(store.tasks(&team.id).unwrap().len(), 1);
    assert!(crate::delegation::is_owner_stopped(&store, &team.id));
    assert_eq!(store.task(&task.id).unwrap().status, TaskStatus::Review);
    let comments = store.comments(&task.id).unwrap();
    assert_eq!(comments.len(), 2);
    assert!(comments.iter().any(|c| c.id == prior[0].id));
    assert!(comments.iter().any(|c| c.author == "[review]"));
    for m in before {
        let saved = store.member(&m.id).unwrap();
        assert_eq!(saved.name, m.name);
        let rt = store.runtime(&m.id);
        match m.name.as_str() {
            "extra" => {
                assert_eq!(m.prompt, saved.prompt);
                assert_eq!(rt.session_id.as_deref(), Some("previous"));
                continue;
            }
            "developer" => assert_eq!(saved.model, crate::adaptive::FLASH),
            "lead" => assert!(crate::adaptive::managed(&saved.prompt)),
            "reviewer" => assert_eq!(store.pending_inbox(&m.id).unwrap().len(), 1),
            _ => panic!(),
        }
        assert!(rt.session_id.is_none());
        if m.name != "developer" {
            assert_eq!(saved.provider, Provider::Codex);
        }
    }
}

#[test]
fn repair_batches_pending_reviews_once_for_each_service() {
    for service in crate::adaptive::SERVICES {
        let (dir, store, team, first) = fixture();
        crate::adaptive::set_default_service(&store, service).unwrap();
        let second = store
            .create_task(&team.id, "Second", "Tests", Some("developer"), "lead")
            .unwrap();
        store.set_task_status(&second.id, TaskStatus::Review).unwrap();
        // Keep the path unchanged so the project move trigger cannot retire
        // stale verdicts on behalf of the role migration.
        let mut original = team.clone();
        original.project_path = dir.path().join("source").to_str().unwrap().into();
        store.update_team(&original).unwrap();
        store.set_meta(super::SOURCE_KEY, &original.project_path).unwrap();
        let key = format!("review:cargo:{}", first.id);
        store.set_meta(&key, "stale").unwrap();

        assert!(repair(&store, &dir).unwrap());
        assert!(!repair(&store, &dir).unwrap());
        let reviewer = store.member_by_name(&team.id, "reviewer").unwrap().unwrap();
        let inbox = store.pending_inbox(&reviewer.id).unwrap();
        assert_eq!(inbox.len(), 1, "{service:?}");
        assert_eq!(store.get_meta(&key).as_deref(), Some("pending"));
        for task in [&first, &second] {
            assert!(inbox[0].text.contains(&format!("#{}", task.number)));
            let comments = store.comments(&task.id).unwrap();
            assert_eq!(comments.iter().filter(|c| c.author == "[review]").count(), 1);
        }
    }
}

#[test]
fn repair_refuses_custom_roles_or_running_work_and_rolls_back_on_failure() {
    for case in [
        "account",
        "prompt",
        "provider",
        "running",
        "active",
        "elsewhere",
        "review_fail",
        "other_path",
    ] {
        let (dir, s, t, task) = fixture();
        let mut dev = s.member_by_name(&t.id, "developer").unwrap().unwrap();
        match case {
            "account" => dev.account_id = Some("custom".into()),
            "prompt" => dev.prompt.push_str(" edited"),
            "provider" => dev.provider = Provider::Codex,
            "running" => {
                s.update_runtime(&dev.id, |r| r.pid = Some(99999)).unwrap();
            }
            "active" => {
                s.update_runtime(&dev.id, |r| r.status = RunStatus::Working)
                    .unwrap();
            }
            "elsewhere" => std::fs::create_dir(&t.project_path).unwrap(),
            "other_path" => s.set_meta(super::SOURCE_KEY, "different").unwrap(),
            "review_fail" => s
                .conn()
                .execute_batch(
                    "CREATE TRIGGER reject_review BEFORE INSERT ON inbox
              BEGIN SELECT RAISE(ABORT,'fixture'); END;",
                )
                .unwrap(),
            _ => panic!(),
        }
        s.update_member(&dev).unwrap();
        assert!(repair(&s, &dir).is_err(), "{case}");
        assert_eq!(
            s.team(&t.id).unwrap().project_path,
            t.project_path,
            "{case}"
        );
        assert_eq!(s.lead(&t.id).unwrap().prompt, "original lead");
        assert_eq!(s.comments(&task.id).unwrap().len(), 1);
    }
}
