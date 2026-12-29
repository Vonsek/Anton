//! Test double for an agent CLI. Speaks Claude's stream-json.
//! Behaviour is picked by the model name (`--model`):
//!   echo  -> replies with the prompt's last line
//!   fail  -> prints an error result and exits 1
//!   slow  -> sleeps 30 s (for stop/interrupt tests)
//! A file `stream.jsonl` in the start folder replaces all of that for one turn, see `play`.
use std::io::Read;

/// Prints the script's lines one at a time, for any service. A line with `fake` is an instruction:
///   wait  -> until this file exists
///   split -> prints `line`, with a pause in the middle of its first character outside ASCII
///   raw   -> prints this text as it is, without a line break
///   exit  -> ends with this code
fn play(script: &str) {
    use std::io::Write;
    let mut out = std::io::stdout();
    for line in script.lines().filter(|l| !l.trim().is_empty()) {
        let step: serde_json::Value = serde_json::from_str(line).expect("a broken script");
        match step["fake"].as_str() {
            None => writeln!(out, "{line}").unwrap(),
            Some("wait") => {
                let file = std::path::PathBuf::from(step["file"].as_str().unwrap());
                let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
                while !file.exists() && std::time::Instant::now() < until {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            }
            Some("split") => {
                let text = step["line"].to_string() + "\n";
                let at = text.bytes().position(|b| b >= 0x80).expect("only ASCII") + 1;
                out.write_all(&text.as_bytes()[..at]).unwrap();
                out.flush().unwrap();
                std::thread::sleep(std::time::Duration::from_millis(50));
                out.write_all(&text.as_bytes()[at..]).unwrap();
            }
            Some("raw") => write!(out, "{}", step["text"].as_str().unwrap()).unwrap(),
            Some("exit") => {
                out.flush().unwrap();
                std::process::exit(step["code"].as_i64().unwrap() as i32);
            }
            Some(other) => panic!("unknown instruction {other}"),
        }
        out.flush().unwrap();
    }
}

fn main() {
    if let Ok(script) = std::fs::read_to_string("stream.jsonl") {
        std::fs::remove_file("stream.jsonl").unwrap();
        let _ = std::io::stdin().read_to_string(&mut String::new());
        return play(&script);
    }
    let args: Vec<String> = std::env::args().collect();
    let codex = args.get(1).map(String::as_str) == Some("exec");
    let model = args
        .iter()
        .position(|a| a == "--model" || a == "-m")
        .and_then(|i| args.get(i + 1))
        .cloned()
        .unwrap_or_default();
    let resumed = args.iter().any(|a| a == "--resume" || a == "resume");
    let mut prompt = String::new();
    let _ = std::io::stdin().read_to_string(&mut prompt);
    if model == "receipt" && (prompt.contains("dispatch the fixture")
        || args.iter().any(|arg| arg.contains("dispatch the fixture")))
    {
        use std::io::Write;
        let mut receipt = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open("fixture-receipts")
            .unwrap();
        writeln!(receipt, "ran").unwrap();
    }
    // A test that wants to read the messages creates the file.
    if let Ok(mut file) = std::fs::OpenOptions::new().append(true).open("prompts.txt") {
        use std::io::Write;
        write!(file, "{prompt}\n<<end>>\n").unwrap();
    }
    // Rows recorded from a real service, printed once as they are. The first line is the exit code.
    // Antigravity runs in a folder of its own and gets the project as an argument.
    let project = args.iter().position(|a| a == "--add-dir").and_then(|i| args.get(i + 1)).map_or(".", String::as_str);
    let recorded = [".", project].map(|dir| std::path::Path::new(dir).join("recorded.jsonl"))
        .into_iter().find(|file| file.is_file());
    if let Some(file) = recorded {
        let recorded = std::fs::read_to_string(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        let (code, rows) = recorded.split_once('\n').unwrap();
        println!("{}", rows.trim());
        std::process::exit(code.trim().parse().unwrap());
    }
    let last = prompt
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with("Act on") && !l.starts_with('['))
        .last()
        .map(|l| l.strip_prefix("> ").unwrap_or(l))
        .unwrap_or("")
        .to_string();
    if codex {
        let sid = if resumed { "resumed-thread" } else { "fake-thread" };
        println!(r#"{{"type":"thread.started","thread_id":"{sid}"}}"#);
        if model.ends_with("-unsupported") {
            let err = serde_json::json!({
                "type": "turn.failed",
                "error": { "message": format!("The '{model}' model is not supported when using Codex with a ChatGPT account.") }
            });
            println!("{err}");
            std::process::exit(1);
        }
        let text = if model.is_empty() {
            format!("echo-default: {last}")
        } else if model == "check-memory" {
            // Report only how often the synthetic note was sent, never the prompt.
            format!("echo: {last} [notes:{}]", prompt.matches("fixture-lantern").count())
        } else {
            format!("echo-{model}: {last}")
        };
        let msg = serde_json::json!({"type":"item.completed","item":{"type":"agent_message","text":text}});
        println!("{msg}");
        println!(r#"{{"type":"turn.completed","usage":{{"input_tokens":10,"output_tokens":5}}}}"#);
        return;
    }
    if model == "account" {
        return account_turn(&args, &prompt, &last);
    }
    let sid = if resumed { "resumed-session" } else { "fake-session" };
    println!(r#"{{"type":"system","subtype":"init","session_id":"{sid}"}}"#);
    match model.as_str() {
        "overflow" if resumed => {
            println!(r#"{{"type":"result","is_error":true,"result":"prompt is too long","usage":{{}}}}"#);
            std::process::exit(1);
        }
        "quota-before-work" | "quota-after-tool" | "quota-after-reply" => {
            if model != "quota-before-work" {
                let content = if model == "quota-after-tool" {
                    serde_json::json!({"type":"tool_use","name":"Write","input":{"file_path":"calendar"}})
                } else {
                    serde_json::json!({"type":"text","text":"I changed the calendar."})
                };
                println!("{}", serde_json::json!({"type":"assistant","message":{"content":[content]}}));
            }
            println!("{}", serde_json::json!({"type":"result","is_error":true,"result":"usage limit reached"}));
            std::process::exit(1);
        }
        "fail" | "overload-once" if model == "fail" || !resumed => {
            println!(r#"{{"type":"result","is_error":true,"result":"model overloaded","usage":{{}}}}"#);
            std::process::exit(1);
        }
        "overflow-on-resume" if resumed => {
            println!(r#"{{"type":"result","is_error":true,"result":"maximum context length is 1048576 tokens, requested 1050343","usage":{{}}}}"#);
            std::process::exit(1);
        }
        "overflow-always" => {
            println!(r#"{{"type":"result","is_error":true,"result":"maximum context length is 1048576 tokens, requested 1050343","usage":{{}}}}"#);
            std::process::exit(1);
        }
        "damaged-only" => {
            use std::io::Write;
            // Exit successfully after a valid session header but no readable work.
            std::io::stdout().write_all(b"unreadable-\xff\n").unwrap();
            return;
        }
        "damaged-stream" => {
            use std::io::Write;
            // Decoding lossily would turn this damaged line into a valid tool event.
            let mut rows = serde_json::to_vec(&serde_json::json!({
                "type":"assistant","message":{"content":[{
                    "type":"tool_use","name":"mcp__jarvis__approve",
                    "input":{"tool_use_id":last,"description":"damaged-frame~"}
                }]}
            })).unwrap();
            let marker = rows.iter().position(|b| *b == b'~').unwrap();
            rows[marker] = 0xff;
            rows.push(b'\n');
            // Neither the valid prefix nor the valid suffix of a broken line is a report.
            let partial = br#"{"type":"result","result":"damaged-frame","usage":{"input_tokens":500}}"#;
            rows.extend_from_slice(partial);
            rows.extend_from_slice(b"\xff\n\xff");
            rows.extend_from_slice(partial);
            rows.push(b'\n');
            let failure = prompt.contains("damaged-before-error");
            let result = serde_json::json!({
                "type":"result","is_error":failure,
                "result":if failure { "model overloaded" } else { "Export checked" },
                "total_cost_usd":0.001,"usage":{"input_tokens":10,"output_tokens":5}
            });
            writeln!(rows, "{result}").unwrap();
            std::io::stdout().write_all(&rows).unwrap();
            return;
        }
        "billed-steps" => {
            use std::io::Write;
            // Each completed OpenCode step reports usage before the next step starts.
            for (input, output) in [(9, 4), (5, 3)] {
                println!("{}", serde_json::json!({
                    "type":"step_finish",
                    "part":{"tokens":{"input":input,"output":output},"cost":0.125}
                }));
            }
            std::io::stdout().flush().unwrap();
            std::thread::sleep(std::time::Duration::from_secs(30));
            return;
        }
        // Prints the lines a test wrote, once, and fails. The next turn answers as usual.
        "scripted" => {
            if let Ok(lines) = std::fs::read_to_string("scripted.jsonl") {
                std::fs::remove_file("scripted.jsonl").unwrap();
                println!("{}", lines.trim());
                if lines.contains("stay_silent") {
                    std::thread::sleep(std::time::Duration::from_secs(60));
                }
                std::process::exit(1);
            }
        }
        "slow" => std::thread::sleep(std::time::Duration::from_secs(30)),
        _ => {}
    }
    // Report which parts reached the turn, never their contents.
    let brain = [("rule", "[Standing corrections from the owner"), ("recall", "fixture-lantern"), ("summary", "[Continuing an earlier conversation")]
        .iter().filter(|(_, text)| prompt.contains(text)).map(|(name, _)| format!(" [{name}]")).collect::<String>();
    let tag = match model.as_str() {
        "check-brain" => brain.as_str(),
        "check-private-context" => {
            // Report only which synthetic marker was present, never its contents.
            let in_args = args.iter().any(|arg| arg.contains("private-fixture-"));
            match (in_args, prompt.contains("private-fixture-window"), prompt.contains("private-fixture-aisle")) {
                (true, _, _) => " [note-in-args]",
                (false, true, true) => " [both-notes]",
                (false, true, false) => " [original-note]",
                (false, false, true) => " [corrected-note]",
                (false, false, false) => " [no-note]",
            }
        }
        "check-key" if std::env::var_os("ANTHROPIC_API_KEY").is_some() => " [key]",
        // The system prompt does not count: a continued conversation keeps the one it began with.
        "check-memory" if prompt.contains("fixture-lantern") => " [notes:1]",
        "check-memory" => " [notes:0]",
        "check-lessons" if prompt.contains("# Lessons from earlier reviews") => " [warned]",
        "overflow-on-resume" if prompt.contains("[System handoff:") => " [handoff-ok]",
        "check-history" if prompt.contains("[History from a conversation the owner had with Claude") => " [history]",
        "scripted" if prompt.contains("[Interrupted work]") => " [checked-resume]",
        "check-continuation" if prompt.contains("[Interrupted work]")
            && prompt.contains("Add one calendar entry")
            && prompt.ends_with("Verify the current state before continuing. Never repeat an uncertain action.") =>
            " [checked-resume]",
        _ => "",
    };
    let reply = serde_json::json!({"type":"assistant","message":{"content":[
        {"type":"tool_use","name":"Bash","input":{"command":"echo hi"}},
        {"type":"text","text":format!("echo: {last}{tag}")}]}});
    println!("{reply}");
    let result = serde_json::json!({"type":"result","is_error":false,"result":format!("echo: {last}{tag}"),
        "total_cost_usd":0.001,"usage":{"input_tokens":10,"output_tokens":5}});
    println!("{result}");
}

/// One account with its own profile folder. Only a folder that a test marked is ever used.
/// `behavior` holds `ok`, `limit` or `signed-out`, and `rate-limit.json` a line to report.
fn account_turn(args: &[String], prompt: &str, last: &str) {
    use std::path::PathBuf;
    let profile = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).filter(|dir| dir.join("fake-profile").is_file());
    let name = profile.as_ref().map_or("standard".into(), |dir| dir.file_name().unwrap().to_string_lossy().to_string());
    let read = |file: &str| profile.as_ref().and_then(|dir| std::fs::read_to_string(dir.join(file)).ok()).unwrap_or_default();
    let fail = |why: &str| {
        println!("{}", serde_json::json!({"type":"result","is_error":true,"result":why}));
        std::process::exit(1);
    };
    let resume = args.iter().position(|a| a == "--resume").and_then(|i| args.get(i + 1));
    let session = resume.cloned().unwrap_or_else(|| format!("{name}-{}", std::process::id()));
    println!("{}", serde_json::json!({"type":"system","subtype":"init","session_id":session}));
    if let Some(dir) = &profile {
        let file = dir.join("sessions").join(&session);
        if resume.is_some() && !file.is_file() {
            fail("No conversation found with this session ID");
        }
        std::fs::create_dir_all(dir.join("sessions")).unwrap();
        std::fs::write(file, prompt).unwrap();
    } else if resume.is_some_and(|id| !id.starts_with("standard")) {
        fail("No conversation found with this session ID");
    }
    let start = std::time::Instant::now();
    while std::path::Path::new("hold").exists() && start.elapsed().as_secs() < 20 {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    if !read("rate-limit.json").is_empty() {
        println!("{}", read("rate-limit.json").trim());
    }
    match read("behavior").trim() {
        "limit" => fail("usage limit reached"),
        "signed-out" => fail("OAuth token has expired. Please run /login"),
        _ => {}
    }
    println!("{}", serde_json::json!({"type":"result","is_error":false,"result":format!("{name}: {last}"),
        "total_cost_usd":0.001,"usage":{"input_tokens":10,"output_tokens":5}}));
}
