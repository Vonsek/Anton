//! Local eval set for Jarvis agent instructions and routing rules.
//!
//! Ten fixed, deterministic cases across routing, quick answers and board updates.
//! No network, no model calls and no paid API: run before and after an instruction change
//! to compare the outcomes:
//!
//!   cargo test -j 4 -p jarvis-core --test agent_instruction_evals -- --nocapture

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
