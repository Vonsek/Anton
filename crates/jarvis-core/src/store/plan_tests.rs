//! The common queries must not read whole tables. The SQL comes from SQLite while the functions
//! run, so a changed query is checked as it is.
use super::*;
use rusqlite::ffi;
use std::cell::RefCell;
use std::ffi::{c_int, c_uint, c_void, CStr};

unsafe extern "C" fn note(_: c_uint, seen: *mut c_void, statement: *mut c_void, _: *mut c_void) -> c_int {
    let sql = ffi::sqlite3_sql(statement.cast());
    if !sql.is_null() {
        (*seen.cast::<RefCell<Vec<String>>>()).borrow_mut().push(CStr::from_ptr(sql).to_string_lossy().into_owned());
    }
    0
}

/// Every statement that `run` sends to SQLite, with its parameters still open.
fn sent(s: &Store, run: impl FnOnce()) -> Vec<String> {
    let seen = RefCell::new(Vec::<String>::new());
    let to = std::ptr::from_ref(&seen).cast_mut().cast::<c_void>();
    unsafe { ffi::sqlite3_trace_v2(s.conn.handle(), ffi::SQLITE_TRACE_STMT, Some(note), to) };
    run();
    unsafe { ffi::sqlite3_trace_v2(s.conn.handle(), 0, None, std::ptr::null_mut()) };
    seen.into_inner()
}

fn plan(s: &Store, sql: &str) -> String {
    let mut st = s.conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
    let mut rows = st.raw_query();
    let mut out = String::new();
    while let Some(row) = rows.next().unwrap() {
        out.push_str(&row.get::<_, String>(3).unwrap());
        out.push('\n');
    }
    out
}

/// Every statement with `part` in it that `run` sends must use `index`.
fn uses(s: &Store, part: &str, index: &str, run: impl FnOnce()) {
    let found: Vec<String> = sent(s, run).into_iter().filter(|sql| sql.contains(part)).collect();
    assert!(!found.is_empty(), "nothing with {part:?} ran");
    for sql in found {
        let plan = plan(s, &sql);
        assert!(plan.contains(index), "{sql}\n{plan}");
    }
}

fn setup() -> (tempfile::TempDir, Store, Team, Member) {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Store::open(&dir.path().join("jarvis.db")).unwrap();
    crate::assistant::ensure(&mut s, dir.path()).unwrap();
    let anton = s.member_by_name(crate::assistant::ID, crate::assistant::NAME).unwrap().unwrap();
    let team = Team {
        id: new_id(), name: "atlas".into(), description: String::new(), project_path: "C:/work/atlas".into(),
        permission_mode: PermissionMode::Ask, isolate_plugins: false, created_at: now_ms(),
    };
    s.create_team(&team, &[Member::new(&team.id, "lead", true)]).unwrap();
    (dir, s, team, anton)
}

#[test]
fn the_common_queries_find_their_rows_by_an_index() {
    let (_dir, s, team, _) = setup();
    uses(&s, "MAX(number)", "tasks_by_team", || { s.create_task(&team.id, "Export", "", None, "lead").unwrap(); });
    uses(&s, "FROM tasks WHERE team_id", "tasks_by_team", || {
        s.tasks(&team.id).unwrap();
        s.task_by_number(&team.id, 1).unwrap();
    });
    uses(&s, "FROM turn_usage", "turn_usage_member", || {
        s.last_member_tier(&team.id, "lead");
        s.last_member_models(&team.id).unwrap();
    });
    uses(&s, "DELETE FROM turn_usage", "turn_usage_time", || {
        s.record_turn_usage(&team.id, "lead", "claude", "balanced", 1, "m", "low", 1, 1).unwrap();
    });
    // SQLite runs this by itself for every goal that is removed, so no function holds it.
    let cleared = plan(&s, "UPDATE tasks SET goal_id=NULL WHERE goal_id=?1");
    assert!(cleared.contains("SEARCH") && cleared.contains("tasks_by_goal"), "{cleared}");
}

#[test]
fn earlier_work_and_open_requests_do_not_read_every_result_and_message() {
    let (_dir, mut s, team, anton) = setup();
    crate::delegation::delegate(&mut s, "Product", "Build the export", Some(&["developer".into()])).unwrap();
    s.post_display_message(crate::assistant::ID, USER, crate::assistant::NAME, "Please plan the export").unwrap();
    // The plus in the query keeps SQLite away from the index that is in the right order but holds the whole team.
    uses(&s, "FROM org_verified_results v WHERE", "org_verified_task", || { crate::brain::search(&s, &anton, "export", &[]).unwrap(); });
    uses(&s, "JOIN teams t ON t.id=m.team_id", "messages_requests", || {
        crate::delegation::follow::overdue(&s, now_ms(), |_| Ok(false)).unwrap();
        crate::delegation::follow::team_is_quiet(&s, &team.id).unwrap();
    });
    uses(&s, "SELECT m.team_id,m.text,m.id", "messages_requests", || {
        crate::brain::continuity::summary(&s, &anton, &[]).unwrap();
    });
}

#[test]
fn a_log_with_nothing_to_remove_is_not_read_to_the_end() {
    let (_dir, s, team, _) = setup();
    s.conn.execute(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<12000)
         INSERT INTO logs(team_id,member,kind,text,created_at) SELECT ?1,'lead','system','x',CASE WHEN i<=700 AND i<>3 THEN 1 ELSE ?2 END FROM n",
        params![team.id, now_ms()]).unwrap();
    let mut removed = 0;
    let deletes = sent(&s, || removed = s.prune_logs(now_ms()).unwrap()).into_iter().filter(|sql| sql.starts_with("DELETE FROM logs")).collect::<Vec<_>>();
    assert_eq!((removed, deletes.len()), (699, 3), "one row with a newer date stopped the cleaning");
    assert_eq!(s.conn.query_row("SELECT count(*) FROM logs WHERE team_id=?1", [&team.id], |r| r.get::<_, i64>(0)).unwrap(), 11_301);
    // The limit comes before the age is compared.
    let mut st = s.conn.prepare(&deletes[0]).unwrap();
    st.execute(params![team.id, i64::MAX, now_ms() - 1_000_000]).unwrap();
    assert!(st.get_status(rusqlite::StatementStatus::VmStep) < 20_000, "every newer row was read");
}

#[test]
fn a_big_project_is_removed_without_holding_the_database_for_its_whole_log() {
    let (_dir, s, team, _) = setup();
    s.conn.execute(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<1200)
         INSERT INTO logs(team_id,member,kind,text,created_at) SELECT ?1,'lead','system','x',1 FROM n", [&team.id]).unwrap();
    let ran = sent(&s, || s.delete_team(&team.id).unwrap());
    let at = |part: &str| ran.iter().position(|sql| sql.starts_with(part)).unwrap();
    assert!(at("COMMIT") < at("DELETE FROM logs"), "the log went in the same write as the project");
    assert_eq!(ran.iter().filter(|sql| sql.starts_with("DELETE FROM logs")).count(), 3);
    assert_eq!(s.last_log_id(&team.id).unwrap(), 0);
}
