use super::*;
use crate::quota::QuotaWindow;

fn at(day: u32, hour: u32, minute: u32) -> i64 {
    Local.with_ymd_and_hms(2026, 3, day, hour, minute, 0).unwrap().timestamp_millis()
}

fn week(s: &Store, left: u8, now: i64) {
    quota::save(s, &AccountQuota {
        provider: Provider::Claude, account_id: None, plan: Some("Max".into()), note: None, checked_at_ms: now,
        windows: vec![
            QuotaWindow { label: "5-timmarsgräns".into(), remaining_pct: Some(50), resets_at_ms: Some(now + 3_600_000), status: "allowed".into() },
            QuotaWindow { label: "Veckogräns".into(), remaining_pct: Some(left), resets_at_ms: Some(now + 90 * 3_600_000), status: "allowed".into() },
        ],
    });
}

#[test]
fn a_night_reaches_from_the_evening_to_the_morning() {
    for (now, night) in [(at(2, 12, 0), false), (at(2, 22, 59), false), (at(2, 23, 0), true), (at(3, 5, 59), true), (at(3, 6, 0), false)] {
        assert_eq!(is_night(now), night, "{now}");
    }
    for now in [at(2, 6, 0), at(2, 12, 0), at(2, 23, 30), at(3, 5, 59)] {
        assert_eq!(morning_after(now).unwrap(), at(3, 6, 0));
    }
    assert_eq!(evening_before(at(3, 6, 0)).unwrap(), at(2, 23, 0));
    let s = Store::open_in_memory().unwrap();
    assert!(!Plan::load(&s).is_open(at(2, 21, 0)));
    begin(&s, at(2, 21, 0)).unwrap();
    assert!(Plan::load(&s).is_open(at(2, 21, 0)) && !Plan::load(&s).is_open(at(3, 6, 0)), "an early night lasts until the morning only");
    wait_for_night(&s).unwrap();
    assert!(!Plan::load(&s).is_open(at(2, 21, 0)));
    // What cannot be read must not become permission to use quota.
    s.set_meta(PLAN, "{broken").unwrap();
    assert_eq!(Plan::load(&s).limit, 0);
}

#[test]
fn jobs_keep_their_order_and_can_be_moved_and_removed() {
    let s = Store::open_in_memory().unwrap();
    let now = at(2, 20, 0);
    assert!(add(&s, "  ", "", now).is_err() && add(&s, "x", "Z:/no/such/folder", now).is_err());
    let ids: Vec<String> = ["one", "two", "three"].iter().map(|t| add(&s, t, "", now).unwrap()).collect();
    let order = || queue(&s).unwrap().into_iter().map(|j| j.text).collect::<Vec<_>>();
    assert_eq!(order(), ["one", "two", "three"]);
    shift(&s, &ids[2], -1).unwrap();
    shift(&s, &ids[0], -1).unwrap();
    assert_eq!(order(), ["one", "three", "two"]);
    remove(&s, &ids[0]).unwrap();
    assert_eq!(order(), ["three", "two"]);
    started(&s, &ids[2], "anton-direct-x", now).unwrap();
    assert!(remove(&s, &ids[2]).is_err(), "a running job disappeared from the queue");
    assert!(started(&s, &ids[2], "anton-direct-y", now).is_err(), "a job started twice");
    ended(&s, &ids[2], State::Done, "All done.", now + 5).unwrap();
    ended(&s, &ids[2], State::Failed, "too late", now + 6).unwrap();
    let done = &of_night(&s, last_morning(&s).unwrap().unwrap()).unwrap()[0];
    assert_eq!((done.state, done.said.as_str()), (State::Done, "All done."));
    assert_eq!(order(), ["two"]);
}

#[test]
fn a_night_counts_only_what_was_used_while_a_job_ran() {
    let s = Store::open_in_memory().unwrap();
    let now = at(2, 23, 10);
    week(&s, 80, now);
    // Read long ago. What the owner used during the day is not the night's.
    s.set_meta(SPENT, &serde_json::to_string(&Spent { morning: at(2, 6, 0), percent: 9., last: [("claude:default".into(), 95)].into() }).unwrap()).unwrap();
    assert_eq!(spent(&s, now).unwrap(), 0.);
    assert_eq!(measure(&s, now, true).unwrap(), 0.);
    week(&s, 77, now);
    assert_eq!(measure(&s, now, false).unwrap(), 3.);
    assert_eq!(measure(&s, now, false).unwrap(), 3., "the same reading was counted twice");
    // The week started again.
    week(&s, 100, now);
    assert_eq!(measure(&s, now, false).unwrap(), 3.);
    week(&s, 98, now);
    assert_eq!(measure(&s, now, false).unwrap(), 5.);
    assert_eq!(spent(&s, now).unwrap(), 5.);
    assert_eq!(spent(&s, at(3, 23, 0)).unwrap(), 0., "a new night has its own limit");
}

#[test]
fn an_older_assignment_moves_to_the_queue_once() {
    let mut s = Store::open_in_memory().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let team = Team { id: new_id(), name: "Shop".into(), project_path: dir.path().display().to_string(),
        description: "".into(), permission_mode: PermissionMode::Ask, isolate_plugins: false, created_at: 0 };
    s.create_team(&team, &[Member::new(&team.id, "lead", true)]).unwrap();
    crate::workday::remember(&s, &team.id, "notes").unwrap();
    s.conn().execute("UPDATE workday SET assignment='Run the slow tests',due=5", []).unwrap();
    take_over_assignments(&s).unwrap();
    take_over_assignments(&s).unwrap();
    let jobs = queue(&s).unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!((jobs[0].text.as_str(), jobs[0].project.as_str()), ("Run the slow tests", team.project_path.as_str()));
    assert_eq!(crate::workday::notes(&s, &team.id).unwrap(), "notes");
}

#[test]
fn the_morning_page_shows_the_first_paragraph() {
    assert_eq!(first_lines("# Klart\n\nAlla test\när gröna.\n\nDetaljer."), "Alla test är gröna.");
    assert_eq!(first_lines("  Klart. "), "Klart.");
    assert_eq!(first_lines("# Bara en rubrik"), "# Bara en rubrik");
}
