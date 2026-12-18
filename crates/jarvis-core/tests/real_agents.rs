//! Real end-to-end run against the installed Claude Code CLI. Costs a few cents.
//! Run with: cargo test -p jarvis-core --test real_agents -- --ignored --nocapture
//! Needs jarvis-mcp.exe built: set JARVIS_MCP_EXE or build the release first.

use jarvis_core::model::*;
use jarvis_core::store::Store;
use jarvis_core::supervisor::{default_resolver, LaunchOptions, Supervisor};
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[test]
#[ignore]
fn two_claude_agents_talk_ask_permission_and_report() {
    let mcp = std::env::var("JARVIS_MCP_EXE").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("target/release/jarvis-mcp.exe"));
    assert!(mcp.exists(), "build jarvis-mcp first: {}", mcp.display());
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("jarvis.db");
    let project = dir.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let mut s = Store::open(&db).unwrap();
    let team = Team {
        id: new_id(),
        name: "smoke".into(),
        description: String::new(),
        project_path: project.display().to_string(),
        permission_mode: PermissionMode::Ask,
        isolate_plugins: true,
        created_at: now_ms(),
    };
    let mut lead = Member::new(&team.id, "lead", true);
    lead.model = "haiku".into();
    lead.prompt = "You coordinate. Delegate work to helper with send_message. Keep every message short.".into();
    let mut helper = Member::new(&team.id, "helper", false);
    helper.model = "haiku".into();
    helper.prompt = "You do what the lead asks, then report to the user with send_message.".into();
    s.create_team(&team, &[lead, helper]).unwrap();

    let sup = Supervisor::new(db.clone(), dir.path().join("data"), mcp, default_resolver());
    assert!(sup.preflight(&team.id).unwrap().is_empty(), "{:?}", sup.preflight(&team.id));
    sup.launch(
        &team.id,
        LaunchOptions {
            brief: Some(
                "Smoke test. Tell helper (send_message to=helper) to create the file smoke.txt in the project folder containing exactly jarvis-ok, using the Write tool. When helper confirms, send the user (to=user) one message that contains the word jarvis-ok. Do nothing else."
                    .into(),
            ),
            ..Default::default()
        },
    )
    .unwrap();

    let start = Instant::now();
    let mut asked = 0;
    let mut done = false;
    while start.elapsed() < Duration::from_secs(300) {
        sup.tick().unwrap();
        for p in s.pending_permissions(Some(&team.id)).unwrap() {
            println!("permission: {} wants {} {}", p.member, p.tool, p.input);
            asked += 1;
            s.decide_permission(&p.id, true, None).unwrap();
        }
        let msgs = s.messages(&team.id, 50).unwrap();
        if msgs.iter().any(|m| m.to == USER && m.text.contains("jarvis-ok")) && project.join("smoke.txt").exists() {
            done = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    for m in s.messages(&team.id, 50).unwrap() {
        println!("[{} -> {}] {}", m.from, m.to, m.text);
    }
    for l in s.recent_logs(&team.id, 200).unwrap() {
        println!("  {:<8} {:?} {}", l.member, l.kind, l.text.chars().take(160).collect::<String>());
    }
    sup.stop(&team.id).unwrap();
    let errors: Vec<String> = s.recent_logs(&team.id, 200).unwrap().into_iter().filter(|l| l.kind == LogKind::Error && l.text.contains("input schema")).map(|l| l.text).collect();
    assert!(errors.is_empty(), "agents called jarvis tools without their schema: {errors:?}");
    assert!(done, "the team never wrote smoke.txt and reported to the user");
    assert!(asked >= 1, "no permission request reached Jarvis");
    for m in s.members(&team.id).unwrap() {
        let rt = s.runtime(&m.id);
        println!("{}: {:?} turns={} tokens={} cost=${:.4}", m.name, rt.status, rt.turns, rt.input_tokens + rt.output_tokens, rt.cost_usd);
    }
}
