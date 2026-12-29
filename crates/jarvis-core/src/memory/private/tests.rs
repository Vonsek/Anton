use super::*;
use crate::assistant;
use crate::memory as shared;
use crate::model::{new_id, PermissionMode, Team};

fn fixture() -> (tempfile::TempDir, Store, Member, Member) {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open_in_memory().unwrap();
    assistant::ensure(&mut store, dir.path()).unwrap();
    let anton = store
        .member_by_name(assistant::ID, assistant::NAME)
        .unwrap()
        .unwrap();
    let team = Team {
        id: new_id(),
        name: "Project".into(),
        description: String::new(),
        project_path: dir.path().to_string_lossy().into_owned(),
        permission_mode: PermissionMode::Ask,
        isolate_plugins: false,
        created_at: now_ms(),
    };
    let project = Member::new(&team.id, assistant::NAME, true);
    store
        .create_team(&team, std::slice::from_ref(&project))
        .unwrap();
    (dir, store, anton, project)
}

#[test]
fn private_notes_are_invisible_to_projects_shared_tools_and_legacy_readers() {
    let (_dir, store, anton, project) = fixture();
    let saved = add(&store, "ConfidentialFixture").unwrap();
    assert_eq!(saved.source, USER);
    assert!(prompt_section(&store, &anton)
        .unwrap()
        .contains(&saved.text));
    assert!(prompt_section(&store, &project).unwrap().is_empty());
    assert!(shared::is_empty(&store));
    assert!(shared::all(&store).unwrap().is_empty());
    assert!(shared::get(&store).is_empty());
    assert!(shared::why(&store, &saved.id).unwrap().is_empty());
    assert!(shared::search(&store, &saved.text).unwrap().is_empty());
    assert!(shared::prompt_section(&store, "").is_empty());
    let fts: i64 = store
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM memories_fts WHERE memories_fts MATCH ?1",
            [&saved.text],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(fts, 0);
    let legacy: i64 = store
        .conn()
        .query_row("SELECT COUNT(*) FROM memories", [], |r| r.get(0))
        .unwrap();
    assert_eq!(legacy, 0);
    assert!(!shared::forget_id(&store, &saved.id).unwrap());
    assert!(shared::remember(&store, "ConfidentialFixture", "lead").unwrap());
    assert_eq!(shared::forget(&store, "ConfidentialFixture").unwrap(), 1);
    assert_eq!(all(&store).unwrap(), [saved]);
}

#[test]
fn direct_sources_must_be_real_owner_messages_and_cannot_replay_after_forget() {
    let (_dir, store, anton, project) = fixture();
    let owner = store
        .post_display_message(assistant::ID, USER, assistant::NAME, "Keep this private")
        .unwrap();
    let community = store
        .post_display_message(assistant::ID, assistant::DISCORD, assistant::NAME, "Event")
        .unwrap();
    let foreign = store
        .post_display_message(&project.team_id, USER, &project.name, "Task")
        .unwrap();
    let response = store
        .post_display_message(assistant::ID, assistant::NAME, USER, "Response")
        .unwrap();
    let mut stale = anton.clone();
    stale.id = new_id();
    assert!(prompt_section(&store, &stale).unwrap().is_empty());
    assert!(add_from_anton(&store, &project, "Private", &owner.id, None).is_err());
    assert!(add_from_anton(&store, &stale, "Private", &owner.id, None).is_err());
    for source in ["", "missing", &community.id, &response.id, &foreign.id] {
        assert!(add_from_anton(&store, &anton, "Private", source, None).is_err());
    }
    assert!(
        all(&store).unwrap().is_empty(),
        "ordinary chat activity must not create notes"
    );
    let first = add_from_anton(&store, &anton, "Private", &owner.id, None).unwrap();
    assert_eq!(first.source_message_id, Some(owner.id.clone()));
    assert_eq!(first.source, assistant::NAME);
    assert!(prompt_section(&store, &stale).unwrap().is_empty());
    assert_eq!(
        add_from_anton(&store, &anton, "Private", &owner.id, None).unwrap(),
        first
    );
    assert_eq!(all(&store).unwrap().len(), 1);
    forget(&store, &first).unwrap();
    assert!(add_from_anton(&store, &anton, "Private", &owner.id, None).is_err());
    assert!(prompt_section(&store, &anton).unwrap().is_empty());
}

#[test]
fn anton_can_correct_what_he_just_saved_and_still_save_more_from_the_message() {
    let (_dir, store, anton, _) = fixture();
    let owner = store.post_display_message(assistant::ID, USER, assistant::NAME, "We moved to Malmo and I am off on Fridays").unwrap();
    let save = |text: &str, replaces: Option<&str>| add_from_anton(&store, &anton, text, &owner.id, replaces);
    save("We moved", None).unwrap();
    let whole = save("We moved to Malmo", Some("We moved")).unwrap();
    save("I am off on Fridays", None).unwrap();
    undo(&store, &whole.id).unwrap();
    assert!(save("moved to Malmo", None).is_err(), "the owner's Undo did not stop the message");
    let mut texts: Vec<String> = all(&store).unwrap().into_iter().map(|n| n.text).collect();
    texts.sort();
    assert_eq!(texts, ["I am off on Fridays", "We moved"]);
}

#[test]
fn direct_add_obeys_the_callers_transaction() {
    let (_dir, store, anton, _) = fixture();
    let msg = store
        .post_display_message(assistant::ID, USER, assistant::NAME, "Save this")
        .unwrap();
    let tx = rusqlite::Transaction::new_unchecked(
        store.conn(),
        rusqlite::TransactionBehavior::Immediate,
    )
    .unwrap();
    let saved = add_from_anton(&store, &anton, "Just for Anton", &msg.id, None).unwrap();
    assert_eq!(all(&store).unwrap(), [saved]);
    tx.rollback().unwrap();
    assert!(all(&store).unwrap().is_empty());
}

#[test]
fn owner_edits_retain_provenance_and_reject_stale_snapshots() {
    let (_dir, store, anton, _) = fixture();
    let owner = store
        .post_display_message(assistant::ID, USER, assistant::NAME, "Please remember")
        .unwrap();
    let note = add_from_anton(&store, &anton, "Original", &owner.id, None).unwrap();
    let pinned = pin(&store, &note, true).unwrap();
    assert!(pinned.pinned);
    assert!(forget(&store, &note).is_err());
    assert!(correct(&store, &note, "Stale edit").is_err());
    assert!(correct(&store, &pinned, "   ").is_err());
    assert!(correct(&store, &pinned, &"ö".repeat(MAX_NOTE_CHARS + 1)).is_err());
    assert_eq!(correct(&store, &pinned, "Original").unwrap(), pinned);
    let current = correct(&store, &pinned, "Corrected").unwrap();
    assert_ne!(current.id, pinned.id);
    assert_eq!(current.supersedes, Some(pinned.id.clone()));
    assert!(current.pinned);
    assert_eq!(current.source, USER);
    assert!(current.source_message_id.is_none());
    assert!(pin(&store, &pinned, false).is_err());
    assert!(add_from_anton(&store, &anton, "Original", &owner.id, None).is_err());
    assert_eq!(all(&store).unwrap(), [current.clone()]);
    let prompt = prompt_section(&store, &anton).unwrap();
    assert!(prompt.contains("Corrected"));
    assert!(!prompt.contains("Original"));
    forget(&store, &current).unwrap();
    let original: String = store
        .conn()
        .query_row(
            "SELECT source_message_id FROM anton_notes WHERE id=?1 AND active=0",
            [&pinned.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(original, owner.id);
    let inactive: i64 = store
        .conn()
        .query_row("SELECT COUNT(*) FROM anton_notes WHERE active=0", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(inactive, 2);
}

#[test]
fn failed_replacement_keeps_the_active_original() {
    let store = Store::open_in_memory().unwrap();
    let note = add(&store, "Before").unwrap();
    assert!(add(&store, "Before").is_err());
    assert!(add(&store, "").is_err());
    assert!(add(&store, &"x".repeat(MAX_NOTE_CHARS + 1)).is_err());
    store
        .conn()
        .execute_batch(
            "CREATE TRIGGER reject_new_note BEFORE INSERT ON anton_notes
         BEGIN SELECT RAISE(ABORT, 'replacement failed'); END;",
        )
        .unwrap();
    assert!(correct(&store, &note, "After").is_err());
    assert_eq!(all(&store).unwrap(), [note]);
}

#[test]
fn already_migrated_profiles_gain_an_empty_store_without_importing_shared_notes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("profile.db");
    {
        let store = Store::open(&path).unwrap();
        shared::remember(&store, "Visible to all", "lead").unwrap();
        store
            .conn()
            .execute("DROP TABLE IF EXISTS anton_notes", [])
            .unwrap();
    }
    let saved = {
        let store = Store::open(&path).unwrap();
        assert!(all(&store).unwrap().is_empty());
        add(&store, "Just for Anton").unwrap()
    };
    let store = Store::open(&path).unwrap();
    assert_eq!(all(&store).unwrap(), [saved]);
    assert_eq!(shared::all(&store).unwrap().len(), 1);
    assert!(!shared::get(&store).contains("Just for Anton"));
}

#[test]
fn private_prompt_is_bounded_even_when_notes_are_pinned() {
    let (_dir, store, anton, _) = fixture();
    for n in 0..50 {
        let row = add(&store, &format!("Reminder {n} {}", "å".repeat(300))).unwrap();
        pin(&store, &row, true).unwrap();
    }
    let prompt = prompt_section(&store, &anton).unwrap();
    assert!(prompt.chars().count() <= PROMPT_LIMIT);
    assert!(prompt.contains("Reminder 49 "));
    assert_eq!(all(&store).unwrap().len(), 50);
}
