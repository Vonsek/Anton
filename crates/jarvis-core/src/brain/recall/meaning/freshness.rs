use super::*;
use super::super::{render, tests::{said, setup}, Access, Section};

const QUERY: &str = "När öppnar sporthallen på söndag?";
const ANSWER: &str = "Strax efter frukost.";

enum Forget { BeforeReview, DuringComparison, Never }

fn review(when: Forget, reply: Result<Vec<Option<f32>>, semantic::Failure>) -> Section {
    let (dir, s, anton) = setup();
    let request = said(&s, ID, USER, NAME, "När öppnar sporthallen på lördag?");
    let answer = said(&s, ID, NAME, USER, ANSWER);
    let writer = Store::open(s.path()).unwrap();
    let team = s.team(ID).unwrap();
    let check = Check { folder: dir.path().to_owned(), version: s.data_version(), query: QUERY.into() };
    assert!(check.version > 0);
    let reader = Reader {
        member: &anton, access: Access::of(&s, &anton), all: std::slice::from_ref(&team),
        skip: &Default::default(), resuming: false, refused: false, handed_out: Default::default(),
    };
    let mut hits = vec![exchange(&s, &anton, &request.id, &[&answer.id], "main", 1.1).unwrap().unwrap()];
    assert!(eligible(&hits, QUERY));
    let pair = Pair { request: request.id.clone(), answer: answer.id };
    let forget = move || {
        writer.conn().execute("INSERT INTO owner_lesson_messages(message_id,lesson_id,forgotten) VALUES(?1,'',1)",
            [&request.id]).unwrap();
    };
    let expect_error = reply.is_err();
    match when {
        Forget::BeforeReview => forget(),
        Forget::DuringComparison => semantic::TEST_COMPARISON.set(Some(Box::new(move || { forget(); reply }))),
        Forget::Never => semantic::TEST_COMPARISON.set(Some(Box::new(move || reply))),
    }
    let result = check.review(&s, &reader, &team, vec![pair], &Given::default(), &mut hits);
    assert!(semantic::TEST_COMPARISON.take().is_none(), "comparison was skipped");
    assert_eq!(result.is_err(), expect_error);
    render(&hits, QUERY)
}

fn assert_abstained(section: Section) {
    assert!(section.text.is_empty(), "reused a forgotten answer: {}", section.text);
    assert!(section.shown.is_empty(), "recorded a forgotten answer as shown");
}

#[test]
fn forget_before_review_discards_the_word_hit() {
    assert_abstained(review(Forget::BeforeReview, Ok(vec![Some(0.9)])));
}

#[test]
fn forget_during_comparison_discards_the_word_hit() {
    assert_abstained(review(Forget::DuringComparison, Ok(vec![Some(0.9)])));
}

#[test]
fn forget_during_timeout_discards_the_word_hit() {
    assert_abstained(review(Forget::DuringComparison, Err(semantic::Failure::Timeout)));
}

#[test]
fn timeout_with_unchanged_sources_keeps_the_word_hit() {
    let section = review(Forget::Never, Err(semantic::Failure::Timeout));
    assert!(section.text.contains(ANSWER));
    assert_eq!(section.shown.len(), 1);
}

#[test]
fn winner_read_error_keeps_the_word_hit() {
    let (dir, s, anton) = setup();
    let request = said(&s, ID, USER, NAME, "När öppnar sporthallen på lördag?");
    let answer = said(&s, ID, NAME, USER, ANSWER);
    let other = said(&s, ID, USER, NAME, "When does the sports hall open on Sunday?");
    let reply = said(&s, ID, NAME, USER, "At eleven.");
    let team = s.team(ID).unwrap();
    let reader = Reader {
        member: &anton, access: Access::of(&s, &anton), all: std::slice::from_ref(&team),
        skip: &Default::default(), resuming: false, refused: false, handed_out: Default::default(),
    };
    let mut hits = vec![exchange(&s, &anton, &request.id, &[&answer.id], "main", 1.1).unwrap().unwrap()];
    let original = render(&hits, QUERY);
    assert!(original.text.contains(ANSWER));
    let pairs = vec![
        Pair { request: request.id, answer: answer.id },
        Pair { request: other.id, answer: reply.id },
    ];
    // Break only the index read in current(). The comparison can still see both pairs.
    s.conn().execute_batch("CREATE TEMP TABLE quick_replies(message_id TEXT)").unwrap();
    let version = s.data_version();
    let check = Check { folder: dir.path().to_owned(), version, query: QUERY.into() };
    semantic::TEST_COMPARISON.set(Some(Box::new(|| Ok(vec![Some(0.5), Some(0.9)]))));
    let error = check.review(&s, &reader, &team, pairs, &Given::default(), &mut hits).unwrap_err();
    assert!(error.to_string().contains("reply"), "{error:#}");
    assert_eq!(s.data_version(), version);
    let result = render(&hits, QUERY);
    assert_eq!(result.text, original.text);
    assert_eq!(result.shown, original.shown);
}
