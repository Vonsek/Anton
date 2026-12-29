use super::*;
use super::super::{section, tests::{said, setup}, Section};

thread_local! {
    static OPT_OUT_DURING_LOOKUP: std::cell::Cell<Option<Store>> = const { std::cell::Cell::new(None) };
}

// Keep the injected comparison local to this test thread. No model files or
// process-wide environment changes are needed to exercise section -> choose.
pub(super) fn folder(s: &Store) -> Option<PathBuf> {
    if let Some(compare) = semantic::TEST_COMPARISON.take() {
        semantic::TEST_COMPARISON.set(Some(compare));
        // The profile had no override when the legacy lookup began.
        if let Some(writer) = OPT_OUT_DURING_LOOKUP.take() {
            writer.set_meta("local_semantic_memory_v1", "off").unwrap();
        }
        return Some(s.path().parent()?.to_owned());
    }
    None
}

enum Write { Background, Forget }

fn during_comparison(change: Write, reply: Result<Vec<Option<f32>>, semantic::Failure>) -> (Section, Section) {
    let (_dir, s, anton) = setup();
    let request = said(&s, ID, USER, NAME, "När öppnar sporthallen?");
    let answer = said(&s, ID, NAME, USER, "Klockan åtta varje morgon.");
    let writer = Store::open(s.path()).unwrap();
    // Two shared words are enough for a word hit, but the additional details
    // also make this question eligible for a second look.
    let inbox = [Message {
        id: "new".into(), team_id: ID.into(), from: USER.into(), to: NAME.into(),
        text: "När öppnar sporthallen under påsklovet för skolklasser, motionsgrupper och simlektioner?".into(),
        created_at: crate::model::now_ms(),
    }];
    let recall = || section(&s, &anton, &inbox, false, &Given::default()).unwrap();
    semantic::TEST_COMPARISON.set(Some(Box::new(|| Err(semantic::Failure::Timeout))));
    let ordinary = recall();
    assert!(semantic::TEST_COMPARISON.take().is_none(), "comparison was skipped");
    assert!(ordinary.text.contains(&answer.text));
    assert_eq!(ordinary.shown, [format!("m:{}", request.id)]);

    let before = s.data_version();
    semantic::TEST_COMPARISON.set(Some(Box::new(move || {
        match change {
            Write::Background => writer.set_meta("test:heartbeat", "1").unwrap(),
            Write::Forget => {
                writer.conn().execute("INSERT INTO owner_lesson_messages(message_id,lesson_id,forgotten) VALUES(?1,'',1)",
                    [&request.id]).unwrap();
            }
        }
        semantic::TEST_COMPARISON.set(Some(Box::new(|| panic!("retried the encoder"))));
        reply
    })));
    let observed = recall();
    assert!(semantic::TEST_COMPARISON.take().is_some());
    assert_ne!(before, s.data_version(), "other connection did not commit during comparison");
    (ordinary, observed)
}

#[test]
fn background_commit_preserves_the_word_hit_on_the_same_turn() {
    for reply in [Ok(vec![Some(0.9)]), Err(semantic::Failure::Timeout)] {
        let (ordinary, observed) = during_comparison(Write::Background, reply);
        assert_eq!(observed.text, ordinary.text);
        assert_eq!(observed.shown, ordinary.shown);
    }
}

#[test]
fn concurrent_forget_removes_the_word_hit_on_the_same_turn() {
    for reply in [Ok(vec![Some(0.9)]), Err(semantic::Failure::Timeout)] {
        let (_, observed) = during_comparison(Write::Forget, reply);
        assert!(observed.text.is_empty());
        assert!(observed.shown.is_empty());
    }
}

#[test]
fn opt_out_during_folder_lookup_stops_dispatch_and_keeps_word_recall() {
    let (_dir, s, anton) = setup();
    let request = said(&s, ID, USER, NAME, "När öppnar sporthallen?");
    let answer = said(&s, ID, NAME, USER, "Klockan åtta varje morgon.");
    let writer = Store::open(s.path()).unwrap();
    let inbox = [Message {
        id: "new".into(), team_id: ID.into(), from: USER.into(), to: NAME.into(),
        text: "När öppnar sporthallen under påsklovet för skolklasser, motionsgrupper och simlektioner?".into(),
        created_at: crate::model::now_ms(),
    }];
    let recall = || {
        semantic::TEST_COMPARISON.set(Some(Box::new(|| Err(semantic::Failure::Timeout))));
        let hits = section(&s, &anton, &inbox, false, &Given::default()).unwrap();
        (hits, semantic::TEST_COMPARISON.take().is_none())
    };
    let (ordinary, compared) = recall();
    assert!(compared, "the baseline must reach the comparison boundary");
    assert!(ordinary.text.contains(&answer.text));
    assert_eq!(ordinary.shown, [format!("m:{}", request.id)]);

    let before = s.data_version();
    OPT_OUT_DURING_LOOKUP.set(Some(writer));
    let (current, compared) = recall();
    assert!(OPT_OUT_DURING_LOOKUP.take().is_none(), "legacy lookup was skipped");
    assert_ne!(before, s.data_version());
    assert_eq!(s.read_meta("local_semantic_memory_v1").unwrap().as_deref(), Some("off"));
    assert!(!compared, "the encoder received questions after the owner opted out");
    assert_eq!(current.text, ordinary.text);
    assert_eq!(current.shown, ordinary.shown);
}
