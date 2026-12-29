use super::*;
use crate::model::{new_id, Message, PermissionMode, Team};
use crate::quota::QuotaWindow;
use anyhow::anyhow;
use serde_json::Value;

const T: i64 = 1_797_000_000_000;

fn window(label: &str, left: u8, reset: i64) -> QuotaWindow {
    QuotaWindow { label: label.into(), remaining_pct: Some(left), resets_at_ms: Some(reset), status: String::new() }
}

fn quota_of(provider: Provider, account: Option<&str>, checked: i64, windows: Vec<QuotaWindow>) -> AccountQuota {
    AccountQuota { provider, account_id: account.map(Into::into), plan: None, windows, note: None, checked_at_ms: checked }
}

fn account(s: &Store, id: &str, provider: Provider) -> Account {
    let a = Account { id: id.into(), name: format!("Name {id}"), provider, config_dir: String::new(), created_at: T };
    s.add_account(&a).unwrap();
    a
}

/// A running Codex team whose lead has one queued message.
fn codex_team(s: &mut Store) -> (Team, Member) {
    let team = Team {
        id: new_id(), name: "Limits".into(), project_path: String::new(), description: String::new(),
        permission_mode: PermissionMode::Ask, isolate_plugins: true, created_at: T,
    };
    let mut lead = Member::new(&team.id, "lead", true);
    lead.provider = Provider::Codex;
    s.create_team(&team, &[lead.clone()]).unwrap();
    let _: Message = s.send_message(&team.id, "user", "lead", "Continue").unwrap();
    (team, lead)
}

#[test]
fn an_account_is_available_again_the_moment_its_last_empty_window_resets() {
    let q = quota_of(Provider::Codex, None, T, vec![
        window("5-timmarsgräns", 0, T + HOUR), window("Veckogräns", 0, T + 3 * HOUR),
    ]);
    assert_eq!(state(Some(&q), T), State::Closed(T + 3 * HOUR));
    assert_eq!(state(Some(&q), T + 3 * HOUR - 1), State::Closed(T + 3 * HOUR));
    assert_eq!(state(Some(&q), T + 3 * HOUR), State::Reopened);
    let week_left = quota_of(Provider::Codex, None, T, vec![
        window("5-timmarsgräns", 0, T + HOUR), window("Veckogräns", 40, T + 90 * HOUR),
    ]);
    assert_eq!(state(Some(&week_left), T), State::Closed(T + HOUR));
    assert_eq!(state(Some(&week_left), T + HOUR), State::Open);
}

#[test]
fn an_unread_account_is_unknown_and_never_shown_as_open() {
    assert_eq!(state(None, T), State::Unknown);
    assert_eq!(state(Some(&quota_of(Provider::Claude, None, T, vec![])), T), State::Unknown);
    let vague = QuotaWindow { remaining_pct: None, ..window("Veckogräns", 0, T + HOUR) };
    assert_eq!(state(Some(&quota_of(Provider::Claude, None, T, vec![vague])), T), State::Unknown);
}

#[test]
fn starts_after_a_reset_are_spread_out_even_when_the_reading_is_refreshed() {
    let mut s = Store::open_in_memory().unwrap();
    let (_, lead) = codex_team(&mut s);
    quota::save(&s, &quota_of(Provider::Codex, None, T, vec![window("Veckogräns", 0, T + HOUR)]));
    assert!(held(&s, &lead, T));
    assert!(!follows_reset(&s, &lead, T));
    let open = T + HOUR;
    quota::save(&s, &quota_of(Provider::Codex, None, open + 1, vec![window("Veckogräns", 100, open + 168 * HOUR)]));
    assert!(!held(&s, &lead, open + 2));
    assert!(follows_reset(&s, &lead, open + 2));
    assert!(slot_free(&s, open + 2));
    take_slot(&s, open + 2);
    assert!(!slot_free(&s, open + 1 + WAKE_GAP_MS));
    assert!(slot_free(&s, open + 2 + WAKE_GAP_MS));
    assert!(slot_free(&s, open - HOUR), "a clock that was set back stopped all work");
    assert!(!follows_reset(&s, &lead, open + WAKE_SPREAD_MS), "ordinary work was slowed down");
}

#[test]
fn readings_are_refreshed_only_around_a_reset_and_after_a_limit() {
    let q = quota_of(Provider::Codex, None, T, vec![window("Veckogräns", 30, T + 10 * HOUR)]);
    let due = |hit, tried, now| refresh_due(Some(&q), hit, tried, now);
    assert!(refresh_due(None, None, None, T) && !refresh_due(None, None, Some(T), T + 90 * HOUR));
    assert!(!due(None, None, T + 9 * HOUR));
    assert!(due(Some(T + HOUR), None, T + HOUR));
    assert!(!due(Some(T + HOUR), Some(T + HOUR), T + 2 * HOUR));
    let reset = T + 10 * HOUR;
    assert!(!due(None, None, reset + RESET_GRACE_MS - 1));
    let first = reset + RESET_GRACE_MS;
    assert!(due(None, Some(T + HOUR), first));
    assert!(!due(None, Some(first), first + 29 * MINUTE));
    assert!(due(None, Some(first), first + 30 * MINUTE), "one failed reading left the account stale");
    assert!(!due(None, Some(reset + 6 * HOUR), reset + 7 * HOUR), "an unreadable account was read for ever");
    assert!(due(None, None, reset + 50 * HOUR), "nothing was read after a long sleep");
}

#[test]
fn idle_accounts_are_read_every_other_hour_while_a_team_runs() {
    let s = Store::open_in_memory().unwrap();
    for p in Provider::ALL {
        quota::save(&s, &quota_of(p, None, T, vec![window("Veckogräns", 50, T + 90 * HOUR)]));
    }
    let running = ["team".to_owned()];
    let mut w = Watcher::new(PathBuf::new());
    assert_eq!(w.next_job(&s, &running, T + STALE_MS - 1).unwrap(), None);
    assert_eq!(w.next_job(&s, &[], T + STALE_MS).unwrap(), None, "nothing runs, so nothing is read");
    let mut jobs = 0;
    while w.next_job(&s, &running, T + STALE_MS).unwrap().is_some() {
        jobs += 1;
    }
    assert_eq!(jobs, 4);
    assert_eq!(w.next_job(&s, &running, T + 2 * STALE_MS - 1).unwrap(), None, "a failed reading was repeated early");
}

#[test]
fn only_claude_versions_with_the_report_are_asked() {
    assert_eq!(version("2.1.355 (Claude Code)"), Some((2, 1, 355)));
    assert!(version("2.1.99 (Claude Code)").unwrap() < CLAUDE_REPORT);
    assert_eq!(version("unknown"), None);
}

#[test]
fn a_used_up_account_is_checked_hourly_because_it_can_open_early() {
    let q = quota_of(Provider::Codex, None, T, vec![window("Veckogräns", 0, T + 90 * HOUR)]);
    assert!(!refresh_due(Some(&q), None, None, T + HOUR - 1));
    assert!(refresh_due(Some(&q), None, None, T + HOUR));
    assert!(!refresh_due(Some(&q), None, Some(T + HOUR), T + 2 * HOUR - 1), "a failed reading was repeated at once");
}

#[test]
fn an_account_the_owner_opened_elsewhere_is_used_again_at_once() {
    let mut s = Store::open_in_memory().unwrap();
    let (_, lead) = codex_team(&mut s);
    quota::save(&s, &quota_of(Provider::Codex, None, T, vec![window("Veckogräns", 0, T + 90 * HOUR)]));
    assert!(held(&s, &lead, T));
    let refused = |s: &Store| s.set_meta("account_block:codex:default", &json!({"signed_out":false,"until":now_ms() + HOUR,"guess":true,"at":T}).to_string()).unwrap();
    let status = |s: &Store| crate::supervisor::accounts::status(s, Provider::Codex, None, now_ms());
    refused(&s);
    mark_open(&s, Provider::Codex, None, T + HOUR).unwrap();
    assert!(!held(&s, &lead, T + HOUR));
    assert!(follows_reset(&s, &lead, T + HOUR), "all waiting agents started at once");
    assert_eq!(status(&s), crate::supervisor::accounts::Status::Open(None), "the refusal still held the account");
    assert_eq!(state(quota::load(&s, Provider::Codex, None).as_ref(), T + HOUR), State::Unknown);
}

#[test]
fn accounts_with_the_same_reset_are_read_one_at_a_time() {
    let s = Store::open_in_memory().unwrap();
    let a = account(&s, "a", Provider::Codex);
    account(&s, "c", Provider::Claude);
    for (p, id) in [(Provider::Codex, None), (Provider::Codex, Some("a")), (Provider::OpenCode, None),
        (Provider::Antigravity, None), (Provider::Claude, None), (Provider::Claude, Some("c"))] {
        quota::save(&s, &quota_of(p, id, T, vec![window("Veckogräns", 0, T + HOUR)]));
    }
    let mut w = Watcher::new(PathBuf::new());
    assert_eq!(w.next_job(&s, &[], T).unwrap(), None);
    let now = T + HOUR + RESET_GRACE_MS;
    let mut jobs = vec![];
    while let Some(job) = w.next_job(&s, &[], now).unwrap() {
        jobs.push(job);
    }
    assert_eq!(jobs.len(), 6, "{jobs:?}");
    assert!(jobs.contains(&Job::Refresh(Provider::Codex, Some(a))));
}

#[test]
fn paused_accounts_are_neither_waited_for_nor_given_a_reset() {
    let mut s = Store::open_in_memory().unwrap();
    let (team, _) = codex_team(&mut s);
    account(&s, "a", Provider::Codex);
    crate::prefs::Prefs { auto_saved_reset: true, ..Default::default() }.save(&s).unwrap();
    for (id, reset) in [(None, T + 50 * HOUR), (Some("a"), T + 2 * HOUR)] {
        quota::save(&s, &quota_of(Provider::Codex, id, T - 1, vec![window("Veckogräns", 0, reset)]));
    }
    s.set_meta(&saved_key(Some("a")), r#"{"count":1,"resets":[]}"#).unwrap();
    let all = s.accounts().unwrap();
    assert_eq!(automatic_reset(&s, &all, &[team.id.clone()], T).unwrap(), Some(Some(all[0].clone())));
    crate::account_choice::set_paused(&s, Provider::Codex, Some("a"), true).unwrap();
    assert_eq!(automatic_reset(&s, &all, &[team.id], T).unwrap(), None);
}

#[test]
fn room_is_the_tightest_limit_still_in_force() {
    let q = quota_of(Provider::Codex, None, T, vec![
        window("5-timmarsgräns", 20, T + HOUR), window("Veckogräns", 60, T + 90 * HOUR), window("codex_other · Veckogräns", 1, T + 90 * HOUR),
    ]);
    assert_eq!(room(Some(&q), T), Some(20));
    assert_eq!(room(Some(&q), T + HOUR), Some(60));
    assert_eq!(room(Some(&q), T + 90 * HOUR), Some(100));
    assert_eq!(room(None, T), None);
}

// Saved resets

fn limits(used: u8, count: i64, expires: &[i64]) -> Value {
    let credits: Vec<_> = expires.iter().enumerate().map(|(i, t)| json!({
        "id": format!("credit-{i}"), "resetType": "codexRateLimits", "status": "available",
        "grantedAt": 1, "expiresAt": t / 1000,
    })).collect();
    json!({
        "rateLimits": {"limitId": "codex", "planType": "plus",
            "primary": {"usedPercent": used, "windowDurationMins": 10080, "resetsAt": (T + 50 * HOUR) / 1000}, "secondary": null},
        "rateLimitResetCredits": {"availableCount": count, "credits": credits}
    })
}

/// Answers in order and records what was sent.
struct Script {
    answers: Vec<Result<Value>>,
    sent: Vec<(String, Value)>,
}

impl Script {
    fn run(&mut self, s: &Store, automatic: bool, now: i64) -> Result<Redeemed> {
        redeem(s, None, automatic, now, &mut |method, params| {
            self.sent.push((method.into(), params));
            self.answers.remove(0)
        })
    }
    fn uses(&self) -> Vec<Value> {
        self.sent.iter().filter(|(m, _)| m == CONSUME).map(|(_, p)| p.clone()).collect()
    }
}

#[test]
fn a_saved_reset_uses_the_first_to_expire_and_opens_the_account() {
    let s = Store::open_in_memory().unwrap();
    s.set_meta("account_block:codex:default", &json!({"signed_out":false,"until":now_ms() + HOUR,"guess":true,"at":T}).to_string()).unwrap();
    let mut script = Script { sent: vec![], answers: vec![
        Ok(limits(100, 2, &[T + 90 * HOUR, T + 20 * HOUR])), Ok(json!({"outcome": "reset"})), Ok(limits(0, 1, &[T + 90 * HOUR])),
    ] };
    assert_eq!(script.run(&s, false, T).unwrap(), Redeemed::Reset);
    let uses = script.uses();
    assert_eq!(uses.len(), 1);
    assert_eq!(uses[0]["creditId"], "credit-1");
    assert!(!uses[0]["idempotencyKey"].as_str().unwrap().is_empty());
    assert_eq!(saved(&s, None).unwrap().left(T), 1);
    assert_eq!(state(quota::load(&s, Provider::Codex, None).as_ref(), T), State::Open);
    assert_eq!(last_used(&s, None), Some(Used { at: T, opened: true }));
    // Work refused before the reset may start at once.
    assert!(s.get_meta("account_block:codex:default").is_none(), "the refusal still held the account");
}

#[test]
fn a_lost_answer_is_repeated_with_the_same_key_and_never_spends_two() {
    let s = Store::open_in_memory().unwrap();
    let mut script = Script { sent: vec![], answers: vec![
        Ok(limits(100, 2, &[T + 20 * HOUR, T + 90 * HOUR])), Err(anyhow!("connection lost")),
        Ok(limits(100, 1, &[T + 90 * HOUR])), Ok(json!({"outcome": "alreadyRedeemed"})), Ok(limits(0, 1, &[T + 90 * HOUR])),
    ] };
    assert!(script.run(&s, false, T).is_err());
    assert_eq!(script.run(&s, false, T + 1000).unwrap(), Redeemed::AlreadyUsed);
    let uses = script.uses();
    assert_eq!(uses.len(), 2);
    assert_eq!(uses[0], uses[1]);
}

#[test]
fn a_reset_that_was_used_without_opening_the_account_is_remembered() {
    let s = Store::open_in_memory().unwrap();
    let full = || Ok(limits(100, 1, &[T + 90 * HOUR]));
    let mut script = Script { sent: vec![], answers: vec![
        full(), Err(anyhow!("connection lost")), full(), Ok(json!({"outcome": "alreadyRedeemed"})), full(),
    ] };
    assert!(script.run(&s, true, T).is_err());
    assert_eq!(script.run(&s, true, T + 1000).unwrap(), Redeemed::AlreadyUsed);
    // The automatic use then leaves the next saved reset to the owner.
    assert_eq!(last_used(&s, None), Some(Used { at: T + 1000, opened: false }));
}

#[test]
fn two_clicks_at_once_use_one_reset() {
    let s = Store::open_in_memory().unwrap();
    let mut second = None;
    let mut calls = 0;
    redeem(&s, None, false, T, &mut |method, _| {
        calls += 1;
        if method == CONSUME {
            second = Some(redeem(&s, None, false, T + 1, &mut |m, _| {
                assert_eq!(m, READ, "a second reset was sent");
                Ok(limits(100, 2, &[]))
            }).is_err());
            return Ok(json!({"outcome": "reset"}));
        }
        Ok(limits(if calls == 1 { 100 } else { 0 }, 2, &[]))
    }).unwrap();
    assert_eq!(second, Some(true));
}

#[test]
fn nothing_is_sent_without_a_reset_or_when_automatic_use_is_not_needed() {
    let s = Store::open_in_memory().unwrap();
    let mut none = Script { sent: vec![], answers: vec![Ok(limits(100, 0, &[]))] };
    assert_eq!(none.run(&s, false, T).unwrap(), Redeemed::NoneLeft);
    let mut expired = Script { sent: vec![], answers: vec![Ok(limits(100, 1, &[T - HOUR]))] };
    assert_eq!(expired.run(&s, false, T).unwrap(), Redeemed::NoneLeft);
    let mut room = Script { sent: vec![], answers: vec![Ok(limits(60, 1, &[T + HOUR]))] };
    assert_eq!(room.run(&s, true, T).unwrap(), Redeemed::NotNeeded);
    assert!(none.uses().is_empty() && expired.uses().is_empty() && room.uses().is_empty());
}

#[test]
fn a_reset_is_used_automatically_only_when_allowed_and_every_account_is_used_up() {
    let mut s = Store::open_in_memory().unwrap();
    let (team, lead) = codex_team(&mut s);
    let a = account(&s, "a", Provider::Codex);
    let empty = |s: &Store, id: Option<&str>, left, reset| quota::save(s, &quota_of(Provider::Codex, id, T, vec![window("Veckogräns", left, reset)]));
    let store_resets = |s: &Store, id: Option<&str>, expires| s.set_meta(&saved_key(id), &serde_json::to_string(&SavedResets {
        count: 1, resets: vec![codex_limits::SavedReset { id: "x".into(), expires_at_ms: Some(expires) }],
    }).unwrap()).unwrap();
    empty(&s, None, 0, T + 50 * HOUR);
    empty(&s, Some("a"), 0, T + 60 * HOUR);
    store_resets(&s, None, T + 80 * HOUR);
    store_resets(&s, Some("a"), T + 10 * HOUR);
    let launched = [team.id.clone()];
    let pick = |s: &Store| automatic_reset(s, &s.accounts().unwrap(), &launched, T).unwrap();

    assert!(!crate::prefs::Prefs::default().auto_saved_reset);
    assert_eq!(pick(&s), None, "a reset was used without permission");
    let prefs = crate::prefs::Prefs { auto_saved_reset: true, ..Default::default() };
    prefs.save(&s).unwrap();
    assert_eq!(pick(&s), Some(Some(a)), "the reset that expires first goes first");
    assert_eq!(automatic_reset(&s, &s.accounts().unwrap(), &[], T).unwrap(), None, "no running team waits");

    empty(&s, None, 3, T + 50 * HOUR);
    assert_eq!(pick(&s), None, "another account still had room");
    empty(&s, None, 0, T + 20 * MINUTE);
    assert_eq!(pick(&s), None, "an account opens soon by itself");
    empty(&s, None, 0, T + 50 * HOUR);
    s.set_meta(&used_key(Some("a")), &serde_json::to_string(&Used { at: T - 2 * HOUR, opened: false }).unwrap()).unwrap();
    assert_eq!(pick(&s), Some(None), "a reset that did not help was repeated");
    s.update_runtime(&lead.id, |r| r.status = RunStatus::Paused).unwrap();
    assert_eq!(pick(&s), None, "the owner paused the only waiting work");
}

#[test]
fn an_account_that_was_never_read_stops_automatic_use() {
    let mut s = Store::open_in_memory().unwrap();
    let (team, _) = codex_team(&mut s);
    crate::prefs::Prefs { auto_saved_reset: true, ..Default::default() }.save(&s).unwrap();
    account(&s, "a", Provider::Codex);
    quota::save(&s, &quota_of(Provider::Codex, None, T, vec![window("Veckogräns", 0, T + 50 * HOUR)]));
    s.set_meta(&saved_key(None), r#"{"count":1,"resets":[]}"#).unwrap();
    let pick = |s: &Store| automatic_reset(s, &s.accounts().unwrap(), &[team.id.clone()], T).unwrap();
    assert_eq!(pick(&s), None);
    // It was tried and cannot be read, so it cannot do the work either.
    quota::save(&s, &quota_of(Provider::Codex, Some("a"), T, vec![]));
    assert_eq!(pick(&s), Some(None));
}
