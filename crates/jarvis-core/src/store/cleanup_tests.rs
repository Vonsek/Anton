use super::*;

fn team(s: &mut Store, id: &str) -> Member {
    let lead = Member::new(id, "lead", true);
    let team = Team {
        id: id.into(), name: format!("Team {id}"), description: String::new(), project_path: String::new(),
        permission_mode: PermissionMode::Ask, isolate_plugins: false, created_at: now_ms(),
    };
    s.create_team(&team, std::slice::from_ref(&lead)).unwrap();
    lead
}

fn count(s: &Store, sql: &str) -> i64 {
    s.conn().query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn a_deleted_team_leaves_no_rows_and_a_failure_leaves_all_of_them() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Store::open(&dir.path().join("jarvis.db")).unwrap();
    // One id is the start of the other.
    for id in ["team-1", "team-10"] {
        let lead = team(&mut s, id);
        s.add_log(id, "lead", LogKind::System, "text").unwrap();
        s.set_meta(&format!("project_rights:{id}"), "{}").unwrap();
        s.set_meta(&format!("route:{id}:abc"), "x").unwrap();
        s.set_meta(&format!("interrupted:{}", lead.id), "[]").unwrap();
        s.conn().execute("INSERT INTO org_runs(id,team_id,member,provider,reason,status,started_at) VALUES(?1,?1,'lead','claude','inbox','completed',1)", [id]).unwrap();
        s.conn().execute("INSERT INTO org_events(event_id,event_type,team_id,actor,payload_json,created_at) VALUES(?1,'x',?1,'lead','{}',1)", [id]).unwrap();
    }
    s.set_meta("project_folder", "kept").unwrap();
    let rows = "SELECT (SELECT count(*) FROM logs)+(SELECT count(*) FROM org_runs)+(SELECT count(*) FROM org_events)
        +(SELECT count(*) FROM teams WHERE id LIKE 'team-1%')
        +(SELECT count(*) FROM meta WHERE key LIKE 'project_rights:%' OR key LIKE 'route:%' OR key LIKE 'interrupted:%')";
    let all = count(&s, rows);
    s.conn().execute_batch("CREATE TEMP TRIGGER stop BEFORE DELETE ON teams BEGIN SELECT RAISE(ABORT,'no'); END").unwrap();
    assert!(s.delete_team("team-1").is_err());
    assert_eq!(count(&s, rows), all, "half of the team was deleted");
    s.conn().execute_batch("DROP TRIGGER stop").unwrap();
    s.delete_team("team-1").unwrap();
    assert_eq!(count(&s, rows) * 2, all, "rows were left behind, or taken from the other team");
    assert!(s.get_meta("project_rights:team-10").is_some());
    assert_eq!(s.get_meta("project_folder").as_deref(), Some("kept"));
}

#[test]
fn a_removal_that_was_cut_off_shows_no_project_and_is_finished_later() {
    let mut s = Store::open_in_memory().unwrap();
    for id in ["team-1", "team-10"] {
        team(&mut s, id);
        s.add_log(id, "lead", LogKind::System, "text").unwrap();
    }
    s.conn().execute_batch("CREATE TEMP TRIGGER stop BEFORE DELETE ON logs BEGIN SELECT RAISE(ABORT,'no'); END").unwrap();
    s.delete_team("team-1").unwrap();
    assert_eq!(s.teams().unwrap().iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["team-10"]);
    assert_eq!(count(&s, "SELECT count(*) FROM logs"), 2);
    s.conn().execute_batch("DROP TRIGGER stop").unwrap();
    s.finish_removals().unwrap();
    assert_eq!(count(&s, "SELECT count(*) FROM logs WHERE team_id='team-10'"), 1);
    assert_eq!(count(&s, "SELECT count(*) FROM logs"), 1);
    assert_eq!(count(&s, "SELECT count(*) FROM meta WHERE key LIKE 'logs_to_remove%'"), 0);
}

#[test]
fn a_chat_gets_a_new_revision_each_time_its_messages_change() {
    let mut s = Store::open_in_memory().unwrap();
    team(&mut s, "one");
    team(&mut s, "two");
    s.send_message("two", "user", "lead", "Other").unwrap();
    let two = s.chat_revision("two").unwrap();
    let mut seen = vec![s.chat_revision("one").unwrap()];
    let first = s.send_message("one", "user", "lead", "First").unwrap();
    seen.push(s.chat_revision("one").unwrap());
    // The policy of the outer statement also applies inside a trigger.
    s.conn().execute("INSERT OR IGNORE INTO messages VALUES('m','one','lead','user','Second',1)", []).unwrap();
    seen.push(s.chat_revision("one").unwrap());
    s.edit_user_message("one", &first.id, "First", "Edited").unwrap();
    seen.push(s.chat_revision("one").unwrap());
    s.conn().execute("DELETE FROM messages WHERE id='m'", []).unwrap();
    seen.push(s.chat_revision("one").unwrap());
    let changes = seen.len();
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(seen.len(), changes, "a change kept the old revision");
    assert_eq!(s.chat_revision("two").unwrap(), two, "another chat changed");
    s.delete_team("one").unwrap();
    assert_eq!(count(&s, "SELECT count(*) FROM chat_revisions"), 1);
}

#[test]
fn only_old_activity_beyond_the_newest_two_thousand_is_pruned() {
    let mut s = Store::open_in_memory().unwrap();
    team(&mut s, "busy");
    team(&mut s, "quiet");
    let day = 24 * 60 * 60 * 1000;
    let now = 100 * day;
    let fill = |team: &str, rows: i64, at: i64| {
        s.conn().execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<?2)
             INSERT INTO logs(team_id,member,kind,text,created_at) SELECT ?1,'lead','system','x',?3 FROM n",
            params![team, rows, at]).unwrap();
    };
    fill("busy", 1200, now - 40 * day);
    fill("busy", 2500, now - 5 * day);
    fill("quiet", 1500, now - 90 * day);
    s.send_message("quiet", "user", "lead", "An old message").unwrap();
    s.conn().execute("UPDATE messages SET created_at=1", []).unwrap();
    assert_eq!(s.prune_logs(now).unwrap(), 1200);
    assert_eq!(count(&s, "SELECT count(*) FROM logs WHERE team_id='busy'"), 2500, "recent rows are kept past 2,000");
    assert_eq!(count(&s, "SELECT count(*) FROM logs WHERE team_id='quiet'"), 1500, "the newest 2,000 are kept past 30 days");
    assert_eq!(count(&s, "SELECT count(*) FROM messages"), 1);
}

#[test]
fn every_team_gets_its_newest_rows_although_fifty_write_at_once() {
    let s = Store::open_in_memory().unwrap();
    s.conn().execute_batch(
        "WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i+1 FROM n WHERE i<50*700-1)
         INSERT INTO logs(team_id,member,kind,text,created_at) SELECT 'team-'||(i%50),'lead','system',i/50,i FROM n").unwrap();
    for n in 0..50 {
        let rows = s.recent_logs(&format!("team-{n}"), 600).unwrap();
        assert_eq!((rows.len(), rows[0].text.as_str(), rows[599].text.as_str()), (600, "100", "699"), "team {n}");
    }
    assert_eq!(s.recent_logs("team-1", 900).unwrap().len(), 700);
}
