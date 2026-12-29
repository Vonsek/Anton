use super::*;
use crate::supervisor::Supervisor;
use chrono::FixedOffset;
use std::sync::Arc;

/// Swedish time in 2026 and 2027, so that the clock changes are the same on every computer.
#[derive(Clone, Debug)]
struct Sweden;

fn utc(text: &str) -> NaiveDateTime {
    NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").unwrap()
}

impl TimeZone for Sweden {
    type Offset = FixedOffset;
    fn from_offset(_: &FixedOffset) -> Self { Sweden }
    fn offset_from_utc_datetime(&self, at: &NaiveDateTime) -> FixedOffset {
        let summer = [("2026-03-29 01:00", "2026-10-25 01:00"), ("2027-03-28 01:00", "2027-10-31 01:00")];
        FixedOffset::east_opt(if summer.iter().any(|(from, to)| (utc(from)..utc(to)).contains(at)) { 7200 } else { 3600 }).unwrap()
    }
    fn offset_from_utc_date(&self, day: &NaiveDate) -> FixedOffset { self.offset_from_utc_datetime(&day.and_hms_opt(0, 0, 0).unwrap()) }
    fn offset_from_local_date(&self, day: &NaiveDate) -> LocalResult<FixedOffset> { self.offset_from_local_datetime(&day.and_hms_opt(0, 0, 0).unwrap()) }
    fn offset_from_local_datetime(&self, wall: &NaiveDateTime) -> LocalResult<FixedOffset> {
        let fits: Vec<_> = [7200, 3600].map(|s| FixedOffset::east_opt(s).unwrap()).into_iter()
            .filter(|offset| self.offset_from_utc_datetime(&(*wall - *offset)) == *offset).collect();
        match fits[..] { [] => LocalResult::None, [one] => LocalResult::Single(one), [first, second, ..] => LocalResult::Ambiguous(first, second) }
    }
}

#[test]
fn times_follow_the_owners_clock_also_when_it_changes() {
    for (now, at, wanted) in [
        // A Wednesday.
        ("2026-12-23 09:00", "tomorrow 08:00", "2026-12-24 08:00 +01:00"),
        ("2026-12-23 09:00", "08:00", "2026-12-24 08:00 +01:00"),
        ("2026-12-23 09:00", "9:30", "2026-12-23 09:30 +01:00"),
        ("2026-12-23 09:00", "Today 17:30", "2026-12-23 17:30 +01:00"),
        ("2026-12-23 09:00", "monday 08:00", "2026-12-28 08:00 +01:00"),
        ("2026-12-23 09:00", "wednesday 08:00", "2026-12-30 08:00 +01:00"),
        ("2026-12-23 09:00", "wednesday 10:00", "2026-12-23 10:00 +01:00"),
        ("2026-12-23 09:00", "2027-07-01T08:00", "2027-07-01 08:00 +02:00"),
        // The night to summer time has 23 hours, and 02:30 never comes.
        ("2026-03-28 20:00", "tomorrow 08:00", "2026-03-29 08:00 +02:00"),
        ("2026-03-28 20:00", "tomorrow 02:30", "2026-03-29 03:30 +02:00"),
        // The night to winter time has 25 hours, and 02:30 comes twice.
        ("2026-10-24 20:00", "tomorrow 08:00", "2026-10-25 08:00 +01:00"),
        ("2026-10-24 20:00", "tomorrow 02:30", "2026-10-25 02:30 +02:00"),
    ] {
        let now = Sweden.from_local_datetime(&utc(now)).unwrap();
        let got = when(at, &now).unwrap().format("%Y-%m-%d %H:%M %:z").to_string();
        assert_eq!(got, wanted, "{at} at {now}");
    }
    // 02:45 for the first time that night. The next 02:30 is the second one.
    let now = Sweden.from_utc_datetime(&utc("2026-10-25 00:45"));
    assert_eq!(when("02:30", &now).unwrap().format("%Y-%m-%d %H:%M %:z").to_string(), "2026-10-25 02:30 +01:00");
    let now = Sweden.from_local_datetime(&utc("2026-12-23 09:00")).unwrap();
    for bad in ["", "imorgon 08:00", "every monday 08:00", "8", "tomorrow", "25:00", "2026-02-30 08:00", "today 08:00", "2026-12-22 08:00"] {
        assert!(when(bad, &now).is_err(), "{bad}");
    }
}

fn profile() -> (tempfile::TempDir, Store, Supervisor) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("jarvis.db");
    let mut store = Store::open(&db).unwrap();
    crate::assistant::ensure(&mut store, dir.path()).unwrap();
    let sup = Supervisor::new(db, dir.path().into(), "unused".into(), Arc::new(|_| None));
    (dir, store, sup)
}

/// Anton in one of his conversations.
fn ask(store: &Store, chat: &str, name: &str, args: Value, now: i64) -> Result<String> {
    let me = store.member_by_name(chat, NAME).unwrap().unwrap();
    call_at(store, &Access::of(store, &me), chat, name, &args, now)
}

fn told(store: &Store, chat: &str) -> Vec<String> {
    store.messages(chat, 50).unwrap().into_iter().filter(|m| m.from == NAME && m.to == USER).map(|m| m.text).collect()
}

#[test]
fn a_reminder_comes_once_by_itself_and_says_when_it_is_late() {
    let (_dir, store, sup) = profile();
    let start = now_ms();
    let set = |args: Value| ask(&store, ID, "remind_owner", args, start);
    let answer = set(json!({"text":"Ta ut pizzan","in_minutes":4})).unwrap();
    assert!(answer.contains(&exact(start + 4 * MINUTE).unwrap()), "{answer}");
    assert!(answer.contains("Notices to the phone are off"), "{answer}");
    // The same turn tried again three minutes later gets the time that was saved. Another time is another reminder.
    let again = ask(&store, ID, "remind_owner", json!({"text":"Ta ut\n pizzan","in_minutes":"4"}), start + 3 * MINUTE).unwrap();
    assert!(again.contains("already waits") && again.contains(&exact(start + 4 * MINUTE).unwrap()), "{again}");
    assert!(set(json!({"text":"Ta ut pizzan","in_minutes":200})).unwrap().starts_with("The reminder is set"));
    set(json!({"text":"Ring mamma","in_minutes":60})).unwrap();
    set(json!({"text":"Fel","in_minutes":30})).unwrap();
    for bad in [json!({"text":"x"}), json!({"in_minutes":5}), json!({"text":"x","in_minutes":0}), json!({"text":"x","in_minutes":5,"at":"08:00"}), json!({"text":"x","at":"every monday"})] {
        assert!(set(bad.clone()).is_err(), "{bad}");
    }
    let waiting = ask(&store, ID, "reminders", json!({}), start).unwrap();
    let wrong = waiting.lines().find(|l| l.ends_with("Fel")).unwrap()[2..14].to_owned();
    ask(&store, ID, "reminders", json!({"remove":wrong}), start).unwrap();
    assert!(ask(&store, ID, "reminders", json!({"remove":wrong}), start).is_err());

    // No conversation runs, and still it comes, without a turn for any model.
    assert!(sup.launched_teams().is_empty());
    sup.tick_at(start + 3 * MINUTE).unwrap();
    assert!(told(&store, ID).is_empty());
    sup.tick_at(start + 4 * MINUTE + 300).unwrap();
    sup.tick_at(start + 5 * MINUTE).unwrap();
    assert_eq!(told(&store, ID), ["Påminnelse: Ta ut pizzan"]);

    // Anton was closed when the next one was due.
    sup.tick_at(start + 4 * 60 * MINUTE).unwrap();
    let late = told(&store, ID).into_iter().find(|t| t.contains("Ring mamma")).unwrap();
    assert!(late.starts_with("Påminnelse: Ring mamma\n\nDen skulle ha kommit "), "{late}");
    assert_eq!(told(&store, ID).len(), 3);
    let all = ask(&store, ID, "reminders", json!({}), start + 4 * 60 * MINUTE).unwrap();
    assert!(all.contains("delivered") && !all.contains("waits"), "{all}");
    sup.tick_at(start + 30 * DAY).unwrap();
    assert!(ask(&store, ID, "reminders", json!({}), start + 30 * DAY).unwrap().ends_with("No reminders."));
}

#[test]
fn a_reminder_comes_in_its_own_thread_or_the_main_chat_when_that_is_gone() {
    let (dir, mut store, sup) = profile();
    let start = now_ms();
    let [open, archived] = ["Pizza", "Gammal"].map(|name| crate::threads::create(&mut store, dir.path(), name, None).unwrap().id);
    for (chat, text) in [(&open, "ett"), (&archived, "två")] {
        ask(&store, chat, "remind_owner", json!({"text":text,"in_minutes":1}), start).unwrap();
    }
    ask(&store, ID, "remind_owner", json!({"text":"tre","in_minutes":1}), start).unwrap();
    store.conn().execute("UPDATE reminders SET team_id='gone' WHERE text='tre'", []).unwrap();
    crate::threads::set_archived(&store, &archived, true).unwrap();
    let me = store.member_by_name(ID, NAME).unwrap().unwrap();
    assert!(call(&store, &Access::of(&store, &me), "abc123def456", "remind_owner", &json!({"text":"x","in_minutes":1})).is_err(), "a project team reminded the owner");
    sup.tick_at(start + MINUTE).unwrap();
    assert_eq!(told(&store, &open), ["Påminnelse: ett"]);
    let main = told(&store, ID);
    assert!(main.len() == 2 && main.iter().any(|t| t.ends_with("två")) && main.iter().any(|t| t.ends_with("tre")), "{main:?}");
}

#[test]
fn a_thread_sees_its_own_reminders_and_the_main_chat_those_its_service_may_read() {
    use crate::service_rules::{self as rules, Mode, Scope, Service};
    let (dir, mut store, _sup) = profile();
    let start = now_ms();
    let [one, two] = ["Ett", "Två"].map(|name| crate::threads::create(&mut store, dir.path(), name, None).unwrap().id);
    for chat in [ID, &one, &two] {
        // The same words in another conversation are another reminder.
        assert!(ask(&store, chat, "remind_owner", json!({"text":"Ring","in_minutes":5}), start).unwrap().starts_with("The reminder is set"));
    }
    let ids = |chat: &str| ask(&store, chat, "reminders", json!({}), start).unwrap().lines().skip(1).map(|l| l[2..14].to_owned()).collect::<Vec<_>>();
    assert_eq!((ids(ID).len(), ids(&one).len(), ids(&two).len()), (3, 1, 1));
    let other = ids(&two).remove(0);
    assert!(ask(&store, &one, "reminders", json!({"remove":other}), start).is_err(), "a thread removed another thread's reminder");
    let service = Service::of_member(&store.member_by_name(ID, NAME).unwrap().unwrap());
    rules::set_mode(&store, &Scope::Thread(two.clone()), service, Some(Mode::Never)).unwrap();
    assert!(!ids(ID).contains(&other) && ids(ID).len() == 2, "the main chat read what its service may not");
    assert!(ask(&store, ID, "reminders", json!({"remove":other}), start).is_err());
    assert_eq!(ids(&two), [other]);
}

/// Windows answers for the owner's own zone. In a zone without summer time there is nothing to check.
#[test]
fn an_hour_that_this_computer_skips_becomes_the_next_one() {
    let day = |n: u64| NaiveDate::from_ymd_opt(2027, 1, 1).unwrap() + Days::new(n);
    let half = |hour: u32| NaiveTime::from_hms_opt(hour, 30, 0).unwrap();
    let now = Local.from_local_datetime(&utc("2026-12-31 12:00")).unwrap();
    for (day, hour) in (0..365).flat_map(|n| (0..23).map(move |hour| (n, hour))).map(|(n, hour)| (day(n), hour)) {
        if Local.from_local_datetime(&day.and_time(half(hour))) == LocalResult::None {
            let got = when(&format!("{day} {hour:02}:30"), &now).unwrap();
            assert_eq!(got.naive_local(), day.and_time(half(hour + 1)));
        }
    }
}
