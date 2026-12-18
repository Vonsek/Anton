//! Owner-managed project notes and one-shot night assignments.
use crate::store::Store;
use anyhow::{Result, ensure};
use crate::model::{new_id, USER};
use chrono::{DateTime, Local, TimeZone};
use rusqlite::{OptionalExtension, params};

const START_WINDOW: i64 = 60 * 60 * 1000;

pub fn next_night(now: DateTime<Local>) -> Result<DateTime<Local>> {
    let today = now.date_naive();
    let start = today.and_hms_opt(23, 0, 0).unwrap();
    let local = if start > now.naive_local() { start } else {
        start.checked_add_days(chrono::Days::new(1)).ok_or_else(|| anyhow::anyhow!("Datum utanför intervallet"))?
    };
    Local.from_local_datetime(&local).single().ok_or_else(|| anyhow::anyhow!("Ogiltig lokal starttid"))
}

pub fn queue(s: &Store, team: &str, text: &str, due: i64) -> Result<()> {
    ensure!(team != crate::assistant::ID && !text.trim().is_empty() && text.chars().count() <= 4000,
        "Välj ett team och skriv ett uppdrag på högst 4 000 tecken.");
    let inserted = s.conn().execute("INSERT INTO workday(team_id,assignment,due) VALUES(?1,?2,?3)
        ON CONFLICT(team_id) DO UPDATE SET assignment=excluded.assignment,due=excluded.due
        WHERE workday.due IS NULL", params![team,text.trim(),due])?;
    ensure!(inserted == 1, "Ett uppdrag är redan köat.");
    Ok(())
}

pub fn pending(s: &Store, team: &str) -> Result<Option<(String,i64)>> {
    Ok(s.conn().query_row("SELECT assignment,due FROM workday WHERE team_id=?1 AND due IS NOT NULL",
        [team], |row| Ok((row.get(0)?,row.get(1)?))).optional()?)
}

pub fn cancel(s: &Store, team: &str, due: i64) -> Result<()> {
    let removed = s.conn().execute("UPDATE workday SET assignment=NULL,due=NULL WHERE team_id=?1 AND due=?2",
        params![team,due])?;
    ensure!(removed == 1, "Uppdraget har redan skickats eller ändrats.");
    Ok(())
}

pub(crate) fn is_due(now: i64, due: i64) -> bool {
    now >= due && now.saturating_sub(due) < START_WINDOW
}

pub fn dispatch(s: &Store, team: &str, now: i64) -> Result<bool> {
    let Some((text,due)) = pending(s, team)? else {return Ok(false)};
    if !is_due(now,due) { return Ok(false); }
    let tx = rusqlite::Transaction::new_unchecked(s.conn(), rusqlite::TransactionBehavior::Immediate)?;
    let lead = s.lead(team)?;
    if crate::monitor::anton_paused(s)? || crate::delegation::is_owner_stopped(s, team)
        || crate::control::state(s, &lead.id)? != "active"
        || matches!(s.runtime(&lead.id).status, crate::model::RunStatus::Paused | crate::model::RunStatus::Error)
        || !s.pending_inbox(&lead.id)?.is_empty() {
        return Ok(false);
    }
    let updated = tx.execute("UPDATE workday SET assignment=NULL,due=NULL,last_sent=?1
        WHERE team_id=?2 AND due=?3 AND assignment=?4", params![now,team,due,text])?;
    if updated == 0 { return Ok(false); }
    let id = new_id();
    tx.execute("INSERT INTO messages(id,team_id,sender,recipient,text,created_at) VALUES(?1,?2,?3,?4,?5,?6)",
        params![id,team,USER,lead.name,format!("Nattuppdrag\n{text}"),now])?;
    tx.execute("INSERT INTO inbox(message_id,member_id,delivered_at) VALUES(?1,?2,NULL)",params![id,lead.id])?;
    tx.commit()?;
    Ok(true)
}

pub fn notes(s: &Store, team: &str) -> Result<String> {
    Ok(s.conn().query_row("SELECT notes FROM workday WHERE team_id=?1",[team],|r| r.get(0))
        .optional()?.unwrap_or_default())
}

pub fn remember(s: &Store, team: &str, text: &str) -> Result<()> {
    ensure!(team != crate::assistant::ID && text.chars().count() <= 2000, "Max 2 000 tecken per team.");
    s.conn().execute("INSERT INTO workday(team_id,notes) VALUES(?1,?2)
        ON CONFLICT(team_id) DO UPDATE SET notes=excluded.notes",params![team,text.trim()])?;
    Ok(())
}

pub fn briefing(s: &Store, team: &str) -> Result<Option<String>> {
    let sent = s.conn().query_row("SELECT last_sent FROM workday WHERE team_id=?1 AND last_sent IS NOT NULL",
        [team],|r| r.get::<_,i64>(0)).optional()?;
    let Some(since) = sent else {return Ok(None)};
    let mut stmt = s.conn().prepare("SELECT number,title,status FROM tasks WHERE team_id=?1
        AND updated_at BETWEEN ?2 AND ?3 ORDER BY updated_at DESC LIMIT 20")?;
    let rows = stmt.query_map(params![team,since,since + 8*START_WINDOW], |r| {
        let label = crate::model::TaskStatus::parse(&r.get::<_,String>(2)?)
            .map(|s| s.label()).unwrap_or("Okänd");
        Ok(format!("#{} · {} · {}",r.get::<_,i64>(0)?,label,r.get::<_,String>(1)?))
    })?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Some(if rows.is_empty() { "Uppdrag skickat. Inga uppgifter med senaste ändring under nattpasset.".into() }
        else { rows.join("\n") }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::*;
    #[test]
    fn workday_is_scoped_once_and_expires() {
        let mut s = Store::open_in_memory().unwrap();
        let team = Team { id: new_id(), name: "test".into(), project_path: "".into(),
            description: "".into(), permission_mode: PermissionMode::Ask, isolate_plugins: false, created_at: 0 };
        let lead = Member::new(&team.id, "lead", true);
        s.create_team(&team, &[lead.clone()]).unwrap();
        let t = &team.id;
        remember(&s, t, "Run UI tests").unwrap();
        assert_eq!(notes(&s, t).unwrap(), "Run UI tests");
        assert!(notes(&s, "other").unwrap().is_empty());
        queue(&s, t, "night task", 10_000).unwrap();
        assert!(queue(&s, t, "duplicate", 10_000).is_err());
        assert!(!dispatch(&s, t, 9999).unwrap());
        crate::monitor::set_anton_paused(&s, true).unwrap();
        assert!(!dispatch(&s, t, 10_000).unwrap());
        assert!(pending(&s,t).unwrap().is_some());
        crate::monitor::set_anton_paused(&s, false).unwrap();
        assert!(dispatch(&s, t, 10_000).unwrap());
        assert!(!dispatch(&s, t, 10_001).unwrap());
        assert_eq!(s.pending_inbox(&lead.id).unwrap().len(), 1);
        queue(&s, t, "expired", 20_000).unwrap();
        assert!(!dispatch(&s, t, 20_000 + 86_400_000).unwrap());
        assert_eq!(s.pending_inbox(&lead.id).unwrap().len(), 1);
        cancel(&s, t, 20_000).unwrap();
        assert!(pending(&s, t).unwrap().is_none());
        assert!(briefing(&s,t).unwrap().unwrap().starts_with("Uppdrag skickat"));
    }
}
