//! Lets the window keep what it has read of the teams where nothing changed.
use super::*;

impl Store {
    /// A new number each time a task or a used model of this team is added, changed or removed,
    /// by any program.
    pub fn work_revision(&self, team: &str) -> Result<i64> {
        Ok(self.conn.query_row("SELECT revision FROM work_revisions WHERE team_id=?1", [team], |r| r.get(0))
            .optional()?.unwrap_or(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_team_gets_a_new_revision_each_time_its_tasks_or_used_models_change() {
        let mut s = Store::open_in_memory().unwrap();
        for id in ["one", "two"] {
            let team = Team {
                id: id.into(), name: format!("Team {id}"), description: String::new(), project_path: String::new(),
                permission_mode: PermissionMode::Ask, isolate_plugins: false, created_at: now_ms(),
            };
            s.create_team(&team, &[Member::new(id, "lead", true), Member::new(id, "dev", false)]).unwrap();
        }
        s.create_task("two", "Other", "", None, "lead").unwrap();
        let two = s.work_revision("two").unwrap();
        let mut seen = vec![s.work_revision("one").unwrap()];
        let task = s.create_task("one", "Build", "", Some("dev"), "lead").unwrap();
        seen.push(s.work_revision("one").unwrap());
        s.record_turn_usage("one", "dev", "claude", "balanced", 3, "model-a", "default", 1, 1).unwrap();
        seen.push(s.work_revision("one").unwrap());
        // Neither of these changes updated_at, the number of rows or the newest one.
        s.conn().execute("UPDATE tasks SET assignee='developer' WHERE id=?1", [&task.id]).unwrap();
        seen.push(s.work_revision("one").unwrap());
        s.conn().execute("UPDATE turn_usage SET member='developer' WHERE team_id='one'", []).unwrap();
        seen.push(s.work_revision("one").unwrap());
        s.conn().execute("DELETE FROM turn_usage WHERE team_id='one'", []).unwrap();
        seen.push(s.work_revision("one").unwrap());
        s.conn().execute("DELETE FROM tasks WHERE id=?1", [&task.id]).unwrap();
        seen.push(s.work_revision("one").unwrap());
        let changes = seen.len();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), changes, "a change kept the old revision");
        assert_eq!(s.work_revision("two").unwrap(), two, "another team changed");
        s.create_task("one", "Last", "", None, "lead").unwrap();
        s.delete_team("one").unwrap();
        s.record_turn_usage("one", "dev", "claude", "balanced", 3, "model-a", "default", 1, 1).unwrap();
        let rows: i64 = s.conn().query_row("SELECT count(*) FROM work_revisions", [], |r| r.get(0)).unwrap();
        assert_eq!(rows, 1, "a removed team left its number behind");
    }
}
