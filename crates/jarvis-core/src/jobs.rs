//! Read reported work from the existing conversation and run ledgers.
use crate::store::Store;
use crate::{delegation, model, org, threads};
use anyhow::Result;
use rusqlite::params;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome { Right, SentBack, Failed, Corrected }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Usage { pub service: String, pub model: String, pub effort: String, pub input: i64, pub output: i64 }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    /// The message with the brief.
    pub request: String,
    pub chat: String,
    pub title: String,
    pub project: String,
    pub started: i64,
    pub worked_ms: i64,
    pub usage: Option<Vec<Usage>>,
    pub outcome: Outcome,
}

/// A late report supersedes the automatic notice that the lead did not report.
/// Keep the newest 300 measured jobs for the estimate.
pub fn finished(store: &Store) -> Result<Vec<Job>> {
    let since = model::now_ms() - 90 * 86_400_000;
    let mut briefs = store.conn().prepare_cached(
        "WITH briefs AS (
            SELECT m.id, m.team_id, m.created_at, COALESCE(l.id,r.id) AS answer,
                   LEAD(m.created_at) OVER chat AS next_start,
                   LAG(COALESCE(l.created_at,r.created_at)) OVER chat AS prior_end
            FROM messages m
            LEFT JOIN messages l ON l.id='report-'||m.id AND l.sender=?1
            LEFT JOIN messages r ON r.id='result-'||m.id AND r.sender=?1
            WHERE m.sender='@anton' AND m.created_at>=?2
            WINDOW chat AS (PARTITION BY m.team_id ORDER BY m.created_at,m.rowid)
         )
         SELECT b.id,b.team_id,b.created_at,t.name,t.description,t.project_path,
                a.created_at,a.text,a.team_id,b.next_start
         FROM briefs b JOIN messages a ON a.id=b.answer JOIN teams t ON t.id=b.team_id
         WHERE a.created_at>b.created_at
           AND (b.next_start IS NULL OR b.next_start>a.created_at+?3)
           AND (b.prior_end IS NULL OR b.created_at>b.prior_end+?3)
         ORDER BY b.created_at DESC,b.id")?;
    // A quick follow-up may be a correction. Without a verdict, leave both briefs out.
    let mut rows = briefs.query(params![delegation::RESULT, since, 3_600_000])?;
    let mut jobs = Vec::new();
    while let Some(row) = rows.next()? {
        let answer: String = row.get(7)?;
        if answer.trim().is_empty() || answer.ends_with("The thread finished without a written answer.")
            || answer.lines().nth(1).is_some_and(|line| {
                line.starts_with("The lead did not report this itself.")
                    || line.starts_with("The owner ended this request without a result.")
            })
        {
            continue;
        }
        let chat: String = row.get(1)?;
        let started: i64 = row.get(2)?;
        let ended: i64 = row.get(6)?;
        let origin: String = row.get(8)?;
        let until = row.get::<_, Option<i64>>(9)?.unwrap_or(i64::MAX);
        let rejected: bool = store.conn().query_row(
            "SELECT EXISTS(SELECT 1 FROM owner_lessons l JOIN messages m ON m.id=l.about_message_id
             WHERE l.kind='failed' AND l.ended IS NOT 'owner' AND m.created_at BETWEEN ?1 AND ?2
               AND (m.team_id=?3 OR (m.team_id=?4 AND m.created_at>=?5 AND instr(m.text,'](#'||?3||')')>0)))",
            params![started, until, chat, origin, ended], |r| r.get(0))?;
        if rejected { continue; }
        let Some((worked_ms, usage)) = measure(store, &chat, started, ended)? else { continue };
        jobs.push(Job {
            request: row.get(0)?, title: row.get(if threads::is_thread(&chat) { 4 } else { 3 })?,
            project: row.get(5)?, chat, started, worked_ms, usage, outcome: Outcome::Right,
        });
        if jobs.len() == 300 { break; }
    }
    Ok(jobs)
}

type Measurement = (i64, Option<Vec<Usage>>);

/// Count concurrent work once. Tokens belong to individual runs and cannot be prorated.
fn measure(store: &Store, chat: &str, started: i64, ended: i64) -> Result<Option<Measurement>> {
    let mut runs = store.conn().prepare_cached(
        "SELECT r.started_at,r.ended_at,r.status,u.provider,u.model,u.effort,u.input_tokens,u.output_tokens
         FROM org_runs r LEFT JOIN turn_usage u ON u.run_id=r.id AND u.team_id=r.team_id
         WHERE r.team_id=?1 AND r.started_at<?3 AND (r.ended_at IS NULL OR r.ended_at>?2)
         ORDER BY r.started_at")?;
    let mut rows = runs.query(params![chat, started, ended])?;
    let mut until = started;
    let mut worked = 0;
    let mut usage = Some(Vec::new());
    while let Some(row) = rows.next()? {
        let start: i64 = row.get(0)?;
        let Some(end) = row.get::<_, Option<i64>>(1)? else { return Ok(None) };
        if end <= start || row.get::<_, String>(2)? != org::RunLedgerStatus::Completed.as_str() {
            return Ok(None);
        }
        worked += (end.min(ended) - start.max(until)).max(0);
        until = until.max(end);
        let service: Option<String> = row.get(3)?;
        if start < started || end > ended || service.is_none() {
            usage = None;
        } else if let (Some(all), Some(service)) = (&mut usage, service) {
            all.push(Usage {
                service, model: row.get(4)?, effort: row.get(5)?, input: row.get(6)?, output: row.get(7)?,
            });
        }
    }
    Ok((worked > 0).then_some((worked, usage)))
}
