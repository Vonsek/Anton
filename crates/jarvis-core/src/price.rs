//! About how long a job takes and how much of a week it uses, told before it starts. It is read
//! from finished jobs that were like it. With too few of those nothing is said.
use crate::brain::text::stems;
use crate::jobs::{self, Job, Outcome};
use crate::quota;
use crate::store::Store;
use anyhow::Result;
use std::collections::{HashMap, HashSet};

/// So many jobs are needed to say anything, and so many of the best are used.
pub const LEAST: usize = 3;
const BEST: usize = 12;
/// A wish with fewer words that carry meaning is like everything.
const WORDS: usize = 2;
/// With so many it is clear that something is asked for.
const CLEAR: usize = 4;
const WEEK_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// Under this much of a week, or so few tokens, a share cannot be read out of the limit.
const LEAST_USED: f64 = 3.0;
const LEAST_TOKENS: f64 = 100_000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Basis { Alike, Project }

#[derive(Clone, Debug, PartialEq)]
pub struct Price {
    pub basis: Basis,
    pub jobs: usize,
    /// Half of the jobs took between these, in milliseconds.
    pub time: (i64, i64),
    /// Percent of a week on one account. None when it cannot be told.
    pub week: Option<(f64, f64)>,
    /// Some of the jobs that this is read from.
    pub like: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Answer { Price(Price), TooFew, TooShort }

/// A wish and everything it took until it was right.
struct Whole { title: String, project: String, words: HashSet<String>, worked: i64, share: Option<f64> }

pub fn estimate(store: &Store, text: &str, project: Option<&str>, now: i64) -> Result<Answer> {
    let words = stems(text);
    if words.len() < WORDS { return Ok(Answer::TooShort); }
    let jobs = jobs::finished(store)?;
    let rates = rates(store, now)?;
    let brief = |id: &str| store.message(id).map(|m| m.map(|m| m.text).unwrap_or_default());
    Ok(from(whole(jobs, &rates, brief)?, &words, project))
}

/// Work that was sent back or corrected went on in the next job of the same chat. Together they are the price.
fn whole(jobs: Vec<Job>, rates: &HashMap<String, f64>, brief: impl Fn(&str) -> Result<String>) -> Result<Vec<Whole>> {
    let mut chats: HashMap<String, Vec<Job>> = HashMap::new();
    let mut order = Vec::new();
    for job in jobs {
        if !chats.contains_key(&job.chat) { order.push(job.chat.clone()); }
        chats.entry(job.chat.clone()).or_default().push(job);
    }
    let mut out = Vec::new();
    for chat in order {
        let mut all = chats.remove(&chat).unwrap_or_default();
        all.sort_by_key(|j| j.started);
        let mut goes_on = false;
        let mut done: Vec<Whole> = Vec::new();
        for job in all {
            // One service whose limit is unknown makes the whole share unknown.
            let share = job.usage.as_ref().filter(|u| !u.is_empty())
                .and_then(|u| u.iter().map(|u| Some(rates.get(&u.service)? * (u.input.max(0) + u.output.max(0)) as f64)).sum::<Option<f64>>());
            match done.last_mut().filter(|_| goes_on) {
                Some(first) => {
                    first.worked += job.worked_ms.max(0);
                    first.share = first.share.zip(share).map(|(a, b)| a + b);
                }
                None => done.push(Whole { words: stems(&format!("{} {}", job.title, brief(&job.request)?)), title: job.title, project: job.project, worked: job.worked_ms.max(0), share }),
            }
            goes_on = matches!(job.outcome, Outcome::SentBack | Outcome::Corrected);
        }
        // What is still being put right has no price yet.
        if goes_on { done.pop(); }
        out.extend(done);
    }
    out.retain(|w| w.worked > 0);
    Ok(out)
}

fn from(jobs: Vec<Whole>, words: &HashSet<String>, project: Option<&str>) -> Answer {
    let mut alike: Vec<(f64, &Whole)> = jobs.iter().filter_map(|j| {
        let both = j.words.intersection(words).count();
        let part = both as f64 / words.len().min(j.words.len()).max(1) as f64;
        (both >= WORDS && part >= 0.3).then_some((part, j))
    }).collect();
    // A short line in a project is as often a question as a job. Only jobs just like it say anything then.
    if alike.len() < LEAST && words.len() < CLEAR { return Answer::TooShort; }
    alike.sort_by(|a, b| b.0.total_cmp(&a.0));
    let (basis, chosen): (_, Vec<&Whole>) = if alike.len() >= LEAST {
        (Basis::Alike, alike.into_iter().take(BEST).map(|a| a.1).collect())
    } else {
        (Basis::Project, jobs.iter().filter(|j| project.is_some_and(|p| !p.is_empty() && p == j.project)).take(BEST).collect())
    };
    if chosen.len() < LEAST { return Answer::TooFew; }
    let shares: Vec<f64> = chosen.iter().filter_map(|j| j.share).collect();
    Answer::Price(Price {
        basis,
        jobs: chosen.len(),
        time: { let (a, b) = middle(chosen.iter().map(|j| j.worked as f64).collect()); (a as i64, b as i64) },
        week: (shares.len() >= LEAST).then(|| middle(shares)),
        like: chosen.iter().take(3).map(|j| j.title.clone()).collect(),
    })
}

/// The middle half: one very short or very long job does not decide.
fn middle(mut all: Vec<f64>) -> (f64, f64) {
    all.sort_by(f64::total_cmp);
    let at = |part: f64| {
        let place = part * (all.len() - 1) as f64;
        let (low, high) = (all[place.floor() as usize], all[place.ceil() as usize]);
        low + (high - low) * place.fract()
    };
    (at(0.25), at(0.75))
}

/// Percent of a week for one token, by service: what the week has used so far against the tokens that
/// were counted in it. Use outside Anton is in the limit but not in the count, so this is rather too high.
fn rates(store: &Store, now: i64) -> Result<HashMap<String, f64>> {
    let mut used: HashMap<&'static str, (f64, i64)> = HashMap::new();
    for q in quota::load_all(store, &store.accounts()?).into_values() {
        let Some(week) = quota::general_windows(&q).find(|w| w.label == "Veckogräns") else { continue };
        let (Some(left), Some(resets)) = (week.remaining_pct, week.resets_at_ms.filter(|&t| t > now)) else { continue };
        let entry = used.entry(q.provider.as_str()).or_insert((0.0, i64::MAX));
        entry.0 += 100.0 - f64::from(left.min(100));
        entry.1 = entry.1.min(resets - WEEK_MS);
    }
    let mut out = HashMap::new();
    for (service, (percent, since)) in used {
        let tokens: f64 = store.conn().query_row(
            "SELECT COALESCE(SUM(MAX(input_tokens,0)+MAX(output_tokens,0)),0) FROM turn_usage WHERE provider=?1 AND created_at>=?2",
            rusqlite::params![service, since], |r| r.get::<_, i64>(0))? as f64;
        if percent >= LEAST_USED && tokens >= LEAST_TOKENS { out.insert(service.to_owned(), percent / tokens); }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::Usage;

    fn job(chat: &str, title: &str, started: i64, minutes: i64, tokens: i64, outcome: Outcome) -> Job {
        Job {
            request: chat.into(), chat: chat.into(), title: title.into(), project: "R:\\spel".into(), started, worked_ms: minutes * 60_000, outcome,
            usage: (tokens > 0).then(|| vec![Usage { service: "claude".into(), model: "m".into(), effort: "high".into(), input: tokens, output: 0 }]),
        }
    }

    fn price(jobs: Vec<Job>, text: &str, project: Option<&str>) -> Answer {
        let rates = HashMap::from([("claude".to_owned(), 0.000_001)]);
        from(whole(jobs, &rates, |_| Ok(String::new())).unwrap(), &stems(text), project)
    }

    #[test]
    fn price_comes_from_jobs_alike_with_their_second_tries() {
        use Outcome::*;
        let jobs = vec![
            job("a", "Bygg hemsida åt kaféet", 1, 10, 1_000_000, Right),
            job("b", "Bygg hemsida åt frisören", 1, 20, 1_000_000, SentBack),
            job("b", "Rätta menyn", 2, 10, 2_000_000, Right),
            job("c", "Bygg hemsida åt skolan", 1, 20, 2_000_000, Right),
            job("d", "Laga nätkoden", 1, 500, 9_000_000, Right),
            // Not right yet, so nobody knows what it will take.
            job("e", "Bygg hemsida åt banken", 1, 900, 9_000_000, Corrected),
        ];
        let Answer::Price(p) = price(jobs.clone(), "Bygg en hemsida åt biblioteket", None) else { panic!() };
        assert_eq!((p.basis, p.jobs, p.time), (Basis::Alike, 3, (15 * 60_000, 25 * 60_000)));
        let (low, high) = p.week.unwrap();
        assert!((low - 1.5).abs() < 1e-6 && (high - 2.5).abs() < 1e-6, "{low} {high}");
        assert_eq!(price(jobs.clone(), "Skriv ett roligt tal till brorsans bröllop i juni", None), Answer::TooFew);
        let Answer::Price(p) = price(jobs, "Skriv ett roligt tal till brorsans bröllop i juni", Some("R:\\spel")) else { panic!() };
        assert_eq!((p.basis, p.jobs), (Basis::Project, 4));
    }

    #[test]
    fn price_says_nothing_about_the_week_when_the_use_is_unknown() {
        let jobs = (0..4).map(|i| job(&i.to_string(), "Bygg hemsida", 1, 5, i64::from(i > 1), Outcome::Right)).collect();
        let Answer::Price(p) = price(jobs, "Bygg hemsida nu", None) else { panic!() };
        assert_eq!(p.week, None);
    }

    #[test]
    fn estimate_reads_worked_time_from_three_finished_threads_without_quota() -> Result<()> {
        use crate::{assistant, delegation, model, org, threads};
        use rusqlite::params;

        const MINUTE: i64 = 60_000;
        let dir = tempfile::tempdir()?;
        let mut store = Store::open(&dir.path().join("jarvis.db"))?;
        let now = model::now_ms();
        let mut started = now - 24 * 60 * MINUTE;
        // Separate conversations leave each answer final, with no possible follow-up brief.
        for (site, minutes) in [("kaféet", 10), ("frisören", 20), ("skolan", 30)] {
            let title = format!("Bygg hemsida åt {site}");
            let chat = threads::create(&mut store, dir.path(), &title, None)?;
            let request = model::new_id();
            let message = "INSERT INTO messages(id,team_id,sender,recipient,text,created_at)
                           VALUES(?1,?2,?3,?4,?5,?6)";
            store.conn().execute(message, params![
                request, chat.id, delegation::REQUEST, assistant::NAME, title, started - MINUTE
            ])?;
            let run = org::start_run(&store, org::StartRun {
                team_id: chat.id, member: assistant::NAME.into(), task_id: None,
                provider: "claude".into(), provider_session_id: None, reason: "inbox".into(),
                head_before: None, owner_identity: None,
            })?;
            assert!(org::finish_run(&store, &run.id, org::RunLedgerStatus::Completed, Some(0), None, None, "")?);
            let ended = started + minutes * MINUTE;
            store.conn().execute("UPDATE org_runs SET started_at=?2,ended_at=?3 WHERE id=?1",
                params![run.id, started, ended])?;
            store.conn().execute(message, params![
                delegation::result_id(&request), assistant::ID, delegation::RESULT,
                assistant::NAME, "Done.", ended + MINUTE
            ])?;
            started = ended + 5 * MINUTE;
        }

        let answer = estimate(&store, "Bygg en hemsida åt biblioteket med karta och öppettider", None, now)?;
        let Answer::Price(p) = answer else { panic!("Expected an estimate from finished threads, got {answer:?}") };
        assert_eq!((p.basis, p.jobs), (Basis::Alike, 3));
        // Time waiting for the run and its report is not work.
        assert_eq!(p.time, (15 * MINUTE, 25 * MINUTE));
        assert_eq!(p.week, None);
        Ok(())
    }

    #[test]
    fn price_of_the_week_is_read_from_the_limit_and_the_count() {
        use crate::quota::{AccountQuota, QuotaWindow};
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(&dir.path().join("jarvis.db")).unwrap();
        let now = crate::model::now_ms();
        let limit = |left| quota::save(&s, &AccountQuota {
            provider: crate::model::Provider::Claude, account_id: None, plan: None, note: None, checked_at_ms: now,
            windows: vec![QuotaWindow { label: "Veckogräns".into(), remaining_pct: Some(left), resets_at_ms: Some(now + 1_000_000), status: String::new() }],
        });
        limit(80);
        assert!(rates(&s, now).unwrap().is_empty());
        s.record_turn_usage("t", "m", "claude", "smart", 2, "x", "high", 900_000, 100_000).unwrap();
        assert!((rates(&s, now).unwrap()["claude"] - 0.000_02).abs() < 1e-12);
        limit(99);
        assert!(rates(&s, now).unwrap().is_empty(), "one percent says too little");
        assert_eq!(estimate(&s, "hej", None, now).unwrap(), Answer::TooShort);
        assert_eq!(estimate(&s, "Bygg en hemsida åt kaféet med karta, meny och öppettider", None, now).unwrap(), Answer::TooFew);
    }
}
