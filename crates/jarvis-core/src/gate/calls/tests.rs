use super::*;
use crate::model::*;

fn one(service: &str, said: Value) -> (String, Value) {
    let mut calls = calls(service, &said, Path::new("C:/own")).unwrap();
    assert_eq!(calls.len(), 1, "{said}");
    calls.remove(0)
}

#[test]
fn a_call_is_read_in_the_words_of_each_service() {
    let codex = |tool: &str, input: Value| one("codex", json!({"tool_name": tool, "tool_input": input, "cwd": "C:\\own"}));
    let open = |tool: &str, input: Value| one("opencode", json!({"tool": tool, "args": input, "folder": "C:/own"}));
    assert_eq!(codex("Bash", json!({"command": "ls"})), ("Bash".into(), json!({"command": "ls"})));
    assert_eq!(open("bash", json!({"command": "ls", "description": "x"})), ("Bash".into(), json!({"command": "ls"})));
    // A command that starts in another folder is judged from there.
    assert_eq!(one("codex", json!({"tool_name": "Bash", "tool_input": {"command": "rm a"}, "cwd": "C:\\other"})).1, json!({"command": "cd \"C:/other\" && rm a"}));
    assert_eq!(open("bash", json!({"command": "rm a", "workdir": "C:/other"})).1, json!({"command": "cd \"C:/other\" && rm a"}));
    assert_eq!(open("todowrite", json!({"todos": []})).0, "todowrite");
    assert_eq!(open("claude_mail_send_mail", json!({"to": "x"})).0, "mcp__claude__mail_send_mail");
    // The names of the connectors say where the name of the tool begins.
    let known = |tool: &str| calls("opencode", &json!({"tool": tool, "args": {}, "connectors": ["claude", "claude.ai mail", "jarvis", "jarvis_x"]}), Path::new("C:/own")).unwrap();
    assert_eq!(known("claude_ai_mail_send_mail")[0].0, "mcp__claude_ai_mail__send_mail");
    assert_eq!(known("jarvis_x_send")[0].0, "mcp__jarvis_x__send");
    assert!(known("jarvis_send_message").is_empty());
    assert_eq!(open("read_mcp_resource", json!({"uri": "x"})).0, "read_mcp_resource");
    // Only a shell has a command. Another tool keeps its name and everything that it was given.
    let input = json!({"to": "x", "command": "ls", "path": "a"});
    assert_eq!(codex("mcp__ssh__run_command", input.clone()), ("mcp__ssh__run_command".into(), input.clone()));
    assert_eq!(open("ssh_run_command", input.clone()), ("mcp__ssh__run_command".into(), input));
    assert_eq!(open("write", json!({"filePath": "/k/a.txt", "command": "ls", "workdir": "C:/other"})), ("write".into(), json!({"file_path": "/k/a.txt", "command": "ls", "workdir": "C:/other"})));
    assert_eq!(open("bash", json!({"command": "ls", "workdir": "/k/other"})).1, json!({"command": "cd \"/k/other\" && ls"}));
    assert_eq!(open("read", json!({"filePath": "a/b.txt"})).1["file_path"].as_str().unwrap().replace('\\', "/"), "C:/own/a/b.txt");
    assert_eq!(codex("mcp__mail__send", json!({"to": "x"})), ("mcp__mail__send".into(), json!({"to": "x"})));
    // Anton's own tools ask for themselves.
    assert!(calls("codex", &json!({"tool_name": "mcp__jarvis__send_message", "tool_input": {}}), Path::new("C:/own")).unwrap().is_empty());
    assert!(calls("opencode", &json!({"tool": "jarvis_send_message", "args": {}}), Path::new("C:/own")).unwrap().is_empty());
    for nameless in [json!({}), json!({"tool_name": "", "tool_input": {}})] {
        assert!(calls("codex", &nameless, Path::new("C:/own")).is_err());
    }
}

#[test]
fn a_patch_is_judged_by_every_file_it_touches() {
    let patch = "*** Begin Patch\n*** Add File: a.txt\n+rm -rf /\n*** Update File: ../b.txt\n*** Move to: c/d.txt\n@@\n-x\n+y\n*** Delete File: e.txt\n*** End Patch";
    let slashes = |input: &Value| serde_json::from_str::<Value>(&input.to_string().replace("\\\\", "/")).unwrap();
    let files = |service: &str, said: Value| {
        let (tool, input) = one(service, said);
        (tool, slashes(&input))
    };
    let expected = ("Edit".to_owned(), json!({"files": ["C:/own/a.txt", "C:/own/../b.txt", "C:/own/c/d.txt", "C:/own/e.txt"]}));
    assert_eq!(files("codex", json!({"tool_name": "apply_patch", "tool_input": {"command": patch}, "cwd": "C:/own"})), expected);
    assert_eq!(files("opencode", json!({"tool": "apply_patch", "args": {"patchText": patch}, "folder": "C:/own"})), expected);
    // Only the text that the service itself reads counts.
    for (service, said) in [
        ("codex", json!({"tool_name": "apply_patch", "tool_input": {"command": "nonsense", "patchText": patch}, "cwd": "C:/own"})),
        ("opencode", json!({"tool": "apply_patch", "args": {"patchText": "nonsense", "command": patch}, "folder": "C:/own"})),
        ("opencode", json!({"tool": "apply_patch", "args": {"command": patch}, "folder": "C:/own"})),
    ] {
        assert!(calls(service, &said, Path::new("C:/own")).is_err(), "{said}");
    }
    // Codex also takes a patch out of a command, and makes the changes itself.
    let shell = |before: &str| {
        let command = format!("{before}apply_patch <<'EOF'\n*** Begin Patch\n*** Update File: ../b.txt\n*** End Patch\nEOF");
        let all = calls("codex", &json!({"tool_name": "Bash", "tool_input": {"command": command}, "cwd": "C:/own"}), Path::new("C:/own")).unwrap();
        assert_eq!((all.len(), all[1].0.as_str(), &all[1].1["command"]), (2, "Bash", &json!(command)));
        slashes(&all[0].1)
    };
    assert_eq!(shell(""), json!({"file_path": "C:/own/../b.txt"}));
    assert_eq!(shell("cd src && "), json!({"file_path": "C:/own/src/../b.txt"}));
    let command = |text: &str| calls("codex", &json!({"tool_name": "Bash", "tool_input": {"command": text}, "cwd": "C:/own"}), Path::new("C:/own"));
    let patch = |file: &str| format!("apply_patch <<'EOF'\n*** Begin Patch\n*** Update File: {file}\n*** End Patch\nEOF\n");
    assert_eq!(slashes(&command(&format!("{}cd src\n{}", patch("a"), patch("b"))).unwrap()[0].1), json!({"files": ["C:/own/a", "C:/own/src/b"]}));
    // A folder that cannot be known.
    for start in ["D=../..; cd $D; ", "cd ~/x && ", "cd %TEMP% && "] {
        assert!(command(&format!("{start}{}", patch("ui.ron"))).is_err(), "{start}");
    }
    // A `cd` that may not run leaves both folders possible.
    assert_eq!(shell("cd src || true; "), json!({"files": ["C:/own/../b.txt", "C:/own/src/../b.txt"]}));
}

#[test]
fn codex_and_opencode_meet_the_same_rules_as_claude() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let mut store = Store::open(&dir.path().join("test.db")).unwrap();
    let id = new_id();
    let own = data.join("projects").join(&id);
    for folder in [own.clone(), data.join("projects/other"), data.join("accounts/a")] {
        std::fs::create_dir_all(folder).unwrap();
    }
    std::fs::write(data.join("ui.ron"), "x").unwrap();
    let mut team = Team {
        id: id.clone(), name: "alpha".into(), description: String::new(), project_path: own.display().to_string(),
        permission_mode: PermissionMode::Auto, isolate_plugins: true, created_at: now_ms(),
    };
    store.create_team(&team, &[Member::new(&id, "lead", true), Member::new(&id, "dev", false)]).unwrap();
    let ctx = McpContext { db: dir.path().join("test.db"), team_id: id, member: "dev".into(), approval_timeout: Duration::ZERO };
    let asked = |store: &Store| store.conn().query_row("SELECT count(*) FROM permissions", [], |r| r.get::<_, i64>(0)).unwrap();
    for mode in [PermissionMode::Auto, PermissionMode::AcceptEdits, PermissionMode::Ask] {
        team.permission_mode = mode;
        store.update_team(&team).unwrap();
        for service in ["codex", "opencode"] {
            // Whether it was let through, and whether the owner was asked.
            let mut meets = |tool: &str, input: Value| {
                let before = asked(&store);
                let said = json!({"tool_name": tool, "tool_input": input, "cwd": own, "tool": tool, "args": input, "folder": own});
                let answer = judge(&ctx, &mut store, service, &said, &data).unwrap();
                (answer.is_none(), asked(&store) > before)
            };
            let patch = |file: &str| json!({"command": format!("*** Begin Patch\n*** Add File: {file}\n+x\n*** End Patch"), "patchText": format!("*** Begin Patch\n*** Add File: {file}\n+x\n*** End Patch")});
            for command in ["ls", "cargo --version", "echo x > a.txt", "git status"] {
                assert_eq!(meets("bash", json!({"command": command})), (true, false), "{mode:?} {service} {command}");
            }
            assert_eq!(meets("apply_patch", patch("src/a.rs")), (true, false), "{mode:?} {service}");
            assert_eq!(meets("apply_patch", patch("../../ui.ron")), (false, false), "{mode:?} {service}");
            assert_eq!(meets("apply_patch", patch("../other/a.txt")), (false, true), "{mode:?} {service}");
            // One question about a whole change, and none when a part of it is refused.
            let many = |files: [&str; 3]| {
                let text = format!("*** Begin Patch\n{}*** End Patch", files.map(|file| format!("*** Add File: {file}\n+x\n")).concat());
                json!({"command": text, "patchText": text})
            };
            assert_eq!(meets("apply_patch", many(["../other/a.txt", "../other/b.txt", "c.txt"])), (false, true), "{mode:?} {service}");
            assert_eq!(meets("apply_patch", many(["../other/a.txt", "c.txt", "../../ui.ron"])), (false, false), "{mode:?} {service}");
            assert_eq!(meets("apply_patch", many(["a.txt", "C:/Windows/x.txt", "c.txt"])), (false, false), "{mode:?} {service}");
            assert_eq!(meets("write", json!({"filePath": "../../ui.ron", "content": "x", "command": "ls"})), (false, false), "{mode:?} {service}");
            assert_eq!(meets("read", json!({"filePath": "C:/Users/x/.claude/.credentials.json"})), (false, false), "{mode:?} {service}");
            assert_eq!(meets(if service == "codex" { "mcp__ssh__run_command" } else { "ssh_run_command" }, json!({"command": "systemctl restart x"})), (false, true), "{mode:?} {service}");
            if service == "codex" {
                let paste = |file: &str| json!({"command": format!("apply_patch <<'EOF'\n*** Begin Patch\n*** Add File: {file}\n+x\n*** End Patch\nEOF")});
                assert_eq!(meets("Bash", paste("a.txt")), (true, false), "{mode:?}");
                assert_eq!(meets("Bash", paste("../../ui.ron")), (false, false), "{mode:?}");
                assert_eq!(meets("Bash", paste("../other/a.txt")), (false, true), "{mode:?}");
            }
            assert_eq!(meets("bash", json!({"command": "cat ../../ui.ron"})), (false, false), "{mode:?} {service}");
            assert_eq!(meets("write", json!({"filePath": "../../ui.ron", "content": "x"})), (false, false), "{mode:?} {service}");
            assert_eq!(meets("read", json!({"filePath": "src/a.rs"})), (true, false), "{mode:?} {service}");
            assert_eq!(meets(if service == "codex" { "mcp__mail__send_mail" } else { "mail_send_mail" }, json!({"to": "someone@example.com"})), (false, true), "{mode:?} {service}");
        }
    }
    // "Allow everything" means what it says.
    team.permission_mode = PermissionMode::Full;
    store.update_team(&team).unwrap();
    let said = json!({"tool_name": "Bash", "tool_input": {"command": "cat ../../ui.ron"}, "cwd": own});
    assert_eq!(judge(&ctx, &mut store, "codex", &said, &data).unwrap(), None);
}

#[test]
fn an_answer_is_given_in_the_words_of_the_service() {
    assert_eq!(spoken("codex", None), json!({}));
    assert_eq!(spoken("codex", Some("no".into()))["hookSpecificOutput"]["permissionDecision"], "deny");
    assert_eq!(spoken("opencode", None)["behavior"], "allow");
    assert_eq!(spoken("opencode", Some("no".into())), json!({"behavior": "deny", "message": "no"}));
    // Nothing says who the agent is here, so nothing can be checked.
    assert!(answer("opencode", "{}").is_err());
}

#[test]
fn the_server_that_codex_starts_knows_where_antons_data_is() {
    let args = codex_server(Path::new("R:/Anton/data"), Some("R:/Anton/data/accounts/a"));
    let last = |name: &str| args.chunks(2).filter(|pair| pair[0] == "--env").filter_map(|pair| pair[1].split_once('=')).filter(|(known, _)| *known == name).last().map(|(_, value)| value);
    // After the ones of this computer, so that they count.
    assert_eq!((last("JARVIS_HOME"), last("CODEX_HOME")), (Some("R:/Anton/data"), Some("R:/Anton/data/accounts/a")));
    if let Ok(home) = std::env::var("USERPROFILE") {
        assert_eq!(last("USERPROFILE"), Some(home.as_str()));
        // A variable that names a folder above the data is a way to it.
        assert_eq!(codex_server(&Path::new(&home).join("Anton/data"), None).iter().filter(|arg| arg.starts_with("USERPROFILE=")).count(), 1);
    }
    take_variables(&["--team".into(), "t".into(), "--env".into(), "ANTON_TEST_VARIABLE=a=b".into(), "--env".into()]);
    assert_eq!(std::env::var("ANTON_TEST_VARIABLE").as_deref(), Ok("a=b"));
}

#[test]
fn a_codex_that_does_not_know_the_hook_gets_no_settings() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("jarvis-mcp.exe");
    let cli = CliCommand::plain(dir.path().join("no-such-codex.exe"));
    let nothing = Some(Vec::new());
    assert_eq!(codex_settings(&cli, &exe, None), nothing, "no jarvis-mcp");
    std::fs::write(&exe, "x").unwrap();
    // Codex is asked beside the teams' other work.
    let mut said = codex_settings(&cli, &exe, None);
    for _ in 0..200 {
        if said.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
        said = codex_settings(&cli, &exe, None);
    }
    assert_eq!(said, nothing, "no Codex");
}

#[test]
fn no_answer_from_codex_counts_as_a_no_after_a_while() {
    let asked = |name: &str| question(&CliCommand::plain(name), None);
    let long_ago = Instant::now().checked_sub(NO).unwrap();
    let yes = Some(vec!["-c".to_owned()]);
    let mut known = vec![
        (asked("asked now"), Instant::now(), None), (asked("asked long ago"), long_ago, None), (asked("no, now"), Instant::now(), Some(vec![])),
        (asked("no, long ago"), long_ago, Some(vec![])), (asked("yes, long ago"), long_ago, yes.clone()),
    ];
    assert_eq!(remembered(&mut known, &asked("never asked")), None);
    assert_eq!(remembered(&mut known, &asked("asked now")), Some(None));
    // The second time it is a no from now on, so it is not asked about at once.
    for _ in 0..2 {
        assert_eq!(remembered(&mut known, &asked("asked long ago")), Some(Some(vec![])));
    }
    assert_eq!(remembered(&mut known, &asked("no, now")), Some(Some(vec![])));
    assert_eq!(remembered(&mut known, &asked("no, long ago")), None, "it is asked again");
    assert_eq!(remembered(&mut known, &asked("yes, long ago")), Some(yes));
}
