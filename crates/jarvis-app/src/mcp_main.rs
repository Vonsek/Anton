//! Stdio MCP server that agents use to talk to Jarvis.

fn main() {
    // Started under another name, such as `gh`, it is the question in front of that program.
    if let Some(program) = jarvis_core::gate::front::called_as() {
        std::process::exit(jarvis_core::gate::front::run(&program, std::env::args_os().skip(1).collect()));
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [check, service] = &args[..] {
        if check == "--check" {
            return jarvis_core::gate::calls::main(service);
        }
    }
    if args.iter().any(|a| a == "--pre-push") {
        // Git runs this before a push and shows the reason when it is refused.
        if let Err(e) = jarvis_core::gate::hook_main(&args) {
            eprintln!("Anton: {e:#}");
            std::process::exit(1);
        }
        return;
    }
    jarvis_core::gate::calls::take_variables(&args);
    jarvis_core::gate::front::step_aside();
    let result = jarvis_core::mcp::McpContext::from_args(&args).and_then(jarvis_core::mcp::serve);
    if let Err(e) = result {
        eprintln!("jarvis-mcp: {e:#}");
        std::process::exit(1);
    }
}
