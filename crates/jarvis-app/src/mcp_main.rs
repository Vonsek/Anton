//! Stdio MCP server that agents use to talk to Jarvis.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = jarvis_core::mcp::McpContext::from_args(&args).and_then(jarvis_core::mcp::serve);
    if let Err(e) = result {
        eprintln!("jarvis-mcp: {e:#}");
        std::process::exit(1);
    }
}
