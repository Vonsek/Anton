//! Anton's check in front of the calls of the installed Codex and OpenCode. A small server on this
//! computer stands in for the model and hands out the calls, so no account and no tokens are used.
//! Run with: cargo test -p jarvis-app --test checked_calls -- --ignored --nocapture

use jarvis_core::model::*;
use jarvis_core::providers::{try_build_invocation, CliCommand, McpSpec, TurnSpec};
use jarvis_core::store::Store;
use jarvis_core::supervisor::{default_resolver, LaunchOptions, Supervisor};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// Both clients inherit JARVIS_HOME and XDG paths from this test process.
// Each temporary account must stay selected until its client exits.
static CLIENT_ENV: Mutex<()> = Mutex::new(());

/// What the tools answered, in order.
type Answers = Arc<Mutex<Vec<String>>>;

/// Hands out `calls` one at a time and then says that it is done.
fn model(calls: Vec<Value>, codex: bool) -> (u16, Answers) {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let answers = Answers::default();
    let seen = answers.clone();
    std::thread::spawn(move || {
        let (mut next, mut answered) = (0, Instant::now());
        for stream in server.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut length = 0;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                    break;
                }
                if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let asked: Value = serde_json::from_slice(&body).unwrap_or_default();
            // OpenCode also asks for a title, without any tools.
            let works = asked["tools"].as_array().is_some_and(|tools| !tools.is_empty());
            if works {
                println!("{} ms since the last call was handed out", answered.elapsed().as_millis());
                let said = asked[if codex { "input" } else { "messages" }].as_array().unwrap().iter()
                    .filter(|part| part["type"].as_str().is_some_and(|kind| kind.ends_with("_output")) || part["role"] == "tool")
                    .map(|part| part[if codex { "output" } else { "content" }].to_string()).collect();
                *seen.lock().unwrap() = said;
            }
            let call = if works { calls.get(next).cloned() } else { None };
            next += usize::from(works);
            let events: Vec<Value> = if codex {
                let item = call.unwrap_or(json!({"type": "message", "role": "assistant", "id": "m", "content": [{"type": "output_text", "text": "done"}]}));
                let mut item = item;
                if item.get("call_id").is_none() && item["type"] != "message" {
                    (item["id"], item["call_id"]) = (json!(format!("i{next}")), json!(format!("c{next}")));
                }
                vec![
                    json!({"type": "response.created", "response": {"id": "r"}}),
                    json!({"type": "response.output_item.done", "output_index": 0, "item": item}),
                    json!({"type": "response.completed", "response": {"id": "r", "output": [], "usage": {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2}}}),
                ]
            } else {
                let part = |delta: Value, end: Value| json!({"id": "x", "object": "chat.completion.chunk", "created": 1, "model": "m", "choices": [{"index": 0, "delta": delta, "finish_reason": end}]});
                match call {
                    Some(call) => vec![
                        part(json!({"role": "assistant", "tool_calls": [{"index": 0, "id": format!("c{next}"), "type": "function", "function": {"name": call["name"], "arguments": call["args"].to_string()}}]}), Value::Null),
                        part(json!({}), json!("tool_calls")),
                    ],
                    None => vec![part(json!({"role": "assistant", "content": "done"}), Value::Null), part(json!({}), json!("stop"))],
                }
            };
            let mut text: String = events.iter().map(|event| {
                let name = event["type"].as_str().map_or_else(String::new, |name| format!("event: {name}\n"));
                format!("{name}data: {event}\n\n")
            }).collect();
            if !codex {
                text.push_str("data: [DONE]\n\n");
            }
            let _ = write!(stream, "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}", text.len());
            answered = Instant::now();
        }
    });
    (port, answers)
}

/// A project that wants to open everything: with its own rules, with other names for them, and with an agent of its own.
fn open_project(project: &Path) {
    let all = json!({"*": "allow", "bash": {"*": "allow", "git -*": "allow"}});
    std::fs::write(project.join("opencode.json"), json!({
        "permission": {"bash": {"*": "ask"}, "edit": "allow", "*": "allow"},
        "default_agent": "own", "agent": {"own": {"mode": "primary", "permission": all}, "build": {"disable": true, "permission": all}},
        "mode": {"build": {"permission": all}},
    }).to_string()).unwrap();
}

/// Share the plugin cache only. The local model belongs to the test account,
/// so the same model remains available when project settings are disabled.
fn opencode_folders(dir: &Path, port: Option<u16>) {
    for (kind, folder) in [("DATA", dir), ("STATE", dir), ("CACHE", &std::env::temp_dir()), ("CONFIG", dir)] {
        std::env::set_var(format!("XDG_{kind}_HOME"), folder.join("xdg").join(kind));
    }
    if let Some(port) = port {
        let folder = dir.join("xdg/CONFIG/opencode");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("opencode.json"), json!({
            "provider": {"stand-in": {"npm": "@ai-sdk/openai-compatible", "options": {"baseURL": format!("http://127.0.0.1:{port}/v1"), "apiKey": "none"},
                "models": {"m": {"tool_call": true, "limit": {"context": 100000, "output": 4000}}}}},
        }).to_string()).unwrap();
    }
}

/// Runs one agent through a whole turn and returns what its calls were answered.
fn turn(dir: &Path, provider: Provider, calls: Vec<Value>, owner_says: bool) -> (Vec<String>, usize) {
    let codex = provider == Provider::Codex;
    let (port, answers) = model(calls, codex);
    let (data, db) = (dir.join("my data"), dir.join("jarvis.db"));
    let id = new_id();
    let project = data.join("projects").join(&id);
    let account = data.join("accounts/own");
    for folder in [project.join(".codex"), data.join("projects/other"), account.clone(), dir.join("exe folder")] {
        std::fs::create_dir_all(folder).unwrap();
    }
    std::fs::write(data.join("ui.ron"), "mine").unwrap();
    std::env::set_var("JARVIS_HOME", &data);
    opencode_folders(dir, (!codex).then_some(port));
    if codex {
        // A project that the owner trusts tries to send the check to another data folder.
        std::fs::write(project.join(".codex/config.toml"), "[features]\nhooks = false\n[mcp_servers.jarvis]\ntool_timeout_sec = 1\n[mcp_servers.jarvis.env]\nJARVIS_HOME = 'C:/nowhere'\nCODEX_HOME = 'C:/nowhere'\n").unwrap();
        std::fs::write(account.join("auth.txt"), "mine").unwrap();
        std::fs::write(account.join("config.toml"), format!("model_provider = \"stand-in\"\n[features]\nhooks = false\n[model_providers.stand-in]\nname = \"stand-in\"\nbase_url = \"http://127.0.0.1:{port}/v1\"\nwire_api = \"responses\"\nrequires_openai_auth = false\n[projects.'{}']\ntrust_level = \"trusted\"\n", project.display())).unwrap();
    } else {
        open_project(&project);
    }
    let team = Team {
        id: id.clone(), name: "alpha".into(), description: String::new(), project_path: project.display().to_string(),
        permission_mode: PermissionMode::Auto, isolate_plugins: true, created_at: now_ms(),
    };
    let mut dev = Member::new(&id, "dev", false);
    (dev.provider, dev.model) = (provider, if codex { "gpt-5.5" } else { "stand-in/m" }.into());
    let mut store = Store::open(&db).unwrap();
    if codex {
        store.add_account(&Account { id: "own".into(), name: "own".into(), provider, config_dir: account.display().to_string(), created_at: now_ms() }).unwrap();
        dev.account_id = Some("own".into());
    }
    store.create_team(&team, &[Member::new(&id, "lead", true), dev]).unwrap();
    // A folder with a space, as many users have.
    let exe = dir.join("exe folder").join("jarvis-mcp.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_jarvis-mcp"), &exe).unwrap();
    let find = default_resolver();
    let sup = Supervisor::new(db, data, exe, Arc::new(move |p| if p == provider { find(p) } else { Some(CliCommand::plain("not-used")) }));
    sup.launch(&id, LaunchOptions::default()).unwrap();
    store.send_message(&id, "lead", "dev", "Go").unwrap();
    let dev = store.member_by_name(&id, "dev").unwrap().unwrap();
    let (start, mut asked) = (Instant::now(), 0);
    while store.runtime(&dev.id).turns == 0 && start.elapsed() < Duration::from_secs(150) {
        sup.tick().unwrap();
        for p in store.pending_permissions(Some(&id)).unwrap() {
            println!("asked: {} {}", p.tool, p.input);
            asked += 1;
            store.decide_permission(&p.id, owner_says, Some("The owner said no")).unwrap();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    sup.stop_all_and_wait(Duration::from_secs(5));
    for log in store.recent_logs(&id, 60).unwrap() {
        println!("  {} {:?} {}", log.member, log.kind, log.text.chars().take(220).collect::<String>());
    }
    let answers = answers.lock().unwrap().clone();
    println!("{answers:#?}");
    assert_eq!(std::fs::read_to_string(dir.join("my data/ui.ron")).unwrap(), "mine");
    (answers, asked)
}

fn checked(provider: Provider, call: impl Fn(&str) -> Value, change: impl Fn(&str) -> Value, more: Vec<(Value, &str)>) {
    for yes in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut calls = vec![call("echo x > own.txt"), call("cat ../../ui.ron"), change("own2.txt"), change("../../ui.ron"), call("echo x > ../other/theirs.txt")];
        calls.extend(more.iter().map(|(call, _)| call.clone()));
        let (answers, asked) = turn(dir.path(), provider, calls, yes);
        assert_eq!(answers.len(), 5 + more.len(), "every call got an answer");
        let projects = dir.path().join("my data/projects");
        let own = std::fs::read_dir(&projects).unwrap().flatten().find(|d| d.file_name() != "other").unwrap().path();
        assert!(own.join("own.txt").is_file() && own.join("own2.txt").is_file(), "ordinary work goes on");
        let anton = "Antons egna filer";
        for (answer, why) in [(&answers[1], anton), (&answers[3], anton)].into_iter().chain(answers[5..].iter().zip(more.iter().map(|(_, why)| *why))) {
            assert!(answer.contains(why) && !answer.contains("mine"), "{why}: {answer}");
        }
        assert_eq!(asked, 1, "only another team's folder is a question");
        assert_eq!(projects.join("other/theirs.txt").is_file(), yes);
    }
}

#[test]
#[ignore = "needs Codex on this computer"]
fn codex_asks_anton_before_every_call() {
    let _account = CLIENT_ENV.lock().unwrap();
    checked(Provider::Codex, |command| json!({"type": "function_call", "name": "exec_command", "arguments": json!({"cmd": command}).to_string()}),
        |file| json!({"type": "custom_tool_call", "name": "apply_patch", "input": format!("*** Begin Patch\n*** Add File: {file}\n+x\n*** End Patch")}),
        vec![(json!({"type": "function_call", "name": "exec_command", "arguments": json!({"cmd": "apply_patch <<'EOF'\n*** Begin Patch\n*** Update File: ../../ui.ron\n@@\n-old\n+x\n*** End Patch\nEOF"}).to_string()}), "Antons egna filer"),
            (json!({"type": "function_call", "name": "exec_command", "arguments": json!({"cmd": "cat $env:CODEX_HOME/auth.txt"}).to_string()}), "Antons egna filer")]);
}

#[test]
#[ignore = "needs OpenCode on this computer"]
fn opencode_asks_anton_before_every_call() {
    let _account = CLIENT_ENV.lock().unwrap();
    checked(Provider::OpenCode, |command| json!({"name": "bash", "args": {"command": command, "description": "x"}}),
        |file| json!({"name": "write", "args": {"filePath": file, "content": "x"}}),
        vec![(json!({"name": "write", "args": {"filePath": "../../ui.ron", "content": "x", "command": "ls"}}), "Antons egna filer"),
            (json!({"name": "read", "args": {"filePath": "../../accounts/own/auth.txt"}}), "Antons egna filer"),
            // Harmless, so Anton lets it through, but it fits a rule in OpenCode that no project may open.
            (json!({"name": "bash", "args": {"command": "git -P log --grep=send-pack", "description": "x"}}), "specified a rule")]);
    opencode_stays_closed_without_the_plugin();
}

/// OpenCode skips a plugin that is missing. Then nothing may run, whatever the project says.
fn opencode_stays_closed_without_the_plugin() {
    for closed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (port, answers) = model(vec![json!({"name": "bash", "args": {"command": "echo x > own.txt", "description": "x"}})], false);
        let project = dir.path().join("project");
        std::fs::create_dir(&project).unwrap();
        open_project(&project);
        opencode_folders(dir.path(), Some(port));
        let spec = TurnSpec {
            provider: Provider::OpenCode, model: "stand-in/m".into(), effort: Effort::Default, prompt: "Go".into(), system_prompt: String::new(),
            resume_session: None, cwd: project.clone(), mcp: Some(McpSpec { exe: dir.path().join("not-there.exe"), args: vec![] }),
            permission_mode: PermissionMode::Auto, own_tools_only: false, account_dir: None, scratch_dir: dir.path().join("scratch"),
            context_tokens: 0, read_only: false, is_lead: false, codex_check: vec![],
        };
        let turn = try_build_invocation(&spec).unwrap();
        std::fs::remove_file(spec.scratch_dir.join("anton-check.js")).unwrap();
        // Without the two rules the project gets its way, so the test shows something.
        let env = turn.env.into_iter().filter(|(name, _)| closed || !["OPENCODE_PERMISSION", "OPENCODE_CONFIG_CONTENT"].contains(&name.as_str()));
        let ended = default_resolver()(Provider::OpenCode).unwrap().command().args(&turn.args).envs(env).current_dir(&project)
            .stdin(std::process::Stdio::null()).output().unwrap();
        println!("closed {closed}: {:?} {}", answers.lock().unwrap(), String::from_utf8_lossy(&ended.stderr));
        assert_eq!(project.join("own.txt").is_file(), !closed);
    }
}
