//! How each agent CLI is found, started and understood.

use crate::model::{Effort, PermissionMode, Provider};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

/// A runnable CLI: the program plus arguments that must come first
/// (for npm shims that point at a `.js` file run by node).
#[derive(Debug, Clone, PartialEq)]
pub struct CliCommand {
    pub program: PathBuf,
    pub prefix_args: Vec<String>,
}

impl CliCommand {
    pub fn plain(p: impl Into<PathBuf>) -> CliCommand {
        CliCommand { program: p.into(), prefix_args: vec![] }
    }

    pub fn command(&self) -> Command {
        let mut c = Command::new(&self.program);
        c.args(&self.prefix_args);
        hide_window(&mut c);
        c
    }
}

#[cfg(windows)]
pub fn hide_window(c: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    c.creation_flags(CREATE_NO_WINDOW);
}
#[cfg(not(windows))]
pub fn hide_window(_c: &mut Command) {}

pub fn binary_name(p: Provider) -> &'static str {
    match p {
        Provider::Claude => "claude",
        Provider::Codex => "codex",
        Provider::OpenCode => "opencode",
        Provider::Antigravity => "agy",
    }
}

fn path_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> =
        std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    // Common install places that are not always on PATH for GUI apps.
    if let Some(home) = dirs::home_dir() {
        dirs.push(home.join(".local").join("bin"));
        dirs.push(home.join(".claude").join("local"));
        dirs.push(home.join(".opencode").join("bin"));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(PathBuf::from(local).join("agy").join("bin"));
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        dirs.push(PathBuf::from(appdata).join("npm"));
    }
    dirs
}

/// Finds `name` on PATH. Native `.exe` wins. An npm `.cmd` shim is unwrapped
/// to the real `.exe` or `node <script.js>` so arguments are never mangled by cmd.exe.
pub fn resolve_cli(name: &str) -> Option<CliCommand> {
    resolve_cli_in(name, &path_dirs())
}

pub fn resolve_cli_in(name: &str, dirs: &[PathBuf]) -> Option<CliCommand> {
    if cfg!(windows) {
        for d in dirs {
            let exe = d.join(format!("{name}.exe"));
            if exe.is_file() {
                return Some(CliCommand::plain(exe));
            }
        }
        for d in dirs {
            let shim = d.join(format!("{name}.cmd"));
            if shim.is_file() {
                if let Some(c) = unwrap_npm_shim(&shim, dirs) {
                    return Some(c);
                }
            }
        }
        None
    } else {
        dirs.iter().map(|d| d.join(name)).find(|p| p.is_file()).map(CliCommand::plain)
    }
}

/// Reads an npm `.cmd` shim and returns what it really runs.
pub fn unwrap_npm_shim(shim: &Path, dirs: &[PathBuf]) -> Option<CliCommand> {
    let text = std::fs::read_to_string(shim).ok()?;
    let dir = shim.parent()?;
    // Look for "%dp0%\something.exe" or "%dp0%\something.js" (last match is the target).
    let mut target: Option<String> = None;
    let mut rest = text.as_str();
    while let Some(i) = rest.find("\"%dp0%\\") {
        let after = &rest[i + 7..];
        if let Some(end) = after.find('"') {
            let rel = &after[..end];
            let lower = rel.to_ascii_lowercase();
            if lower.ends_with(".exe") || lower.ends_with(".js") || lower.ends_with(".cjs") || lower.ends_with(".mjs") {
                if !lower.ends_with("node.exe") {
                    target = Some(rel.to_string());
                }
            }
            rest = &after[end..];
        } else {
            break;
        }
    }
    let rel = target?;
    let full = dir.join(rel.replace('\\', std::path::MAIN_SEPARATOR_STR));
    if !full.is_file() {
        return None;
    }
    if full.extension().map(|e| e.eq_ignore_ascii_case("exe")).unwrap_or(false) {
        return Some(CliCommand::plain(full));
    }
    let local_node = dir.join("node.exe");
    let node = if local_node.is_file() {
        local_node
    } else {
        dirs.iter().map(|d| d.join("node.exe")).find(|p| p.is_file())?
    };
    Some(CliCommand { program: node, prefix_args: vec![full.to_string_lossy().to_string()] })
}

/// Environment variable that points a CLI at another account's config folder.
pub fn account_env_var(p: Provider) -> &'static str {
    match p {
        Provider::Claude => "CLAUDE_CONFIG_DIR",
        Provider::Codex => "CODEX_HOME",
        Provider::OpenCode => "XDG_DATA_HOME",
        // agy keeps its sign-in under the user profile's .gemini folder.
        Provider::Antigravity => "USERPROFILE",
    }
}

/// Command that signs an account in, run in a visible console by the GUI.
pub fn login_args(p: Provider) -> Vec<&'static str> {
    match p {
        Provider::Claude => vec!["auth", "login"],
        Provider::Codex => vec!["login"],
        Provider::OpenCode => vec!["auth", "login"],
        // agy signs in the first time it starts interactively.
        Provider::Antigravity => vec![],
    }
}

pub fn auth_status_args(p: Provider) -> Vec<&'static str> {
    match p {
        Provider::Claude => vec!["auth", "status"],
        Provider::Codex => vec!["login", "status"],
        Provider::OpenCode => vec!["auth", "list"],
        // Shows the account's quota; fails when signed out.
        Provider::Antigravity => vec!["usage"],
    }
}

/// Where the Jarvis MCP bridge lives and how to call it for one member.
#[derive(Debug, Clone)]
pub struct McpSpec {
    pub exe: PathBuf,
    pub args: Vec<String>,
}

/// Everything needed to run one turn for one member.
#[derive(Debug, Clone)]
pub struct TurnSpec {
    pub provider: Provider,
    pub model: String,
    pub effort: Effort,
    pub prompt: String,
    pub system_prompt: String,
    pub resume_session: Option<String>,
    pub cwd: PathBuf,
    pub mcp: Option<McpSpec>,
    pub permission_mode: PermissionMode,
    pub isolate_plugins: bool,
    pub account_dir: Option<String>,
    /// Folder for per-member generated config (OpenCode MCP config).
    pub scratch_dir: PathBuf,
    /// Compact the conversation before it grows past this many tokens (0 = the CLI default).
    pub context_tokens: u32,
    /// Read-only one-shot mode (side-channel quick answers): disables edit/shell tools,
    /// skips session persistence, and keeps MCP off.
    pub read_only: bool,
    /// Team lead: Jarvis blocks every tool that can write or edit files. Leads only
    /// coordinate and delegate all code; read tools and the jarvis MCP tools (board,
    /// messages and the read-only `git` tool) stay available so the owner can always talk
    /// to the lead.
    pub is_lead: bool,
}

/// The final process invocation for a turn.
#[derive(Debug, Clone)]
pub struct Invocation {
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub stdin: Option<String>,
    /// Run in this folder instead of the project folder (Antigravity reads its MCP config
    /// from the folder it starts in, and the project must not be written to).
    pub cwd: Option<PathBuf>,
}

/// Folders a sandboxed Codex may write besides its working folder: the sibling
/// `<project>-wt` worktree folder, `<project>-build` target folder, and its own scratch folder.
fn codex_writable_roots(spec: &TurnSpec) -> Vec<PathBuf> {
    let mut roots = vec![];
    if let (Some(parent), Some(name)) = (spec.cwd.parent(), spec.cwd.file_name()) {
        let base = name.to_string_lossy();
        roots.push(parent.join(format!("{base}-wt")));
        roots.push(parent.join(format!("{base}-build")));
    }
    roots.push(spec.scratch_dir.clone());
    roots
}

fn toml_literal(s: &str) -> String {
    if s.contains('\'') || s.contains('\n') {
        // Basic string with escapes.
        format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n"))
    } else {
        format!("'{s}'")
    }
}

/// Prompts longer than this go through a file: the Windows command line stops at 32 767
/// characters (8 191 through cmd shims), and a long inbox made the CLI fail with os error 206.
pub const INLINE_PROMPT_MAX: usize = 6000;

/// The prompt for CLIs that only take it as an argument. A long one is written to a file
/// in the member's scratch folder and the argument tells the agent to read it.
fn arg_prompt(spec: &TurnSpec, prompt: String) -> String {
    let path = spec.scratch_dir.join("turn-prompt.md");
    if prompt.len() <= INLINE_PROMPT_MAX {
        // No stale file from an earlier long turn for the agent to stumble on.
        let _ = std::fs::remove_file(&path);
        return prompt;
    }
    let _ = std::fs::create_dir_all(&spec.scratch_dir);
    match std::fs::write(&path, &prompt) {
        Ok(()) => format!(
            "Your instructions and new messages for this turn are too long for the command line, so they are in this file:\n{}\n\nRead the whole file now with your file-reading tool (it is {} characters), then do what it says.",
            path.display(),
            prompt.len()
        ),
        Err(_) => {
            // Better a cut message than a turn that cannot start.
            let mut end = INLINE_PROMPT_MAX;
            while !prompt.is_char_boundary(end) {
                end -= 1;
            }
            format!("{}\n\n[Cut: the rest did not fit.]", &prompt[..end])
        }
    }
}

/// Reads only `enabledPlugins` and `extraKnownMarketplaces` from `<home>/.claude/settings.json`
/// (never credentials, tokens or auth settings) so extra Claude accounts load the owner's plugins.
pub fn claude_plugin_settings_from(home_dir: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(home_dir.join(".claude").join("settings.json")).ok()?;
    let val: Value = serde_json::from_str(&raw).ok()?;
    let obj = val.as_object()?;
    let mut out = serde_json::Map::new();
    for key in ["enabledPlugins", "extraKnownMarketplaces"] {
        if let Some(v) = obj.get(key) {
            out.insert(key.to_string(), v.clone());
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(Value::Object(out).to_string())
    }
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy()),
    }
}

/// Ensures `link` points to `target` via a directory junction (Windows) or symlink (Unix).
/// Idempotent and strictly non-destructive: never deletes or overwrites anything at `link`.
fn ensure_dir_link(link: &Path, target: &Path) {
    if !target.is_dir() {
        return;
    }
    if link.exists() || std::fs::symlink_metadata(link).is_ok() {
        return;
    }
    if let Some(parent) = link.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    #[cfg(windows)]
    {
        let mut c = Command::new("cmd");
        c.args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        hide_window(&mut c);
        let _ = c.status();
    }
    #[cfg(unix)]
    {
        let _ = std::os::unix::fs::symlink(target, link);
    }
}

/// Makes the owner's installed skills and plugins visible inside an extra account's own config
/// directory (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`, `USERPROFILE`) using idempotent directory
/// junctions/symlinks for skill/plugin folders only. Never touches credentials, auth files or
/// tokens, and never deletes anything in `account_dir`.
pub fn sync_account_plugins(provider: Provider, account_dir: &Path, home_dir: &Path) {
    if account_dir.as_os_str().is_empty() {
        return;
    }
    let _ = std::fs::create_dir_all(account_dir);
    match provider {
        Provider::Claude => {
            let src = home_dir.join(".claude");
            if same_dir(account_dir, &src) {
                return;
            }
            for sub in ["skills", "plugins", "agents", "commands"] {
                ensure_dir_link(&account_dir.join(sub), &src.join(sub));
            }
        }
        Provider::Codex => {
            let src = home_dir.join(".codex");
            if same_dir(account_dir, &src) {
                return;
            }
            for sub in ["skills", "plugins"] {
                ensure_dir_link(&account_dir.join(sub), &src.join(sub));
            }
        }
        Provider::Antigravity => {
            if same_dir(account_dir, home_dir) {
                return;
            }
            ensure_dir_link(
                &account_dir.join(".agents").join("skills"),
                &home_dir.join(".agents").join("skills"),
            );
            ensure_dir_link(
                &account_dir.join(".gemini").join("config").join("plugins"),
                &home_dir.join(".gemini").join("config").join("plugins"),
            );
        }
        // OpenCode isolates auth via XDG_DATA_HOME while user plugins live in ~/.config/opencode.
        Provider::OpenCode => {}
    }
}

/// Paid or money-moving MCP connectors blocked for headless Claude agents so no agent can
/// create charges, move money, issue invoices, or provision paid infrastructure without approval.
pub const CLAUDE_DISALLOWED_CONNECTORS: &[&str] = &[
    "mcp__claude_ai_Stripe",
    "mcp__claude_ai_Fortnox",
    "mcp__claude_ai_Railway",
    "mcp__stripe",
    "mcp__fortnox",
    "mcp__railway",
    "mcp__higgsfield",
];

/// Paid/money-moving MCP servers that must be disabled on Codex agent turns when present
/// in the owner's Codex config.toml. Only configured entries are disabled because Codex
/// rejects `-c mcp_servers.<name>.enabled=false` for servers not defined in config.toml.
pub const CODEX_DISALLOWED_MCP_SERVERS: &[&str] = &[
    "leonardo",
    "stripe",
    "fortnox",
    "railway",
    "higgsfield",
];

/// Returns which entries of `CODEX_DISALLOWED_MCP_SERVERS` are configured in
/// `<config_dir>/config.toml` (matching `[mcp_servers.<name>]` section headers).
pub fn codex_configured_disallowed_mcp_servers(config_dir: &Path) -> Vec<&'static str> {
    let Ok(raw) = std::fs::read_to_string(config_dir.join("config.toml")) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for line in raw.lines() {
        let trimmed = line.split('#').next().unwrap_or("").trim();
        let Some(inner) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
            continue;
        };
        let Some(rest) = inner.trim().strip_prefix("mcp_servers.") else {
            continue;
        };
        let name = rest
            .split('.')
            .next()
            .unwrap_or("")
            .trim()
            .trim_matches('"')
            .trim_matches('\'');
        for &blocked in CODEX_DISALLOWED_MCP_SERVERS {
            if name.eq_ignore_ascii_case(blocked) && !found.contains(&blocked) {
                found.push(blocked);
            }
        }
    }
    found
}
/// Tools a team lead may never use. One fail-closed mechanism for every provider: file
/// edits and both shell tools are blocked at the provider boundary, so a lead cannot write
/// files or run git writes (merge, push, tag, checkout) in any team, Jarvis included.
/// Read tools and the jarvis MCP tools stay available so the owner can always talk to the
/// lead: board, messages, and a narrow read-only `git` tool (status/log/diff/show/lists).
/// There is no lead path for merge, push, tag or checkout; QA (or a non-lead teammate where
/// the team has no QA member) merges approved branches and does the push and release build
/// on the lead's go.
///
/// Per-provider lead enforcement (no coding by leads):
/// - Claude: `--disallowedTools` denies Edit, Write, NotebookEdit, Bash and PowerShell
///   entirely (plus the paid connectors); prefix lists were not a write boundary because
///   redirects, `bash -c`, `python -c` and PowerShell commands bypass them.
/// - Codex: forced `-c sandbox_mode="read-only"`; never the bypass or write sandboxes, so
///   git writes and local merges are impossible.
/// - OpenCode: generated `opencode.json` denies edit, write and bash; never passes `--auto`.
/// - Antigravity: forced `--mode plan` (read-only planning mode); the jarvis MCP config stays.
///
/// Required config files (OpenCode `opencode.json`, Antigravity `mcp_config.json`) are
/// fail-closed: if writing them fails, the turn is refused before spawn instead of running
/// without the restrictions or without the jarvis MCP tools.
///
/// Limits: this covers native CLI tool/config restrictions only, not OS-wide write
/// isolation. Owner-installed third-party plugins/skills still load, and Claude's Full
/// permission mode keeps `--dangerously-skip-permissions` alongside the deny list (denied
/// native tools stay blocked).
pub const CLAUDE_LEAD_DISALLOWED_TOOLS: &[&str] = &["Edit", "Write", "NotebookEdit", "Bash", "PowerShell"];

/// Builds the arguments for one turn. The first turn of a Codex/OpenCode session
/// carries the role prompt inline because those CLIs have no system-prompt flag.
/// Real agent turns (`!spec.read_only`) always load the owner's installed skills and plugins.
/// A team lead (`spec.is_lead`) gets write/edit/shell-write tools blocked for its provider.
///
/// Panics when required per-turn config cannot be written; production callers use
/// [`try_build_invocation`] so the turn fails closed before spawn.
pub fn build_invocation(spec: &TurnSpec) -> Invocation {
    build_invocation_with_home(spec, dirs::home_dir().as_deref())
}

pub fn build_invocation_with_home(spec: &TurnSpec, home_dir: Option<&Path>) -> Invocation {
    try_build_invocation_with_home(spec, home_dir).expect("build_invocation failed")
}

/// Fallible build: returns an error when required per-turn config cannot be written, so the
/// caller refuses the turn before spawning any process or consuming its inbox. After the
/// build it verifies the provider arguments/config really carry the lead/read-only guard.
pub fn try_build_invocation(spec: &TurnSpec) -> anyhow::Result<Invocation> {
    let inv = try_build_invocation_with_home(spec, dirs::home_dir().as_deref())?;
    verify_guard(spec, &inv)?;
    Ok(inv)
}

/// Second half of the fail-closed mechanism: verify the built invocation carries the
/// provider's lead/read-only guard, refusing to spawn if a future change dropped it.
fn verify_guard(spec: &TurnSpec, inv: &Invocation) -> anyhow::Result<()> {
    if !(spec.read_only || spec.is_lead) {
        return Ok(());
    }
    let arg_value = |flag: &str| -> Option<&str> {
        let i = inv.args.iter().position(|a| a == flag)?;
        inv.args.get(i + 1).map(String::as_str)
    };
    match spec.provider {
        Provider::Claude => {
            if spec.is_lead && !spec.read_only {
                let deny = arg_value("--disallowedTools").unwrap_or("");
                let missing: Vec<&str> = CLAUDE_LEAD_DISALLOWED_TOOLS
                    .iter()
                    .copied()
                    .filter(|tool| !deny.split(',').any(|x| x == *tool))
                    .collect();
                if !missing.is_empty() {
                    anyhow::bail!("Claude lead guard missing tools: {}", missing.join(", "));
                }
            }
            if spec.read_only && arg_value("--tools") != Some("") {
                anyhow::bail!("Claude read-only guard missing --tools \"\"");
            }
        }
        Provider::Codex => {
            if !inv.args.iter().any(|a| a == "sandbox_mode=\"read-only\"") {
                anyhow::bail!("Codex read-only sandbox guard missing");
            }
        }
        Provider::OpenCode => {
            let cfg_path = inv
                .env
                .iter()
                .find(|(k, _)| k == "OPENCODE_CONFIG")
                .map(|(_, v)| v.clone())
                .ok_or_else(|| anyhow::anyhow!("OpenCode config missing; refusing to start without the guard"))?;
            let text = std::fs::read_to_string(&cfg_path)
                .map_err(|e| anyhow::anyhow!("OpenCode config unreadable at {cfg_path}: {e}"))?;
            let cfg: Value = serde_json::from_str(&text)
                .map_err(|e| anyhow::anyhow!("OpenCode config invalid: {e}"))?;
            for perm in ["edit", "bash", "write"] {
                if cfg["permission"][perm] != "deny" {
                    anyhow::bail!("OpenCode guard missing permission {perm}=deny");
                }
            }
        }
        Provider::Antigravity => {
            if !inv.args.windows(2).any(|w| w[0] == "--mode" && w[1] == "plan") {
                anyhow::bail!("Antigravity plan-mode guard missing");
            }
            if spec.is_lead && !spec.read_only && spec.mcp.is_some() {
                let mcp = spec.scratch_dir.join(".agents").join("mcp_config.json");
                if !mcp.exists() {
                    anyhow::bail!("Antigravity MCP config missing; refusing to start");
                }
            }
        }
    }
    Ok(())
}

pub fn try_build_invocation_with_home(spec: &TurnSpec, home_dir: Option<&Path>) -> anyhow::Result<Invocation> {
    use anyhow::Context;
    let mut env: Vec<(String, String)> = Vec::new();
    if let Some(dir) = &spec.account_dir {
        env.push((account_env_var(spec.provider).to_string(), dir.clone()));
    }
    match spec.provider {
        Provider::Claude => {
            let mut a: Vec<String> = vec![
                "-p".into(),
                "--output-format".into(),
                "stream-json".into(),
                "--verbose".into(),
            ];
            if !spec.model.trim().is_empty() {
                a.extend(["--model".into(), spec.model.trim().into()]);
            }
            if spec.effort != Effort::Default {
                a.extend(["--effort".into(), spec.effort.as_str().into()]);
            }
            if !spec.system_prompt.is_empty() {
                a.extend(["--append-system-prompt".into(), spec.system_prompt.clone()]);
            }
            if let Some(s) = &spec.resume_session {
                a.extend(["--resume".into(), s.clone()]);
            }
            if spec.read_only {
                // Quick answers have no tools, so skip user MCP/plugins to keep them lean and fast.
                a.extend(["--tools".into(), String::new()]);
                a.push("--no-session-persistence".into());
                a.push("--strict-mcp-config".into());
                a.extend(["--setting-sources".into(), "project,local".into()]);
            } else {
                if let Some(m) = &spec.mcp {
                    let cfg = serde_json::json!({
                        // Only the team tools load up front; Claude Code's own extras stay deferred
                        // behind tool search, which saves ~17k tokens on every model call.
                        "mcpServers": { "jarvis": {
                            "command": m.exe.to_string_lossy(),
                            "args": m.args,
                            "alwaysLoad": true,
                        }}
                    });
                    a.extend(["--mcp-config".into(), cfg.to_string()]);
                    a.extend(["--allowedTools".into(), "mcp__jarvis".into()]);
                }
                let mut denied: Vec<&str> = CLAUDE_DISALLOWED_CONNECTORS.to_vec();
                if spec.is_lead {
                    denied.extend_from_slice(CLAUDE_LEAD_DISALLOWED_TOOLS);
                }
                a.extend(["--disallowedTools".into(), denied.join(",")]);
                // Extra Claude accounts use a separate CLAUDE_CONFIG_DIR without the owner's
                // settings.json: forward enabledPlugins/extraKnownMarketplaces so owner plugins load.
                if let (Some(acc_dir), Some(home)) = (&spec.account_dir, home_dir) {
                    if !same_dir(Path::new(acc_dir), &home.join(".claude")) {
                        if let Some(plugin_settings) = claude_plugin_settings_from(home) {
                            a.extend(["--settings".into(), plugin_settings]);
                        }
                    }
                }
                match spec.permission_mode {
                    PermissionMode::Full => a.push("--dangerously-skip-permissions".into()),
                    PermissionMode::AcceptEdits | PermissionMode::Ask | PermissionMode::Auto => {
                        let mode = if spec.permission_mode == PermissionMode::AcceptEdits {
                            "acceptEdits"
                        } else {
                            "default"
                        };
                        a.extend(["--permission-mode".into(), mode.into()]);
                        if spec.mcp.is_some() {
                            a.extend([
                                "--permission-prompt-tool".into(),
                                "mcp__jarvis__approve".into(),
                            ]);
                        }
                    }
                }
            }
            // Huge windows make agents slow and sloppy: compact before the owner's limit.
            if spec.context_tokens > 0 {
                env.push(("CLAUDE_CODE_AUTO_COMPACT_WINDOW".into(), spec.context_tokens.to_string()));
            }
            Ok(Invocation { args: a, env, stdin: Some(spec.prompt.clone()), cwd: None })
        }
        Provider::Codex => {
            let mut a: Vec<String> = vec!["exec".into()];
            let mut opts: Vec<String> = vec!["--json".into(), "--skip-git-repo-check".into()];
            if !spec.model.trim().is_empty() {
                opts.extend(["-m".into(), spec.model.trim().into()]);
            }
            if let Some(e) = spec.effort.codex_value() {
                opts.extend(["-c".into(), format!("model_reasoning_effort=\"{e}\"")]);
            }
            opts.extend(["-c".into(), "approval_policy=\"never\"".into()]);
            if spec.context_tokens > 0 {
                opts.extend(["-c".into(), format!("model_auto_compact_token_limit={}", spec.context_tokens)]);
            }
            if spec.read_only {
                opts.extend(["-c".into(), "sandbox_mode=\"read-only\"".into()]);
                opts.push("--ephemeral".into());
                opts.push("--ignore-user-config".into());
            } else {
                if spec.is_lead {
                    // Leads never code: read-only sandbox blocks file writes and patches, while
                    // reads and the jarvis MCP tools stay available.
                    opts.extend(["-c".into(), "sandbox_mode=\"read-only\"".into()]);
                } else {
                    match spec.permission_mode {
                        PermissionMode::Full => opts.push("--dangerously-bypass-approvals-and-sandbox".into()),
                        // "Jarvis bestämmer" never asks, and workspace-write keeps .git read-only, so
                        // a Codex agent could not commit or add a worktree. `-s` is not accepted by
                        // `exec resume`; the config key works for both.
                        PermissionMode::Auto => opts.extend(["-c".into(), "sandbox_mode=\"danger-full-access\"".into()]),
                        _ => {
                            opts.extend(["-c".into(), "sandbox_mode=\"workspace-write\"".into()]);
                            // Agents push, open PRs and keep worktrees next to the project, so the
                            // sandbox needs the network and the sibling `<project>-wt` folder.
                            opts.extend(["-c".into(), "sandbox_workspace_write.network_access=true".into()]);
                            let roots: Vec<String> = codex_writable_roots(spec).iter().map(|r| toml_literal(&r.to_string_lossy())).collect();
                            opts.extend(["-c".into(), format!("sandbox_workspace_write.writable_roots=[{}]", roots.join(","))]);
                        }
                    }
                }
                if let Some(m) = &spec.mcp {
                    opts.extend([
                        "-c".into(),
                        format!("mcp_servers.jarvis.command={}", toml_literal(&m.exe.to_string_lossy())),
                    ]);
                    let args: Vec<String> = m.args.iter().map(|s| toml_literal(s)).collect();
                    opts.extend(["-c".into(), r#"mcp_servers.jarvis.env_vars=["JARVIS_MCP_SESSION"]"#.into()]);
                    opts.extend(["-c".into(), format!("mcp_servers.jarvis.args=[{}]", args.join(","))]);
                    // Headless Codex cannot ask, and "approval_policy=never" alone rejects MCP calls.
                    opts.extend(["-c".into(), "mcp_servers.jarvis.default_tools_approval_mode=\"approve\"".into()]);
                }
                let codex_dir = spec
                    .account_dir
                    .as_deref()
                    .filter(|d| !d.is_empty())
                    .map(PathBuf::from)
                    .or_else(|| home_dir.map(|h| h.join(".codex")));
                if let Some(dir) = codex_dir {
                    for srv in codex_configured_disallowed_mcp_servers(&dir) {
                        opts.extend(["-c".into(), format!("mcp_servers.{srv}.enabled=false")]);
                    }
                }
            }
            let prompt = if spec.resume_session.is_none() && !spec.system_prompt.is_empty() {
                format!("{}\n\n---\n\n{}", spec.system_prompt, spec.prompt)
            } else {
                spec.prompt.clone()
            };
            match &spec.resume_session {
                Some(s) => {
                    a.push("resume".into());
                    a.extend(opts);
                    a.push(s.clone());
                    a.push("-".into());
                }
                None => {
                    a.extend(opts);
                    a.extend(["-C".into(), spec.cwd.to_string_lossy().to_string()]);
                    a.push("-".into());
                }
            }
            Ok(Invocation { args: a, env, stdin: Some(prompt), cwd: None })
        }
        Provider::OpenCode => {
            let mut a: Vec<String> = vec!["run".into(), "--format".into(), "json".into()];
            if !spec.model.trim().is_empty() {
                a.extend(["-m".into(), crate::adaptive::flash_only(&spec.model)?.into()]);
            }
            if spec.effort != Effort::Default {
                a.extend(["--variant".into(), spec.effort.as_str().into()]);
            }
            if let Some(s) = &spec.resume_session {
                a.extend(["--session".into(), s.clone()]);
            }
            if !spec.read_only && !spec.is_lead && spec.permission_mode == PermissionMode::Full {
                a.push("--auto".into());
            }
            if spec.read_only {
                a.push("--pure".into());
            }
            a.extend(["--dir".into(), spec.cwd.to_string_lossy().to_string()]);
            {
                let mut cfg = if spec.read_only {
                    serde_json::json!({
                        "$schema": "https://opencode.ai/config.json",
                        "permission": { "edit": "deny", "bash": "deny", "write": "deny", "external_directory": "deny" }
                    })
                } else if spec.is_lead {
                    // Leads never code: deny edit, write and bash (shell writes). Read tools and
                    // the jarvis MCP tools (including the read-only `git` tool) stay available,
                    // and --auto is never passed.
                    serde_json::json!({
                        "$schema": "https://opencode.ai/config.json",
                        "permission": { "edit": "deny", "write": "deny", "bash": "deny", "external_directory": "allow" }
                    })
                } else {
                    // Headless OpenCode turns an "ask" into a refusal, so reading handover notes or a
                    // sibling worktree outside the project would always fail.
                    serde_json::json!({
                        "$schema": "https://opencode.ai/config.json",
                        "permission": { "external_directory": "allow" }
                    })
                };
                if !spec.read_only {
                    if let Some(m) = &spec.mcp {
                        let mut command = vec![m.exe.to_string_lossy().to_string()];
                        command.extend(m.args.iter().cloned());
                        cfg["mcp"] = serde_json::json!({ "jarvis": { "type": "local", "command": command, "enabled": true } });
                    }
                }
                // Fail closed: the config carries the lead's tool blocks, so a turn must
                // never spawn without it.
                std::fs::create_dir_all(&spec.scratch_dir)
                    .with_context(|| format!("Kunde inte skapa OpenCode-mappen {}", spec.scratch_dir.display()))?;
                let path = spec.scratch_dir.join("opencode.json");
                std::fs::write(&path, cfg.to_string())
                    .with_context(|| format!("Kunde inte skriva OpenCode-konfigurationen {}", path.display()))?;
                env.push(("OPENCODE_CONFIG".into(), path.to_string_lossy().to_string()));
            }
            let prompt = if spec.resume_session.is_none() && !spec.system_prompt.is_empty() {
                format!("{}\n\n---\n\n{}", spec.system_prompt, spec.prompt)
            } else {
                spec.prompt.clone()
            };
            let short = arg_prompt(spec, prompt);
            // OpenCode attaches the file itself, so reading it needs no permission. `--file`
            // takes a list and swallows every word after it, so the message must come first.
            let file = spec.scratch_dir.join("turn-prompt.md");
            let attach = short.contains(&file.display().to_string());
            a.push(short);
            if attach {
                a.extend(["--file".into(), file.display().to_string()]);
            }
            Ok(Invocation { args: a, env, stdin: None, cwd: None })
        }
        Provider::Antigravity => {
            // agy reads MCP servers from `<start folder>/.agents/mcp_config.json`. Each member
            // gets its own scratch folder with that file, and the project is added with
            // --add-dir, so nothing is ever written into the project for Jarvis' sake.
            let project = spec.cwd.to_string_lossy().to_string();
            let mut a: Vec<String> = vec!["--output-format".into(), "stream-json".into()];
            let neon = crate::adaptive::neon_id(&spec.model, spec.effort);
            a.extend(["--model".into(), neon.into()]);
            if spec.effort != Effort::Default {
                let effort = if spec.effort == Effort::Max { Effort::XHigh } else { spec.effort };
                a.extend(["--effort".into(), effort.as_str().into()]);
            }
            if let Some(s) = &spec.resume_session {
                a.extend(["--conversation".into(), s.clone()]);
            }
            if spec.read_only || spec.is_lead {
                // Leads never code: plan mode is read-only, so no edit/write tools. The jarvis MCP
                // config below is still written for leads (only read_only quick answers skip it).
                a.extend(["--mode".into(), "plan".into()]);
            } else {
                match spec.permission_mode {
                    PermissionMode::Full => a.push("--dangerously-skip-permissions".into()),
                    // Headless agy cannot ask; edits are allowed, risky commands are refused by policy.
                    PermissionMode::AcceptEdits | PermissionMode::Ask | PermissionMode::Auto => a.extend(["--mode".into(), "accept-edits".into()]),
                }
            }
            a.extend(["--add-dir".into(), project.clone()]);
            let agents_dir = spec.scratch_dir.join(".agents");
            std::fs::create_dir_all(&agents_dir)
                .with_context(|| format!("Kunde inte skapa Antigravity-mappen {}", agents_dir.display()))?;
            let mcp_path = agents_dir.join("mcp_config.json");
            if !spec.read_only {
                if let Some(m) = &spec.mcp {
                    let cfg = serde_json::json!({
                        "mcpServers": { "jarvis": { "command": m.exe.to_string_lossy(), "args": m.args } }
                    });
                    // Fail closed: without this file the lead would lose the jarvis tools.
                    std::fs::write(&mcp_path, cfg.to_string())
                        .with_context(|| format!("Kunde inte skriva Antigravity MCP-konfigurationen {}", mcp_path.display()))?;
                }
            } else if let Err(e) = std::fs::remove_file(&mcp_path) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    return Err(e).with_context(|| format!("Kunde inte rensa {}", mcp_path.display()));
                }
            }
            let prompt = if spec.read_only {
                if !spec.system_prompt.is_empty() {
                    format!("{}\n\n---\n\n{}", spec.system_prompt, spec.prompt)
                } else {
                    spec.prompt.clone()
                }
            } else {
                let where_to_work = if spec.is_lead {
                    format!(
                        "Projektmappen är {project}. Läs och kör läsande kommandon där (absoluta sökvägar, Cwd = projektmappen), inte i startmappen. Du är lead och delegerar all kod till teamet."
                    )
                } else {
                    format!(
                        "Projektmappen är {project}. Läs, skriv och kör kommandon där (absoluta sökvägar, Cwd = projektmappen), inte i startmappen."
                    )
                };
                if spec.resume_session.is_none() && !spec.system_prompt.is_empty() {
                    format!("{}\n\n{where_to_work}\n\n---\n\n{}", spec.system_prompt, spec.prompt)
                } else {
                    format!("{where_to_work}\n\n{}", spec.prompt)
                }
            };
            a.extend(["-p".into(), arg_prompt(spec, prompt)]);
            Ok(Invocation { args: a, env, stdin: None, cwd: Some(spec.scratch_dir.clone()) })
        }
    }
}

/// What a line of CLI output means, independent of the CLI.
#[derive(Debug, Clone, PartialEq)]
pub enum AgentEvent {
    Session(String),
    Text(String),
    Thinking(String),
    Tool { name: String, detail: String },
    ToolResult { text: String, is_error: bool },
    Usage { input: i64, output: i64, cost_usd: f64 },
    RateLimit(Vec<crate::quota::QuotaWindow>),
    Finished { text: Option<String>, is_error: bool },
    Error(String),
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

fn short(text: &str, n: usize) -> String {
    let t = text.trim();
    if t.chars().count() <= n {
        t.to_string()
    } else {
        format!("{}…", t.chars().take(n).collect::<String>())
    }
}

/// A one-line human summary of a tool's input.
pub fn summarize_tool_input(name: &str, input: &Value) -> String {
    for key in ["command", "file_path", "path", "pattern", "url", "query", "description", "to", "title"] {
        if let Some(v) = input.get(key).and_then(|v| v.as_str()) {
            return short(v, 160);
        }
    }
    if name.contains("send_message") {
        return short(&s(&input["text"]), 160);
    }
    short(&input.to_string(), 160)
}

fn tool_result_text(content: &Value) -> String {
    match content {
        Value::String(t) => t.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join("\n"),
        other => other.to_string(),
    }
}

/// Parses one stdout line. Non-JSON lines become plain text.
pub fn parse_line(provider: Provider, line: &str) -> Vec<AgentEvent> {
    let line = line.trim();
    if line.is_empty() {
        return vec![];
    }
    let v: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(_) => return vec![AgentEvent::Text(line.to_string())],
    };
    match provider {
        Provider::Claude => parse_claude(&v),
        Provider::Codex => parse_codex(&v),
        Provider::OpenCode => parse_opencode(&v),
        Provider::Antigravity => parse_antigravity(&v),
    }
}

fn parse_claude(v: &Value) -> Vec<AgentEvent> {
    let mut out = vec![];
    match v["type"].as_str().unwrap_or("") {
        "system" if v["subtype"] == "init" => {
            if let Some(id) = v["session_id"].as_str() {
                out.push(AgentEvent::Session(id.to_string()));
            }
        }
        "assistant" => {
            for block in v["message"]["content"].as_array().into_iter().flatten() {
                match block["type"].as_str().unwrap_or("") {
                    "text" => {
                        let t = s(&block["text"]);
                        if !t.trim().is_empty() {
                            out.push(AgentEvent::Text(t));
                        }
                    }
                    "thinking" => {
                        let t = s(&block["thinking"]);
                        if !t.trim().is_empty() {
                            out.push(AgentEvent::Thinking(t));
                        }
                    }
                    "tool_use" => {
                        let name = s(&block["name"]);
                        let detail = summarize_tool_input(&name, &block["input"]);
                        out.push(AgentEvent::Tool { name, detail });
                    }
                    _ => {}
                }
            }
        }
        "user" => {
            for block in v["message"]["content"].as_array().into_iter().flatten() {
                if block["type"] == "tool_result" {
                    out.push(AgentEvent::ToolResult {
                        text: short(&tool_result_text(&block["content"]), 600),
                        is_error: block["is_error"].as_bool().unwrap_or(false),
                    });
                }
            }
        }
        "rate_limit_event" => {
            if let Some(windows) = crate::quota::parse_claude_rate_limit(v) {
                out.push(AgentEvent::RateLimit(windows));
            }
        }
        "result" => {
            let u = &v["usage"];
            let input = u["input_tokens"].as_i64().unwrap_or(0)
                + u["cache_creation_input_tokens"].as_i64().unwrap_or(0)
                + u["cache_read_input_tokens"].as_i64().unwrap_or(0);
            out.push(AgentEvent::Usage {
                input,
                output: u["output_tokens"].as_i64().unwrap_or(0),
                cost_usd: v["total_cost_usd"].as_f64().unwrap_or(0.0),
            });
            let is_error = v["is_error"].as_bool().unwrap_or(false);
            let text = v["result"].as_str().map(str::to_string).or_else(|| {
                v["errors"].as_array().map(|e| {
                    e.iter().map(|x| x.as_str().unwrap_or_default()).collect::<Vec<_>>().join("; ")
                })
            });
            out.push(AgentEvent::Finished { text, is_error });
        }
        _ => {}
    }
    out
}

fn parse_codex(v: &Value) -> Vec<AgentEvent> {
    let mut out = vec![];
    let ty = v["type"].as_str().unwrap_or("");
    match ty {
        "thread.started" => {
            if let Some(id) = v["thread_id"].as_str() {
                out.push(AgentEvent::Session(id.to_string()));
            }
        }
        "item.started" | "item.completed" => {
            let item = &v["item"];
            let done = ty == "item.completed";
            match item["type"].as_str().unwrap_or("") {
                "agent_message" if done => out.push(AgentEvent::Text(s(&item["text"]))),
                "reasoning" if done => out.push(AgentEvent::Thinking(s(&item["text"]))),
                "command_execution" => {
                    if done {
                        let code = item["exit_code"].as_i64().unwrap_or(0);
                        out.push(AgentEvent::ToolResult {
                            text: short(&s(&item["aggregated_output"]), 600),
                            is_error: code != 0,
                        });
                    } else {
                        out.push(AgentEvent::Tool {
                            name: "shell".into(),
                            detail: short(&s(&item["command"]), 160),
                        });
                    }
                }
                "mcp_tool_call" if !done => out.push(AgentEvent::Tool {
                    name: format!("{}.{}", s(&item["server"]), s(&item["tool"])),
                    detail: summarize_tool_input("", &item["arguments"]),
                }),
                "file_change" if done => {
                    let files: Vec<String> = item["changes"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|c| s(&c["path"]))
                        .collect();
                    out.push(AgentEvent::Tool { name: "edit".into(), detail: files.join(", ") });
                }
                "web_search" if !done => out.push(AgentEvent::Tool {
                    name: "web_search".into(),
                    detail: s(&item["query"]),
                }),
                "error" => out.push(AgentEvent::Error(s(&item["message"]))),
                _ => {}
            }
        }
        "turn.completed" => {
            let u = &v["usage"];
            out.push(AgentEvent::Usage {
                input: u["input_tokens"].as_i64().unwrap_or(0),
                output: u["output_tokens"].as_i64().unwrap_or(0),
                cost_usd: 0.0,
            });
            out.push(AgentEvent::Finished { text: None, is_error: false });
        }
        "turn.failed" => {
            let msg = s(&v["error"]["message"]);
            out.push(AgentEvent::Error(msg.clone()));
            out.push(AgentEvent::Finished { text: Some(msg), is_error: true });
        }
        "error" => out.push(AgentEvent::Error(s(&v["message"]))),
        _ => {}
    }
    out
}

/// Looks up a key without caring about case (agy writes `Path`, `CommandLine`, ...).
fn get_ci<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    let obj = v.as_object()?;
    keys.iter().find_map(|k| obj.iter().find(|(name, _)| name.eq_ignore_ascii_case(k)).map(|(_, v)| v))
}

/// Same object with lower-case keys, so `summarize_tool_input` finds `path`, `command`, ...
fn lower_keys(v: &Value) -> Value {
    match v.as_object() {
        Some(o) => Value::Object(o.iter().map(|(k, v)| (k.to_ascii_lowercase(), v.clone())).collect()),
        None => v.clone(),
    }
}

fn parse_antigravity(v: &Value) -> Vec<AgentEvent> {
    let mut out = vec![];
    match v["event"].as_str().unwrap_or("") {
        "init" => {
            if let Some(id) = v["conversation_id"].as_str() {
                out.push(AgentEvent::Session(id.to_string()));
            }
        }
        "step_update" => {
            let st = &v["step_update"];
            let done = st["state"] == "DONE";
            match st["step_type"].as_str().unwrap_or("") {
                "tool" => {
                    let info = &st["tool_info"];
                    let params = &info["parameters"];
                    let mut name = st["tool_name"].as_str().or(info["name"].as_str()).unwrap_or("tool").to_string();
                    let mut input = lower_keys(params);
                    // MCP tools go through one generic tool; show the real one (jarvis send_message etc.).
                    if name == "call_mcp_tool" {
                        let tool = get_ci(params, &["toolname", "tool_name", "tool", "name"]).and_then(|t| t.as_str()).unwrap_or("mcp");
                        let server = get_ci(params, &["servername", "server_name", "server"]).and_then(|t| t.as_str()).unwrap_or("mcp");
                        name = format!("mcp__{server}__{tool}");
                        let args = get_ci(params, &["arguments", "args", "input"]).cloned().unwrap_or(Value::Null);
                        let args = match args {
                            Value::String(s) => serde_json::from_str(&s).unwrap_or(Value::String(s)),
                            other => other,
                        };
                        input = lower_keys(&args);
                    }
                    if !done {
                        out.push(AgentEvent::Tool { detail: summarize_tool_input(&name, &input), name });
                    } else {
                        let text = info["output"].as_str().map(str::to_string).unwrap_or_else(|| tool_result_text(&info["output"]));
                        let is_error = st["error"].is_object() || st["error"].is_string() || info["error"].is_string();
                        out.push(AgentEvent::ToolResult { text: short(&text, 600), is_error });
                    }
                }
                "agent_response" | "planner_response" if done => {
                    let u = &st["usage"];
                    if u.is_object() {
                        out.push(AgentEvent::Usage {
                            input: u["input_tokens"].as_i64().unwrap_or(0),
                            output: u["output_tokens"].as_i64().unwrap_or(0) + u["thinking_tokens"].as_i64().unwrap_or(0),
                            cost_usd: 0.0,
                        });
                    }
                }
                _ => {}
            }
        }
        "result" => {
            let r = &v["result"];
            let text = r["response"].as_str().map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
            let ok = r["status"] == "SUCCESS";
            if ok {
                if let Some(t) = &text {
                    out.push(AgentEvent::Text(t.clone()));
                }
            }
            out.push(AgentEvent::Finished { text: if ok { text } else { Some(r["error"].as_str().map(str::to_string).unwrap_or_else(|| format!("Antigravity: {}", s(&r["status"])))) }, is_error: !ok });
        }
        "error" => {
            let e = &v["error"];
            out.push(AgentEvent::Error(e["message"].as_str().map(str::to_string).unwrap_or_else(|| e.to_string())));
        }
        _ => {}
    }
    out
}

fn parse_opencode(v: &Value) -> Vec<AgentEvent> {
    let mut out = vec![];
    if let Some(id) = v["sessionID"].as_str() {
        out.push(AgentEvent::Session(id.to_string()));
    }
    let part = &v["part"];
    match v["type"].as_str().unwrap_or("") {
        "text" => {
            let t = s(&part["text"]);
            if !t.trim().is_empty() {
                out.push(AgentEvent::Text(t));
            }
        }
        "reasoning" => out.push(AgentEvent::Thinking(s(&part["text"]))),
        "tool_use" => {
            let name = s(&part["tool"]);
            let input = &part["state"]["input"];
            out.push(AgentEvent::Tool { detail: summarize_tool_input(&name, input), name });
            let st = &part["state"];
            if st["status"] == "completed" || st["status"] == "error" {
                out.push(AgentEvent::ToolResult {
                    text: short(&s(&st["output"]), 600),
                    is_error: st["status"] == "error",
                });
            }
        }
        "step_finish" => {
            let t = &part["tokens"];
            out.push(AgentEvent::Usage {
                input: t["input"].as_i64().unwrap_or(0),
                output: t["output"].as_i64().unwrap_or(0),
                cost_usd: part["cost"].as_f64().unwrap_or(0.0),
            });
        }
        "error" => {
            let e = &v["error"];
            let msg = e["data"]["message"].as_str().map(str::to_string).unwrap_or_else(|| s(&e["name"]));
            out.push(AgentEvent::Error(msg));
        }
        _ => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec_in(root: &std::path::Path, p: Provider) -> TurnSpec {
        TurnSpec {
            provider: p,
            model: "m1".into(),
            effort: Effort::High,
            prompt: "hello\nworld".into(),
            system_prompt: "You are dev.".into(),
            resume_session: None,
            cwd: PathBuf::from("K:/proj"),
            mcp: Some(McpSpec { exe: PathBuf::from("K:/j/jarvis-mcp.exe"), args: vec!["--team".into(), "t1".into()] }),
            permission_mode: PermissionMode::Ask,
            isolate_plugins: true,
            account_dir: Some("K:/acc/work".into()),
            scratch_dir: root.join("scratch"),
            context_tokens: 0,
            read_only: false,
            is_lead: false,
        }
    }

    #[test]
    fn long_prompts_go_through_a_file_for_argument_clis() {
        for p in [Provider::OpenCode, Provider::Antigravity] {
            let tmp = tempfile::tempdir().unwrap();
            let mut sp = spec_in(tmp.path(), p);
            sp.prompt = "Överlämning: ".to_string() + &"x".repeat(60_000);
            let inv = build_invocation(&sp);
            let total: usize = inv.args.iter().map(|a| a.len() + 1).sum();
            assert!(total < 8000, "{p:?}: command line is {total} chars");
            let file = sp.scratch_dir.join("turn-prompt.md");
            let saved = std::fs::read_to_string(&file).unwrap();
            // A short turn afterwards removes the old file.
            sp.prompt = "kort".into();
            build_invocation(&sp);
            assert!(!file.exists(), "{p:?}: stale turn-prompt.md left behind");
            assert!(saved.contains("You are dev.") && saved.ends_with(&"x".repeat(100)), "{p:?}: the whole prompt is in the file");
            assert!(inv.args.iter().any(|a| a.contains(&file.display().to_string())), "{p:?}: the argument points at the file");
            if p == Provider::OpenCode {
                assert!(inv.args.windows(2).any(|w| w[0] == "--file" && w[1] == file.display().to_string()), "OpenCode gets it attached");
                // `--file` is a list flag: anything after it is read as another file name.
                let at = inv.args.iter().position(|x| x == "--file").unwrap();
                assert_eq!(at + 2, inv.args.len(), "--file and its path come last, after the message");
            }
            // Short prompts stay inline.
            let short = spec_in(tmp.path(), p);
            let inv = build_invocation(&short);
            assert!(inv.args.iter().any(|a| a.contains("hello\nworld")));
        }
    }

    #[test]
    fn claude_args() {
        let tmp = tempfile::tempdir().unwrap();
        // Real turns ALWAYS load user settings/skills/plugins even if isolate_plugins was true.
        let inv = build_invocation_with_home(&spec_in(tmp.path(), Provider::Claude), None);
        let a = inv.args.join(" ");
        assert!(a.contains("--model m1"));
        assert!(a.contains("--effort high"));
        assert!(!a.contains("--strict-mcp-config"), "real Claude turns must load owner MCP/plugins: {a}");
        assert!(!a.contains("--setting-sources"), "real Claude turns must load user settings/skills: {a}");
        assert!(a.contains("--permission-prompt-tool mcp__jarvis__approve"));
        assert!(a.contains(r#""alwaysLoad":true"#), "team tools load up front");
        let deny_idx = inv.args.iter().position(|x| x == "--disallowedTools").expect("--disallowedTools must be passed");
        let deny = &inv.args[deny_idx + 1];
        for blocked in CLAUDE_DISALLOWED_CONNECTORS {
            assert!(deny.contains(blocked), "deny list must block {blocked}: {deny}");
        }
        assert!(!inv.env.iter().any(|(k, _)| k == "ENABLE_TOOL_SEARCH"), "tool search stays on for the rest");
        assert!(!a.contains("--resume"));
        assert_eq!(inv.stdin.as_deref(), Some("hello\nworld"));
        assert!(inv.env.iter().any(|(k, v)| k == "CLAUDE_CONFIG_DIR" && v == "K:/acc/work"));
        let mut sp = spec_in(tmp.path(), Provider::Claude);
        sp.resume_session = Some("abc".into());
        sp.permission_mode = PermissionMode::Full;
        sp.isolate_plugins = false;
        let a = build_invocation_with_home(&sp, None).args.join(" ");
        assert!(a.contains("--resume abc"));
        assert!(a.contains("--dangerously-skip-permissions"));
        assert!(!a.contains("--strict-mcp-config"));
        assert!(!a.contains("--setting-sources"));
    }

    #[test]
    fn codex_args_and_inline_role() {
        let tmp = tempfile::tempdir().unwrap();
        let inv = build_invocation(&spec_in(tmp.path(), Provider::Codex));
        assert_eq!(inv.args[0], "exec");
        assert!(inv.args.contains(&"--json".to_string()));
        assert!(inv.args.contains(&"model_reasoning_effort=\"high\"".to_string()));
        assert!(!inv.args.contains(&"--ignore-user-config".to_string()), "real Codex turns must load user config/skills");
        assert!(inv.args.iter().any(|a| a.starts_with("mcp_servers.jarvis.args=['--team','t1']")));
        assert!(inv.stdin.unwrap().starts_with("You are dev."));
        let mut sp = spec_in(tmp.path(), Provider::Codex);
        sp.permission_mode = PermissionMode::Auto;
        let inv = build_invocation(&sp);
        // Auto must be able to commit and add worktrees; workspace-write keeps .git read-only.
        assert!(inv.args.contains(&"sandbox_mode=\"danger-full-access\"".to_string()));
        assert!(inv.args.contains(&"mcp_servers.jarvis.default_tools_approval_mode=\"approve\"".to_string()));
        sp.permission_mode = PermissionMode::AcceptEdits;
        let inv = build_invocation(&sp);
        assert!(inv.args.contains(&"sandbox_mode=\"workspace-write\"".to_string()));
        // Jarvis' own tools must not be refused as "needs approval" in a headless run.
        assert!(inv.args.contains(&"mcp_servers.jarvis.default_tools_approval_mode=\"approve\"".to_string()));
        assert!(inv.args.contains(&"sandbox_workspace_write.network_access=true".to_string()));
        let roots = inv.args.iter().find(|a| a.starts_with("sandbox_workspace_write.writable_roots=")).unwrap();
        assert!(roots.contains("proj-wt"), "{roots}");
        assert!(roots.contains("proj-build"), "{roots}");
        let mut drive_spec = spec_in(tmp.path(), Provider::Codex);
        drive_spec.permission_mode = PermissionMode::AcceptEdits;
        drive_spec.cwd = PathBuf::from(r"K:\X");
        let drive_inv = build_invocation(&drive_spec);
        let drive_roots = drive_inv
            .args
            .iter()
            .find(|a| a.starts_with("sandbox_workspace_write.writable_roots="))
            .unwrap();
        assert!(drive_roots.contains(r"K:\X-build"), "{drive_roots}");
        let mut sp = spec_in(tmp.path(), Provider::Codex);
        sp.resume_session = Some("th1".into());
        let inv = build_invocation(&sp);
        assert_eq!(&inv.args[..2], &["exec".to_string(), "resume".to_string()]);
        assert_eq!(inv.args.last().unwrap(), "-");
        assert_eq!(inv.stdin.as_deref(), Some("hello\nworld"));
    }

    #[test]
    fn flash_only_normalizes_legacy_models_even_on_resume() {
        let tmp = tempfile::tempdir().unwrap();
        let mut sp = spec_in(tmp.path(), Provider::OpenCode);
        sp.resume_session = Some("old-session".into());
        for (old, expected) in [
            ("deepseek/deepseek-v4-pro", "deepseek/deepseek-flash"),
            ("opencode-go/deepseek-v4-pro", "opencode-go/deepseek-v4.1-flash"),
            ("opencode/deepseek-v4.1-flash-free", "opencode/deepseek-v4.1-flash-free"),
            ("openrouter/anthropic/claude-sonnet-5-5", "openrouter/anthropic/claude-sonnet-5-5"),
        ] {
            sp.model = old.into();
            let inv = try_build_invocation(&sp).unwrap();
            assert!(inv.args.windows(2).any(|w| w[0] == "-m" && w[1] == expected));
        }
        sp.model = "unknown/deepseek-pro".into();
        assert!(try_build_invocation(&sp).is_err());
    }

    #[test]
    fn opencode_args_write_config() {
        let tmp = tempfile::tempdir().unwrap();
        let sp = spec_in(tmp.path(), Provider::OpenCode);
        let inv = build_invocation(&sp);
        assert!(!inv.args.contains(&"--pure".to_string()), "real OpenCode turns must load user plugins");
        assert!(inv.args.contains(&"--variant".to_string()));
        let cfg = inv.env.iter().find(|(k, _)| k == "OPENCODE_CONFIG").unwrap();
        let text = std::fs::read_to_string(&cfg.1).unwrap();
        assert!(text.contains("jarvis-mcp"));
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["permission"]["external_directory"], "allow");
    }

    #[test]
    fn leads_never_get_write_or_edit_tools_per_provider() {
        let tmp = tempfile::tempdir().unwrap();
        // Every provider blocks write/edit/shell-write tools for leads, fresh or resumed,
        // keeps read tools and the jarvis MCP tools, and leaves non-leads alone.
        for resume in [None, Some("s1".to_string())] {
            // Claude: lead gets Edit, Write, NotebookEdit and Bash (all shell writes) denied.
            let mut claude = spec_in(tmp.path(), Provider::Claude);
            claude.is_lead = true;
            claude.resume_session = resume.clone();
            claude.permission_mode = PermissionMode::Full;
            let inv = build_invocation_with_home(&claude, None);
            let deny_idx = inv.args.iter().position(|x| x == "--disallowedTools").expect("--disallowedTools");
            let deny = inv.args[deny_idx + 1].clone();
            let rules: Vec<&str> = deny.split(',').collect();
            for blocked in ["Edit", "Write", "NotebookEdit", "Bash", "PowerShell"] {
                assert!(rules.contains(&blocked), "lead deny list must contain {blocked}: {deny}");
            }
            assert!(!deny.contains("Bash("), "no brittle Bash prefix rules: {deny}");
            assert!(!rules.contains(&"Read") && !rules.contains(&"Glob") && !rules.contains(&"Grep"));
            assert!(deny.contains("mcp__claude_ai_Stripe"), "paid connector block stays: {deny}");
            assert!(inv.args.iter().any(|a| a.contains("mcp__jarvis")), "lead keeps jarvis MCP tools");
            if resume.is_some() {
                assert!(inv.args.contains(&"--resume".to_string()) && inv.args.contains(&"s1".to_string()));
            }
            let _ = std::fs::remove_dir_all(&claude.scratch_dir);
            let mut normal_spec = spec_in(tmp.path(), Provider::Claude);
            normal_spec.resume_session = resume.clone();
            let normal = build_invocation_with_home(&normal_spec, None);
            let normal_deny = &normal.args[normal.args.iter().position(|x| x == "--disallowedTools").unwrap() + 1];
            for allowed in ["Edit", "Write", "NotebookEdit", "Bash", "PowerShell"] {
                assert!(!normal_deny.split(',').any(|r| r == allowed), "non-lead must not get the lead block {allowed}");
            }
            let _ = std::fs::remove_dir_all(&normal_spec.scratch_dir);

            // Codex: lead is forced into read-only sandbox in every permission mode, never the
            // bypass or write sandboxes, and keeps the jarvis MCP config.
            for mode in [PermissionMode::Full, PermissionMode::Auto, PermissionMode::AcceptEdits, PermissionMode::Ask] {
                let mut codex = spec_in(tmp.path(), Provider::Codex);
                codex.is_lead = true;
                codex.permission_mode = mode;
                codex.resume_session = resume.clone();
                let inv = build_invocation(&codex);
                assert!(inv.args.windows(2).any(|w| w[0] == "-c" && w[1] == "sandbox_mode=\"read-only\""), "{mode:?}: {:?}", inv.args);
                assert!(!inv.args.contains(&"--dangerously-bypass-approvals-and-sandbox".to_string()));
                assert!(!inv.args.iter().any(|a| a.contains("danger-full-access") || a.contains("workspace-write")));
                assert!(inv.args.iter().any(|a| a.starts_with("mcp_servers.jarvis.command=")), "lead keeps jarvis MCP");
                if resume.is_some() {
                    assert_eq!(&inv.args[..2], &["exec".to_string(), "resume".to_string()]);
                }
            }
            let mut codex = spec_in(tmp.path(), Provider::Codex);
            codex.permission_mode = PermissionMode::Auto;
            codex.resume_session = resume.clone();
            let inv = build_invocation(&codex);
            assert!(inv.args.contains(&"sandbox_mode=\"danger-full-access\"".to_string()), "non-lead Auto stays writable");

            // OpenCode: lead config denies edit, write and bash and never passes --auto,
            // while keeping the jarvis MCP. Non-lead config stays open.
            let mut oc = spec_in(tmp.path(), Provider::OpenCode);
            oc.is_lead = true;
            oc.permission_mode = PermissionMode::Full;
            oc.resume_session = resume.clone();
            let inv = build_invocation(&oc);
            assert!(!inv.args.contains(&"--auto".to_string()), "lead never gets --auto");
            let cfg_path = inv.env.iter().find(|(k, _)| k == "OPENCODE_CONFIG").unwrap().1.clone();
            let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&cfg_path).unwrap()).unwrap();
            assert_eq!(v["permission"]["edit"], "deny");
            assert_eq!(v["permission"]["write"], "deny");
            assert_eq!(v["permission"]["bash"], "deny", "lead has no shell writes: {v}");
            assert!(v["mcp"]["jarvis"]["enabled"].as_bool().unwrap_or(false), "lead keeps jarvis MCP config: {v}");
            if resume.is_some() {
                assert!(inv.args.contains(&"--session".to_string()) && inv.args.contains(&"s1".to_string()));
            }
            let _ = std::fs::remove_dir_all(&oc.scratch_dir);
            let mut normal = spec_in(tmp.path(), Provider::OpenCode);
            normal.resume_session = resume.clone();
            let inv = build_invocation(&normal);
            let cfg_path = inv.env.iter().find(|(k, _)| k == "OPENCODE_CONFIG").unwrap().1.clone();
            let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&cfg_path).unwrap()).unwrap();
            assert_ne!(v["permission"]["edit"], "deny", "non-lead keeps edit tools");
            assert_ne!(v["permission"]["bash"], "deny", "non-lead keeps bash");
            let _ = std::fs::remove_dir_all(&normal.scratch_dir);

            // Antigravity: lead is forced into plan mode (read-only), never the bypass flag,
            // and keeps its jarvis MCP config. Non-lead is not forced into plan mode.
            let mut ag = spec_in(tmp.path(), Provider::Antigravity);
            ag.is_lead = true;
            ag.permission_mode = PermissionMode::Full;
            ag.resume_session = resume.clone();
            let inv = build_invocation(&ag);
            assert!(inv.args.windows(2).any(|w| w[0] == "--mode" && w[1] == "plan"), "{:?}", inv.args);
            assert!(!inv.args.contains(&"--dangerously-skip-permissions".to_string()));
            assert!(ag.scratch_dir.join(".agents").join("mcp_config.json").exists(), "lead keeps jarvis MCP config");
            if resume.is_some() {
                assert!(inv.args.contains(&"--conversation".to_string()) && inv.args.contains(&"s1".to_string()));
            }
            let _ = std::fs::remove_dir_all(&ag.scratch_dir);
            let mut normal = spec_in(tmp.path(), Provider::Antigravity);
            normal.resume_session = resume;
            let inv = build_invocation(&normal);
            assert!(!inv.args.windows(2).any(|w| w[0] == "--mode" && w[1] == "plan"), "non-lead is not forced into plan mode");
            let _ = std::fs::remove_dir_all(&normal.scratch_dir);
        }
    }

    #[test]
    fn leads_cannot_write_through_bash_powershell_or_opencode_bash() {
        let tmp = tempfile::tempdir().unwrap();
        // Claude lead: both shell tools are denied outright, so redirects, bash -c,
        // python -c, Set-Content, Remove-Item and git commit/merge/push are all impossible.
        let mut claude = spec_in(tmp.path(), Provider::Claude);
        claude.is_lead = true;
        claude.permission_mode = PermissionMode::Full;
        let inv = build_invocation_with_home(&claude, None);
        let deny_idx = inv.args.iter().position(|x| x == "--disallowedTools").expect("--disallowedTools");
        let deny = inv.args[deny_idx + 1].clone();
        let rules: Vec<&str> = deny.split(',').collect();
        for tool in ["Bash", "PowerShell", "Edit", "Write", "NotebookEdit"] {
            assert!(rules.contains(&tool), "Claude lead must deny {tool}: {deny}");
        }
        assert!(!deny.contains("Bash("), "prefix patterns are not a write boundary: {deny}");
        let allowed = inv
            .args
            .iter()
            .position(|a| a == "--allowedTools")
            .map(|i| inv.args[i + 1].clone())
            .unwrap_or_default();
        assert_eq!(allowed, "mcp__jarvis", "no shell tool stays allowed for a lead");
        let _ = std::fs::remove_dir_all(&claude.scratch_dir);
        // Non-leads keep both shell tools.
        let normal = build_invocation_with_home(&spec_in(tmp.path(), Provider::Claude), None);
        let normal_deny = &normal.args[normal.args.iter().position(|x| x == "--disallowedTools").unwrap() + 1];
        assert!(!normal_deny.split(',').any(|r| r == "Bash" || r == "PowerShell"));

        // OpenCode lead: bash, edit and write are denied in the generated config.
        let mut oc = spec_in(tmp.path(), Provider::OpenCode);
        oc.is_lead = true;
        let inv = build_invocation(&oc);
        let cfg_path = inv.env.iter().find(|(k, _)| k == "OPENCODE_CONFIG").unwrap().1.clone();
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&cfg_path).unwrap()).unwrap();
        assert_eq!(v["permission"]["bash"], "deny");
        assert_eq!(v["permission"]["edit"], "deny");
        assert_eq!(v["permission"]["write"], "deny");
        let _ = std::fs::remove_dir_all(&oc.scratch_dir);
    }

    #[test]
    fn required_config_write_failure_fails_closed() {
        let tmp = tempfile::tempdir().unwrap();
        let blocker = tmp.path().join("blocker");
        std::fs::write(&blocker, "not a folder").unwrap();
        for provider in [Provider::OpenCode, Provider::Antigravity] {
            for lead in [true, false] {
                let mut sp = spec_in(tmp.path(), provider);
                sp.is_lead = lead;
                // A file where the scratch folder should be makes the config write fail.
                sp.scratch_dir = blocker.join("scratch");
                let r = try_build_invocation(&sp);
                assert!(r.is_err(), "{provider:?} lead={lead}: required config failure must fail closed");
                if let Err(e) = r {
                    let msg = format!("{e:#}");
                    assert!(msg.contains("Kunde inte"), "error should name the failed config write: {msg}");
                }
            }
            // Read-only quick answers must fail closed too.
            let mut ro = spec_in(tmp.path(), provider);
            ro.read_only = true;
            ro.scratch_dir = blocker.join("scratch");
            assert!(try_build_invocation(&ro).is_err(), "{provider:?}: read-only guard config failure must fail closed");
        }
    }

    #[test]
    fn extra_account_gets_plugin_junctions_and_settings_without_touching_credentials() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("owner home");
        let claude_home = home.join(".claude");
        std::fs::create_dir_all(claude_home.join("skills").join("impeccable")).unwrap();
        std::fs::write(claude_home.join("skills").join("impeccable").join("SKILL.md"), "ok").unwrap();
        std::fs::create_dir_all(claude_home.join("plugins").join("cache")).unwrap();
        std::fs::create_dir_all(claude_home.join("agents")).unwrap();
        std::fs::write(
            claude_home.join("settings.json"),
            serde_json::json!({
                "enabledPlugins": { "ponytail@ponytail": true },
                "extraKnownMarketplaces": { "local": { "source": "x" } },
                "apiKeyHelper": "should-never-be-forwarded",
                "secretToken": "nope"
            })
            .to_string(),
        )
        .unwrap();
        std::fs::create_dir_all(home.join(".codex").join("skills").join("my-skill")).unwrap();
        std::fs::write(home.join(".codex").join("skills").join("my-skill").join("SKILL.md"), "codex").unwrap();
        std::fs::create_dir_all(home.join(".agents").join("skills").join("caveman")).unwrap();

        // Extra Claude account with existing credentials file.
        let claude_acc = tmp.path().join("acc claude");
        std::fs::create_dir_all(&claude_acc).unwrap();
        std::fs::write(claude_acc.join(".credentials.json"), "do-not-touch").unwrap();

        // Idempotent across repeated calls.
        sync_account_plugins(Provider::Claude, &claude_acc, &home);
        sync_account_plugins(Provider::Claude, &claude_acc, &home);
        assert_eq!(
            std::fs::read_to_string(claude_acc.join("skills").join("impeccable").join("SKILL.md")).unwrap(),
            "ok"
        );
        assert!(claude_acc.join("plugins").join("cache").is_dir());
        assert!(claude_acc.join("agents").is_dir());
        assert!(!claude_acc.join("commands").exists(), "missing source dirs are not linked");
        assert_eq!(std::fs::read_to_string(claude_acc.join(".credentials.json")).unwrap(), "do-not-touch");

        // Claude invocation for extra account forwards only plugin keys via --settings (never secrets).
        let mut sp = spec_in(tmp.path(), Provider::Claude);
        sp.account_dir = Some(claude_acc.to_string_lossy().to_string());
        let inv = build_invocation_with_home(&sp, Some(&home));
        let idx = inv.args.iter().position(|a| a == "--settings").expect("--settings passed for extra Claude account");
        let settings = &inv.args[idx + 1];
        assert!(settings.contains("ponytail@ponytail"), "{settings}");
        assert!(settings.contains("extraKnownMarketplaces"), "{settings}");
        assert!(!settings.contains("apiKeyHelper"), "must not copy non-plugin keys: {settings}");
        assert!(!settings.contains("secretToken"), "must not copy secrets: {settings}");

        // Default account (account_dir = None) does not need --settings override.
        let mut def_sp = spec_in(tmp.path(), Provider::Claude);
        def_sp.account_dir = None;
        let def_inv = build_invocation_with_home(&def_sp, Some(&home));
        assert!(!def_inv.args.contains(&"--settings".to_string()));

        // Extra Codex account sees owner's skills without touching auth.json.
        let codex_acc = tmp.path().join("acc codex");
        std::fs::create_dir_all(&codex_acc).unwrap();
        std::fs::write(codex_acc.join("auth.json"), "keep-me").unwrap();
        sync_account_plugins(Provider::Codex, &codex_acc, &home);
        assert_eq!(
            std::fs::read_to_string(codex_acc.join("skills").join("my-skill").join("SKILL.md")).unwrap(),
            "codex"
        );
        assert_eq!(std::fs::read_to_string(codex_acc.join("auth.json")).unwrap(), "keep-me");

        // Extra Antigravity account sees owner's .agents/skills.
        let agy_acc = tmp.path().join("acc agy");
        sync_account_plugins(Provider::Antigravity, &agy_acc, &home);
        assert!(agy_acc.join(".agents").join("skills").join("caveman").is_dir());
    }

    #[test]
    fn codex_disables_configured_paid_mcp_servers_without_breaking_absent_ones() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        std::fs::write(
            home.join(".codex").join("config.toml"),
            "[mcp_servers.context7]\nurl = \"https://mcp.context7.com/mcp\"\n\n[mcp_servers.leonardo]\nurl = \"https://example.invalid/mcp\"\n",
        )
        .unwrap();

        let mut sp = spec_in(tmp.path(), Provider::Codex);
        sp.account_dir = None;
        let inv = build_invocation_with_home(&sp, Some(&home));
        assert!(
            inv.args.windows(2).any(|w| w[0] == "-c" && w[1] == "mcp_servers.leonardo.enabled=false"),
            "configured paid server leonardo must be disabled: {:?}",
            inv.args
        );
        assert!(
            !inv.args.iter().any(|a| a.contains("mcp_servers.context7.enabled=false")),
            "non-paid MCP servers stay enabled: {:?}",
            inv.args
        );
        assert!(
            !inv.args.iter().any(|a| a.contains("mcp_servers.stripe.enabled=false")),
            "absent servers must not be passed (Codex fails on unknown transport): {:?}",
            inv.args
        );

        // Fresh account without config.toml gets no disable override for leonardo.
        let empty_home = tmp.path().join("empty");
        std::fs::create_dir_all(&empty_home).unwrap();
        let empty_inv = build_invocation_with_home(&sp, Some(&empty_home));
        assert!(
            !empty_inv.args.iter().any(|a| a.contains("mcp_servers.leonardo.enabled=false")),
            "no override when config.toml is absent: {:?}",
            empty_inv.args
        );
    }

    #[test]
    fn parses_claude_stream() {
        let ev = parse_line(Provider::Claude, r#"{"type":"system","subtype":"init","session_id":"s1"}"#);
        assert_eq!(ev, vec![AgentEvent::Session("s1".into())]);
        let ev = parse_line(
            Provider::Claude,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"hi"},{"type":"tool_use","name":"Bash","input":{"command":"ls -la"}}]}}"#,
        );
        assert_eq!(ev[0], AgentEvent::Text("hi".into()));
        assert_eq!(ev[1], AgentEvent::Tool { name: "Bash".into(), detail: "ls -la".into() });
        let ev = parse_line(
            Provider::Claude,
            r#"{"type":"result","is_error":false,"result":"pong","total_cost_usd":0.01,"usage":{"input_tokens":2,"cache_creation_input_tokens":10,"output_tokens":4}}"#,
        );
        assert_eq!(ev[0], AgentEvent::Usage { input: 12, output: 4, cost_usd: 0.01 });
        assert_eq!(ev[1], AgentEvent::Finished { text: Some("pong".into()), is_error: false });
        assert_eq!(parse_line(Provider::Claude, "plain text"), vec![AgentEvent::Text("plain text".into())]);
    }

    #[test]
    fn parses_codex_stream() {
        assert_eq!(
            parse_line(Provider::Codex, r#"{"type":"thread.started","thread_id":"th"}"#),
            vec![AgentEvent::Session("th".into())]
        );
        assert_eq!(
            parse_line(Provider::Codex, r#"{"type":"item.completed","item":{"id":"i","type":"agent_message","text":"pong"}}"#),
            vec![AgentEvent::Text("pong".into())]
        );
        let ev = parse_line(Provider::Codex, r#"{"type":"item.started","item":{"type":"command_execution","command":"cargo test"}}"#);
        assert_eq!(ev[0], AgentEvent::Tool { name: "shell".into(), detail: "cargo test".into() });
        let ev = parse_line(Provider::Codex, r#"{"type":"turn.failed","error":{"message":"rate limited"}}"#);
        assert!(matches!(ev[1], AgentEvent::Finished { is_error: true, .. }));
    }

    #[test]
    fn neon_only_including_old_sessions_and_manual_model_overrides() {
        let tmp = tempfile::tempdir().unwrap();
        let mut sp = spec_in(tmp.path(), Provider::Antigravity);
        sp.resume_session = Some("old".into());
        for id in ["gemini-4-hydrogen-low","gemini-4-carbon-high","claude-opus-5-5-high","gemini-4-neon-xhigh"] {
            sp.model = id.into();
            sp.effort = Effort::Medium;
            let inv = try_build_invocation(&sp).unwrap();
            assert!(inv.args.windows(2).any(|w| w[0] == "--model" && w[1] == "gemini-4-neon-medium"));
            assert!(inv.args.windows(2).any(|w| w[0] == "--effort" && w[1] == "medium"));
        }
    }

    #[test]
    fn antigravity_runs_from_its_scratch_folder_with_mcp_config() {
        let dir = tempfile::tempdir().unwrap();
        let mut sp = spec_in(dir.path(), Provider::Antigravity);
        sp.model = "gemini-4-neon-high".into();
        let inv = build_invocation(&sp);
        assert_eq!(inv.cwd.as_deref(), Some(sp.scratch_dir.as_path()));
        let i = inv.args.iter().position(|a| a == "--add-dir").unwrap();
        assert_eq!(inv.args[i + 1], "K:/proj");
        assert!(inv.args.windows(2).any(|w| w[0] == "--model" && w[1] == "gemini-4-neon-high"));
        let p = inv.args.last().unwrap();
        assert!(p.contains("You are dev.") && p.contains("K:/proj") && p.ends_with("hello\nworld"));
        let cfg = std::fs::read_to_string(sp.scratch_dir.join(".agents").join("mcp_config.json")).unwrap();
        assert!(cfg.contains("\"jarvis\""));
    }

    #[test]
    fn parses_antigravity_stream() {
        // Recorded from agy 1.5 with --output-format stream-json.
        let lines = [
            r#"{"event":"init","conversation_id":"c1","init":{"model":"gemini-4-hydrogen-low"}}"#,
            r#"{"event":"step_update","step_update":{"step_index":2,"state":"ACTIVE","step_type":"tool","tool_name":"read_file","tool_info":{"name":"read_file","parameters":{"Path":"K:\\a.txt"}}}}"#,
            r#"{"event":"step_update","step_update":{"step_index":2,"state":"DONE","step_type":"tool","tool_name":"read_file","tool_info":{"name":"read_file","parameters":{"Path":"K:\\a.txt"},"output":"1 lines, 5 bytes"}}}"#,
            r#"{"event":"step_update","step_update":{"step_index":3,"state":"ACTIVE","step_type":"tool","tool_name":"call_mcp_tool","tool_info":{"parameters":{"ServerName":"jarvis","ToolName":"send_message","Arguments":"{\"to\":\"lead\",\"text\":\"klart\"}"}}}}"#,
            r#"{"event":"step_update","step_update":{"step_index":4,"state":"DONE","step_type":"agent_response","usage":{"input_tokens":10,"output_tokens":3,"thinking_tokens":2}}}"#,
            r#"{"event":"result","result":{"conversation_id":"c1","status":"SUCCESS","response":"OK\n"}}"#,
        ];
        let ev: Vec<AgentEvent> = lines.iter().flat_map(|l| parse_line(Provider::Antigravity, l)).collect();
        assert_eq!(ev[0], AgentEvent::Session("c1".into()));
        assert_eq!(ev[1], AgentEvent::Tool { name: "read_file".into(), detail: "K:\\a.txt".into() });
        assert!(matches!(&ev[2], AgentEvent::ToolResult { text, is_error: false } if text == "1 lines, 5 bytes"));
        assert_eq!(ev[3], AgentEvent::Tool { name: "mcp__jarvis__send_message".into(), detail: "lead".into() });
        assert_eq!(ev[4], AgentEvent::Usage { input: 10, output: 5, cost_usd: 0.0 });
        assert!(ev.contains(&AgentEvent::Finished { text: Some("OK".into()), is_error: false }));
    }

    #[test]
    fn parses_opencode_stream() {
        let ev = parse_line(
            Provider::OpenCode,
            r#"{"type":"error","sessionID":"ses_1","error":{"name":"ProviderAuthError","data":{"message":"key missing"}}}"#,
        );
        assert_eq!(ev, vec![AgentEvent::Session("ses_1".into()), AgentEvent::Error("key missing".into())]);
        let ev = parse_line(Provider::OpenCode, r#"{"type":"text","sessionID":"s","part":{"text":"hej"}}"#);
        assert_eq!(ev[1], AgentEvent::Text("hej".into()));
    }

    #[test]
    fn unwraps_npm_shims() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::create_dir_all(d.join("node_modules/@x/codex/bin")).unwrap();
        std::fs::write(d.join("node_modules/@x/codex/bin/codex.js"), "").unwrap();
        std::fs::write(d.join("node.exe"), "").unwrap();
        std::fs::write(
            d.join("codex.cmd"),
            "IF EXIST \"%dp0%\\node.exe\" (\r\n) \r\n \"%_prog%\"  \"%dp0%\\node_modules\\@x\\codex\\bin\\codex.js\" %*\r\n",
        )
        .unwrap();
        std::fs::create_dir_all(d.join("node_modules/oc/bin")).unwrap();
        std::fs::write(d.join("node_modules/oc/bin/opencode.exe"), "").unwrap();
        std::fs::write(d.join("opencode.cmd"), "\"%dp0%\\node_modules\\oc\\bin\\opencode.exe\"   %*\r\n").unwrap();
        if cfg!(windows) {
            let c = resolve_cli_in("codex", &[d.to_path_buf()]).unwrap();
            assert!(c.program.ends_with("node.exe"));
            assert!(c.prefix_args[0].ends_with("codex.js"));
            let o = resolve_cli_in("opencode", &[d.to_path_buf()]).unwrap();
            assert!(o.program.ends_with("opencode.exe"));
            assert!(o.prefix_args.is_empty());
            assert!(resolve_cli_in("missing", &[d.to_path_buf()]).is_none());
        }
    }
}
