//! Codex reports the total of the whole session after every turn, also when it resumes one. The
//! other services report the turn alone.
use super::*;
use rusqlite::params;

fn key(member: &str) -> String {
    format!("codex_total:{member}")
}

/// What this turn added to what the service counted before.
pub(super) fn of_turn(s: &Store, m: &Member, input: i64, output: i64) -> Result<(i64, i64)> {
    if m.provider != Provider::Codex {
        return Ok((input, output));
    }
    let Some(session) = s.runtime(&m.id).session_id else { return Ok((input, output)) };
    let last = s.get_meta(&key(&m.id))
        .and_then(|raw| serde_json::from_str::<(String, i64, i64)>(&raw).ok())
        .filter(|(id, ..)| *id == session);
    let turn = match last {
        // A lower number is not a total. Newer versions can report the turn alone.
        Some((_, i, o)) if input >= i && output >= o => (input - i, output - o),
        Some(_) => (input, output),
        // A session from before totals were kept. Its share of this turn is not known.
        None if s.conn().query_row(
            "SELECT EXISTS(SELECT 1 FROM org_runs WHERE team_id=?1 AND provider_session_id=?2 AND status<>'running')",
            params![m.team_id, session], |r| r.get(0),
        )? => (0, 0),
        None => (input, output),
    };
    s.retry_write(|| s.set_meta(&key(&m.id), &serde_json::to_string(&(&session, input, output))?))?;
    Ok(turn)
}

#[test]
fn a_codex_session_is_counted_once() {
    let mut s = Store::open_in_memory().unwrap();
    let team = Team { id: new_id(), name: "Usage".into(), description: String::new(), project_path: ".".into(),
        permission_mode: PermissionMode::Auto, isolate_plugins: true, created_at: 0 };
    let mut lead = Member::new(&team.id, "lead", true);
    lead.provider = Provider::Codex;
    s.create_team(&team, &[lead.clone()]).unwrap();
    let session = |id: &str| { s.update_runtime(&lead.id, |r| r.session_id = Some(id.into())).unwrap(); };
    let turn = |input, output| of_turn(&s, &lead, input, output).unwrap();
    session("a");
    assert_eq!(turn(1000, 50), (1000, 50));
    assert_eq!(turn(2500, 80), (1500, 30));
    assert_eq!(turn(300, 10), (300, 10), "a lower number is the turn itself");
    session("b");
    assert_eq!(turn(700, 20), (700, 20), "a new session starts from zero");
    s.conn().execute(
        "INSERT INTO org_runs(id,team_id,member,provider,provider_session_id,reason,status,started_at)
         VALUES('old',?1,'lead','codex','c','inbox','completed',1)", [&team.id]).unwrap();
    session("c");
    assert_eq!(turn(90_000, 900), (0, 0), "an old session was counted again");
    assert_eq!(turn(90_400, 910), (400, 10));
    lead.provider = Provider::Claude;
    assert_eq!(of_turn(&s, &lead, 5, 5).unwrap(), (5, 5));
}
