//! Development cases for automatic recall. No real model, profile or provider.
use super::*;
use crate::assistant::{ID, NAME};
use serde::Deserialize;

#[test]
fn role_check_needs_an_unambiguous_contradiction() {
    let conflict = |old: &str, query: &str| entity::conflicts(query, &Doc {
        main: old.to_owned(), extra: "Ett vykort.".to_owned(),
    });
    let route = "What did I carry from Rosendal to Backa?";
    assert!(conflict(route, "What did I carry from Backa to Rosendal?"));
    assert!(!conflict(route, "What did I carry to Backa from Rosendal?"));
    assert!(!conflict("Vad skrev jag till Mira?", "Vad skrev jag till Hanna och Mira?"));
    assert!(!conflict("Vad skrev jag inte till Mira?", "Vad skrev jag inte till Hanna?"));
    assert!(!conflict("Vem läste ”Dagen”?", "Vem läste ”Natten”?"));
    assert!(!conflict("Vad lade jag i lådan märkt ”Eko”?", "What did I put in the box marked \"Eko\"?"));
}

#[derive(Deserialize)]
struct Trial {
    sources: HashMap<String, [String; 2]>,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    id: String,
    history: Vec<String>,
    query: String,
    want: Vec<String>,
}

fn exercise(trial: &Trial, case: &Case, failed: &mut Vec<String>) {
    let (_dir, store, anton) = setup();
    let now = now_ms();
    let mut ids = HashMap::new();
    for (i, label) in case.history.iter().enumerate() {
        let [question, answer] = &trial.sources[label];
        let age = i64::try_from(case.history.len() - i).unwrap() * 4 * 3_600_000;
        for (dt, from, to, body) in [(0, USER, NAME, question), (1, NAME, USER, answer)] {
            let m = said(&store, ID, from, to, body);
            assert_eq!(store.conn().execute("UPDATE messages SET created_at=?1 WHERE id=?2",
                rusqlite::params![now - age + dt, m.id]).unwrap(), 1);
            if from == USER { ids.insert(m.id, label.as_str()); }
        }
    }
    let inbox = [Message { id: "fresh".into(), team_id: ID.into(), from: USER.into(), to: NAME.into(),
        text: case.query.clone(), created_at: now }];
    let mut want: Vec<_> = case.want.iter().map(String::as_str).collect();
    want.sort_unstable();
    // The test hook also keeps an externally configured encoder out of this test.
    // Its proposed winner is the newest question, irrespective of the expected answer.
    #[cfg(all(feature = "semantic-memory", target_os = "windows", target_arch = "x86_64"))]
    let modes = ["timeout", "newest"];
    #[cfg(not(all(feature = "semantic-memory", target_os = "windows", target_arch = "x86_64")))]
    let modes = ["words"];
    for mode in modes {
        #[cfg(all(feature = "semantic-memory", target_os = "windows", target_arch = "x86_64"))]
        {
            use crate::brain::semantic::{Failure, TEST_COMPARISON};
            let mut scores = vec![Some(0.1); case.history.len()];
            scores[0] = Some(0.98);
            TEST_COMPARISON.set(Some(Box::new(move || {
                if mode == "timeout" { Err(Failure::Timeout) } else { Ok(scores) }
            })));
        }
        let result = section(&store, &anton, &inbox, false, &Given::default());
        #[cfg(all(feature = "semantic-memory", target_os = "windows", target_arch = "x86_64"))]
        let compared = crate::brain::semantic::TEST_COMPARISON.take().is_none();
        #[cfg(not(all(feature = "semantic-memory", target_os = "windows", target_arch = "x86_64")))]
        let compared = false;
        let result = result.unwrap();
        let mut shown: Vec<_> = result.shown.iter().map(|key| {
            shown_message_id(key).and_then(|id| ids.get(id).copied()).unwrap_or("unexpected source")
        }).collect();
        let mut answers: Vec<_> = trial.sources.iter().filter_map(|(id, [_, answer])| {
            result.text.contains(answer.as_str()).then_some(id.as_str())
        }).collect();
        shown.sort_unstable();
        answers.sort_unstable();
        let ok = shown == want && answers == want && result.text.is_empty() == want.is_empty();
        println!("{} {mode} compared={compared} want={want:?} shown={shown:?} answers={answers:?}", case.id);
        if !ok { failed.push(format!("{} {mode}", case.id)); }
    }
}

// With little word overlap the comparison can be the only source of a hit.
// Simulate the same confident recommendation for both explicit labels.
#[cfg(all(feature = "semantic-memory", target_os = "windows", target_arch = "x86_64"))]
fn proposed_label(trial: &Trial, failed: &mut Vec<String>) {
    use crate::brain::semantic::TEST_COMPARISON;
    let (_dir, store, anton) = setup();
    let [question, answer] = &trial.sources["E"];
    let original = said(&store, ID, USER, NAME, question);
    said(&store, ID, NAME, USER, answer);
    for (query, expected) in [
        ("What did I put inside the wooden container marked ”Dis”?", true),
        ("Vad förvarar jag i boxen med etiketten ”Gryning”?", false),
    ] {
        let inbox = [Message { id: "fresh".into(), team_id: ID.into(), from: USER.into(), to: NAME.into(),
            text: query.into(), created_at: now_ms() }];
        TEST_COMPARISON.set(Some(Box::new(|| Ok(vec![Some(0.98)]))));
        let result = section(&store, &anton, &inbox, false, &Given::default());
        let compared = TEST_COMPARISON.take().is_none();
        let result = result.unwrap();
        let ok = if expected {
            compared && result.shown == [format!("m:{}", original.id)] && result.text.contains(answer.as_str())
        } else {
            result.shown.is_empty() && result.text.is_empty()
        };
        println!("label proposal compared={compared} expected={expected} shown={}", result.shown.len());
        if !ok { failed.push(query.to_owned()); }
    }
}

#[test]
fn automatic_recall_distinguishes_people_directions_and_labels() {
    let trial: Trial = serde_json::from_str(include_str!("entities.json")).unwrap();
    assert_eq!(trial.cases.len(), 13);
    let mut failed = Vec::new();
    for case in &trial.cases { exercise(&trial, case, &mut failed); }
    #[cfg(all(feature = "semantic-memory", target_os = "windows", target_arch = "x86_64"))]
    proposed_label(&trial, &mut failed);
    assert!(failed.is_empty(), "wrong or missing sources: {failed:?}");
}
