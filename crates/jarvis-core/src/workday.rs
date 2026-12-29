//! Owner-managed project notes. The night assignments that were here are in `night`.
use crate::store::Store;
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension, params};

/// How a message began that the owner left for the night in an earlier version.
pub(crate) const ORDER: &str = "Nattuppdrag\n";

pub fn notes(s: &Store, team: &str) -> Result<String> {
    Ok(s.conn().query_row("SELECT notes FROM workday WHERE team_id=?1",[team],|r| r.get(0))
        .optional()?.unwrap_or_default())
}

pub fn remember(s: &Store, team: &str, text: &str) -> Result<()> {
    ensure!(!crate::assistant::is_direct(team) && text.chars().count() <= 2000, "Max 2 000 tecken per team.");
    s.conn().execute("INSERT INTO workday(team_id,notes) VALUES(?1,?2)
        ON CONFLICT(team_id) DO UPDATE SET notes=excluded.notes",params![team,text.trim()])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::*;

    #[test]
    fn notes_belong_to_one_team() {
        let mut s = Store::open_in_memory().unwrap();
        let team = Team { id: new_id(), name: "test".into(), project_path: "".into(),
            description: "".into(), permission_mode: PermissionMode::Ask, isolate_plugins: false, created_at: 0 };
        s.create_team(&team, &[Member::new(&team.id, "lead", true)]).unwrap();
        remember(&s, &team.id, "Run UI tests").unwrap();
        assert_eq!(notes(&s, &team.id).unwrap(), "Run UI tests");
        assert!(notes(&s, "other").unwrap().is_empty());
    }
}
