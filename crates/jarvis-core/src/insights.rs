//! Count local observations, never store free-form inputs in advice.
use std::{collections::BTreeMap, path::Path};

#[derive(Debug, Default)]
pub struct Report {
    pub teams: BTreeMap<String, Evidence>,
    pub lessons: BTreeMap<String, Vec<crate::lessons::Lesson>>,
    /// What the owner's corrections have taught Anton.
    pub taught: Vec<crate::brain::taught::Lesson>,
    /// Possible rules in older messages, waiting for the owner.
    pub suggested: Vec<crate::brain::taught::Lesson>,
    /// Lessons he stopped using because they did not help or nobody needed them.
    pub dropped: Vec<crate::brain::taught::Lesson>,
}

#[derive(Debug, Default)]
pub struct Evidence {
    pub shadow: crate::shadow::Shadow,
    recent_ok: usize,
    pub attempts: usize,
    pub succeeded: usize,
    pub slow: usize,
    pub returned: usize,
    pub context: usize,
    pub limited: usize,
}

impl Evidence {
    /// Successful attempts in the previous ten and the latest ten.
    pub fn comparison(&self) -> Option<(usize, usize)> {
        (self.attempts == 20).then(|| (self.succeeded - self.recent_ok, self.recent_ok))
    }

    pub fn advice(&self) -> Vec<&'static str> {
        let mut tips = Vec::new();
        if self.context >= 2 {
            tips.push("Sammanfatta delresultat och läs bara relevanta utdrag. Historiken har blivit för lång flera gånger.");
        }
        if self.limited >= 2 {
            tips.push("Kontrollera återstående kvot före större körningar. Undvik upprepade försök vid kvotstopp.");
        }
        if self.slow >= 3 {
            tips.push("Dela långa körningar i verifierbara steg och spara delresultaten.");
        }
        if self.returned >= 2 {
            tips.push("Kontrollera tidigare granskningskommentarer och kör ett regressionstest före nästa överlämning.");
        }
        tips
    }
}

pub fn read(path: &Path, now: i64) -> anyhow::Result<Report> {
    let mut report = Report::default();
    if !path.try_exists()? {
        return Ok(report);
    }
    let db =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(std::time::Duration::from_millis(100))?;
    let mut stmt=db.prepare("SELECT team_id,kind,outcome,error_kind,latency_ms,reviewer_verdict,role,provider,tier,model,effort
        FROM learn_events WHERE ts BETWEEN ?1 AND ?2 AND team_id IS NOT NULL AND
        ((kind='turn' AND outcome IN ('ok','failed','retried')) OR (kind='task' AND reviewer_verdict IS NOT NULL))
        ORDER BY ts DESC,id DESC LIMIT 2000")?;
    let mut rows = stmt.query([now - 7 * 86_400_000, now])?;
    let mut reviews = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let team: String = row.get(0)?;
        let evidence = report.teams.entry(team.clone()).or_default();
        if row.get::<_, String>(1)? == "task" {
            let count = reviews.entry(team).or_insert(0);
            if *count < 10 && row.get::<_, String>(5)? == "changes_requested" {
                evidence.returned += 1;
            }
            *count += 1;
            continue;
        }
        if let (Some(role), Some(provider), Some(tier), Some(model), Some(effort)) = (
            row.get::<_,Option<String>>(6)?, row.get::<_,Option<String>>(7)?,
            row.get::<_,Option<i64>>(8)?, row.get::<_,Option<String>>(9)?,
            row.get::<_,Option<String>>(10)?,
        ) {
            evidence.shadow.observe(&role,&provider,tier,&model,&effort,row.get::<_,String>(2)?=="ok");
        }
        if evidence.attempts >= 20 {
            continue;
        }
        evidence.attempts += 1;
        if row.get::<_, String>(2)? == "ok" {
            evidence.succeeded += 1;
            if evidence.attempts <= 10 {
                evidence.recent_ok += 1;
            }
        }
        let error = row.get::<_, Option<String>>(3)?;
        match error.as_deref() {
            // Older profiles still hold the previous code.
            Some("context_overflow" | "context_limit") => evidence.context += 1,
            Some("rate_limit") => evidence.limited += 1,
            _ => {}
        }
        if error.as_deref() == Some("timeout")
            || row
                .get::<_, Option<i64>>(4)?
                .is_some_and(|ms| ms >= 120_000)
        {
            evidence.slow += 1;
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jarvis_learning::{LearnEvent, LearnStore};

    #[test]
    fn shadow_only_compares_like_turns_and_never_changes_advice() {
        let root = tempfile::tempdir().unwrap();
        let db = root.path().join("learn.db");
        let now = jarvis_learning::now_ms();
        let mut store = LearnStore::open(&db).unwrap();
        let mut record = |team: &str, tier: i64, model: &str, effort: &str, outcome: &str| {
            store.record(&LearnEvent {
                ts: now, kind:"turn".into(), team_id:Some(team.into()),
                role:Some("lead".into()), provider:Some("codex".into()), tier:Some(tier),
                model:Some(model.into()), effort:Some(effort.into()), outcome:Some(outcome.into()),
                ..Default::default()
            }).unwrap();
        };
        for _ in 0..10 {
            record("a",1,"model-a","low","ok");
            record("a",1,"model-b","high","failed");
            record("b",1,"model-b","high","ok");
            record("a",2,"model-b","high","ok");
            record("a",1,"model-a","low","cancelled");
        }
        let report=read(&db,now).unwrap();
        let a=&report.teams["a"];
        let options=a.shadow.suggestions(crate::shadow::Version::LinUcb1);
        assert_eq!(options.len(),1);
        assert_eq!(options[0].model,"model-a");
        assert_eq!(options[0].effort,"low");
        assert_eq!(options[0].samples,10);
        assert!(a.shadow.suggestions(crate::shadow::Version::Off).is_empty());
        assert!(report.teams["b"].shadow.suggestions(crate::shadow::Version::LinUcb1).is_empty());
        assert!(a.advice().is_empty());
    }

    #[test]
    fn context_overflow_counts_real_failure_and_retry_codes() {
        let root = tempfile::tempdir().unwrap();
        let db = root.path().join("learn.db");
        let now = jarvis_learning::now_ms();
        let mut store = LearnStore::open(&db).unwrap();
        for (outcome, error) in [
            ("failed", "context_overflow"),
            ("retried", "context_overflow"),
            ("cancelled", "context_overflow"),
            ("failed", "rate_limit"),
        ] {
            store.record(&LearnEvent {
                ts: now,
                kind: jarvis_learning::KIND_TURN.into(),
                team_id: Some("fixture".into()),
                outcome: Some(outcome.into()),
                error_kind: Some(error.into()),
                ..Default::default()
            }).unwrap();
        }
        let report = read(&db, now).unwrap();
        let evidence = &report.teams["fixture"];
        assert_eq!((evidence.attempts, evidence.context, evidence.limited), (3, 2, 1));
        assert_eq!(evidence.advice().len(), 1);
    }

    #[test]
    fn insights_respect_project_age_cancellation_and_recent_recovery() {
        let root = tempfile::tempdir().unwrap();
        let db = root.path().join("learn.db");
        let now = jarvis_learning::now_ms();
        assert!(read(&db, now).unwrap().teams.is_empty());
        assert!(!db.exists());
        let mut store = LearnStore::open(&db).unwrap();
        let mut record = |team: &str, outcome: &str, ts: i64| {
            store
                .record(&LearnEvent {
                    ts,
                    kind: "turn".into(),
                    team_id: Some(team.into()),
                    outcome: Some(outcome.into()),
                    error_kind: (outcome != "ok").then(|| "context_limit".into()),
                    ..Default::default()
                })
                .unwrap();
        };
        record("a", "failed", now - 8 * 86_400_000);
        record("a", "cancelled", now);
        record("a", "retried", now);
        record("b", "failed", now);
        record("a", "failed", now);
        let report = read(&db, now).unwrap();
        let a = &report.teams["a"];
        assert_eq!((a.attempts, a.context), (2, 2));
        assert_eq!(a.advice().len(), 1);
        assert!(report.teams["b"].advice().is_empty());
        for _ in 0..20 {
            record("a", "ok", now);
        }
        let recovered = read(&db, now).unwrap();
        assert!(recovered.teams["a"].advice().is_empty());
        assert_eq!(recovered.teams["a"].succeeded, 20);
    }
}
