//! Same user-facing path with and without the local encoder. These manual cases
//! need the separately obtained model to reach the retrieval target. No network.
use super::{recall, Message, Store, USER};
use crate::assistant::{self, ID, NAME};
use crate::model::now_ms;
use std::time::Instant;

#[derive(serde::Deserialize)]
struct Corpus {
    /// Original question, recorded answer, and a fresh paraphrase.
    entries: Vec<[String; 3]>,
    unrelated: Vec<String>,
}

fn evaluate(development: bool) {
    let corpus: Corpus = serde_json::from_str(include_str!("meaning.json")).unwrap();
    assert_eq!((corpus.entries.len(), corpus.unrelated.len()), (32, 12));
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("meaning.db")).unwrap();
    assistant::ensure(&mut store, dir.path()).unwrap();
    let member = store.member_by_name(ID, NAME).unwrap().unwrap();
    let now = now_ms();
    let mut keys = Vec::new();
    for (i, [request, answer, _]) in corpus.entries.iter().enumerate() {
        let age = i64::try_from(corpus.entries.len() - i).unwrap() * 3 * 3_600_000;
        for (dt, from, to, text) in [(0, USER, NAME, request), (1, NAME, USER, answer)] {
            let m = store.post_display_message(ID, from, to, text).unwrap();
            store.conn().execute("UPDATE messages SET created_at=?1 WHERE id=?2",
                rusqlite::params![now - age + dt, m.id]).unwrap();
            if from == USER { keys.push(m.id); }
        }
    }

    let (targets, distractors) = if development { (0..8, 0..4) } else { (8..32, 4..12) };
    let (mut correct, mut extra, mut quiet) = (0, 0, 0);
    let mut times = Vec::new();
    for (goal, query) in targets.clone().map(|i| (Some(i), &corpus.entries[i][2]))
        .chain(distractors.clone().map(|i| (None, &corpus.unrelated[i]))) {
        let ask = Message { id: "fresh".into(), team_id: ID.into(), from: USER.into(), to: NAME.into(),
            text: query.clone(), created_at: now };
        let start = Instant::now();
        let section = recall::section(&store, &member, &[ask], false, &Default::default()).unwrap();
        times.push(start.elapsed().as_micros());
        let shown: Vec<usize> = section.shown.iter().map(|key| {
            let id = recall::shown_message_id(key).expect("only original exchanges");
            keys.iter().position(|k| k == id).unwrap()
        }).collect();
        let hit = goal.is_some_and(|i| shown.contains(&i) && section.text.contains(&corpus.entries[i][1]));
        correct += usize::from(hit);
        extra += shown.len() - usize::from(hit);
        quiet += usize::from(goal.is_none() && section.text.is_empty());
        println!("MEANING query={} target={goal:?} hit={hit} shown={shown:?}", times.len());
    }
    let cold = times.remove(0);
    times.sort_unstable();
    println!("MEANING TOTAL dev={development} hits={correct}/{} extra={extra} quiet={quiet}/{} first_us={cold} warm_median_us={} max_us={}",
        targets.len(), distractors.len(), times[times.len()/2], times.last().unwrap());
    assert!(correct >= targets.len()/2, "at least half the paraphrases must recover the actual answer");
    assert_eq!(quiet, distractors.len(), "unrelated requests must stay quiet");
    assert_eq!(extra, 0, "a second unrelated message isn't a success");
}

#[test]
#[ignore = "manual comparison with pinned local model files"]
fn paraphrases_development() { evaluate(true); }

#[test]
#[ignore = "manual comparison with pinned local model files"]
fn paraphrases_evaluation() { evaluate(false); }
