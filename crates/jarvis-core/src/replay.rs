//! A finished job as a short film: what was asked, what was done, and what came out of it.
//! It is read from the messages and the log, so nothing is kept for its sake. As in `turn`, a step
//! is a kind and at most a file name. Commands and addresses stay in the log.
use crate::model::{LogKind, USER};
use crate::store::Store;
use crate::turn::{describe, What, STARTED};
use anyhow::Result;
use rusqlite::params;
use std::collections::HashSet;

/// The most rounds and the most pictures of work in one film.
const ROUNDS: usize = 5;
const WORK: usize = 14;
/// Names shown with one picture.
const NAMES: usize = 3;
// ponytail: a job with a longer log begins at the first row that is read.
const ROWS: i64 = 20_000;
const MESSAGES: i64 = 1_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shot {
    Ask { text: String, at: i64 },
    /// Steps of the same kind in a row.
    Work { what: What, names: Vec<String>, count: usize, failed: bool, at: i64, took: i64 },
    Answer { text: String, at: i64 },
}

impl Shot {
    pub fn at(&self) -> i64 {
        match self { Shot::Ask { at, .. } | Shot::Work { at, .. } | Shot::Answer { at, .. } => *at }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Film {
    pub shots: Vec<Shot>,
    /// How long somebody worked. The time between the turns is not counted.
    pub worked: i64,
    pub steps: usize,
    pub files: usize,
    pub tests: usize,
}

#[derive(Default)]
struct Round { ask: Option<Shot>, work: Vec<Shot>, answer: Option<Shot> }

/// The film of a conversation, or none when nothing has been both asked and answered.
pub fn film(store: &Store, team: &str) -> Result<Option<Film>> {
    let mut query = store.conn().prepare_cached(
        "SELECT sender,recipient,text,created_at FROM (SELECT rowid AS n,sender,recipient,text,created_at FROM messages WHERE team_id=?1
         AND (recipient='user' OR sender IN ('user','discord','@anton')) ORDER BY created_at DESC,rowid DESC LIMIT ?2) ORDER BY created_at,n")?;
    let mut rounds: Vec<Round> = Vec::new();
    let mut rows = query.query(params![team, MESSAGES])?;
    while let Some(row) = rows.next()? {
        let (from, to, text, at): (String, String, String, i64) = (row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?);
        if to != USER {
            match rounds.last_mut() {
                // Two messages before an answer are one wish.
                Some(Round { ask: Some(Shot::Ask { text: asked, .. }), answer: None, .. }) => { asked.push('\n'); asked.push_str(&text); }
                _ => rounds.push(Round { ask: Some(Shot::Ask { text, at }), ..Default::default() }),
            }
        } else if from != USER {
            // The last thing that was said is the answer.
            if let Some(round) = rounds.last_mut() { round.answer = Some(Shot::Answer { text, at }); }
        }
    }
    let mut film = Film::default();
    let mut files = HashSet::new();
    let mut query = store.conn().prepare_cached(
        "SELECT kind,text,created_at FROM (SELECT id,kind,substr(text,1,400) AS text,created_at FROM logs WHERE team_id=?1 ORDER BY id DESC LIMIT ?2) ORDER BY id")?;
    let mut rows = query.query(params![team, ROWS])?;
    let (mut began, mut last): (Option<i64>, i64) = (None, 0);
    while let Some(row) = rows.next()? {
        let (kind, text, at): (String, String, i64) = (row.get(0)?, row.get(1)?, row.get(2)?);
        let kind = LogKind::parse(&kind);
        if kind == LogKind::System && text.starts_with(STARTED) {
            if let Some(began) = began.replace(at) { film.worked += (last - began).max(0); }
        }
        last = at;
        let starts: Vec<i64> = rounds.iter().map(|r| r.ask.as_ref().map_or(0, Shot::at)).collect();
        // The work belongs to the latest wish before it.
        let Some(place) = starts.partition_point(|&s| s <= at).checked_sub(1) else { continue };
        let work = &mut rounds[place].work;
        match kind {
            LogKind::Tool => {
                let (step, name) = describe(&text);
                film.steps += 1;
                film.tests += usize::from(step == What::Test);
                if step == What::Edit { files.extend(name.clone()); }
                let name = name.filter(|_| matches!(step, What::Read | What::Edit));
                match work.last_mut() {
                    Some(Shot::Work { what, names, count, failed, at: from, took }) if *what == step => {
                        *count += 1;
                        *took = at - *from;
                        *failed = false;
                        if let Some(name) = name { if names.len() < NAMES && !names.contains(&name) { names.push(name); } }
                    }
                    _ => work.push(Shot::Work { what: step, names: name.into_iter().collect(), count: 1, failed: false, at, took: 0 }),
                }
            }
            LogKind::Error | LogKind::ToolResult => if let Some(Shot::Work { failed, at: from, took, .. }) = work.last_mut() {
                *failed = kind == LogKind::Error;
                *took = at - *from;
            },
            _ => {}
        }
    }
    if let Some(began) = began { film.worked += (last - began).max(0); }
    film.files = files.len();
    rounds.retain(|r| r.answer.is_some());
    if rounds.is_empty() || film.steps == 0 { return Ok(None); }
    // How it began and how it ended say the most about a long job.
    if rounds.len() > ROUNDS { rounds.drain(2..rounds.len() - (ROUNDS - 2)); }
    let each = (WORK / rounds.len()).max(3);
    for round in rounds {
        film.shots.extend(round.ask);
        film.shots.extend(shorten(round.work, each));
        film.shots.extend(round.answer);
    }
    Ok(Some(film))
}

/// Keeps the pictures that say the most: changes and tests first, then what took the longest.
fn shorten(work: Vec<Shot>, most: usize) -> Vec<Shot> {
    let mut order: Vec<usize> = (0..work.len()).collect();
    let weight = |i: &usize| match &work[*i] {
        Shot::Work { what: What::Edit | What::Test | What::Build, took, .. } => (1, *took),
        Shot::Work { took, .. } => (0, *took),
        _ => (0, 0),
    };
    order.sort_by_key(|i| std::cmp::Reverse(weight(i)));
    let keep: HashSet<usize> = order.into_iter().take(most).collect();
    let mut out: Vec<Shot> = Vec::new();
    for (_, shot) in work.into_iter().enumerate().filter(|(i, _)| keep.contains(i)) {
        // Two of a kind can meet when what stood between them is gone.
        if let (Some(Shot::Work { what: a, names, count, failed, took, .. }), Shot::Work { what: b, names: more, count: n, failed: f, took: t, .. }) = (out.last_mut(), &shot) {
            if a == b {
                *count += n;
                *took += t;
                *failed = *f;
                for name in more { if names.len() < NAMES && !names.contains(name) { names.push(name.clone()); } }
                continue;
            }
        }
        out.push(shot);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &Store, table: &str, ms: i64) {
        s.conn().execute(&format!("UPDATE {table} SET created_at=?1 WHERE rowid=(SELECT max(rowid) FROM {table})"), [ms]).unwrap();
    }

    #[test]
    fn replay_tells_a_job_from_wish_to_answer() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Store::open(&dir.path().join("jarvis.db")).unwrap();
        crate::assistant::ensure(&mut s, dir.path()).unwrap();
        let id = crate::threads::create(&mut s, dir.path(), "Kafé", None).unwrap().id;
        let who = s.members(&id).unwrap()[0].name.clone();
        assert_eq!(film(&s, &id).unwrap(), None);
        let say = |from: &str, to: &str, text: &str, ms| { s.post_display_message(&id, from, to, text).unwrap(); at(&s, "messages", ms); };
        let log = |kind, text: &str, ms| { s.add_log(&id, &who, kind, text).unwrap(); at(&s, "logs", ms); };
        say(USER, &who, "Bygg en sida", 1_000);
        say(USER, &who, "med meny", 1_500);
        log(LogKind::System, "Ny tur, meddelanden från user", 2_000);
        for (i, name) in ["a.css", "b.css", "a.css", "c.css", "d.css"].iter().enumerate() {
            log(LogKind::Tool, &format!("Edit: R:\\x\\{name}"), 3_000 + i as i64 * 1_000);
            log(LogKind::ToolResult, "ok", 3_500 + i as i64 * 1_000);
        }
        log(LogKind::Tool, "Bash: npm test -- hemligt", 9_000);
        log(LogKind::Error, "1 failed", 12_000);
        say(&who, USER, "Halvvägs", 12_100);
        say(&who, USER, "Sidan är klar", 12_500);
        // The night between two turns is not work.
        say(USER, &who, "Tack, visa", 90_000_000);
        log(LogKind::System, "Ny tur, meddelanden från user", 90_001_000);
        log(LogKind::Tool, "Read: R:\\x\\a.css", 90_002_000);
        log(LogKind::ToolResult, "ok", 90_003_000);
        say(&who, USER, "Här", 90_004_000);
        say(USER, &who, "En fråga till", 90_005_000);
        let f = film(&s, &id).unwrap().unwrap();
        assert_eq!((f.worked, f.steps, f.files, f.tests), (12_000, 7, 4, 1));
        assert_eq!(f.shots, [
            Shot::Ask { text: "Bygg en sida\nmed meny".into(), at: 1_000 },
            Shot::Work { what: What::Edit, names: vec!["a.css".into(), "b.css".into(), "c.css".into()], count: 5, failed: false, at: 3_000, took: 4_500 },
            Shot::Work { what: What::Test, names: vec![], count: 1, failed: true, at: 9_000, took: 3_000 },
            Shot::Answer { text: "Sidan är klar".into(), at: 12_500 },
            Shot::Ask { text: "Tack, visa".into(), at: 90_000_000 },
            Shot::Work { what: What::Read, names: vec!["a.css".into()], count: 1, failed: false, at: 90_002_000, took: 1_000 },
            Shot::Answer { text: "Här".into(), at: 90_004_000 },
        ]);
    }

    #[test]
    fn replay_keeps_changes_and_tests_when_a_job_was_long() {
        let shot = |what, took| Shot::Work { what, names: vec![], count: 1, failed: false, at: 0, took };
        let kept = shorten(vec![shot(What::Read, 9), shot(What::Edit, 1), shot(What::Search, 5), shot(What::Edit, 2), shot(What::Test, 1)], 3);
        assert_eq!(kept, [Shot::Work { what: What::Edit, names: vec![], count: 2, failed: false, at: 0, took: 3 }, shot(What::Test, 1)]);
    }
}
