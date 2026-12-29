use super::*;
use crate::quota::{AccountQuota, QuotaWindow};
use crate::readiness::Login;
use std::ffi::OsString;

const HOUR: i64 = 3_600_000;

fn quota_of(account: Option<&str>, windows: &[(&str, Option<u8>, i64, &str)]) -> AccountQuota {
    AccountQuota {
        provider: Provider::Claude, account_id: account.map(str::to_string), plan: None, note: None, checked_at_ms: 0,
        windows: windows.iter().map(|(label, left, reset, status)| QuotaWindow {
            label: label.to_string(), remaining_pct: *left, resets_at_ms: Some(*reset), status: status.to_string(),
        }).collect(),
    }
}

fn fixture() -> (tempfile::TempDir, Supervisor, Store, Member) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("test.db");
    let mut s = Store::open(&db).unwrap();
    let team = Team {
        id: new_id(), name: "alpha".into(), description: String::new(), project_path: dir.path().display().to_string(),
        permission_mode: PermissionMode::Auto, isolate_plugins: true, created_at: 0,
    };
    let lead = Member::new(&team.id, "lead", true);
    s.create_team(&team, &[lead.clone()]).unwrap();
    for id in ["a", "b"] {
        s.add_account(&Account { id: id.into(), name: id.into(), provider: Provider::Claude, config_dir: String::new(), created_at: 0 }).unwrap();
    }
    let sup = Supervisor::new(db, dir.path().join("data"), "unused".into(), Arc::new(|_| Some(CliCommand::plain("unused"))));
    (dir, sup, s, lead)
}

#[test]
fn an_account_is_usable_when_every_used_up_window_has_reset() {
    let now = 1_000_000;
    let q = quota_of(None, &[
        ("5-timmarsgräns", Some(0), now + HOUR, "rejected"),
        ("Veckogräns", Some(0), now + 5 * HOUR, "rejected"),
        ("Veckogräns (Opus)", Some(0), now + 9 * HOUR, "rejected"),
    ]);
    assert_eq!(quota::exhausted_until(&q, now), Some(now + 5 * HOUR));
    assert_eq!(quota::exhausted_until(&q, now + 5 * HOUR), None);
    let q = quota_of(None, &[("5-timmarsgräns", Some(5), now - 1, "allowed"), ("Veckogräns", Some(40), now + HOUR, "allowed")]);
    assert_eq!(quota::room(&q, now), Some(40), "a window that has reset still counted");
    assert_eq!(quota::room(&quota_of(None, &[("Veckogräns", None, now + HOUR, "allowed")]), now), None);
}

#[test]
fn a_sign_in_check_blocks_and_restores_an_account() {
    let (_dir, _sup, s, _) = fixture();
    let now = now_ms();
    let state = || status(&s, Provider::Claude, Some("a"), now);
    note_login(&s, Provider::Claude, Some("a"), &Login::SignedOut("Inte inloggad".into()));
    assert_eq!(state(), Status::SignedOut);
    assert_eq!(status(&s, Provider::Claude, Some("b"), now), Status::Open(None));
    note_login(&s, Provider::Claude, Some("a"), &Login::Unknown("Svarade inte i tid".into()));
    assert_eq!(state(), Status::SignedOut);
    note_login(&s, Provider::Claude, Some("a"), &Login::SignedIn("inloggad".into()));
    assert_eq!(state(), Status::Open(None));
    note_login(&s, Provider::Antigravity, None, &Login::SignedOut("network unreachable".into()));
    assert_eq!(status(&s, Provider::Antigravity, None, now), Status::Open(None));
}

#[test]
fn a_refusal_uses_the_reported_reset_or_a_short_pause() {
    let (_dir, _sup, s, mut m) = fixture();
    let until = |id: &str| match status(&s, Provider::Claude, Some(id), now_ms()) {
        Status::Full(until) => until,
        other => panic!("{other:?}"),
    };
    let told = now_ms() / 1000 + 7_200;
    m.account_id = Some("a".into());
    refused(&s, &m, &format!("Claude AI usage limit reached|{told}"));
    assert_eq!(until("a"), told * 1000);
    m.account_id = Some("b".into());
    refused(&s, &m, "429 Too Many Requests");
    assert!(until("b") <= now_ms() + RETRY_RATE_MS);
    refused(&s, &m, "model overloaded");
    assert_eq!(status(&s, Provider::Claude, None, now_ms()), Status::Open(None));
}

#[test]
fn quick_answers_avoid_an_account_without_room() {
    let (_dir, sup, mut s, lead) = fixture();
    let msg = s.send_message(&lead.team_id, USER, "lead", "status?").unwrap();
    let full = [("Veckogräns", Some(0), now_ms() + HOUR, "rejected")];
    quota::save(&s, &quota_of(None, &full));
    quota::save(&s, &quota_of(Some("a"), &full));
    assert_eq!(sup.account_for_quick(&s, &lead, &msg).unwrap().0.account_id.as_deref(), Some("b"));
    assert_eq!(s.lead(&lead.team_id).unwrap().account_id, None, "a side answer moved the conversation");
    quota::save(&s, &quota_of(Some("b"), &full));
    assert!(sup.account_for_quick(&s, &lead, &msg).is_err());
}

#[test]
fn billed_keys_are_used_only_when_the_owner_shares_them() {
    let shared = |c: &std::process::Command, name: &str| {
        c.get_envs().find(|(k, _)| *k == name).map(|(_, v)| v.map(|v| v.to_string_lossy().to_string()))
    };
    let mut c = std::process::Command::new("unused");
    providers::apply_shared_env(&mut c, Provider::Claude, true, [("CLAUDE_CODE_OAUTH_TOKEN".to_string(), "fixture".to_string())]);
    for name in ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "CLAUDE_CODE_OAUTH_TOKEN"] {
        assert_eq!(shared(&c, name), Some(None), "{name} reached a subscription");
    }
    assert_eq!(shared(&c, "OPENAI_API_KEY"), None, "a project key of another service was removed");
    let mut c = std::process::Command::new("unused");
    providers::apply_shared_env(&mut c, Provider::Codex, false, [("OPENAI_API_KEY".to_string(), "fixture".to_string())]);
    assert_eq!(shared(&c, "OPENAI_API_KEY"), Some(Some("fixture".into())));
    assert_eq!(shared(&c, "CODEX_API_KEY"), Some(None));

    let (_dir, _sup, s, lead) = fixture();
    assert!(uses_subscription(&s, &lead));
    s.put_secret("ANTHROPIC_API_KEY", "sealed", "masked", false, "test").unwrap();
    assert!(uses_subscription(&s, &lead), "a private key changed how agents are billed");
}

#[test]
fn an_account_folder_inherited_from_an_agent_is_forgotten() {
    let dir = tempfile::tempdir().unwrap();
    let own = dir.path().join("a");
    let other = dir.path().join("owner");
    for d in [&own, &other] {
        std::fs::create_dir_all(d).unwrap();
    }
    let accounts = [Account { id: "a".into(), name: "a".into(), provider: Provider::Claude, config_dir: own.display().to_string(), created_at: 0 }];
    let found = |value: &Path| {
        let value: OsString = value.into();
        providers::inherited_account_vars(&accounts, |name| (name == "CLAUDE_CONFIG_DIR").then(|| value.clone()))
    };
    assert_eq!(found(&own), ["CLAUDE_CONFIG_DIR"]);
    assert!(found(&other).is_empty(), "the owner's own folder was dropped");
}

fn plan_only(s: &Store, p: Provider) {
    let q = AccountQuota { provider: p, plan: Some("Plan".into()), ..quota_of(None, &[]) };
    quota::save(s, &q);
}

fn claude_is_full(s: &Store) {
    for id in [None, Some("a"), Some("b")] {
        quota::save(s, &quota_of(id, &[("Veckogräns", Some(0), now_ms() + HOUR, "rejected")]));
    }
}

/// Runs only the choice, without starting a process.
fn choose(sup: &Supervisor, s: &mut Store, m: &Member, from: &str, text: &str) -> Option<Member> {
    let msg = s.send_message(&m.team_id, from, &m.name, text).unwrap();
    sup.account_for_turn(s, &s.member(&m.id).unwrap(), &s.runtime(&m.id), vec![msg]).unwrap().map(|(m, ..)| m)
}

/// Work that the main chat gives a thread.
fn delegated(sup: &Supervisor, s: &mut Store, m: &Member) -> Option<Member> {
    let mut msg = s.send_message(&m.team_id, USER, &m.name, HARD).unwrap();
    msg.from = crate::delegation::REQUEST.into();
    sup.account_for_turn(s, &s.member(&m.id).unwrap(), &s.runtime(&m.id), vec![msg]).unwrap().map(|(m, ..)| m)
}

fn chat(s: &Store, team: &str) -> Vec<String> {
    s.messages(team, 50).unwrap().into_iter().filter(|m| m.to == USER).map(|m| m.text).collect()
}

const HARD: &str = "Granska arkitekturen och refaktorera hela kodbasen noggrant";

#[test]
fn a_full_service_continues_on_another_subscription_and_returns_for_the_next_conversation() {
    let (_dir, sup, mut s, lead) = fixture();
    s.update_runtime(&lead.id, |r| r.session_id = Some("old".into())).unwrap();
    s.send_message(&lead.team_id, USER, "lead", "Use the blue layout").unwrap();
    claude_is_full(&s);
    assert!(choose(&sup, &mut s, &lead, USER, HARD).is_none(), "used a service that was never connected");
    assert!(chat(&s, &lead.team_id).is_empty());
    plan_only(&s, Provider::Codex);
    let moved = choose(&sup, &mut s, &lead, USER, HARD).unwrap();
    assert_eq!((moved.provider, moved.model.as_str()), (Provider::Codex, Provider::Codex.default_model()));
    assert!(s.runtime(&lead.id).session_id.is_none());
    assert!(handoff(&s, &moved, &[]).unwrap().contains("Use the blue layout"));
    let lines = chat(&s, &lead.team_id);
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains("Använder Codex, eftersom Claude är slut till"), "{}", lines[0]);
    assert_eq!(reason(&s, &lead.id).as_ref(), Some(&lines[0]));
    // Claude opens again. The conversation stays, and the next one returns.
    for id in [None, Some("a"), Some("b")] {
        quota::save(&s, &quota_of(id, &[("Veckogräns", Some(90), now_ms() + HOUR, "allowed")]));
    }
    settled(&s, &moved);
    s.update_runtime(&lead.id, |r| r.session_id = Some("codex".into())).unwrap();
    assert_eq!(choose(&sup, &mut s, &lead, USER, HARD).unwrap().provider, Provider::Codex);
    s.update_runtime(&lead.id, |r| r.session_id = None).unwrap();
    let back = choose(&sup, &mut s, &lead, USER, HARD).unwrap();
    assert_eq!((back.provider, back.model), (Provider::Claude, lead.model));
}

#[test]
fn a_rule_stops_a_service_and_says_which_rule_and_when_the_next_account_opens() {
    use crate::service_rules::{self as rules, Mode, Rule};
    let (_dir, sup, mut s, lead) = fixture();
    let team = s.team(&lead.team_id).unwrap();
    rules::set_mode(&s, &Scope::Project(team.project_path.clone()), Service::Claude, Some(Mode::Never)).unwrap();
    assert!(choose(&sup, &mut s, &lead, USER, "Hej").is_none());
    let said = s.runtime(&lead.id).activity;
    assert_eq!(said, "En regel stoppar arbetet: Claude aldrig i projektet");
    assert!(is_waiting(&said));
    assert!(sup.account_for_quick(&s, &lead, &s.pending_inbox(&lead.id).unwrap()[0]).is_err(), "a quick answer passed the rule");
    quota::save(&s, &AccountQuota { provider: Provider::Codex, ..quota_of(None, &[("Veckogräns", Some(0), now_ms() + HOUR, "")]) });
    assert!(choose(&sup, &mut s, &lead, USER, "Hej").is_none());
    assert!(s.runtime(&lead.id).activity.contains("Nästa konto öppnar"));
    // A narrower rule wins.
    rules::set_mode(&s, &Scope::Thread(team.id.clone()), Service::Claude, Some(Mode::Automatic)).unwrap();
    assert_eq!(choose(&sup, &mut s, &lead, USER, "Hej").unwrap().provider, Provider::Claude);
    // "Use DeepSeek for this" applies at once and to demanding work too.
    rules::set(&s, &Scope::Thread(team.id), Rule { prefer: Some(Service::DeepseekCredits), ..Rule::default() }).unwrap();
    let asked = choose(&sup, &mut s, &lead, USER, HARD).unwrap();
    assert_eq!((asked.provider, asked.model.as_str()), (Provider::OpenCode, "deepseek/deepseek-flash"));
}

#[test]
fn a_global_preference_cannot_override_a_narrower_project_restriction() {
    use crate::service_rules::{self as rules, Mode, Rule};
    for mode in [Mode::Never, Mode::OnRequest] {
        let (_dir, sup, mut s, lead) = fixture();
        let project = Scope::Project(s.team(&lead.team_id).unwrap().project_path);
        plan_only(&s, Provider::Codex);
        rules::set(&s, &Scope::All, Rule { prefer: Some(Service::Codex), ..Rule::default() }).unwrap();
        rules::set_mode(&s, &project, Service::Codex, Some(mode)).unwrap();
        let chosen = choose(&sup, &mut s, &lead, USER, HARD).unwrap();
        assert_eq!(chosen.provider, Provider::Claude, "global preference overrode {mode:?}");

        rules::set_mode(&s, &project, Service::Codex, None).unwrap();
        assert_eq!(choose(&sup, &mut s, &lead, USER, HARD).unwrap().provider, Provider::Codex);
    }
}

#[test]
fn credits_take_simple_work_when_subscriptions_are_full_and_leave_the_rest_waiting() {
    use crate::service_rules::{self as rules, Mode};
    let (_dir, sup, mut s, lead) = fixture();
    claude_is_full(&s);
    s.put_secret("DEEPSEEK_API_KEY", "sealed", "masked", true, "test").unwrap();
    s.put_secret("OPENROUTER_API_KEY", "sealed", "masked", true, "test").unwrap();
    rules::set_mode(&s, &Scope::All, Service::DeepseekCredits, Some(Mode::OnRequest)).unwrap();
    assert!(choose(&sup, &mut s, &lead, USER, "Hej").is_none(), "used credits without being asked");
    rules::set_mode(&s, &Scope::All, Service::DeepseekCredits, None).unwrap();
    assert!(choose(&sup, &mut s, &lead, USER, HARD).is_none(), "moved demanding work to a weaker model");
    assert!(s.runtime(&lead.id).activity.starts_with(WAITING));
    let simple = choose(&sup, &mut s, &lead, USER, "Hej").unwrap();
    assert_eq!(simple.model, "deepseek/deepseek-flash");
    assert!(choose(&sup, &mut s, &lead, USER, HARD).is_none(), "demanding work stayed on the weaker model");
}

#[test]
fn waiting_work_goes_on_when_the_first_usable_account_opens() {
    let (_dir, sup, mut s, lead) = fixture();
    let now = now_ms();
    let msg = s.send_message(&lead.team_id, USER, "lead", HARD).unwrap();
    for (id, hours) in [(None, 5), (Some("a"), 2), (Some("b"), 9)] {
        quota::save(&s, &quota_of(id, &[("Veckogräns", Some(0), now + hours * HOUR, "rejected")]));
    }
    let opens = |s: &Store| match sup.route(s, &lead, std::slice::from_ref(&msg)).unwrap() {
        Route::Hold { until, .. } => until,
        other => panic!("{other:?}"),
    };
    assert_eq!(opens(&s), Some(now + 2 * HOUR));
    account_choice::set_paused(&s, Provider::Claude, Some("a"), true).unwrap();
    assert_eq!(opens(&s), Some(now + 5 * HOUR), "waited for a paused account");
}

#[test]
fn a_refusal_without_a_known_reset_waits_instead_of_looping() {
    let (_dir, _sup, s, lead) = fixture();
    let limits = |p: &[(&str, Option<u8>, i64, &str)]| quota::save(&s, &AccountQuota { checked_at_ms: now_ms(), ..quota_of(None, p) });
    let guess = |s: &Store| match status(s, Provider::Claude, None, now_ms()) {
        Status::Full(until) => until - now_ms(),
        other => panic!("{other:?}"),
    };
    refused(&s, &lead, "usage limit reached");
    assert!((RETRY_LIMIT_MS - 5_000..=RETRY_LIMIT_MS).contains(&guess(&s)));
    // A newer reading that shows room still leaves a pause. One that names the reset is exact.
    limits(&[("Veckogräns", Some(50), now_ms() + 9 * HOUR, "allowed")]);
    assert!(guess(&s) > RETRY_LIMIT_MS - 5_000);
    limits(&[("5-timmarsgräns", Some(0), now_ms() + 60_000, "rejected")]);
    assert!(guess(&s) <= 60_000, "waited longer than the reset");
    std::thread::sleep(std::time::Duration::from_millis(5));
    limits(&[("5-timmarsgräns", Some(0), now_ms(), "rejected")]);
    assert!(matches!(status(&s, Provider::Claude, None, now_ms()), Status::Open(_)), "waited after the reset");
    // Claude can refuse one model only. The account stays open for the others.
    reopened(&s, Provider::Claude, None);
    limits(&[("Veckogräns (Opus)", None, now_ms() + 40 * HOUR, "rejected")]);
    refused(&s, &Member { model: "claude-opus-5-6".into(), ..lead.clone() }, "usage limit reached");
    assert!(matches!(status(&s, Provider::Claude, None, now_ms()), Status::Open(_)));
}

#[test]
fn the_page_gets_the_order_that_new_work_uses() {
    let (_dir, sup, s, _) = fixture();
    let now = now_ms();
    for (id, left, days) in [(None, 80, 5), (Some("a"), 50, 1), (Some("b"), 90, 3)] {
        quota::save(&s, &AccountQuota { checked_at_ms: now, ..quota_of(id, &[("Veckogräns", Some(left), now + days * 24 * HOUR, "allowed")]) });
    }
    let order = |s: &Store| sup.account_order(s, Provider::Claude).unwrap().into_iter().map(|(id, _)| id).collect::<Vec<_>>();
    let id = |x: &str| Some(x.to_owned());
    assert_eq!(order(&s), [id("a"), id("b"), None]);
    refused(&s, &Member { account_id: id("a"), provider: Provider::Claude, ..Member::new("t", "x", false) }, "You've hit your session limit");
    assert_eq!(order(&s), [id("b"), None, id("a")]);
    // A saved order counts only while the owner has chosen to use it.
    account_choice::shift(&s, Provider::Claude, None, true).unwrap();
    assert_eq!(order(&s), [id("b"), None, id("a")]);
    set_automatic(&s, false).unwrap();
    assert_eq!(order(&s), [None, id("a"), id("b")]);
    set_automatic(&s, true).unwrap();
    assert!(automatic(&s));
}

#[test]
fn a_temporary_limit_on_credits_never_becomes_a_retry_loop() {
    let (_dir, sup, mut s, lead) = fixture();
    let mut m = lead.clone();
    (m.provider, m.model) = (Provider::OpenCode, "deepseek/deepseek-flash".into());
    s.update_member(&m).unwrap();
    let msg = s.send_message(&m.team_id, USER, "lead", "Hej").unwrap();
    refused(&s, &m, "429 Too Many Requests");
    assert!(!sup.rotate_account(&s, &m, &[msg.id.clone()], "429 Too Many Requests"));
    let mut rt = MemberRuntime { status: RunStatus::Error, last_error: Some("429 Too Many Requests".into()), updated_at: now_ms(), ..s.runtime(&m.id) };
    assert!(!sup.account_wait_over(&s, &m, &rt, &[msg.clone()]).unwrap(), "started again at once");
    rt.updated_at -= RETRY_RATE_MS;
    assert!(sup.account_wait_over(&s, &m, &rt, &[msg]).unwrap());
}

#[test]
fn work_that_waited_goes_on_when_the_owner_opens_an_account_early() {
    let (_dir, sup, mut s, lead) = fixture();
    let msg = s.send_message(&lead.team_id, USER, "lead", HARD).unwrap();
    claude_is_full(&s);
    quota::save(&s, &quota_of(None, &[]));
    refused(&s, &lead, "usage limit reached");
    let rt = MemberRuntime { status: RunStatus::Error, last_error: Some("usage limit reached".into()), ..s.runtime(&lead.id) };
    assert!(!sup.account_wait_over(&s, &lead, &rt, std::slice::from_ref(&msg)).unwrap());
    reopened(&s, Provider::Claude, None);
    assert!(sup.account_wait_over(&s, &lead, &rt, &[msg]).unwrap());
}

#[test]
fn an_empty_balance_is_told_once_and_never_leads_to_a_bill() {
    let (_dir, sup, mut s, lead) = fixture();
    let mut m = lead.clone();
    (m.provider, m.model) = (Provider::OpenCode, "deepseek/deepseek-flash".into());
    s.update_member(&m).unwrap();
    s.put_secret("OPENROUTER_API_KEY", "sealed", "masked", true, "test").unwrap();
    s.put_secret("OPENAI_API_KEY", "sealed", "masked", true, "test").unwrap();
    plan_only(&s, Provider::Codex);
    assert!(choose(&sup, &mut s, &m, USER, "Hej").is_some());
    refused(&s, &m, "402 Insufficient Balance");
    crate::service_rules::set_mode(&s, &Scope::All, Service::Codex, Some(crate::service_rules::Mode::Never)).unwrap();
    assert!(choose(&sup, &mut s, &m, USER, "Hej").is_none(), "continued on a key that is billed afterwards");
    crate::service_rules::set_mode(&s, &Scope::All, Service::Codex, None).unwrap();
    for _ in 0..3 {
        // The shared key is held back, so this is the Codex subscription.
        let next = choose(&sup, &mut s, &m, USER, "Hej").unwrap();
        assert!(next.provider == Provider::Codex && uses_subscription(&s, &next), "continued on a key that is billed afterwards");
    }
    let told = chat(&s, &m.team_id);
    assert_eq!(told.iter().filter(|t| t.contains("DeepSeek-saldot är slut")).count(), 1, "{told:?}");
    credits::note(&s, Some(credits::Balance { usd: 5.0, available: true }));
    assert!(choose(&sup, &mut s, &m, USER, "Hej").is_some());
}

#[test]
fn simple_background_work_spares_a_scarce_subscription_but_uses_expiring_room_first() {
    let (_dir, sup, mut s, lead) = fixture();
    let dev = Member { model: "claude-sonnet-5-5".into(), ..Member::new(&lead.team_id, "dev", false) };
    s.add_member(&dev).unwrap();
    s.put_secret("DEEPSEEK_API_KEY", "sealed", "masked", true, "test").unwrap();
    let left = |s: &Store, pct, days: i64| for id in [None, Some("a"), Some("b")] {
        quota::save(s, &AccountQuota { checked_at_ms: now_ms(), ..quota_of(id, &[("Veckogräns", Some(pct), now_ms() + days * 24 * HOUR, "allowed")]) });
    };
    left(&s, 20, 1);
    assert_eq!(choose(&sup, &mut s, &dev, "lead", "Byt rubriken").unwrap().provider, Provider::Claude);
    forget(&s, &fresh_key(&dev.id));
    left(&s, 20, 5);
    assert_eq!(choose(&sup, &mut s, &dev, "lead", HARD).unwrap().provider, Provider::Claude);
    forget(&s, &fresh_key(&dev.id));
    assert_eq!(choose(&sup, &mut s, &dev, "lead", "Byt rubriken").unwrap().model, "deepseek/deepseek-flash");
}

#[test]
fn a_coding_team_changes_planner_and_reviewer_together() {
    let (_dir, sup, mut s, _) = fixture();
    crate::adaptive::set_default_service(&s, Provider::Claude).unwrap();
    crate::delegation::delegate(&mut s, "Product", "Fix the typo", Some(&["developer".into()])).unwrap();
    let team = s.team_by_name("Product").unwrap().unwrap().id;
    claude_is_full(&s);
    plan_only(&s, Provider::Codex);
    let lead = s.lead(&team).unwrap();
    let inbox = s.pending_inbox(&lead.id).unwrap();
    let (moved, ..) = sup.account_for_turn(&s, &lead, &s.runtime(&lead.id), inbox).unwrap().unwrap();
    assert_eq!(moved.provider, Provider::Codex);
    let reviewer = s.member_by_name(&team, "reviewer").unwrap().unwrap();
    assert_eq!(reviewer.provider, Provider::Codex);
    // A rule moves the developer too.
    let dev = s.member_by_name(&team, "developer").unwrap().unwrap();
    crate::service_rules::set_mode(&s, &Scope::All, Service::DeepseekGo, Some(crate::service_rules::Mode::Never)).unwrap();
    let ready = choose(&sup, &mut s, &dev, &moved.name, "Fix the typo").unwrap();
    assert_eq!(ready.provider, Provider::Codex);
}

#[test]
fn only_a_new_task_lets_an_open_conversation_follow_the_order() {
    let (_dir, sup, mut s, lead) = fixture();
    let dev = Member::new(&lead.team_id, "dev", false);
    s.add_member(&dev).unwrap();
    for title in ["One", "Two"] {
        s.create_task(&lead.team_id, title, "", Some("dev"), "lead").unwrap();
    }
    let week = |s: &Store, id: Option<&str>, days: i64| quota::save(s, &AccountQuota {
        checked_at_ms: now_ms(), ..quota_of(id, &[("Veckogräns", Some(50), now_ms() + days * 24 * HOUR, "allowed")]) });
    for (id, days) in [(None, 1), (Some("a"), 3), (Some("b"), 6)] { week(&s, id, days); }
    assert_eq!(choose(&sup, &mut s, &dev, "lead", "Start #1").unwrap().account_id, None);
    s.update_runtime(&dev.id, |r| r.session_id = Some("one".into())).unwrap();
    settled(&s, &dev);
    week(&s, None, 7);
    assert_eq!(choose(&sup, &mut s, &dev, "lead", "More on #1").unwrap().account_id, None, "moved in the middle of a task");
    assert_eq!(choose(&sup, &mut s, &dev, "lead", "Start #2").unwrap().account_id.as_deref(), Some("a"));
}

#[test]
fn background_work_stops_at_the_main_chats_reserve() {
    let (dir, sup, mut s, lead) = fixture();
    crate::assistant::ensure(&mut s, dir.path()).unwrap();
    let mut anton = s.member_by_name(crate::assistant::ID, crate::assistant::NAME).unwrap().unwrap();
    (anton.provider, anton.model) = (Provider::Claude, "opus".into());
    s.update_member(&anton).unwrap();
    let dev = Member::new(&lead.team_id, "dev", false);
    s.add_member(&dev).unwrap();
    claude_is_full(&s);
    quota::save(&s, &quota_of(None, &[("Veckogräns", Some(9), now_ms() + HOUR, "allowed")]));
    assert!(choose(&sup, &mut s, &dev, "lead", "Fix it").is_none());
    assert!(s.runtime(&dev.id).activity.starts_with(KEPT));
    assert!(choose(&sup, &mut s, &anton, USER, "Hej").is_some(), "the main chat could not answer");
}

/// The agent has stopped waiting when the owner says yes. The yes only holds for a day.
#[test]
fn the_owners_yes_to_a_command_does_not_wait_behind_the_reserve() {
    let (_dir, _sup, mut s, lead) = fixture();
    let dev = Member::new(&lead.team_id, "dev", false);
    s.add_member(&dev).unwrap();
    for (yes, starts) in [(false, false), (true, true)] {
        let id = s.create_permission(&dev.team_id, "dev", "git push", r#"{"command":"git push"}"#).unwrap().id;
        s.decide_permission(&id, yes, None).unwrap();
        s.set_meta(&format!("push_waiting:{}:{id}", dev.team_id), "0 dev").unwrap();
        crate::gate::report_answers(&mut s, &dev.team_id).unwrap();
        let inbox = s.pending_inbox(&dev.id).unwrap();
        let told = inbox.last().expect("the agent was not told");
        assert!(told.from == "jarvis" && told.text.contains("git push"), "{told:?}");
        assert_eq!(owner_job::covers(&s, &dev, std::slice::from_ref(told)).unwrap(), starts);
        assert_eq!(Terms::of(&s, &dev, std::slice::from_ref(told), false).unwrap().own, starts);
    }
}

/// The main chat on Claude and two threads, opened the way the owner does it.
fn chats(s: &mut Store, dir: &std::path::Path) -> (Member, Member, Member) {
    use crate::{assistant, threads};
    assistant::ensure(s, dir).unwrap();
    let mut anton = s.member_by_name(assistant::ID, assistant::NAME).unwrap().unwrap();
    (anton.provider, anton.model, anton.account_id) = (Provider::Claude, "opus".into(), None);
    s.update_member(&anton).unwrap();
    let mut open = |name| {
        let id = threads::create(s, dir, name, None).unwrap().id;
        s.member_by_name(&id, assistant::NAME).unwrap().unwrap()
    };
    let (one, two) = (open("One"), open("Two"));
    (anton, one, two)
}

#[test]
fn threads_leave_the_reserve_to_the_owner_and_follow_their_own_rules() {
    use crate::service_rules::{self as rules, Mode, Rule};
    let (dir, sup, mut s, _) = fixture();
    let (anton, one, two) = chats(&mut s, dir.path());
    claude_is_full(&s);
    quota::save(&s, &quota_of(None, &[("Veckogräns", Some(9), now_ms() + HOUR, "allowed")]));
    assert!(delegated(&sup, &mut s, &one).is_none(), "automatic work used the owner's reserve");
    assert!(s.runtime(&one.id).activity.starts_with(KEPT));
    assert!(choose(&sup, &mut s, &anton, USER, HARD).is_some(), "the main chat could not answer");
    // A thread's rule applies to that thread only.
    quota::save(&s, &quota_of(None, &[("Veckogräns", Some(90), now_ms() + HOUR, "allowed")]));
    plan_only(&s, Provider::Codex);
    rules::set_mode(&s, &Scope::Thread(one.team_id.clone()), Service::Claude, Some(Mode::Never)).unwrap();
    assert_eq!(choose(&sup, &mut s, &one, USER, HARD).unwrap().provider, Provider::Codex);
    assert_eq!(choose(&sup, &mut s, &two, USER, HARD).unwrap().provider, Provider::Claude);
    assert_eq!(choose(&sup, &mut s, &anton, USER, HARD).unwrap().provider, Provider::Claude);
    rules::set(&s, &Scope::Thread(two.team_id.clone()), Rule::only(&[Service::Claude])).unwrap();
    claude_is_full(&s);
    assert!(choose(&sup, &mut s, &two, USER, HARD).is_none(), "left the only allowed service");
    assert!(s.runtime(&two.id).activity.starts_with(WAITING));
}

#[test]
fn a_new_thread_gets_the_owners_choice_and_not_the_account_a_limit_led_to() {
    let (dir, sup, mut s, _) = fixture();
    let (anton, ..) = chats(&mut s, dir.path());
    quota::save(&s, &quota_of(None, &[("Veckogräns", Some(0), now_ms() + HOUR, "rejected")]));
    assert!(choose(&sup, &mut s, &anton, USER, "Hej").unwrap().account_id.is_some());
    let id = crate::threads::create(&mut s, dir.path(), "Three", None).unwrap().id;
    assert_eq!(s.member_by_name(&id, crate::assistant::NAME).unwrap().unwrap().account_id, None);
}

#[test]
fn a_new_model_or_service_keeps_the_conversation_and_the_owners_account() {
    let (dir, sup, mut s, _) = fixture();
    let (anton, ..) = chats(&mut s, dir.path());
    s.send_message(&anton.team_id, USER, &anton.name, "Use the blue layout").unwrap();
    let mut next = anton.clone();
    for (provider, model) in [(Provider::Claude, "claude-opus-5-6"), (Provider::Codex, "gpt-6.3-astra")] {
        s.update_runtime(&anton.id, |r| r.session_id = Some("old".into())).unwrap();
        (next.provider, next.model) = (provider, model.into());
        crate::assistant::configure(&mut s, &next).unwrap();
        assert!(s.runtime(&anton.id).session_id.is_none());
        assert!(handoff(&s, &next, &[]).unwrap().contains("Use the blue layout"), "{model} forgot the conversation");
        settled(&s, &next);
        assert!(handoff(&s, &next, &[]).is_none());
    }
    // A model that the owner picks while Anton is on another account stays after the reset.
    (next.provider, next.model) = (Provider::Claude, "opus".into());
    crate::assistant::configure(&mut s, &next).unwrap();
    quota::save(&s, &quota_of(None, &[("Veckogräns", Some(0), now_ms() + HOUR, "rejected")]));
    let mut moved = choose(&sup, &mut s, &next, USER, "Hej").unwrap();
    assert!(moved.account_id.is_some());
    settled(&s, &moved);
    moved.model = "claude-opus-5-6".into();
    crate::assistant::configure(&mut s, &moved).unwrap();
    assert_eq!(owner_choice(&s, &moved).model, "claude-opus-5-6");
    assert_eq!(owner_choice(&s, &moved).account_id, None);
}

#[test]
fn the_owners_stop_wins_over_waiting_and_account_changes() {
    let (_dir, sup, mut s, lead) = fixture();
    claude_is_full(&s);
    let msg = s.send_message(&lead.team_id, USER, "lead", HARD).unwrap();
    let seen = s.runtime(&lead.id);
    let stop = |s: &Store| s.update_runtime(&lead.id, |r| {
        r.status = RunStatus::Paused;
        r.activity = "Stoppad av dig".into();
        r.updated_at = now_ms() + 1;
    }).unwrap();
    // The stop arrives while the scheduler compares accounts.
    stop(&s);
    assert!(sup.account_for_turn(&s, &lead, &seen, vec![msg.clone()]).unwrap().is_none());
    let rt = s.runtime(&lead.id);
    assert_eq!((rt.status, rt.activity.as_str()), (RunStatus::Paused, "Stoppad av dig"));
    // It also wins over a refused turn that could continue on another account.
    quota::save(&s, &quota_of(Some("b"), &[("Veckogräns", Some(90), now_ms() + HOUR, "allowed")]));
    assert!(!sup.rotate_account(&s, &lead, &[msg.id], "usage limit reached"));
    assert_eq!(s.member(&lead.id).unwrap().account_id, None);
    assert_eq!(s.runtime(&lead.id).status, RunStatus::Paused);
    let rt = MemberRuntime { last_error: Some("usage limit reached".into()), ..s.runtime(&lead.id) };
    assert!(!continues_by_itself(&s, &lead, &rt), "a stopped agent would start after the reset");
}

#[test]
fn a_paused_account_is_never_used() {
    let (_dir, sup, mut s, lead) = fixture();
    account_choice::set_paused(&s, Provider::Claude, None, true).unwrap();
    account_choice::set_paused(&s, Provider::Claude, Some("a"), true).unwrap();
    s.update_runtime(&lead.id, |r| r.session_id = Some("old".into())).unwrap();
    assert_eq!(choose(&sup, &mut s, &lead, USER, "Hej").unwrap().account_id.as_deref(), Some("b"));
    account_choice::set_paused(&s, Provider::Claude, Some("b"), true).unwrap();
    assert!(choose(&sup, &mut s, &lead, USER, "Hej").is_none());
    assert_eq!(s.runtime(&lead.id).activity, PAUSED);
}

const NOBODY: &str = "account_rotation_released_v1";

fn sign_out(s: &Store, ids: &[Option<&str>]) {
    for id in ids {
        note_login(s, Provider::Claude, *id, &Login::SignedOut("expired".into()));
    }
}

#[test]
fn a_missing_sign_in_never_starts_a_paused_account() {
    let (_dir, sup, mut s, lead) = fixture();
    account_choice::set_paused(&s, Provider::Claude, None, true).unwrap();
    account_choice::set_paused(&s, Provider::Claude, Some("a"), true).unwrap();
    sign_out(&s, &[Some("b")]);
    assert_eq!(choose(&sup, &mut s, &lead, USER, "Hej").unwrap().account_id.as_deref(), Some("b"), "a paused account started");
    let msg = s.pending_inbox(&lead.id).unwrap().remove(0);
    assert_eq!(sup.account_for_quick(&s, &s.lead(&lead.team_id).unwrap(), &msg).unwrap().0.account_id.as_deref(), Some("b"));
}

#[test]
fn a_missing_sign_in_never_starts_a_forbidden_service() {
    use crate::service_rules::{self as rules, Mode};
    let (_dir, sup, mut s, lead) = fixture();
    claude_is_full(&s);
    plan_only(&s, Provider::Codex);
    let moved = choose(&sup, &mut s, &lead, USER, HARD).unwrap();
    assert_eq!(moved.provider, Provider::Codex);
    settled(&s, &moved);
    for id in [None, Some("a"), Some("b")] {
        quota::save(&s, &quota_of(id, &[]));
    }
    sign_out(&s, &[None, Some("a"), Some("b")]);
    rules::set_mode(&s, &Scope::All, Service::Codex, Some(Mode::Never)).unwrap();
    assert_eq!(choose(&sup, &mut s, &moved, USER, HARD).unwrap().provider, Provider::Claude, "a forbidden service started");
}

#[test]
fn a_new_attempt_at_a_guessed_limit_never_starts_a_paused_or_forbidden_account() {
    use crate::service_rules::{self as rules, Mode};
    let (_dir, sup, mut s, lead) = fixture();
    claude_is_full(&s);
    quota::save(&s, &quota_of(None, &[]));
    refused(&s, &lead, "usage limit reached");
    std::thread::sleep(std::time::Duration::from_millis(5));
    assert!(choose(&sup, &mut s, &lead, USER, HARD).is_some(), "the owner could not ask for a new attempt");
    account_choice::set_paused(&s, Provider::Claude, None, true).unwrap();
    assert!(choose(&sup, &mut s, &lead, USER, HARD).is_none(), "a paused account started");
    account_choice::set_paused(&s, Provider::Claude, None, false).unwrap();
    rules::set_mode(&s, &Scope::All, Service::Claude, Some(Mode::Never)).unwrap();
    assert!(choose(&sup, &mut s, &lead, USER, HARD).is_none(), "a forbidden service started");
}

#[test]
fn an_account_billed_per_use_stays_unused_while_it_is_paused() {
    let (_dir, sup, mut s, lead) = fixture();
    let m = Member { provider: Provider::OpenCode, model: "openrouter/some/model".into(), ..lead.clone() };
    s.update_member(&m).unwrap();
    s.add_account(&Account { id: "o".into(), name: "o".into(), provider: Provider::OpenCode, config_dir: String::new(), created_at: 0 }).unwrap();
    account_choice::set_paused(&s, Provider::OpenCode, Some("o"), true).unwrap();
    let msg = s.send_message(&m.team_id, USER, "lead", "Hej").unwrap();
    assert!(!sup.rotate_account(&s, &m, &[msg.id], "429 Too Many Requests"), "moved to a paused account");
    assert_eq!(s.member(&m.id).unwrap().account_id, None);
    account_choice::set_paused(&s, Provider::OpenCode, None, true).unwrap();
    assert!(choose(&sup, &mut s, &m, USER, "Hej").is_none(), "a paused account started");
}

#[test]
fn an_automatic_change_of_service_keeps_the_owners_stop() {
    let (_dir, sup, mut s, _) = fixture();
    crate::adaptive::set_default_service(&s, Provider::Claude).unwrap();
    crate::delegation::delegate(&mut s, "Product", "Fix the typo", Some(&["developer".into()])).unwrap();
    let team = s.team_by_name("Product").unwrap().unwrap().id;
    claude_is_full(&s);
    plan_only(&s, Provider::Codex);
    let (lead, reviewer) = (s.lead(&team).unwrap(), s.member_by_name(&team, "reviewer").unwrap().unwrap());
    s.update_runtime(&lead.id, |r| {
        r.status = RunStatus::Paused;
        r.activity = "Stoppad av dig".into();
    }).unwrap();
    assert_eq!(choose(&sup, &mut s, &reviewer, &lead.name, "Review it").unwrap().provider, Provider::Codex);
    assert_eq!(s.lead(&team).unwrap().provider, Provider::Codex);
    let rt = s.runtime(&lead.id);
    assert_eq!((rt.status, rt.activity.as_str()), (RunStatus::Paused, "Stoppad av dig"));
}

/// A value that SQLite returns but that is not text, which is how a failed read looks.
fn damage(s: &Store, key: &str) {
    s.conn().execute("INSERT OR REPLACE INTO meta(key,value) VALUES(?1, x'ff')", [key]).unwrap();
}

#[test]
fn work_waits_while_the_owners_rules_cannot_be_read() {
    for key in ["service_rules", "account_choice"] {
        let (_dir, sup, mut s, lead) = fixture();
        damage(&s, key);
        assert!(choose(&sup, &mut s, &lead, USER, "Hej").is_none(), "{key} was ignored");
        assert!(is_waiting(&s.runtime(&lead.id).activity));
        s.set_meta(key, "{}").unwrap();
        assert!(choose(&sup, &mut s, &lead, USER, "Hej").is_some());
    }
}

#[test]
fn credits_wait_while_their_limit_or_balance_cannot_be_read() {
    for key in ["credits_limit:deepseek", "credits:deepseek", "prefs"] {
        let (_dir, sup, mut s, lead) = fixture();
        let m = Member { provider: Provider::OpenCode, model: "deepseek/deepseek-flash".into(), ..lead.clone() };
        s.update_member(&m).unwrap();
        assert!(choose(&sup, &mut s, &m, USER, "Hej").is_some());
        damage(&s, key);
        assert!(choose(&sup, &mut s, &m, USER, "Hej").is_none(), "{key} was ignored");
        assert!(chat(&s, &m.team_id).iter().all(|t| !t.contains("saldot är slut")), "a failed read was called an empty balance");
    }
}

#[test]
fn accounts_left_by_the_old_rotation_are_not_the_owners_choice() {
    let (dir, sup, s, lead) = fixture();
    let db = dir.path().join("test.db");
    let dev = Member { account_id: Some("a".into()), ..Member::new(&lead.team_id, "dev", false) };
    s.add_member(&dev).unwrap();
    s.update_member(&Member { account_id: Some("a".into()), ..lead.clone() }).unwrap();
    s.update_runtime(&dev.id, |r| r.session_id = Some("open".into())).unwrap();
    s.conn().execute("DELETE FROM meta WHERE key=?1", [NOBODY]).unwrap();
    for (id, days) in [(None, 6), (Some("a"), 5), (Some("b"), 1)] {
        quota::save(&s, &AccountQuota { checked_at_ms: now_ms(), ..quota_of(id, &[("Veckogräns", Some(50), now_ms() + days * 24 * HOUR, "allowed")]) });
    }
    drop(s);
    let mut s = Store::open(&db).unwrap();
    assert_eq!(choose(&sup, &mut s, &lead, USER, "Hej").unwrap().account_id.as_deref(), Some("b"), "the old rotation still decided");
    // An open conversation keeps its session until it ends.
    assert_eq!(choose(&sup, &mut s, &dev, USER, "Hej").unwrap().account_id.as_deref(), Some("a"));
    assert!(s.runtime(&dev.id).session_id.is_some());
    assert_eq!(owner_choice(&s, &s.member(&dev.id).unwrap()).account_id, None);
    // A choice made after the upgrade stays.
    s.update_member(&Member { account_id: Some("a".into()), ..s.lead(&lead.team_id).unwrap() }).unwrap();
    forget(&s, &fresh_key(&lead.id));
    drop(s);
    let mut s = Store::open(&db).unwrap();
    assert_eq!(choose(&sup, &mut s, &lead, USER, "Hej").unwrap().account_id.as_deref(), Some("a"), "the owner's choice was removed");
}

#[test]
fn an_almost_used_up_account_never_holds_work_that_another_service_can_take() {
    let (_dir, sup, mut s, lead) = fixture();
    plan_only(&s, Provider::Codex);
    for id in [None, Some("a"), Some("b")] {
        // 99.7 percent used is shown as zero left, and Claude still says "allowed".
        quota::save(&s, &quota_of(id, &[("5-timmarsgräns", Some(0), now_ms() + HOUR, "allowed"), ("Veckogräns", Some(60), now_ms() + 50 * HOUR, "allowed")]));
        s.set_meta(&meter_key(Provider::Claude, id), r#"[0,{"samples":5,"cost":8.0},{"samples":5,"cost":2.0}]"#).unwrap();
    }
    assert_eq!(choose(&sup, &mut s, &lead, USER, HARD).unwrap().provider, Provider::Codex);
}

#[test]
fn only_a_payment_status_stops_the_credits() {
    let (_dir, _sup, s, lead) = fixture();
    let m = Member { provider: Provider::OpenCode, model: "deepseek/deepseek-flash".into(), ..lead };
    for why in ["429 rate limit after 402 ms", "rate limit, request req_402a", "quota of 1402 tokens", "rate limit in line 402", "status 4021"] {
        refused(&s, &m, why);
        assert_eq!(credits::stop(&s, now_ms()), None, "{why}");
    }
    for why in ["HTTP 402", "402 Payment Required", r#"{"statusCode":402,"message":"pay"}"#, "Error code: 402 - no money", "status=402", "Insufficient Balance"] {
        refused(&s, &m, why);
        assert_eq!(credits::stop(&s, now_ms()), Some(credits::Stop::Empty), "{why}");
        credits::note(&s, Some(credits::Balance { usd: 5.0, available: true }));
    }
}

#[test]
fn the_reserve_is_for_everything_the_owner_writes_and_stops_only_automatic_work() {
    let (dir, sup, mut s, lead) = fixture();
    let dev = Member::new(&lead.team_id, "dev", false);
    s.add_member(&dev).unwrap();
    let (_, one, _) = chats(&mut s, dir.path());
    claude_is_full(&s);
    quota::save(&s, &quota_of(None, &[("Veckogräns", Some(9), now_ms() + HOUR, "allowed")]));
    assert!(choose(&sup, &mut s, &dev, "lead", HARD).is_none(), "automatic work used the reserve");
    assert!(delegated(&sup, &mut s, &one).is_none(), "work from the main chat used the reserve");
    for (m, place) in [(&lead, "project"), (&one, "thread")] {
        assert!(choose(&sup, &mut s, m, USER, HARD).is_some(), "the owner could not write in a {place}");
    }
}

/// The owner said "start now" to a team that waited. The lead began, and its developer waited for days.
#[test]
fn a_job_the_owner_starts_covers_the_whole_team_until_it_ends() {
    use crate::delegation::REQUEST;
    let (_dir, sup, mut s, lead) = fixture();
    let dev = Member::new(&lead.team_id, "dev", false);
    s.add_member(&dev).unwrap();
    claude_is_full(&s);
    quota::save(&s, &quota_of(None, &[("Veckogräns", Some(9), now_ms() + HOUR, "allowed")]));
    let begins = |s: &mut Store, m: &Member, from: &str| {
        let msg = Message { id: new_id(), team_id: m.team_id.clone(), from: from.into(), to: m.name.clone(), text: HARD.into(), created_at: now_ms() };
        owner_job::follow(s, m, &[msg]).unwrap();
    };
    let brief = s.send_message(&lead.team_id, USER, "lead", "Bygg klart").unwrap();
    // Anton's own brief, and a lead that only says that the owner wants it.
    begins(&mut s, &lead, REQUEST);
    assert!(choose(&sup, &mut s, &dev, "lead", "Ägaren vill att du börjar nu").is_none(), "the lead's word was enough");
    // The owner's own message covers what the team hands on, in both directions.
    owner_job::follow(&s, &lead, std::slice::from_ref(&brief)).unwrap();
    assert!(choose(&sup, &mut s, &dev, "lead", HARD).is_some(), "the developer waited in the owner's job");
    assert!(choose(&sup, &mut s, &lead, "dev", HARD).is_some(), "the lead could not take the answer");
    begins(&mut s, &dev, "lead");
    begins(&mut s, &lead, "dev");
    assert!(choose(&sup, &mut s, &dev, "lead", HARD).is_some(), "the job ended too early");
    // Planned work still waits, also while the job is on. Once the lead takes it up, the job is over.
    assert!(choose(&sup, &mut s, &lead, "jarvis", HARD).is_none(), "planned work used the reserve");
    begins(&mut s, &lead, "jarvis");
    assert!(choose(&sup, &mut s, &dev, "lead", HARD).is_none(), "the job never ended");
    // The report ends it too.
    owner_job::follow(&s, &lead, std::slice::from_ref(&brief)).unwrap();
    assert!(choose(&sup, &mut s, &dev, "lead", HARD).is_some());
    owner_job::end(&s, &lead.team_id).unwrap();
    assert!(choose(&sup, &mut s, &dev, "lead", HARD).is_none());
    // A progress report does not end it while there are tasks left. A task that lay there since before does not count.
    owner_job::follow(&s, &lead, std::slice::from_ref(&brief)).unwrap();
    s.create_task(&lead.team_id, "Kopior", "", None, "lead").unwrap();
    s.conn().execute("UPDATE tasks SET updated_at=updated_at-25*3600000", []).unwrap();
    owner_job::end(&s, &lead.team_id).unwrap();
    assert!(choose(&sup, &mut s, &dev, "lead", HARD).is_none(), "an old task kept the job going");
    s.conn().execute("UPDATE tasks SET updated_at=?1", [now_ms()]).unwrap();
    owner_job::follow(&s, &lead, std::slice::from_ref(&brief)).unwrap();
    owner_job::end(&s, &lead.team_id).unwrap();
    assert!(choose(&sup, &mut s, &dev, "lead", HARD).is_some(), "a progress report ended the job");
    // Without a new message from the owner it lasts for a week at most.
    s.conn().execute("UPDATE messages SET created_at=created_at-7*24*3600000 WHERE id=?1", [&brief.id]).unwrap();
    assert!(choose(&sup, &mut s, &dev, "lead", HARD).is_none(), "the job lasted for ever");
    s.conn().execute("UPDATE messages SET created_at=?1 WHERE id=?2", rusqlite::params![now_ms(), brief.id]).unwrap();
    assert!(choose(&sup, &mut s, &dev, "lead", HARD).is_some());
    s.conn().execute("UPDATE tasks SET status='done'", []).unwrap();
    owner_job::end(&s, &lead.team_id).unwrap();
    assert!(choose(&sup, &mut s, &dev, "lead", HARD).is_none(), "the job went on after its last task");
    // A new brief that the lead takes up is Anton's own idea, also when there are tasks left.
    s.conn().execute("UPDATE tasks SET status='todo'", []).unwrap();
    owner_job::follow(&s, &lead, std::slice::from_ref(&brief)).unwrap();
    assert!(choose(&sup, &mut s, &dev, "lead", HARD).is_some());
    begins(&mut s, &lead, REQUEST);
    assert!(choose(&sup, &mut s, &dev, "lead", HARD).is_none(), "Anton's next idea used the reserve");
    // A mark without the owner's message behind it is worth nothing.
    begins(&mut s, &lead, USER);
    assert!(choose(&sup, &mut s, &dev, "lead", HARD).is_none(), "an invented message counted as the owner's");
}

/// The owner wrote in the main chat, and only a message in the team's own chat could start the team.
#[test]
fn an_answer_the_owner_presses_in_the_main_chat_starts_the_team_that_waits_there() {
    use crate::{asks, assistant::ID, delegation::REQUEST};
    let (dir, sup, mut s, lead) = fixture();
    let dev = Member::new(&lead.team_id, "dev", false);
    s.add_member(&dev).unwrap();
    let (_, one, _) = chats(&mut s, dir.path());
    claude_is_full(&s);
    quota::save(&s, &quota_of(None, &[("Veckogräns", Some(9), now_ms() + HOUR, "allowed")]));
    let brief = |m: &Member, at: i64| Message { id: new_id(), team_id: m.team_id.clone(), from: REQUEST.into(), to: m.name.clone(), text: HARD.into(), created_at: at };
    let begins = |s: &mut Store, m: &Member, msg: Message| {
        let inbox = vec![msg];
        let place = sup.account_for_turn(s, &s.member(&m.id).unwrap(), &s.runtime(&m.id), inbox.clone()).unwrap();
        if place.is_some() { owner_job::follow(s, m, &inbox).unwrap(); }
        place.is_some()
    };
    let takes = |s: &mut Store, m: &Member, at: i64| begins(s, m, brief(m, at));
    // Anton's own tools, called from `chat`. The time is moved on, so that nothing counts as sent before the press.
    let sends = |s: &mut Store, chat: &str, m: &Member, text: &str| {
        if crate::threads::is_thread(&m.team_id) {
            crate::threads::call(s, chat, "send_to_thread", &serde_json::json!({"thread":m.team_id,"text":text})).unwrap();
        } else {
            crate::delegation::delegate_from(s, chat, "alpha", text, None).unwrap();
        }
        let mut msg = s.messages(&m.team_id, 50).unwrap().into_iter().find(|x| x.text == text).unwrap();
        msg.created_at += 10_000;
        msg
    };
    let anton = s.members(ID).unwrap().remove(0).id;
    let turn = |s: &mut Store, at: i64, status: RunStatus| {
        s.conn().execute("UPDATE inbox SET delivered_at=?2 WHERE member_id=?1 AND delivered_at IS NULL", rusqlite::params![anton, at]).unwrap();
        s.update_runtime(&anton, |r| r.status = status).unwrap();
    };
    let question = |name: &str, id: &str| serde_json::json!({"question":format!("Vänta med {name} till fredag?"),
        "options":[{"label":"Vänta"},{"label":"Starta nu","starts":id}]});
    let press = |s: &mut Store, answer: usize| {
        let id = asks::all(s, ID).unwrap().into_iter().find(|(_, ask)| ask.state == asks::State::Open).unwrap().0;
        asks::answer(s, &sup, ID, &id, answer).unwrap();
    };
    for (m, name) in [(&lead, "alpha"), (&one, "One")] {
        let waited = now_ms();
        let ask = question(name, &m.team_id);
        // The question alone starts nothing, nor does the other answer.
        asks::call(&s, ID, "ask_owner", &ask).unwrap();
        assert!(!takes(&mut s, m, waited), "{name} started before the owner answered");
        press(&mut s, 0);
        assert!(!takes(&mut s, m, waited), "{name} started although the owner chose to wait");
        asks::call(&s, ID, "ask_owner", &ask).unwrap();
        press(&mut s, 1);
        let pressed = now_ms();
        assert!(!takes(&mut s, m, pressed + 1000), "a brief to {name} that no answer led to used the reserve");
        // What Anton sends while he takes up the answer belongs to it. Before and after that it is his own idea.
        let early = sends(&mut s, ID, m, "Före svaret");
        assert!(!begins(&mut s, m, early), "a brief to {name} from before Anton read the answer used the reserve");
        turn(&mut s, pressed + 2000, RunStatus::Working);
        let led_to = sends(&mut s, ID, m, "Kör punkt 2");
        turn(&mut s, pressed + 3000, RunStatus::Idle);
        let after = sends(&mut s, ID, m, "Efter turen");
        s.send_message(ID, USER, crate::assistant::NAME, "Vad blir det för väder?").unwrap();
        turn(&mut s, pressed + 4000, RunStatus::Working);
        let later = sends(&mut s, ID, m, "En ny idé");
        assert!(!begins(&mut s, m, after) && !begins(&mut s, m, later), "a later brief to {name} used the reserve");
        assert!(begins(&mut s, m, led_to), "{name} waited although the owner pressed the button");
        asks::call(&s, ID, "ask_owner", &ask).unwrap();
        press(&mut s, 1);
        if !crate::threads::is_thread(&m.team_id) {
            // Another conversation has nothing to do with the answer, also while Anton takes it up.
            turn(&mut s, pressed + 5000, RunStatus::Working);
            s.update_runtime(&one.id, |r| r.status = RunStatus::Working).unwrap();
            let elsewhere = sends(&mut s, &one.team_id, m, "Från en tråd");
            s.update_runtime(&one.id, |r| r.status = RunStatus::Idle).unwrap();
            assert!(!begins(&mut s, m, elsewhere), "a brief from a thread used the reserve");
        }
        assert!(takes(&mut s, m, waited), "{name} did not start when the owner pressed the button");
        turn(&mut s, 1, RunStatus::Idle);
        s.conn().execute("UPDATE inbox SET delivered_at=1 WHERE member_id=?1", [&anton]).unwrap();
    }
    // The team hands on within the job, as when the owner writes in its own chat.
    assert!(choose(&sup, &mut s, &dev, "lead", HARD).is_some(), "the developer waited in the owner's job");
    // The owner has to see what starts, and a stopped team is not started this way.
    assert!(asks::call(&s, ID, "ask_owner", &question("allt", &lead.team_id)).is_err(), "the button hid what it starts");
    assert!(asks::call(&s, ID, "ask_owner", &question("Anton", ID)).is_err());
    crate::delegation::set_owner_stopped(&s, &lead.team_id, true).unwrap();
    assert!(asks::call(&s, ID, "ask_owner", &question("alpha", &lead.team_id)).is_err(), "a stopped team got a start button");
}

#[test]
fn only_what_the_owner_wrote_goes_before_the_teams() {
    use crate::{assistant::ID, delegation::RESULT};
    let (dir, _sup, mut s, _) = fixture();
    let (anton, one, _) = chats(&mut s, dir.path());
    let terms = |m: &Member, from: &str| {
        let msg = Message { id: new_id(), team_id: m.team_id.clone(), from: from.into(), to: m.name.clone(), text: HARD.into(), created_at: now_ms() };
        let terms = Terms::of(&s, m, &[msg], false).unwrap();
        (terms.own, terms.asked)
    };
    assert_eq!(anton.team_id, ID);
    assert_eq!((terms(&anton, USER), terms(&one, USER)), ((true, true), (true, true)));
    assert_eq!((terms(&anton, RESULT), terms(&anton, crate::assistant::DISCORD)), ((true, false), (true, false)));
    assert_eq!(terms(&one, crate::delegation::REQUEST), (false, false));
}

fn paid_extra(s: &Store) {
    let event = serde_json::json!({"type":"rate_limit_event","rate_limit_info":{
        "status":"allowed","resetsAt":(now_ms() + HOUR) / 1000,"rateLimitType":"five_hour","overageStatus":"allowed","isUsingOverage":true,
        "unifiedWindows":{"five_hour":{"utilization":1.0,"resetsAt":(now_ms() + HOUR) / 1000,"status":"allowed"},
            "seven_day":{"utilization":0.5,"resetsAt":(now_ms() + 50 * HOUR) / 1000,"status":"allowed"}}}});
    quota::update_windows(s, Provider::Claude, None, quota::parse_claude_rate_limit(&event).unwrap());
}

#[test]
fn paid_extra_usage_counts_as_full_until_the_owner_allows_bills() {
    use crate::service_rules::{self as rules, Mode};
    let (_dir, sup, mut s, lead) = fixture();
    s.update_runtime(&lead.id, |r| r.session_id = Some("open".into())).unwrap();
    paid_extra(&s);
    assert!(matches!(status(&s, Provider::Claude, None, now_ms()), Status::Full(_)));
    assert!(choose(&sup, &mut s, &lead, USER, HARD).unwrap().account_id.is_some(), "went on with paid extra usage");
    let (_dir, sup, mut s, lead) = fixture();
    s.update_runtime(&lead.id, |r| r.session_id = Some("open".into())).unwrap();
    paid_extra(&s);
    rules::set_mode(&s, &Scope::All, Service::OtherApi, Some(Mode::Automatic)).unwrap();
    // The hourly reading only knows that the plan is used up.
    quota::save_probe(&s, AccountQuota { checked_at_ms: now_ms() + 1, ..quota_of(None, &[("5-timmarsgräns", Some(0), now_ms() + HOUR, "rejected")]) });
    assert!(matches!(status(&s, Provider::Claude, None, now_ms()), Status::Open(_)));
    assert_eq!(choose(&sup, &mut s, &lead, USER, HARD).unwrap().account_id, None);
}

#[test]
fn a_shared_key_that_bills_is_used_only_when_the_owner_allows_bills() {
    use crate::service_rules::{self as rules, Mode, Rule};
    let (_dir, _sup, s, lead) = fixture();
    let codex = Member { provider: Provider::Codex, ..lead.clone() };
    for name in ["ANTHROPIC_API_KEY", "OPENAI_API_KEY"] {
        s.put_secret(name, &crate::secrets::seal("fixture").unwrap(), "masked", true, "test").unwrap();
    }
    let given = |m: &Member| shared_keys(&s, m.provider, may_bill(&s, &scopes_of(&s, m))).map(|(name, _)| name).collect::<Vec<_>>();
    assert!(uses_subscription(&s, &lead) && uses_subscription(&s, &codex), "a shared key was billed without being asked for");
    assert_eq!((given(&lead), given(&codex)), (vec!["OPENAI_API_KEY".to_owned()], vec!["ANTHROPIC_API_KEY".to_owned()]), "the agent got the key that bills it");
    rules::set_mode(&s, &Scope::All, Service::OtherApi, Some(Mode::Automatic)).unwrap();
    assert!(!uses_subscription(&s, &lead) && !uses_subscription(&s, &codex));
    assert_eq!((given(&lead).len(), given(&codex).len()), (2, 2));
    rules::set(&s, &Scope::Thread(lead.team_id.clone()), Rule::only(&[Service::Claude])).unwrap();
    assert!(uses_subscription(&s, &lead), "the thread's own rule was ignored");
}

#[test]
fn the_reserve_counts_the_main_chat_and_threads_without_any_lead_on_the_service() {
    let (dir, sup, mut s, lead) = fixture();
    let dev = Member::new(&lead.team_id, "dev", false);
    s.add_member(&dev).unwrap();
    let (_, one, _) = chats(&mut s, dir.path());
    s.update_member(&Member { provider: Provider::Codex, model: "gpt-6.3-astra".into(), ..lead }).unwrap();
    claude_is_full(&s);
    quota::save(&s, &quota_of(None, &[("Veckogräns", Some(9), now_ms() + HOUR, "allowed")]));
    assert!(choose(&sup, &mut s, &dev, "lead", HARD).is_none(), "automatic work emptied the account that the main chat uses");
    assert!(choose(&sup, &mut s, &one, USER, HARD).is_some());
}

#[test]
fn waiting_work_says_the_real_reason() {
    let (_dir, sup, mut s, lead) = fixture();
    claude_is_full(&s);
    assert!(choose(&sup, &mut s, &lead, USER, HARD).is_none());
    let plain = s.runtime(&lead.id).activity;
    assert!(plain.starts_with(WAITING));
    s.put_secret("ANTHROPIC_API_KEY", "sealed", "masked", true, "test").unwrap();
    assert!(choose(&sup, &mut s, &lead, USER, HARD).is_none());
    let said = s.runtime(&lead.id).activity;
    assert_eq!(said, format!("Den delade API-nyckeln används inte, eftersom Andra API-nycklar inte står på Automatiskt. {plain}"));
    assert!(is_waiting(&said));
    let why = sup.with_reset_time(&s, &lead, &[], "Not logged in".into());
    assert_eq!(humanize_error(&why), "Den delade API-nyckeln används inte, eftersom Andra API-nycklar inte står på Automatiskt. Inte inloggad. Logga in under Inställningar, Konton.");

    for (key, broken) in [("credits_limit:deepseek", "?"), ("credits:deepseek", "?")] {
        let (_dir, sup, mut s, lead) = fixture();
        let m = Member { provider: Provider::OpenCode, model: "deepseek/deepseek-flash".into(), ..lead };
        s.update_member(&m).unwrap();
        s.set_meta(key, broken).unwrap();
        assert!(choose(&sup, &mut s, &m, USER, "Hej").is_none());
        let said = s.runtime(&m.id).activity;
        assert!(said.starts_with("DeepSeek-saldot eller din gräns för det går inte att läsa") && is_waiting(&said), "{said}");
        // Saving the limit again is what the text asks for.
        credits::set_limit(&s, Some(5.0)).unwrap();
        assert!(choose(&sup, &mut s, &m, USER, "Hej").is_some(), "{key} stayed broken");
    }
}

#[test]
fn every_switch_to_a_billed_service_is_held_back() {
    for name in ["CLAUDE_CODE_USE_BEDROCK", "CLAUDE_CODE_USE_VERTEX", "CLAUDE_CODE_USE_FOUNDRY", "CLAUDE_CODE_USE_GATEWAY"] {
        let mut c = std::process::Command::new("unused");
        providers::apply_shared_env(&mut c, Provider::Claude, false, []);
        assert!(c.get_envs().any(|(k, v)| k == name && v.is_none()), "{name} reached a subscription");
        assert!(crate::secrets::changes_billing(name), "{name} is shared without a warning");
    }
}

#[test]
fn a_model_that_costs_extra_waits_alone_and_says_why() {
    let (_dir, sup, mut s, lead) = fixture();
    let event = |account: Option<&str>, model: &str, extra: bool| {
        let raw = serde_json::json!({"type":"rate_limit_event","rate_limit_info":{"status":"allowed","rateLimitType":"five_hour","isUsingOverage":extra,
            "unifiedWindows":{"five_hour":{"utilization":0.2,"resetsAt":null,"status":"allowed"}}}});
        quota::note_event(&s, Provider::Claude, account, model, quota::parse_claude_rate_limit(&raw).unwrap());
    };
    let accounts = account_choice::all(&s, Provider::Claude).unwrap();
    for account in &accounts {
        event(account.as_deref(), &lead.model, true);
    }
    assert!(costs_extra(&s, &lead, &lead.model) && !costs_extra(&s, &lead, "another"));
    event(None, "another", false);
    assert!(costs_extra(&s, &lead, &lead.model), "another model opened this one");
    event(None, &lead.model, false);
    assert!(!costs_extra(&s, &lead, &lead.model), "the plan covers the model again");
    event(None, &lead.model, true);
    assert!(choose(&sup, &mut s, &lead, USER, HARD).is_none());
    let said = s.runtime(&lead.id).activity;
    assert!(said == PAID_MODEL_TEXT && is_waiting(&said), "{said}");
    assert_eq!(humanize_error(&format!("{INTERRUPTED}{PAID_MODEL}")), PAID_MODEL_TEXT);
}

#[test]
fn every_way_to_start_uses_this_turns_answer_about_bills() {
    use crate::service_rules::{set_mode, Mode};
    let (_dir, sup, mut s, lead) = fixture();
    let task = s.create_task(&lead.team_id, "Paid", "", None, "lead").unwrap();
    set_mode(&s, &Scope::Task(task.id), Service::OtherApi, Some(Mode::Automatic)).unwrap();
    let mut message = |text: &str| s.send_message(&lead.team_id, USER, "lead", text).unwrap();
    let (paid, plain) = (message(&format!("Work on #{}", task.number)), message("Hello"));
    let turn = |msg: &Message| {
        let m = s.member(&lead.id).unwrap();
        sup.account_for_turn(&s, &m, &s.runtime(&m.id), vec![msg.clone()]).unwrap().unwrap().2
    };
    let quick = |msg: &Message| sup.account_for_quick(&s, &s.member(&lead.id).unwrap(), msg).unwrap().1;
    assert!(turn(&paid) && quick(&paid));
    assert!(!quick(&plain), "a quick answer followed the last task");
    assert!(!turn(&plain), "the next turn followed the last task");
    assert!(turn(&paid));
    for id in [None, Some("a"), Some("b")] {
        note_login(&s, Provider::Claude, id, &crate::readiness::Login::SignedOut("Not logged in".into()));
    }
    assert!(!turn(&plain) && !quick(&plain), "a sign-in followed the last task");
}

#[test]
fn a_reading_that_is_a_little_behind_does_not_open_paid_extra_usage() {
    let (_dir, sup, mut s, lead) = fixture();
    claude_is_full(&s);
    quota::save(&s, &quota_of(None, &[]));
    paid_extra(&s);
    let read = |left: u8| {
        quota::save_probe(&s, AccountQuota { checked_at_ms: now_ms() + 1, ..quota_of(None, &[("5-timmarsgräns", Some(left), now_ms() + HOUR, "allowed")]) });
        matches!(status(&s, Provider::Claude, None, now_ms()), Status::Full(_))
    };
    for left in [1, 3, 5] {
        assert!(read(left), "{left} % left opened the account");
    }
    assert!(choose(&sup, &mut s, &lead, USER, HARD).is_none());
    let said = s.runtime(&lead.id).activity;
    assert!(said.starts_with(PAID_WAIT) && is_waiting(&said), "{said}");
    assert!(!said.contains("ny kvot") && !humanize_error(&format!("{INTERRUPTED}{PAID}")).contains("Kvoten tog slut"));
    let read = |left: u8| {
        quota::save_probe(&s, AccountQuota { checked_at_ms: now_ms() + 2, ..quota_of(None, &[("5-timmarsgräns", Some(left), now_ms() + HOUR, "allowed")]) });
        matches!(status(&s, Provider::Claude, None, now_ms()), Status::Full(_))
    };
    assert!(!read(60), "real room did not open the account");
}

#[test]
fn work_on_anton_follows_the_rules_and_the_reserve_and_is_never_billed() {
    use crate::service_rules::{self as rules, Mode, Rule};
    let (_dir, sup, mut s, other) = fixture();
    let team = Team { id: new_id(), name: "Anton".into(), project_path: String::new(), ..s.team(&other.team_id).unwrap() };
    let (lead, dev) = (Member::new(&team.id, "lead", true), Member::new(&team.id, "developer", false));
    s.create_team(&team, &[lead.clone(), dev.clone()]).unwrap();
    s.put_secret("ANTHROPIC_API_KEY", &crate::secrets::seal("fixture").unwrap(), "masked", true, "test").unwrap();
    // The owner allows bills for everything, and even asks for them here.
    rules::set_mode(&s, &Scope::All, Service::OtherApi, Some(Mode::Automatic)).unwrap();
    rules::set(&s, &Scope::Thread(team.id.clone()), Rule { prefer: Some(Service::OtherApi), ..Default::default() }).unwrap();
    let turn = |s: &mut Store, m: &Member, from: &str| {
        let msg = s.send_message(&team.id, from, &m.name, "Fix it").unwrap();
        sup.account_for_turn(s, &s.member(&m.id).unwrap(), &s.runtime(&m.id), vec![msg]).unwrap()
    };
    let (ready, _, billed) = turn(&mut s, &dev, "@self").unwrap();
    assert!(!billed && uses_subscription(&s, &ready), "a self-change was billed");
    assert_eq!(shared_keys(&s, ready.provider, billed).count(), 0, "the agent got the key that bills it");
    assert!(may_bill(&s, &scopes_of(&s, &other)), "the rule for other work changed");
    // Agents set up on such a service do not start there either.
    let mut api = dev.clone();
    (api.provider, api.model) = (Provider::OpenCode, "openrouter/some-model".into());
    s.update_member(&api).unwrap();
    assert!(turn(&mut s, &api, "@self").is_none_or(|(m, ..)| Service::of_member(&m) != Service::OtherApi));
    s.update_member(&dev).unwrap();
    // The reserve is for what the owner writes, also when the work was approved.
    claude_is_full(&s);
    quota::save(&s, &quota_of(None, &[("Veckogräns", Some(9), now_ms() + HOUR, "allowed")]));
    assert!(turn(&mut s, &dev, "@self").is_none());
    assert!(s.runtime(&dev.id).activity.starts_with(KEPT), "{}", s.runtime(&dev.id).activity);
    assert!(turn(&mut s, &lead, USER).is_some());
    rules::set_mode(&s, &Scope::All, Service::Claude, Some(Mode::Never)).unwrap();
    assert!(turn(&mut s, &dev, "@self").is_none() && turn(&mut s, &lead, USER).is_none(), "used a service the owner has forbidden");
}

/// The conversation moves to a service that may not read a folder it has worked with.
#[test]
fn a_handover_leaves_out_what_the_new_service_may_not_read() {
    use crate::assistant::{ID, NAME};
    let (dir, _sup, mut s, _) = fixture();
    crate::assistant::ensure(&mut s, dir.path()).unwrap();
    let mut anton = s.member_by_name(ID, NAME).unwrap().unwrap();
    let post = |id: &str, from: &str, to: &str, text: &str| {
        s.conn().execute("INSERT INTO messages(id,team_id,sender,recipient,text,created_at) VALUES(?1,?2,?3,?4,?5,?6)",
            rusqlite::params![id, ID, from, to, text, now_ms()]).unwrap();
    };
    post("q1", USER, NAME, "Use the blue layout");
    post("a1", NAME, USER, "The layout is blue");
    post("result-r1", crate::delegation::RESULT, NAME, "Project: Island Demo. Request: r1.\nThe bridge is violet");
    post("a2", NAME, USER, "They painted it violet");
    post("q2", USER, NAME, "Never show the zebra page");
    crate::brain::taught::observe(&s, &anton, &[s.message("q2").unwrap().unwrap()]).unwrap();
    let lesson = crate::brain::taught::all(&s).unwrap().remove(0);
    s.set_meta(&handoff_key(&anton.id), "1").unwrap();
    anton.provider = Provider::Codex;
    assert!(handoff(&s, &anton, &[]).unwrap().contains("painted it violet"));
    anton.provider = Provider::Claude;
    let text = handoff(&s, &anton, &[]).unwrap();
    assert!(text.contains("blue layout") && text.contains("layout is blue"), "{text}");
    assert!(!text.contains("violet"), "{text}");
    assert!(text.contains("Island Demo") && text.contains("QA-A1"), "the reader must know that the project reported: {text}");
    crate::brain::taught::forget(&s, &lesson).unwrap();
    assert!(!handoff(&s, &anton, &[]).unwrap().contains("zebra"), "the owner had it forgotten");
}

#[test]
fn a_session_does_not_go_on_with_a_model_that_may_read_less() {
    let (_dir, _sup, s, lead) = fixture();
    let put = |model: &str| {
        s.update_member(&Member { provider: Provider::OpenCode, model: model.into(), ..s.member(&lead.id).unwrap() }).unwrap();
        s.runtime(&lead.id).session_id
    };
    put(crate::adaptive::FLASH);
    s.update_runtime(&lead.id, |r| r.session_id = Some("old".into())).unwrap();
    assert_eq!(put("deepseek/deepseek-flash").as_deref(), Some("old"));
    assert_eq!(put("openrouter/anthropic/claude-sonnet-5-6"), None, "what the session has read went to a service that may not read it");
}
