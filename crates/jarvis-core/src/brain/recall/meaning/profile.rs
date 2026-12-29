//! Exercise the real recall path using the thread-local legacy folder and comparison
//! from reread. No environment changes, model files or provider processes.
use super::super::{section, tests::{said, setup}};
use super::*;
use crate::prefs::Prefs;

const KEY: &str = "local_semantic_memory_v1";
const ANSWER: &str = "Klockan åtta varje morgon.";

fn seed(s: &Store) {
    said(s, ID, USER, NAME, "När öppnar sporthallen?");
    said(s, ID, NAME, USER, ANSWER);
}

fn compared(s: &Store, anton: &Member) -> bool {
    let inbox = [Message {
        id: "new".into(), team_id: ID.into(), from: USER.into(), to: NAME.into(),
        text: "När öppnar sporthallen under påsklovet för skolklasser, motionsgrupper och simlektioner?".into(),
        created_at: crate::model::now_ms(),
    }];
    semantic::TEST_COMPARISON.set(Some(Box::new(|| Err(semantic::Failure::Timeout))));
    let recalled = section(s, anton, &inbox, false, &Given::default()).unwrap();
    let attempted = semantic::TEST_COMPARISON.take().is_none();
    assert!(recalled.text.contains(ANSWER), "ordinary word recall must still work");
    attempted
}

#[test]
fn explicit_off_overrides_the_legacy_folder_only_in_that_profile_after_reopen() {
    let (_first, s, anton) = setup();
    let (_second, other, another) = setup();
    seed(&s);
    seed(&other);
    assert!(compared(&s, &anton), "the unset profile should honor the legacy folder");
    let path = s.path().to_owned();
    s.set_meta(KEY, "off").unwrap();
    Prefs::change(&s, |prefs| prefs.pc_watch = !prefs.pc_watch).unwrap();
    drop(s);

    let reopened = Store::open(&path).unwrap();
    assert!(!compared(&reopened, &anton), "Off reached the encoder");
    assert!(compared(&other, &another), "the other profile lost its legacy folder");
    assert!(other.read_meta(KEY).unwrap().is_none());
}

#[test]
fn a_removed_local_model_does_not_redirect_to_the_legacy_folder() {
    let (dir, s, anton) = setup();
    seed(&s);
    let folder = dir.path().join("modell åäö");
    std::fs::create_dir(&folder).unwrap();
    s.set_meta(KEY, folder.to_str().unwrap()).unwrap();
    std::fs::remove_dir(&folder).unwrap();
    assert!(!compared(&s, &anton), "missing model reached the encoder");
    assert_eq!(s.read_meta(KEY).unwrap().as_deref(), folder.to_str());
}

#[test]
fn invalid_or_unreadable_local_settings_do_not_authorize_the_legacy_folder() {
    let (_dir, s, anton) = setup();
    seed(&s);
    for raw in ["", "relative/path", r"\\server\share\model"] {
        s.set_meta(KEY, raw).unwrap();
        assert!(!compared(&s, &anton), "invalid setting reached the encoder");
    }
    s.conn().execute("UPDATE meta SET value=x'ff' WHERE key=?1", [KEY]).unwrap();
    assert!(s.read_meta(KEY).is_err());
    assert!(!compared(&s, &anton), "read failure reached the encoder");
}

#[test]
fn unreadable_or_disabled_project_advice_never_dispatches_a_comparison() {
    let (_dir, s, anton) = setup();
    seed(&s);
    assert!(compared(&s, &anton));
    for raw in [r#"{"project_advice":false}"#, r#"{"project_advice":"bad"}"#, "bad"] {
        s.set_meta("prefs", raw).unwrap();
        assert!(!compared(&s, &anton), "project advice did not permit a comparison");
    }
}
