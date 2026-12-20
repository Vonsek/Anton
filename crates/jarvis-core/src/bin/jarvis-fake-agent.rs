//! Test double for an agent CLI. Speaks Claude's stream-json.
//! Behaviour is picked by the model name (`--model`):
//!   echo  -> replies with the prompt's last line
//!   fail  -> prints an error result and exits 1
//!   slow  -> sleeps 30 s (for stop/interrupt tests)
use std::io::Read;

fn main() {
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
    let last = prompt
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with("Act on") && !l.starts_with('['))
        .last()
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
        } else {
            format!("echo-{model}: {last}")
        };
        let msg = serde_json::json!({"type":"item.completed","item":{"type":"agent_message","text":text}});
        println!("{msg}");
        println!(r#"{{"type":"turn.completed","usage":{{"input_tokens":10,"output_tokens":5}}}}"#);
        return;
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
        "slow" => std::thread::sleep(std::time::Duration::from_secs(30)),
        _ => {}
    }
    let tag = match model.as_str() {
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
        "overflow-on-resume" if prompt.contains("[System handoff:") => " [handoff-ok]",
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
