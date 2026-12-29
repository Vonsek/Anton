//! Offline checks for Anton's conversation, delegation, review and routing rules.
//!
//! The ten original examples exercise legacy classifiers. They do not enable
//! quick replies. The Anton scenarios check current behavior on disposable
//! profiles. Run with cargo test -p jarvis-core --test agent_instruction_evals.

use jarvis_core::mcp::{call_tool, McpContext};
use jarvis_core::model::*;
use jarvis_core::prefs::UsageMode;
use jarvis_core::quick;
use jarvis_core::router;
use jarvis_core::store::Store;
use jarvis_core::supervisor;
use serde_json::json;

struct Eval {
    id: &'static str,
    expected: &'static str,
    passed: bool,
}

fn msg(from: &str, to: &str, text: &str) -> Message {
    Message {
        id: "eval-msg".into(),
        team_id: "eval-team".into(),
        from: from.into(),
        to: to.into(),
        text: text.into(),
        created_at: 1,
    }
}

fn member(provider: Provider, model: &str, effort: Effort) -> Member {
    let mut m = Member::new("eval-team", "lead", true);
    m.provider = provider;
    m.model = model.into();
    m.effort = effort;
    m
}

fn run_evals() -> Vec<Eval> {
    let mut evals = Vec::new();

    // 1. A short status question routes to the cheapest tier.
    evals.push(Eval {
        id: "routing-01-short-status",
        expected: "T0",
        passed: router::classify(&[msg(USER, "lead", "status?")]) == router::Tier::T0,
    });

    // 2. A real implementation request is not downgraded by a short down-word.
    let build = "Det här ser bra ut som bas, men nu behöver vi bygga stöd för att spara valda filter per projekt i databasen och ladda dem när appen öppnas.";
    evals.push(Eval {
        id: "routing-02-long-build",
        expected: "tier >= T2",
        passed: router::classify(&[msg(USER, "lead", build)]) >= router::Tier::T2,
    });

    // 3. A bug/review request routes to the hard tier.
    evals.push(Eval {
        id: "routing-03-hard-bug",
        expected: "T3",
        passed: router::classify(&[msg(USER, "lead", "Fixa bugg i röstinspelningen")]) == router::Tier::T3,
    });

    // 4. A bare approval keeps the previous higher tier instead of dropping to T0.
    evals.push(Eval {
        id: "routing-04-approval-keeps-tier",
        expected: "T3",
        passed: router::classify_turn(&[msg(USER, "lead", "ja")], false, Some(router::Tier::T3)) == router::Tier::T3,
    });

    // 5. Balanced routing picks Claude's cheapest model for a light turn, never above configured.
    let opus = member(Provider::Claude, "claude-opus-5-5", Effort::High);
    evals.push(Eval {
        id: "routing-05-cheap-claude-light",
        expected: "Some(haiku), Low",
        passed: router::route(router::Tier::T1, UsageMode::Balanced, &opus) == (Some("haiku".into()), Effort::Low),
    });

    // 6. A short owner question to the lead is classified as a quick question.
    evals.push(Eval {
        id: "quick-06-question",
        expected: "quick answer",
        passed: quick::is_quick_question(USER, "lead", "lead", "Hur går det med röstläget?"),
    });

    // 7. A command phrased as a question is real work and waits for the lead turn.
    evals.push(Eval {
        id: "quick-07-command-waits",
        expected: "not quick",
        passed: !quick::is_quick_question(USER, "lead", "lead", "Kan du fixa buggen i röstläget?"),
    });

    // 8. While the lead is busy, a stretched ping gets a fast side-channel answer.
    evals.push(Eval {
        id: "quick-08-busy-ping",
        expected: "quick answer while busy",
        passed: quick::should_quick_answer(USER, "lead", "lead", "Hallååå", true),
    });

    // 9. The lead assigns a real teammate, who updates the board through Jarvis tools.
    let mut s = Store::open_in_memory().unwrap();
    let team = Team {
        id: "eval-team".into(),
        name: "eval".into(),
        description: String::new(),
        project_path: String::new(),
        permission_mode: PermissionMode::Auto,
        isolate_plugins: false,
        created_at: 0,
    };
    let lead = Member::new(&team.id, "lead", true);
    let developer = Member::new(&team.id, "developer", false);
    s.create_team(&team, &[lead.clone(), developer.clone()]).unwrap();
    let mut ctx = McpContext {
        db: ":memory:".into(),
        team_id: team.id.clone(),
        member: lead.name.clone(),
        approval_timeout: std::time::Duration::ZERO,
    };
    let created = call_tool(&ctx, &mut s, "create_task", &json!({"title":"Build the export","assignee":"developer"}));
    assert_eq!(created["isError"], false, "{created}");
    ctx.member = developer.name.clone();
    let mut update = |tool: &str, args: serde_json::Value| {
        let result = call_tool(&ctx, &mut s, tool, &args);
        assert_eq!(result["isError"], false, "{result}");
    };
    update("update_task", json!({"number":1,"status":"in_progress"}));
    update("comment_task", json!({"number":1,"text":"On it"}));
    update("update_task", json!({"number":1,"status":"review"}));
    update("update_task", json!({"number":1,"status":"done"}));
    let saved = s.task_by_number(&team.id, 1).unwrap();
    let comments = s.comments(&saved.id).unwrap();
    evals.push(Eval {
        id: "board-09-task-lifecycle",
        expected: "assignee developer, status done, 1 comment",
        passed: saved.assignee.as_deref() == Some("developer")
            && s.pending_inbox(&developer.id).unwrap().iter().any(|m| m.text.contains("task #1"))
            && saved.status == TaskStatus::Done
            && comments.len() == 1
            && comments[0].author == "developer"
            && comments[0].text == "On it",
    });

    // 10. Board validation: a blank task title is rejected and valid tasks get sequential numbers.
    let blank = call_tool(&ctx, &mut s, "create_task", &json!({"title":"   "}));
    let next = call_tool(&ctx, &mut s, "create_task", &json!({"title":"Second task"}));
    evals.push(Eval {
        id: "board-10-validation-numbering",
        expected: "blank rejected, next task is #2",
        passed: blank["isError"] == true && next["isError"] == false
            && s.task_by_number(&team.id, 2).is_ok_and(|task| task.title == "Second task"),
    });

    // Also keep the prompt attachment rule in the set: a quick reply already sent reaches the lead's inbox prompt.
    let pending = vec![msg(USER, "lead", "Hur går det med röstläget?")];
    let mut replies = std::collections::HashMap::new();
    replies.insert(pending[0].id.clone(), "Röstläget är grönt.".to_string());
    let before = supervisor::compose_turn_prompt_with_replies(&lead, &pending, &Default::default());
    let after = supervisor::compose_turn_prompt_with_replies(&lead, &pending, &replies);
    assert!(!before.contains("[Quick reply already sent to user:"));
    assert!(after.contains("[Quick reply already sent to user: Röstläget är grönt.]"), "prompt attachment rule changed: {after}");
    assert!(after.contains("do not repeat what was already answered"), "missing follow-up instruction: {after}");

    evals
}

#[test]
fn agent_instruction_eval_set() {
    let evals = run_evals();
    let mut failed = 0;
    for e in &evals {
        println!("{} {} — expected {}", if e.passed { "PASS" } else { "FAIL" }, e.id, e.expected);
        if !e.passed {
            failed += 1;
        }
    }
    println!("Eval summary: {}/{} passed", evals.len() - failed, evals.len());
    assert_eq!(evals.len(), 10, "the eval set is fixed at 10 cases");
    assert_eq!(failed, 0, "instruction eval failures: {:?}", evals.iter().filter(|e| !e.passed).map(|e| e.id).collect::<Vec<_>>());
}

// The ten instruction examples above stay frozen. These scenarios exercise
// the application path, including the switch that disables the legacy channel.
mod anton {
    use super::*;
    use anyhow::Result;
    use jarvis_core::{
        adaptive, archive, assistant, control, delegation, insights, prefs::Prefs, providers::CliCommand,
        review_proof, shadow::Version, supervisor::{Budget, Supervisor},
    };
    use jarvis_learning::{LearnEvent, LearnStore};
    use serde_json::Value;
    use std::{fs, path::Path, sync::Arc, time::Duration};

    struct Fixture {
        store: Store,
        root: tempfile::TempDir,
    }

    impl Fixture {
        fn new() -> Result<Self> {
            let root = tempfile::tempdir()?;
            let mut store = Store::open(&root.path().join("jarvis.db"))?;
            assistant::ensure(&mut store, root.path())?;
            Ok(Self { store, root })
        }

        // Use the desktop's single-voice setting. A missing executable keeps
        // preflight independent of provider installations and credentials.
        fn supervisor(&self) -> Supervisor {
            let missing = self.root.path().join("no-provider");
            let sup = Supervisor::new(
                self.store.path().into(),
                self.root.path().into(),
                self.root.path().join("no-mcp"),
                Arc::new(move |_| Some(CliCommand::plain(missing.clone()))),
            );
            sup.use_single_voice();
            sup
        }

        fn check(&mut self, team: &str, actor: &str, tool: &str, args: Value, allowed: bool) {
            let ctx = McpContext {
                db: self.store.path().into(),
                team_id: team.into(),
                member: actor.into(),
                approval_timeout: Duration::ZERO,
            };
            let result = call_tool(&ctx, &mut self.store, tool, &args);
            assert_eq!(result["isError"], !allowed, "{actor} calling {tool}: {result}");
        }

        fn coding_project(&mut self, name: &str) -> Result<Team> {
            self.check(
                assistant::ID, assistant::NAME, "start_team",
                json!({"team":name,"text":"Add an offline export","roles":["developer"]}), true,
            );
            Ok(self.store.team_by_name(name)?.expect("managed coding project"))
        }
    }

    #[test]
    fn direct_chat_keeps_one_ordinary_request_after_a_local_answer() -> Result<()> {
        let mut f = Fixture::new()?;
        let sup = f.supervisor();
        let id = assistant::ID;
        let roster = f.store.members(id)?;
        assert_eq!(roster.len(), 1);
        let me = &roster[0];
        assert_eq!(me.name, assistant::NAME);
        assert!(!me.is_lead);
        assert!(f.store.teams()?.is_empty());
        let reply = assistant::send(&mut f.store, &sup, f.root.path(), "vad är klockan?", &[])?;
        assert!(reply.is_some());
        assert!(!sup.is_launched(id));
        assert!(f.store.pending_inbox(&me.id)?.is_empty());
        let work = "Build the export for the local archive";
        assert!(assistant::send(&mut f.store, &sup, f.root.path(), work, &[])?.is_none());
        assert!(sup.is_launched(id));
        let pending = f.store.pending_inbox(&me.id)?;
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].to, me.name);
        assert_eq!(pending[0].text, work);
        let visible = f.store.owner_messages(id, None, 10)?;
        assert_eq!(visible.len(), 3);
        assert_eq!(visible[0].to, me.name);
        assert_eq!(visible[1].to, USER);
        assert_eq!(Some(visible[1].text.as_str()), reply.as_deref());
        assert_eq!(visible[2].id, pending[0].id);
        Ok(())
    }

    #[test]
    fn single_voice_suppresses_the_legacy_side_channel_on_an_active_project() -> Result<()> {
        let mut f = Fixture::new()?;
        let team = f.coding_project("Atlas")?;
        let sup = f.supervisor();
        sup.launch(&team.id, Default::default())?;
        let lead = f.store.lead(&team.id)?;
        // Hold the normal worker so the scheduler's synchronous pass over
        // this local-status candidate cannot be mistaken for a model turn.
        f.store.set_meta(&control::key(&lead.id), "stopped_by_owner")?;
        let text = "status?";
        assert!(jarvis_core::level0::recognize(text).is_some());
        let request = f.store.send_message(&team.id, USER, &lead.name, text)?;
        sup.trigger_quick_answer(&team.id);
        sup.tick_at(now_ms())?;
        assert!(sup.quick_answering_teams().is_empty());
        sup.stop_all_and_wait(Duration::from_secs(5));
        assert!(f.store.quick_reply(&request.id).is_none());
        let visible = f.store.owner_messages(&team.id, None, 20)?;
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].id, request.id);
        assert!(f.store.pending_inbox(&lead.id)?.iter().any(|m| m.id == request.id));
        Ok(())
    }

    #[test]
    fn private_report_is_bound_to_one_request_and_one_project_lead() -> Result<()> {
        let mut f = Fixture::new()?;
        let team = f.coding_project("Atlas")?;
        let other = f.coding_project("Harbor")?;
        let lead = f.store.lead(&team.id)?;
        let inbox = f.store.pending_inbox(&lead.id)?;
        assert_eq!(inbox.len(), 1);
        assert_eq!(inbox[0].from, delegation::REQUEST);
        let delegated = json!({"team":"Third","text":"New export","roles":["developer"]});
        f.check(&team.id, &lead.name, "start_team", delegated, false);
        assert!(f.store.team_by_name("Third")?.is_none());
        let report = json!({"request":inbox[0].id,"text":"Export checked in the project."});
        f.check(&team.id, "developer", "report_to_anton", report.clone(), false);
        f.check(&other.id, "lead", "report_to_anton", report.clone(), false);
        f.check(&team.id, &lead.name, "report_to_anton", report.clone(), true);
        f.check(&team.id, &lead.name, "report_to_anton", report, false);
        let me = f.store.member_by_name(assistant::ID, assistant::NAME)?.unwrap();
        let received = f.store.pending_inbox(&me.id)?;
        assert_eq!(received.len(), 1);
        assert_eq!(received[0].from, delegation::RESULT);
        assert!(received[0].text.contains(&inbox[0].id));
        for id in [assistant::ID, &team.id, &other.id] {
            assert!(f.store.owner_messages(id, None, 20)?.is_empty());
        }
        Ok(())
    }

    #[test]
    fn owner_stop_and_pending_work_survive_reopen_and_replayed_delegation() -> Result<()> {
        let mut f = Fixture::new()?;
        let team = f.coding_project("Atlas")?;
        let lead = f.store.lead(&team.id)?;
        let before = f.store.pending_inbox(&lead.id)?;
        assert_eq!(before.len(), 1);
        assert_eq!(delegation::requested_starts(&f.store)?, [team.id.clone()]);
        f.supervisor().stop(&team.id)?;
        let path = f.store.path().to_owned();
        drop(f.store);
        f.store = Store::open(&path)?;
        assert_eq!(f.coding_project("Atlas")?.id, team.id);
        assert_eq!(f.store.pending_inbox(&lead.id)?, before);
        f.check(assistant::ID, assistant::NAME, "send_to_team",
            json!({"team":"Atlas","text":"Also export the headings"}), true);
        assert_eq!(f.store.pending_inbox(&lead.id)?.len(), 2);
        assert!(delegation::is_owner_stopped(&f.store, &team.id));
        assert!(delegation::requested_starts(&f.store)?.is_empty());
        Ok(())
    }

    #[test]
    fn managed_routes_keep_selected_reviewers_and_flash_across_budget_and_retry() -> Result<()> {
        let mut f = Fixture::new()?;
        assert_eq!(adaptive::default_service(&f.store), Provider::Antigravity);
        let work = [msg(USER, "developer", "Debug the failing integration test")];
        let prefs = Prefs::default();
        for service in [Provider::Antigravity, Provider::Claude, Provider::Codex] {
            adaptive::set_default_service(&f.store, service)?;
            let team = f.coding_project(service.as_str())?;
            let planner = f.store.lead(&team.id)?;
            let reviewer = f.store.member_by_name(&team.id, "reviewer")?.unwrap();
            let coder = f.store.member_by_name(&team.id, "developer")?.unwrap();
            assert!(adaptive::managed(&planner.prompt));
            assert_ne!(planner.id, reviewer.id);
            assert!(!reviewer.is_lead);
            assert_eq!(planner.provider, service);
            assert_eq!(reviewer.provider, service);
            assert_eq!(coder.provider, Provider::OpenCode);
            assert_eq!(coder.model, adaptive::FLASH);
            for (budget, retry) in [(Budget::Fine, false), (Budget::Tight, true)] {
                let (_, model, _) = supervisor::route_turn(
                    &prefs, budget, &team.name, &coder, &work, retry, None, retry, Some(adaptive::PRO),
                )?;
                assert_eq!(model, adaptive::FLASH);
            }
            assert!(supervisor::route_turn(
                &prefs, Budget::Out, &team.name, &coder, &work, true, None, true, Some(adaptive::PRO),
            ).is_err());
            if service == Provider::Antigravity {
                for member in [planner, reviewer] {
                    let (_, model, _) = supervisor::route_turn(
                        &prefs, Budget::Tight, &team.name, &member, &work, true, None, true,
                        Some("gemini-4-hydrogen-low"),
                    )?;
                    assert!(model.starts_with("gemini-4-neon-"), "{model}");
                }
            }
        }
        Ok(())
    }

    #[test]
    fn selected_reviewer_needs_current_tested_source_and_a_fresh_verdict() -> Result<()> {
        let mut f = Fixture::new()?;
        let team = f.coding_project("Atlas")?;
        let source = Path::new(&team.project_path);
        let tests = source.join("tests");
        fs::create_dir(&tests)?;
        fs::write(source.join("pyproject.toml"), "")?;
        fs::write(source.join("exporter.py"), "def export():\n    return 'ok'\n")?;
        fs::write(
            tests.join("test_export.py"),
            "import unittest\nfrom exporter import export\nclass Output(unittest.TestCase):\n    def test_format(self):\n        self.assertEqual(export(), 'ok')\n",
        )?;
        let id = &team.id;
        review_proof::automatic::permission(&f.store, id, source, true)?;
        let done = json!({"number":1,"status":"done"});
        let pass = json!({"number":1,"text":"TEST PASS: unittest, one case."});
        let mut plan = json!({"title":"Export","assignee":"developer"});
        f.check(id, "lead", "create_task", plan.clone(), false);
        plan["description"] = json!("Implement export(). Run unittest and verify it returns 'ok'.");
        f.check(id, "lead", "create_task", plan, true);
        f.check(id, "developer", "update_task", json!({"number":1,"status":"review"}), true);
        f.check(id, "reviewer", "comment_task", pass.clone(), true);
        f.check(id, "reviewer", "update_task", done.clone(), false);
        let run = |s: &Store, name: &str| -> Result<()> {
            let root = s.path().parent().unwrap();
            let copy = root.join(format!("{name}-archive"));
            archive::snapshot_source(source, &copy)?;
            let log = review_proof::verify_python(s, id, &copy, &root.join(name))?;
            assert!(fs::read_to_string(log)?.contains("Anton unittest: 1 passed"));
            Ok(())
        };
        run(&f.store, "first")?;
        f.check(id, "reviewer", "update_task", done.clone(), false);
        f.check(id, "reviewer", "comment_task", pass.clone(), true);
        fs::write(source.join("exporter.py"), "def export():\n    return 'OK'.lower()\n")?;
        f.check(id, "reviewer", "update_task", done.clone(), false);
        assert_eq!(f.store.task_by_number(id, 1)?.status, TaskStatus::Review);
        run(&f.store, "second")?;
        f.check(id, "reviewer", "update_task", done.clone(), false);
        f.check(id, "reviewer", "comment_task", pass, true);
        for actor in ["lead", "developer"] {
            f.check(id, actor, "update_task", done.clone(), false);
        }
        let reviewer = f.store.member_by_name(id, "reviewer")?.unwrap();
        let state = control::key(&reviewer.id);
        f.store.set_meta(&state, "stopped_by_owner")?;
        f.check(id, "reviewer", "update_task", done.clone(), false);
        assert_eq!(f.store.task_by_number(id, 1)?.status, TaskStatus::Review);
        f.store.set_meta(&state, "active")?;
        f.check(id, "reviewer", "update_task", done, true);
        assert_eq!(f.store.task_by_number(id, 1)?.status, TaskStatus::Done);
        Ok(())
    }

    #[test]
    fn shadow_policy_is_repeatable_and_rollback_preserves_live_routing() -> Result<()> {
        let f = Fixture::new()?;
        let path = f.root.path().join("learn.db");
        let now = jarvis_learning::now_ms();
        let mut events = LearnStore::open(&path)?;
        let mut record = |project: &str, tier: i64, model: &str, effort: &str, outcome: &str| {
            events.record(&LearnEvent {
                ts: now, kind:"turn".into(), team_id:Some(project.into()),
                role:Some("lead".into()), provider:Some("codex".into()), tier:Some(tier),
                model:Some(model.into()), effort:Some(effort.into()), outcome:Some(outcome.into()),
                ..Default::default()
            })
        };
        for _ in 0..5 {
            record("a", 2, "model-a", "low", "ok")?;
            record("a", 2, "model-b", "high", "ok")?;
            record("a", 3, "model-b", "high", "failed")?;
            record("b", 2, "model-a", "low", "failed")?;
        }
        let version = Version::LinUcb1;
        let tied = insights::read(&path, now)?;
        assert!(tied.teams["a"].shadow.suggestions(version).is_empty());
        record("a", 2, "model-b", "high", "failed")?;
        let planner = member(Provider::Codex, "gpt-6.3-astra", Effort::High);
        let work = [msg(USER, "lead", "Review the export")];
        let live = |prefs: &Prefs| supervisor::route_turn(
            prefs, Budget::Fine, "Atlas", &planner, &work, false, None, false, None,
        );
        let mut prefs = Prefs::load(&f.store);
        assert_eq!(prefs.shadow_version, Version::Off);
        let baseline = live(&prefs)?;
        for setting in [version, version, Version::Off] {
            prefs.shadow_version = setting;
            prefs.save(&f.store)?;
            let saved = Prefs::load(&f.store);
            assert_eq!(saved.shadow_version, setting);
            let report = insights::read(&path, now)?;
            let choices = report.teams["a"].shadow.suggestions(saved.shadow_version);
            if setting == Version::Off {
                assert!(choices.is_empty());
            } else {
                assert_eq!(choices.len(), 1);
                let pick = &choices[0];
                assert_eq!((pick.tier, pick.model, pick.effort), (2, "model-a", "low"));
                assert_eq!((pick.successes, pick.samples), (5, 5));
            }
            assert!(report.teams["b"].shadow.suggestions(setting).is_empty());
            assert_eq!(live(&saved)?, baseline);
        }
        Ok(())
    }
}
