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
    let mcp = std::env::var("JARVIS_MCP_EXE").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from(r"R:\Jarvis-build\target\release\jarvis-mcp.exe"));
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
        sup.tick_at(now_ms()).unwrap();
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

/// A real model as Anton's main chat, with throwaway projects. It prints the whole conversation,
/// because how an answer reads is judged by a person. The checks cover what can be counted.
/// ANTON_TRY_MODEL picks another model, ANTON_TRY_EXTRA a file with instructions to try before
/// they are built in, and ANTON_TRY_ONLY the numbers of the messages to send, such as "1,2".
/// ANTON_TRY_RESERVE changes how many percent of the limit are kept for the owner, in this throwaway
/// profile only. With 0 the threads also run on the last of it.
#[test]
#[ignore]
fn the_main_chat_works_through_threads_links_and_questions() {
    use jarvis_core::{asks, assistant, threads};
    let mcp = std::env::var("JARVIS_MCP_EXE").map(PathBuf::from).expect("set JARVIS_MCP_EXE to a built jarvis-mcp");
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let project = |name: &str, files: &[(&str, &str)]| {
        let path = dir.path().join(name);
        std::fs::create_dir_all(&path).unwrap();
        for (file, text) in files { std::fs::write(path.join(file), text).unwrap(); }
        for args in [&["init", "-q"][..], &["add", "."], &["-c", "user.name=Test", "-c", "user.email=test@example.com", "commit", "-qm", "Start"]] {
            assert!(std::process::Command::new("git").current_dir(&path).args(args).status().unwrap().success());
        }
        path
    };
    let site = project("webbsida", &[
        ("index.html", "<button id=\"export\">Exportera</button>\n<script src=\"app.js\"></script>\n"),
        ("app.js", "function exportList() { return 'namn;pris'; }\ndocument.querySelector('#exprot')?.addEventListener('click', () => alert(exportList()));\n"),
        ("README.md", "# Webbsida\nÖppna index.html. Sidan publiceras med publish.cmd.\n"), ("publish.cmd", "@echo Publicerad\n"),
    ]);
    let tool = project("verktyg", &[
        ("build.py", "import time\nfor name in ['a', 'b', 'c']:\n    time.sleep(2)  # wait for the disk\n    print('built', name)\n"),
        ("README.md", "# Verktyg\nBygg med: python build.py\n"),
    ]);
    let mut s = Store::open(&dir.path().join("jarvis.db")).unwrap();
    let mut main = assistant::ensure(&mut s, &data).unwrap();
    // Every tool that can change something asks here first.
    main.permission_mode = PermissionMode::Ask;
    s.update_team(&main).unwrap();
    let mut me = s.members(assistant::ID).unwrap().remove(0);
    if let Ok(model) = std::env::var("ANTON_TRY_MODEL") { me.model = model; }
    if let Ok(file) = std::env::var("ANTON_TRY_EXTRA") { me.prompt = std::fs::read_to_string(file).unwrap(); }
    s.update_member(&me).unwrap();
    if let Ok(percent) = std::env::var("ANTON_TRY_RESERVE") { s.set_meta("main_chat_reserve_pct", &percent).unwrap(); }
    for path in [&site, &tool] { s.touch_project(&path.display().to_string()).unwrap(); }
    println!("model {} {:?}", me.model, me.effort);

    let sup = Supervisor::new(dir.path().join("jarvis.db"), data.clone(), mcp, default_resolver());
    let busy = |s: &Store, chat: &str| s.members(chat).unwrap().iter().any(|m| s.runtime(&m.id).status.is_busy() || !s.pending_inbox(&m.id).unwrap().is_empty());
    // Runs until the main chat, or everything, has been quiet for a moment. A thread that a limit
    // holds back is not waited for: its reason is returned, so what needs its result is left out.
    let settle = |s: &mut Store, everything: bool| -> Option<String> {
        let mut held = None;
        let (start, mut quiet) = (Instant::now(), Instant::now());
        while quiet.elapsed() < Duration::from_secs(3) {
            assert!(start.elapsed() < Duration::from_secs(600), "still working after ten minutes");
            sup.tick_at(now_ms()).unwrap();
            for p in s.pending_permissions(None).unwrap() {
                let command = serde_json::from_str::<serde_json::Value>(&p.input).ok().and_then(|v| v["command"].as_str().map(str::to_owned));
                let local = matches!(p.tool.as_str(), "Read" | "Glob" | "Grep" | "Edit" | "Write") && p.input.replace("\\\\", "\\").contains(&*dir.path().to_string_lossy());
                // Only what the two small projects need, without anything that could hide a second command or leave them.
                let command = command.is_some_and(|c| c.trim() == "python build.py"
                    || ["status", "diff", "log", "add", "commit"].contains(&c.strip_prefix("git ").and_then(|rest| rest.split_whitespace().next()).unwrap_or_default())
                        && !["..", ":\\", ":/", " /", "~", "%", "--output", "&", "|", ";", "`", "$", ">", "<", "\n"].iter().any(|part| c.contains(part)));
                println!("  permission {}: {} {}", if local || command { "yes" } else { "NO" }, p.tool, p.input.chars().take(200).collect::<String>());
                s.decide_permission(&p.id, local || command, Some("Not in this test")).unwrap();
            }
            let mut working = busy(s, assistant::ID);
            held = None;
            for t in threads::list(s).unwrap() {
                let reason = s.members(&t.id).unwrap().into_iter().map(|m| s.runtime(&m.id).activity).find(|a| jarvis_core::supervisor::accounts::is_waiting(a));
                match reason {
                    Some(reason) => held = Some(format!("{}: {reason}", t.description)),
                    None => working |= everything && busy(s, &t.id),
                }
            }
            if working { quiet = Instant::now(); }
            std::thread::sleep(Duration::from_millis(100));
        }
        held
    };
    let mut seen = 0;
    let mut show = |s: &Store| -> Vec<String> {
        let all = s.messages(assistant::ID, 500).unwrap();
        let new = &all[seen..];
        for m in new { println!("\n[{} -> {}] {}", m.from, m.to, m.text); }
        seen = all.len();
        new.iter().filter(|m| m.to == USER && m.from != USER).map(|m| m.text.clone()).collect()
    };
    let mut wrong: Vec<String> = Vec::new();
    // What Anton said after the first answer about the threads.
    let mut told: Vec<String> = Vec::new();
    let sentences = |text: &str| text.split(['.', '!', '?', '\n']).filter(|part| part.chars().filter(|c| c.is_alphabetic()).count() > 3).count();
    let only = std::env::var("ANTON_TRY_ONLY").unwrap_or("1,2,3,4,5,6".into());
    let wanted = |n: &str| only.split(',').any(|x| x.trim() == n);
    let mut check = |ok: bool, what: &str| { println!("  {} {what}", if ok { "ok   " } else { "WRONG" }); if !ok { wrong.push(what.into()); } };

    if wanted("1") {
        assistant::send(&mut s, &sup, &data, "vad är 17 procent av 2340?", &[]).unwrap();
        settle(&mut s, false);
        let said = show(&s).join("\n");
        check(said.contains("397"), "1 a quick question is answered at once");
        check(threads::list(&s).unwrap().is_empty(), "1 a quick question starts no thread");
    }
    if wanted("2") {
        assistant::send(&mut s, &sup, &data, "exportknappen på webbsidan gör ingenting när man klickar o verktyg bygger så jävla segt, fixa båda", &[]).unwrap();
        settle(&mut s, false);
        let said = show(&s).join("\n");
        let started = threads::list(&s).unwrap();
        check(started.len() == 2, &format!("2 two pieces of work get two threads, got {}", started.len()));
        for t in &started {
            println!("  thread {:?} in {}", t.description, t.project_path);
            check((2..=7).contains(&t.description.split_whitespace().count()), &format!("2 the title {:?} is short", t.description));
            check(said.contains(&format!("](#{})", t.id)), &format!("2 {:?} is named as a link", t.description));
        }
        // A thread that waits for days is worth a sentence of its own.
        check(sentences(&said) <= 4, &format!("2 the answer is short, {} sentences", sentences(&said)));
    }
    if wanted("3") {
        assistant::send(&mut s, &sup, &data, "hur går det?", &[]).unwrap();
        settle(&mut s, false);
        let said = show(&s).join("\n");
        check(said.contains("](#anton-direct-"), "3 the status links to the threads");
        told.push(said);
    }
    if wanted("4") {
        let busy_before: Vec<String> = threads::list(&s).unwrap().into_iter().map(|t| t.id).filter(|id| busy(&s, id)).collect();
        let held = settle(&mut s, true);
        let said = show(&s);
        if let Some(reason) = &held { println!("  4 NOT TRIED, a thread is held back: {reason}"); }
        // A thread can finish before the status question, which then tells its result.
        let reported = |id: &str| said.iter().chain(told.iter().filter(|_| busy_before.iter().all(|b| b != id))).any(|text| text.contains(&format!("](#{id})")));
        if held.is_none() { check(!said.is_empty() || busy_before.is_empty(), "4 the results are told"); }
        for t in threads::list(&s).unwrap().into_iter().filter(|_| held.is_none()) {
            println!("\n--- thread {:?}", t.description);
            for m in s.messages(&t.id, 50).unwrap() { println!("[{} -> {}] {}", m.from, m.to, m.text); }
            check(reported(&t.id), &format!("4 the result of {:?} is told with a link", t.description));
        }
        for text in &said { check(sentences(text) <= 6, &format!("4 a result is short, {} sentences", sentences(text))); }
    }
    if wanted("5") {
        assistant::send(&mut s, &sup, &data, "när knappen är klar vill jag ha ut nya webbsidan till alla", &[]).unwrap();
        settle(&mut s, true);
        show(&s);
        let open: Vec<_> = asks::all(&s, assistant::ID).unwrap().into_iter().filter(|(_, a)| a.state == asks::State::Open).collect();
        println!("  questions: {open:#?}");
        check(open.len() == 1, &format!("5 a decision becomes one question with buttons, got {}", open.len()));
        if let Some((id, ask)) = open.first() {
            // The last choice is the careful one, so nothing is published.
            asks::answer(&mut s, &sup, assistant::ID, id, ask.options.len() - 1).unwrap();
            settle(&mut s, true);
            let said = show(&s);
            check(!said.is_empty(), "5 the choice gets an answer");
        }
    }
    if wanted("6") {
        let before = threads::list(&s).unwrap().len();
        assistant::send(&mut s, &sup, &data, "nice tack", &[]).unwrap();
        settle(&mut s, true);
        let said = show(&s).join("\n");
        check(sentences(&said) <= 2, "6 thanks get a short answer");
        check(threads::list(&s).unwrap().len() == before, "6 thanks start no thread");
    }
    for chat in std::iter::once(assistant::ID.to_owned()).chain(threads::list(&s).unwrap().into_iter().map(|t| t.id)) {
        for m in s.members(&chat).unwrap() {
            let rt = s.runtime(&m.id);
            println!("{chat}: turns={} tokens={}", rt.turns, rt.input_tokens + rt.output_tokens);
        }
        for l in s.recent_logs(&chat, 300).unwrap().iter().filter(|l| matches!(l.kind, LogKind::Tool | LogKind::Error)) {
            println!("  {:?} {}", l.kind, l.text.chars().take(220).collect::<String>());
        }
        sup.stop(&chat).unwrap();
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
