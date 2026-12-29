//! Several subscriptions of one service, with temporary profiles and the fake agent.
//! No test signs in, opens a connection or reads the computer's own accounts.

use jarvis_core::model::*;
use jarvis_core::org::list_runs_for_team;
use jarvis_core::providers::CliCommand;
use jarvis_core::quota::{self, AccountQuota, QuotaWindow};
use jarvis_core::store::Store;
use jarvis_core::supervisor::{accounts::status, LaunchOptions, Supervisor};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Env {
    dir: tempfile::TempDir,
    sup: Supervisor,
    team: String,
}

impl Drop for Env {
    fn drop(&mut self) {
        self.sup.stop_all_and_wait(Duration::from_secs(5));
    }
}

impl Env {
    /// A launched team where every agent uses the fake Claude account.
    fn new(accounts: &[&str], workers: &[&str]) -> Env {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jarvis.db");
        let project = dir.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        let mut s = Store::open(&db).unwrap();
        let team = Team {
            id: new_id(),
            name: "alpha".into(),
            description: String::new(),
            project_path: project.display().to_string(),
            permission_mode: PermissionMode::Full,
            isolate_plugins: true,
            created_at: now_ms(),
        };
        let mut members = vec![Member::new(&team.id, "lead", true)];
        members.extend(workers.iter().map(|name| Member::new(&team.id, name, false)));
        for m in &mut members {
            m.model = "account".into();
        }
        s.create_team(&team, &members).unwrap();
        for id in accounts {
            let profile = dir.path().join("accounts").join(id);
            // Existing folders keep the owner's own plugins from being linked into the test.
            for sub in ["skills", "plugins", "agents", "commands"] {
                std::fs::create_dir_all(profile.join(sub)).unwrap();
            }
            std::fs::write(profile.join("fake-profile"), "").unwrap();
            s.add_account(&Account {
                id: id.to_string(),
                name: format!("Konto {id}"),
                provider: Provider::Claude,
                config_dir: profile.display().to_string(),
                created_at: now_ms(),
            }).unwrap();
        }
        let fake = PathBuf::from(env!("CARGO_BIN_EXE_jarvis-fake-agent"));
        let sup = Supervisor::new(db, dir.path().join("data"), "unused-mcp".into(),
            Arc::new(move |_| Some(CliCommand::plain(fake.clone()))));
        sup.use_single_voice();
        sup.launch(&team.id, LaunchOptions::default()).unwrap();
        Env { dir, sup, team: team.id }
    }

    fn store(&self) -> Store {
        Store::open(&self.dir.path().join("jarvis.db")).unwrap()
    }

    fn profile(&self, id: &str) -> PathBuf {
        self.dir.path().join("accounts").join(id)
    }

    fn behave(&self, id: &str, how: &str) {
        std::fs::write(self.profile(id).join("behavior"), how).unwrap();
    }

    fn sessions(&self, id: &str) -> Vec<(String, String)> {
        std::fs::read_dir(self.profile(id).join("sessions")).into_iter().flatten().flatten()
            .map(|f| (f.file_name().to_string_lossy().to_string(), std::fs::read_to_string(f.path()).unwrap()))
            .collect()
    }

    fn member(&self, name: &str) -> Member {
        self.store().member_by_name(&self.team, name).unwrap().unwrap()
    }

    fn put(&self, name: &str, account: Option<&str>) {
        let mut m = self.member(name);
        m.account_id = account.map(str::to_string);
        self.store().update_member(&m).unwrap();
    }

    fn send(&self, to: &str, text: &str) -> Message {
        self.store().send_message(&self.team, USER, to, text).unwrap()
    }

    fn runs(&self) -> usize {
        list_runs_for_team(&self.store(), &self.team, 100).unwrap().len()
    }

    fn until(&self, what: &str, done: impl Fn(&Store) -> bool) {
        let s = self.store();
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(20) {
            self.sup.tick_at(now_ms()).unwrap();
            if done(&s) {
                return;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        let agents: Vec<_> = s.members(&self.team).unwrap().into_iter()
            .map(|m| (m.name.clone(), m.account_id.clone(), s.runtime(&m.id), s.pending_inbox(&m.id).unwrap().len(), status(&s, m.provider, m.account_id.as_deref(), now_ms())))
            .collect();
        let logs: Vec<_> = s.recent_logs(&self.team, 30).unwrap().into_iter().map(|l| l.text).collect();
        panic!("timed out waiting for: {what}\n{} runs at {}\n{agents:#?}\n{logs:#?}", self.runs(), now_ms());
    }

    fn tick_for(&self, ms: u64) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(ms) {
            self.sup.tick_at(now_ms()).unwrap();
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn turns(&self, name: &str, count: i64) {
        let id = self.member(name).id;
        self.until(&format!("{name} finishes turn {count}"), |s| s.runtime(&id).turns == count && !self.sup.is_running(&id));
    }

    /// Remaining percent in the short and the weekly window. Zero is a refused window.
    fn quota(&self, account: Option<&str>, short: u8, week: u8, resets_in_ms: i64) {
        let now = now_ms();
        let window = |label: &str, left: u8| QuotaWindow {
            label: label.into(),
            remaining_pct: Some(left),
            resets_at_ms: Some(now + resets_in_ms),
            status: if left == 0 { "rejected" } else { "allowed" }.into(),
        };
        quota::save(&self.store(), &AccountQuota {
            provider: Provider::Claude,
            account_id: account.map(str::to_string),
            plan: None,
            windows: vec![window("5-timmarsgräns", short), window("Veckogräns", week)],
            note: None,
            checked_at_ms: now,
        });
    }
}

const HOUR: i64 = 3_600_000;

#[test]
fn a_known_limit_moves_the_owners_chat_before_a_turn_is_wasted() {
    let env = Env::new(&["a", "b"], &[]);
    env.quota(None, 60, 0, HOUR);
    // The weekly limit decides: a has more left in the short window, b has more left to use.
    env.quota(Some("a"), 90, 10, HOUR);
    env.quota(Some("b"), 50, 60, HOUR);
    env.send("lead", "Fix the export");
    env.turns("lead", 1);
    assert_eq!(env.member("lead").account_id.as_deref(), Some("b"));
    assert_eq!(env.runs(), 1, "a turn was wasted on an account without quota");
    assert!(env.store().messages(&env.team, 5).unwrap().iter().any(|m| m.to == USER && m.text.starts_with("b: ")));
}

#[test]
fn a_running_conversation_keeps_its_account_while_there_is_room() {
    let env = Env::new(&["a"], &["dev"]);
    env.put("dev", Some("a"));
    env.send("dev", "First");
    env.turns("dev", 1);
    env.quota(Some("a"), 5, 5, HOUR);
    env.quota(None, 100, 100, HOUR);
    env.send("dev", "Second");
    env.turns("dev", 2);
    assert_eq!(env.member("dev").account_id.as_deref(), Some("a"));
    assert_eq!(env.sessions("a").len(), 1, "the conversation was not resumed");
}

#[test]
fn simultaneous_new_conversations_use_different_accounts() {
    let env = Env::new(&["a", "b"], &["dev", "tester"]);
    let hold = env.dir.path().join("project").join("hold");
    std::fs::write(&hold, "").unwrap();
    for name in ["lead", "dev", "tester"] {
        env.send(name, "Start");
    }
    env.until("three parallel turns", |_| ["lead", "dev", "tester"].iter().all(|n| env.sup.is_running(&env.member(n).id)));
    let mut used: Vec<_> = ["lead", "dev", "tester"].iter().map(|n| env.member(n).account_id).collect();
    std::fs::remove_file(&hold).unwrap();
    used.sort();
    assert_eq!(used, [None, Some("a".into()), Some("b".into())]);
    for name in ["lead", "dev", "tester"] {
        env.turns(name, 1);
    }
}

#[test]
fn an_account_chosen_by_the_owner_is_kept_for_new_conversations() {
    let env = Env::new(&["a", "b"], &["dev"]);
    env.quota(Some("a"), 30, 30, HOUR);
    env.quota(Some("b"), 95, 95, HOUR);
    env.put("dev", Some("a"));
    env.send("dev", "Start");
    env.turns("dev", 1);
    assert_eq!(env.member("dev").account_id.as_deref(), Some("a"));
}

#[test]
fn exhausted_accounts_hold_the_message_and_continue_after_the_first_reset() {
    let env = Env::new(&["a"], &[]);
    env.quota(None, 50, 0, 2 * HOUR);
    env.quota(Some("a"), 0, 50, 2_500);
    let sent = env.send("lead", "Fix the export");
    env.tick_for(300);
    assert_eq!(env.runs(), 0, "started without quota");
    let lead = env.member("lead");
    let rt = env.store().runtime(&lead.id);
    assert_eq!(env.store().pending_inbox(&lead.id).unwrap()[0].id, sent.id);
    assert_eq!(rt.status, RunStatus::Idle);
    let (reason, when) = rt.activity.split_once(": ").expect("no reset time shown");
    assert_eq!(reason, "Väntar på ny kvot, fortsätter av sig själv");
    assert!(when.contains(':'), "{when}");
    let updated = rt.updated_at;
    env.tick_for(200);
    assert_eq!(env.store().runtime(&lead.id).updated_at, updated, "every tick rewrote the same status");
    env.turns("lead", 1);
    assert_eq!(env.member("lead").account_id.as_deref(), Some("a"));
    assert_eq!(env.runs(), 1);
}

#[test]
fn a_refusal_on_the_last_account_continues_by_itself_after_the_reset() {
    let env = Env::new(&["a"], &[]);
    env.quota(None, 50, 0, 2 * HOUR);
    env.behave("a", "limit");
    // Claude reports whole seconds.
    let reset = now_ms() / 1000 + 4;
    std::fs::write(env.profile("a").join("rate-limit.json"), serde_json::json!({
        "type":"rate_limit_event","rate_limit_info":{"unifiedWindows":{
            "five_hour":{"status":"rejected","utilization":1.0,"resetsAt":reset}}}
    }).to_string()).unwrap();
    env.send("lead", "Fix the export");
    let lead = env.member("lead").id;
    env.until("refusal", |s| s.runtime(&lead).status == RunStatus::Error && !env.sup.is_running(&lead));
    let shown = jarvis_core::supervisor::humanize_error(&env.store().runtime(&lead).last_error.unwrap());
    assert!(shown.contains("fortsätter av sig själv") && shown.contains(':'), "{shown}");
    env.behave("a", "ok");
    std::fs::remove_file(env.profile("a").join("rate-limit.json")).unwrap();
    env.tick_for(200);
    assert_eq!(env.runs(), 1, "tried again before the reset");
    env.turns("lead", 1);
    assert_eq!(env.runs(), 2);
}

#[test]
fn a_refusal_recorded_after_its_own_reset_is_tried_again_soon() {
    let env = Env::new(&["a"], &[]);
    env.quota(None, 50, 0, 2 * HOUR);
    env.behave("a", "limit");
    let hold = env.dir.path().join("project").join("hold");
    std::fs::write(&hold, "").unwrap();
    env.send("lead", "Fix the export");
    let lead = env.member("lead").id;
    env.until("started", |_| env.sup.is_running(&lead));
    // The limit ends while the refusal is on its way.
    std::fs::write(env.profile("a").join("rate-limit.json"), serde_json::json!({
        "type":"rate_limit_event","rate_limit_info":{"unifiedWindows":{
            "five_hour":{"status":"rejected","utilization":1.0,"resetsAt":now_ms() / 1000 - 1}}}
    }).to_string()).unwrap();
    std::fs::remove_file(&hold).unwrap();
    env.until("refusal", |s| s.runtime(&lead).status == RunStatus::Error && !env.sup.is_running(&lead));
    env.behave("a", "ok");
    std::fs::remove_file(env.profile("a").join("rate-limit.json")).unwrap();
    env.turns("lead", 1);
    assert_eq!(env.runs(), 2);
}

#[test]
fn two_agents_never_keep_switching_between_refusing_accounts() {
    let env = Env::new(&["a", "b"], &["dev"]);
    env.quota(None, 50, 0, HOUR);
    env.behave("a", "limit");
    env.behave("b", "limit");
    let (lead, dev) = (env.member("lead").id, env.member("dev").id);
    env.send("lead", "One");
    env.send("dev", "Two");
    env.until("both agents settle", |s| {
        [&lead, &dev].iter().all(|id| {
            let rt = s.runtime(id);
            !env.sup.is_running(id) && (rt.status == RunStatus::Error || rt.activity.contains("Väntar"))
        })
    });
    env.tick_for(1_000);
    let settled = env.runs();
    assert!(settled <= 4, "{settled} attempts on two accounts");
    env.tick_for(700);
    assert_eq!(env.runs(), settled, "the agents kept trying");
    for id in [&lead, &dev] {
        assert_eq!(env.store().pending_inbox(id).unwrap().len(), 1, "a message was lost");
    }
    // A new request from the owner may test a limit whose reset time is only a guess.
    env.behave(env.member("lead").account_id.as_deref().unwrap(), "ok");
    std::thread::sleep(Duration::from_millis(5));
    env.send("lead", "Try now");
    env.turns("lead", 1);
}

#[test]
fn an_expired_sign_in_is_reported_and_avoided_without_counting_as_a_limit() {
    let env = Env::new(&["a", "b"], &["dev", "tester"]);
    env.quota(None, 50, 0, HOUR);
    env.quota(Some("a"), 100, 100, HOUR);
    env.quota(Some("b"), 40, 40, HOUR);
    env.behave("a", "signed-out");
    env.send("dev", "One");
    env.turns("dev", 1);
    assert_eq!(env.member("dev").account_id.as_deref(), Some("b"));
    assert_eq!(env.runs(), 2);
    let logs = env.store().recent_logs(&env.team, 50).unwrap();
    assert!(logs.iter().any(|l| l.text.contains("Konto a") && l.text.contains("utloggat")), "sign-in was not reported");
    assert!(!logs.iter().any(|l| l.text.contains("Gränsen nådd")));
    assert!(!quota::exhausted(&quota::load(&env.store(), Provider::Claude, Some("a")).unwrap(), now_ms()));
    env.send("tester", "Two");
    env.turns("tester", 1);
    assert_eq!(env.member("tester").account_id.as_deref(), Some("b"));
    assert_eq!(env.runs(), 3, "another agent tried the signed-out account");
}

#[test]
fn a_new_account_receives_the_recent_conversation_and_open_tasks() {
    let env = Env::new(&["a"], &["dev"]);
    env.quota(Some("a"), 20, 20, HOUR);
    env.quota(None, 90, 90, HOUR);
    env.send("dev", "Start");
    env.turns("dev", 1);
    assert_eq!(env.member("dev").account_id, None);
    let s = env.store();
    let mut task = s.create_task(&env.team, "Rebuild the exporter", "Keep the CSV column order", Some("dev"), "lead").unwrap();
    task.status = TaskStatus::InProgress;
    s.update_task(&task).unwrap();
    // Old history that must not crowd out the latest decision or grow without a limit.
    for i in 0..150 {
        s.post_display_message(&env.team, "dev", "lead", &format!("old-{i} {}", "x".repeat(2_000))).unwrap();
    }
    let decision = format!("Decision start {} decision end", "detail ".repeat(500));
    s.post_display_message(&env.team, "lead", "dev", &decision).unwrap();
    s.post_display_message(&env.team, "lead", "user", "not for dev").unwrap();
    env.quota(None, 50, 0, HOUR);
    env.send("dev", "Continue with step seven");
    env.turns("dev", 2);
    let sessions = env.sessions("a");
    assert_eq!(sessions.len(), 1);
    let prompt = &sessions[0].1;
    assert!(prompt.contains(&decision), "a recent message was cut");
    assert!(prompt.contains("Rebuild the exporter") && prompt.contains("Keep the CSV column order"));
    assert!(prompt.contains("old-149") && !prompt.contains("old-3 "));
    assert!(!prompt.contains("not for dev"));
    assert_eq!(prompt.matches("Continue with step seven").count(), 1);
    assert!(prompt.chars().count() < 45_000, "{} characters", prompt.chars().count());
    // The next turn resumes and does not need the summary again.
    env.send("dev", "Step eight");
    env.turns("dev", 3);
    let resumed = &env.sessions("a")[0].1;
    assert!(!resumed.contains("old-149"), "the summary was repeated");
}

#[test]
fn a_refused_conversation_continues_with_its_history_on_the_next_account() {
    let env = Env::new(&["a", "b"], &["dev"]);
    env.quota(None, 50, 0, HOUR);
    env.put("dev", Some("a"));
    env.send("dev", "Use the blue layout");
    env.turns("dev", 1);
    env.behave("a", "limit");
    env.send("dev", "Continue");
    env.turns("dev", 2);
    assert_eq!(env.member("dev").account_id.as_deref(), Some("b"));
    let sessions = env.sessions("b");
    assert!(sessions[0].1.contains("Use the blue layout"), "the conversation was lost: {}", sessions[0].1);
}

#[test]
fn a_changed_account_never_resumes_a_session_from_another_folder() {
    let env = Env::new(&["a", "b"], &["dev"]);
    env.put("dev", Some("a"));
    env.send("dev", "Use the blue layout");
    env.turns("dev", 1);
    env.put("dev", Some("b"));
    env.send("dev", "Continue");
    env.turns("dev", 2);
    assert!(env.sessions("b")[0].1.contains("Use the blue layout"));
    env.store().delete_account("b").unwrap();
    env.send("dev", "Again");
    env.turns("dev", 3);
    assert_eq!(env.runs(), 3, "a session from a removed account was resumed");
}

#[test]
fn parallel_accounts_keep_sessions_and_quota_apart() {
    let env = Env::new(&["a", "b"], &["one", "two"]);
    for (name, id, used) in [("one", "a", 0.25), ("two", "b", 0.75)] {
        env.put(name, Some(id));
        std::fs::write(env.profile(id).join("rate-limit.json"), serde_json::json!({
            "type":"rate_limit_event","rate_limit_info":{"unifiedWindows":{
                "seven_day":{"status":"allowed","utilization":used,"resetsAt":now_ms() / 1000 + 9_000}}}
        }).to_string()).unwrap();
    }
    for turn in 1..=2 {
        env.send("one", &format!("for-one {turn}"));
        env.send("two", &format!("for-two {turn}"));
        env.turns("one", turn);
        env.turns("two", turn);
    }
    for (id, own, other, left) in [("a", "for-one", "for-two", 75), ("b", "for-two", "for-one", 25)] {
        let sessions = env.sessions(id);
        assert_eq!(sessions.len(), 1);
        assert!(sessions[0].0.starts_with(id));
        assert!(sessions[0].1.contains(own) && !sessions[0].1.contains(other));
        let saved = quota::load(&env.store(), Provider::Claude, Some(id)).unwrap();
        assert_eq!(saved.windows[0].remaining_pct, Some(left));
    }
}

#[test]
fn many_threads_share_the_accounts_and_start_together() {
    use jarvis_core::{assistant, threads};
    let env = Env::new(&["a", "b"], &[]);
    let data = env.dir.path().join("data");
    let mut s = env.store();
    assistant::ensure(&mut s, &data).unwrap();
    let mut main = s.member_by_name(assistant::ID, assistant::NAME).unwrap().unwrap();
    (main.provider, main.model, main.account_id) = (Provider::Claude, "account".into(), None);
    s.update_member(&main).unwrap();
    // The week of a ends first and its short window has room for two turns.
    env.quota(None, 100, 100, 6 * HOUR);
    env.quota(Some("a"), 40, 80, HOUR);
    env.quota(Some("b"), 100, 80, 3 * HOUR);
    let mut chats = vec![];
    for i in 0..7 {
        let team = threads::create(&mut s, &data, &format!("Thread {i}"), None).unwrap();
        std::fs::write(std::path::Path::new(&team.project_path).join("hold"), "").unwrap();
        chats.push(team);
    }
    let member = |s: &Store, chat: &str| s.member_by_name(chat, assistant::NAME).unwrap().unwrap();
    for t in &chats {
        s.send_message(&t.id, USER, assistant::NAME, "Start").unwrap();
        env.sup.launch(&t.id, LaunchOptions::default()).unwrap();
    }
    env.until("seven threads at once", |s| chats.iter().all(|t| env.sup.is_running(&member(s, &t.id).id)));
    let on = |id: Option<&str>| chats.iter().filter(|t| member(&s, &t.id).account_id.as_deref() == id).count();
    assert_eq!((on(Some("a")), on(Some("b")), on(None)), (2, 5, 0));
    for t in &chats {
        std::fs::remove_file(std::path::Path::new(&t.project_path).join("hold")).unwrap();
    }
    env.until("seven answers", |s| chats.iter().all(|t| {
        let id = member(s, &t.id).id;
        s.runtime(&id).turns == 1 && !env.sup.is_running(&id)
    }));
    for t in &chats {
        assert_eq!(list_runs_for_team(&s, &t.id, 10).unwrap().len(), 1, "a thread was started twice");
    }
}

#[test]
fn a_failed_thread_starts_again_when_the_main_chat_writes_to_it() {
    use jarvis_core::{assistant, mcp::{call_tool, McpContext}, threads};
    let env = Env::new(&["a"], &[]);
    let data = env.dir.path().join("data");
    let mut s = env.store();
    assistant::ensure(&mut s, &data).unwrap();
    let chat = threads::create(&mut s, &data, "Thread", None).unwrap().id;
    let mut me = s.member_by_name(&chat, assistant::NAME).unwrap().unwrap();
    (me.provider, me.model, me.account_id) = (Provider::Claude, "account".into(), Some("a".into()));
    s.update_member(&me).unwrap();
    env.sup.launch(&chat, LaunchOptions::default()).unwrap();
    s.update_runtime(&me.id, |r| {
        r.status = RunStatus::Error;
        r.last_error = Some("broken".into());
    }).unwrap();
    std::thread::sleep(Duration::from_millis(5));
    let main = McpContext {
        db: s.path().to_owned(), team_id: assistant::ID.into(), member: assistant::NAME.into(), approval_timeout: Duration::ZERO,
    };
    let sent = call_tool(&main, &mut s, "send_to_thread", &serde_json::json!({"thread":chat,"text":"Try again"}));
    assert_eq!(sent["isError"], false, "{sent}");
    env.until("the thread answers", |s| s.runtime(&me.id).turns == 1 && !env.sup.is_running(&me.id));
}

#[test]
fn a_stop_while_waiting_for_quota_lasts_after_the_reset() {
    let env = Env::new(&["a"], &["dev"]);
    env.quota(None, 50, 0, 2 * HOUR);
    env.quota(Some("a"), 0, 50, 1_500);
    env.send("dev", "Fix the export");
    let dev = env.member("dev").id;
    env.until("waiting", |s| s.runtime(&dev).activity.contains("ny kvot"));
    env.sup.owner_stop(&dev).unwrap();
    env.tick_for(2_000);
    assert_eq!(env.runs(), 0, "the reset started an agent that the owner had stopped");
    assert_eq!(env.store().runtime(&dev).status, RunStatus::Paused);
    assert_eq!(env.store().pending_inbox(&dev).unwrap().len(), 1);
    env.sup.resume(&dev).unwrap();
    env.store().set_meta(&format!("agent_state:{dev}"), "active").unwrap();
    env.turns("dev", 1);
}

#[test]
fn a_restart_remembers_refused_accounts_and_where_the_conversation_moved() {
    let mut env = Env::new(&["a", "b"], &["dev"]);
    env.quota(None, 50, 0, HOUR);
    env.put("dev", Some("a"));
    env.behave("a", "limit");
    env.send("dev", "One");
    env.turns("dev", 1);
    assert_eq!((env.runs(), env.member("dev").account_id.as_deref()), (2, Some("b")));
    env.sup.stop_all_and_wait(Duration::from_secs(5));
    let fake = PathBuf::from(env!("CARGO_BIN_EXE_jarvis-fake-agent"));
    env.sup = Supervisor::new(env.dir.path().join("jarvis.db"), env.dir.path().join("data"), "unused-mcp".into(),
        Arc::new(move |_| Some(CliCommand::plain(fake.clone()))));
    env.sup.use_single_voice();
    env.sup.launch(&env.team, LaunchOptions::default()).unwrap();
    env.send("dev", "Two");
    env.turns("dev", 2);
    assert_eq!(env.runs(), 3, "the refused account was tried again after a restart");
    assert_eq!(env.sessions("b").len(), 1);
}

#[test]
fn the_account_that_starts_is_never_the_paused_one() {
    use jarvis_core::{account_choice::set_paused, readiness::Login, supervisor::accounts::note_login};
    let env = Env::new(&["a", "b"], &[]);
    let s = env.store();
    set_paused(&s, Provider::Claude, None, true).unwrap();
    set_paused(&s, Provider::Claude, Some("a"), true).unwrap();
    note_login(&s, Provider::Claude, Some("b"), &Login::SignedOut("expired".into()));
    env.send("lead", "Fix the export");
    env.turns("lead", 1);
    assert_eq!((env.runs(), env.sessions("a").len(), env.sessions("b").len()), (1, 0, 1));
    assert!(s.messages(&env.team, 5).unwrap().iter().any(|m| m.to == USER && m.text.starts_with("b: ")), "another account answered");
}

#[test]
fn a_paid_key_follows_the_rule_of_this_turn_and_not_of_the_last_task() {
    use jarvis_core::service_rules::{set_mode, Mode, Scope, Service};
    let env = Env::new(&[], &[]);
    let s = env.store();
    let mut lead = env.member("lead");
    lead.model = "check-key".into();
    s.update_member(&lead).unwrap();
    s.put_secret("ANTHROPIC_API_KEY", &jarvis_core::secrets::seal("fixture").unwrap(), "masked", true, "test").unwrap();
    let task = s.create_task(&env.team, "Paid", "", None, "lead").unwrap();
    set_mode(&s, &Scope::Task(task.id), Service::OtherApi, Some(Mode::Automatic)).unwrap();
    let answers = |s: &Store| s.messages(&env.team, 20).unwrap().into_iter().filter(|m| m.to == USER).map(|m| m.text).collect::<Vec<_>>();
    env.send("lead", &format!("Work on #{}", task.number));
    env.turns("lead", 1);
    assert!(answers(&s).iter().any(|a| a.contains("[key]")), "the task's own rule was ignored: {:?}", answers(&s));
    env.send("lead", "Hello");
    env.turns("lead", 2);
    let after = answers(&s);
    assert_eq!(after.len(), 2);
    assert_eq!(after.iter().filter(|a| a.contains("[key]")).count(), 1, "a turn without the task was billed: {after:?}");
}

#[test]
fn the_main_chat_hears_that_a_restricted_thread_reported_but_not_what() {
    use jarvis_core::assistant::{self, ID, NAME};
    let env = Env::new(&["a"], &[]);
    let data = env.dir.path().join("data");
    let mut s = env.store();
    assistant::ensure(&mut s, &data).unwrap();
    let mut me = s.member_by_name(ID, NAME).unwrap().unwrap();
    (me.provider, me.model, me.account_id) = (Provider::Claude, "account".into(), Some("a".into()));
    s.update_member(&me).unwrap();
    let folder = env.dir.path().join("island-demo");
    std::fs::create_dir_all(&folder).unwrap();
    let thread = jarvis_core::threads::create(&mut s, &data, "Bridge railing colour", Some(&folder.to_string_lossy())).unwrap().id;
    let db = rusqlite::Connection::open(s.path()).unwrap();
    for (id, text) in [
        ("result-r1", format!("Thread: Bridge railing colour ({thread}). Request: r1.\nThe bridge is violet")),
        ("failed-r2", format!("Thread: Bridge railing colour ({thread}).\nIt stopped with an error and is not done: violet paint ran out")),
        ("result-r3", "Project: Island Demo. Request: r3.\nThe tower is violet".into()),
        ("result-r4", "Project: atlas. Request: r4.\nThe map is green".into()),
    ] {
        db.execute("INSERT INTO messages(id,team_id,sender,recipient,text,created_at) VALUES(?1,?2,'@result',?3,?4,?5)", (id, ID, NAME, &text, now_ms())).unwrap();
        db.execute("INSERT INTO inbox(message_id,member_id,delivered_at) VALUES(?1,?2,NULL)", [id, me.id.as_str()]).unwrap();
    }
    env.sup.launch(ID, LaunchOptions::default()).unwrap();
    env.until("the main chat reads its reports", |s| s.runtime(&me.id).turns == 1 && !env.sup.is_running(&me.id));
    let prompt = env.sessions("a")[0].1.clone();
    assert!(!prompt.contains("violet") && !prompt.contains("railing"), "{prompt}");
    assert!(prompt.contains(&thread) && prompt.contains("Request: r1.") && prompt.contains("stopped with an error") && prompt.contains("Island Demo"), "{prompt}");
    assert!(prompt.contains("QA-A1") && prompt.contains("The map is green"), "{prompt}");
    assert!(s.message("result-r1").unwrap().unwrap().text.contains("violet"), "the owner still sees the whole report");
}
