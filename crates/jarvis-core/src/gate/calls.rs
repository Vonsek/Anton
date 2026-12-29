//! The question before every call that Codex and OpenCode make, with the rules that `approve` has for
//! Claude. Codex has a hook that calls a tool of Anton's own server, which already runs beside the
//! agent. OpenCode has a plugin that starts `jarvis-mcp --check opencode`.
//!
//! Neither service waits for the owner by itself, so only what the owner decides is a question here.
//! A check that cannot answer refuses the call.

use super::{command, front, moves_to};
use crate::mcp::{self, McpContext};
use crate::providers::CliCommand;
use crate::store::Store;
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{mpsc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

#[cfg(test)]
mod tests;

/// Longer than the owner has to answer, so that the check itself always gets to say no.
const LIMIT: Duration = Duration::from_secs(25 * 60);
/// Tools that OpenCode has itself. Another name with `_` in it comes from a connector.
const OPENCODE_TOOLS: &[&str] = &[
    "apply_patch", "bash", "edit", "glob", "grep", "invalid", "list", "list_mcp_resource_templates", "list_mcp_resources", "lsp", "patch", "plan_exit", "plan_enter", "question", "read", "read_mcp_resource", "skill", "task", "todoread", "todowrite",
    "webfetch", "websearch", "write",
];

/// `jarvis-mcp --check <service>`. Reads the call from stdin and prints the answer.
pub fn main(service: &str) {
    let answer = std::io::read_to_string(std::io::stdin()).map_err(Into::into).and_then(|text| answer(service, &text));
    let answer = answer.unwrap_or_else(|e| Some(format!("Anton could not check this call, so it was not run: {e:#}")));
    println!("{}", spoken(service, answer));
}

/// The answer in the words of the service. `None` lets the call through.
fn spoken(service: &str, refused: Option<String>) -> Value {
    match (service, refused) {
        ("codex", None) => json!({}),
        ("codex", Some(why)) => json!({"hookSpecificOutput": {"hookEventName": "PreToolUse", "permissionDecision": "deny", "permissionDecisionReason": why}}),
        (_, None) => json!({"behavior": "allow"}),
        (_, Some(why)) => json!({"behavior": "deny", "message": why}),
    }
}

fn answer(service: &str, text: &str) -> Result<Option<String>> {
    let ctx = McpContext::from_args(&front::who()?)?;
    let mut store = Store::open(&ctx.db)?;
    mcp::authenticate_process(&store, &ctx)?;
    judge(&ctx, &mut store, service, &serde_json::from_str(text)?, &crate::paths::data_dir())
}

/// Why the call is refused, or nothing.
fn judge(ctx: &McpContext, store: &mut Store, service: &str, said: &Value, data: &Path) -> Result<Option<String>> {
    let root = super::work_folder(store, &ctx.team_id, &ctx.member)?;
    for (tool, input) in calls(service, said, &root)? {
        let answer = mcp::check(ctx, store, &json!({"tool_name": tool, "input": input}), data)?;
        if answer["behavior"] != "allow" {
            return Ok(Some(answer["message"].as_str().unwrap_or("Refused").to_owned()));
        }
    }
    Ok(None)
}

/// What the service is about to do, in the names that Claude's tools have. Nothing for Anton's own
/// tools, which ask for themselves.
fn calls(service: &str, said: &Value, root: &Path) -> Result<Vec<(String, Value)>> {
    let codex = match service {
        "codex" => true,
        "opencode" => false,
        _ => bail!("unknown service {service}"),
    };
    let (tool, input) = if codex { (&said["tool_name"], &said["tool_input"]) } else { (&said["tool"], &said["args"]) };
    let tool = tool.as_str().filter(|tool| !tool.is_empty()).context("the call has no name")?;
    // Only the field that the service itself uses. Another one can say something harmless.
    let text = |key: &str| input[key].as_str().with_context(|| format!("the call has no {key}"));
    let from = PathBuf::from(said[if codex { "cwd" } else { "folder" }].as_str().unwrap_or_default());
    match tool {
        "apply_patch" | "patch" => {
            let files = patched(text(if codex { "command" } else { "patchText" })?);
            ensure!(!files.is_empty(), "the change names no file");
            return Ok(vec![change(files.into_iter().map(|file| joined(&from, file)).collect())]);
        }
        "bash" | "Bash" => {
            let command = text("command")?;
            let from = input["workdir"].as_str().map_or_else(|| from.clone(), |folder| joined(&from, folder));
            let mut calls = vec![("Bash".into(), json!({"command": in_folder(&from, root, command)}))];
            // Codex finds a patch that is written to its shell, and makes the changes itself.
            let mut files = Vec::new();
            for (at, start) in command.match_indices("*** Begin Patch").filter(|_| codex) {
                let patch = command[at + start.len()..].split(start).next().unwrap_or_default();
                let folders = stands_in(&from, &command[..at])?;
                files.extend(patched(patch).iter().flat_map(|file| folders.iter().map(|folder| joined(folder, file))));
            }
            if !files.is_empty() {
                calls.insert(0, change(files));
            }
            return Ok(calls);
        }
        _ => {}
    }
    if codex && tool.starts_with("mcp__") {
        return Ok(if tool.starts_with("mcp__jarvis__") { vec![] } else { vec![(tool.to_owned(), input.clone())] });
    }
    if !codex && tool.contains('_') && !OPENCODE_TOOLS.contains(&tool) {
        // OpenCode writes `my.mail` and `send` as `my_mail_send`.
        let plain = |name: &str| name.replace(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '-'), "_");
        let server = said["connectors"].as_array().into_iter().flatten().filter_map(Value::as_str).map(plain)
            .filter(|server| tool.strip_prefix(server.as_str()).is_some_and(|rest| rest.starts_with('_'))).max_by_key(String::len);
        let server = server.unwrap_or_else(|| tool.split('_').next().unwrap_or_default().to_owned());
        return Ok(if server == "jarvis" { vec![] } else { vec![(format!("mcp__{server}__{}", &tool[server.len() + 1..]), input.clone())] });
    }
    let mut input = input.clone();
    if let Some(path) = input.as_object_mut().and_then(|input| input.remove("filePath")) {
        input["file_path"] = path;
    }
    // A path that is not written in full starts where the service stands.
    for key in ["file_path", "path"] {
        if let Some(path) = input.get(key).and_then(Value::as_str).filter(|path| !path.is_empty()) {
            input[key] = json!(joined(&from, path));
        }
    }
    Ok(vec![(tool.to_owned(), input)])
}

/// One change to all these files, so that the owner gets one question about them.
fn change(files: Vec<PathBuf>) -> (String, Value) {
    ("Edit".into(), if let [file] = &files[..] { json!({"file_path": file}) } else { json!({"files": files}) })
}

/// `path` as seen from the folder `from`. One that begins at the top is left as it is written, since
/// `/k/x` and `/mnt/k/x` can mean `R:/x`.
fn joined(from: &Path, path: &str) -> PathBuf {
    if path.starts_with(['/', '\\']) || path.as_bytes().get(1) == Some(&b':') { path.into() } else { from.join(path) }
}

/// The folders where a shell that began in `from` can stand after `text`.
fn stands_in(from: &Path, text: &str) -> Result<Vec<PathBuf>> {
    let walk = |commands: &[command::Cmd]| commands.iter().filter_map(moves_to).fold(from.to_path_buf(), |folder, to| joined(&folder, to));
    let sure = command::in_order(text);
    let readings = command::readings(text);
    ensure!(!readings.iter().flatten().filter_map(moves_to).any(|to| to.starts_with('~') || to.contains(['$', '%'])),
        "write the folder of the patch in full, without variables");
    let mut folders = vec![walk(&sure)];
    if readings.iter().any(|commands| !commands.iter().filter_map(moves_to).eq(sure.iter().filter_map(moves_to))) {
        folders.push(from.to_path_buf());
        folders.extend(readings.iter().map(|commands| walk(commands)));
    }
    folders.sort();
    folders.dedup();
    Ok(folders)
}

/// The command as it would be written from the agent's own folder.
fn in_folder(from: &Path, root: &Path, command: &str) -> String {
    let plain = |path: &Path| path.to_string_lossy().replace('\\', "/").trim_end_matches('/').to_lowercase();
    if from.as_os_str().is_empty() || plain(from) == plain(root) {
        return command.to_owned();
    }
    format!("cd \"{}\" && {command}", from.to_string_lossy().replace('\\', "/"))
}

/// The files that a patch adds, changes, moves or removes.
fn patched(patch: &str) -> Vec<&str> {
    let starts = ["*** Add File:", "*** Update File:", "*** Delete File:", "*** Move to:"];
    patch.lines().filter_map(|line| starts.iter().find_map(|start| line.trim_start().strip_prefix(start))).map(str::trim).filter(|file| !file.is_empty()).collect()
}

/// The tool of Anton's own server that Codex's hook calls. It is not among the tools that agents see.
pub const TOOL: &str = "check_call";

/// The settings that put the hook in front of every call in Codex. The same for every agent, since the
/// server knows who it is. An open terminal takes commands that no hook sees, so it is off.
fn codex_hook() -> Vec<String> {
    let input = r#"{tool_name="${tool_name}",tool_input="${tool_input}",cwd="${cwd}"}"#;
    vec![
        // The owner or a project can have switched hooks off.
        "-c".into(), "features.hooks=true".into(),
        "-c".into(), "features.unified_exec_tty=false".into(),
        "-c".into(), format!("hooks.PreToolUse=[{{matcher=\".*\",hooks=[{{type=\"mcp_tool\",server=\"jarvis\",tool=\"{TOOL}\",input={input},timeout={},onFailure=\"block\"}}]}}]", LIMIT.as_secs()),
    ]
}

/// What Anton's server is told beside its usual arguments when Codex starts it. Codex passes on few
/// variables, and a project can set others for the server. The rules need the same data folder as Anton,
/// and every variable that an agent's shell could use to reach it.
pub fn codex_server(data: &Path, account: Option<&str>) -> Vec<String> {
    let plain = |path: &Path| path.to_string_lossy().replace('\\', "/").trim_end_matches('/').to_lowercase();
    let near = |value: &str| {
        let (value, data) = (plain(Path::new(value)), plain(data));
        value.contains('/') && !value.contains(';') && (Path::new(&value).starts_with(&data) || Path::new(&data).starts_with(&value))
    };
    let mut vars: Vec<(String, String)> = std::env::vars_os().filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .filter(|(name, value)| ["USERPROFILE", "HOME", "CODEX_HOME"].iter().any(|known| name.eq_ignore_ascii_case(known)) || near(value)).collect();
    vars.push(("JARVIS_HOME".into(), data.to_string_lossy().into_owned()));
    vars.extend(account.map(|dir| ("CODEX_HOME".into(), dir.to_owned())));
    vars.into_iter().flat_map(|(name, value)| ["--env".into(), format!("{name}={value}")]).collect()
}

/// Takes in what `codex_server` wrote. The last one of a name counts.
pub fn take_variables(args: &[String]) {
    for pair in args.windows(2).filter(|pair| pair[0] == "--env") {
        if let Some((name, value)) = pair[1].split_once('=').filter(|(name, _)| !name.is_empty()) {
            std::env::set_var(name, value);
        }
    }
}

/// The answer to Codex's hook. An error refuses the call.
pub fn for_codex(ctx: &McpContext, store: &mut Store, said: &Value) -> Result<String> {
    Ok(spoken("codex", judge(ctx, store, "codex", said, &crate::paths::data_dir())?).to_string())
}

/// One version of Codex, with one account, and the file where the computer's owner can forbid hooks.
type Asked = (PathBuf, Option<SystemTime>, Option<String>, Option<SystemTime>);
/// What Codex said, and since when: nothing yet, no (no settings), or the settings to use.
type Answer = (Asked, Instant, Option<Vec<String>>);
static ACCEPTED: Mutex<Vec<Answer>> = Mutex::new(Vec::new());
/// How long a no is remembered, so that a Codex that does not answer is not asked before every turn.
const NO: Duration = Duration::from_secs(600);

fn accepted() -> MutexGuard<'static, Vec<Answer>> {
    ACCEPTED.lock().unwrap_or_else(|e| e.into_inner())
}

/// The answer to an earlier question. No answer for as long as a no is remembered is a no too.
fn remembered(known: &mut Vec<Answer>, asked: &Asked) -> Option<Option<Vec<String>>> {
    known.retain(|(_, at, settings)| settings.as_ref().is_none_or(|settings| !settings.is_empty()) || at.elapsed() < NO);
    let (_, at, settings) = known.iter_mut().find(|(known, _, _)| known == asked)?;
    if settings.is_none() && at.elapsed() >= NO {
        (*at, *settings) = (Instant::now(), Some(Vec::new()));
    }
    Some(settings.clone())
}

/// Asks Codex again before the next turn, unless it has said yes.
pub(crate) fn ask_again() {
    accepted().retain(|(_, _, settings)| settings.as_ref().is_some_and(|settings| !settings.is_empty()));
}

/// As if this Codex has been asked and does not answer.
#[cfg(test)]
pub(crate) fn never_answers(cli: &CliCommand) {
    accepted().push((question(cli, None), Instant::now(), None));
}

fn question(cli: &CliCommand, account: Option<&str>) -> Asked {
    let program = cli.prefix_args.first().map_or(cli.program.clone(), PathBuf::from);
    let changed = |file: &Path| std::fs::metadata(file).and_then(|file| file.modified()).ok();
    // The owner's rules for the whole computer can forbid the hook.
    let rules = std::env::var_os("ProgramData").and_then(|dir| changed(&Path::new(&dir).join("OpenAI/Codex/requirements.toml")));
    (program.clone(), changed(&program), account.map(str::to_owned), rules)
}

/// The settings for a Codex that really runs Anton's hook, and none when it would not. `None` while Codex
/// is being asked, which takes some seconds and happens beside the teams' other work. Codex skips a
/// hook that has no mark of trust, and says nothing about it. The owner has said yes to this one hook, so
/// Anton gives it the mark for the processes that he starts. The owner's own hooks and settings are left alone.
pub fn codex_settings(cli: &CliCommand, exe: &Path, account: Option<&str>) -> Option<Vec<String>> {
    // Without Anton's server nobody can answer the hook.
    if !exe.is_file() {
        return Some(Vec::new());
    }
    let asked = question(cli, account);
    let mut known = accepted();
    if let Some(settings) = remembered(&mut known, &asked) {
        return settings;
    }
    known.push((asked.clone(), Instant::now(), None));
    drop(known);
    let cli = cli.clone();
    std::thread::spawn(move || {
        let ask = || trusted(&cli, &codex_hook(), asked.2.as_deref());
        // A computer with much to do can be too slow the first time.
        let settings = ask().or_else(ask).unwrap_or_default();
        let mut known = accepted();
        known.retain(|(known, _, _)| *known != asked);
        known.push((asked, Instant::now(), Some(settings)));
    });
    None
}

fn trusted(cli: &CliCommand, hook: &[String], account: Option<&str>) -> Option<Vec<String>> {
    let (key, hash, _) = listed(cli, hook, account)?;
    if key.contains('\'') || !hash.chars().all(|c| c.is_ascii_alphanumeric() || c == ':') {
        return None;
    }
    let mut settings = hook.to_vec();
    settings.extend(["-c".into(), format!("hooks.state={{'{key}'={{enabled=true,trusted_hash=\"{hash}\"}}}}")]);
    let (_, _, runs) = listed(cli, &settings, account)?;
    runs.then_some(settings)
}

/// Asks Codex about the hook in these settings: its key, its hash and whether it would run. No model is used.
fn listed(cli: &CliCommand, settings: &[String], account: Option<&str>) -> Option<(String, String, bool)> {
    let mut command = cli.command();
    command.arg("app-server").args(settings).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    if let Some(dir) = account {
        command.env(crate::providers::account_env_var(crate::model::Provider::Codex), dir);
    }
    let mut child = command.spawn().ok()?;
    let (mut input, output) = (child.stdin.take()?, child.stdout.take()?);
    let (tell, told) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(|line| line.ok()) {
            if tell.send(line).is_err() {
                break;
            }
        }
    });
    let started = Instant::now();
    let mut ask = |id: u32, method: &str, params: Value| -> Option<Value> {
        writeln!(input, "{}", json!({"id": id, "method": method, "params": params})).ok()?;
        loop {
            let line = told.recv_timeout(Duration::from_secs(20).checked_sub(started.elapsed())?).ok()?;
            match serde_json::from_str::<Value>(&line) {
                Ok(said) if said["id"] == id => return Some(said["result"].clone()),
                _ => {}
            }
        }
    };
    let found = ask(1, "initialize", json!({"clientInfo": {"name": "anton", "version": "1"}}))
        .and_then(|_| ask(2, "hooks/list", json!({"cwds": [std::env::temp_dir()]})));
    // Codex ends when nobody can ask it more.
    drop(input);
    for _ in 0..40 {
        if !matches!(child.try_wait(), Ok(None)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if matches!(child.try_wait(), Ok(None)) {
        // It can be the child of a `node`.
        crate::supervisor::kill_tree(child.id());
    }
    let _ = child.wait();
    let found = found?;
    let hooks: Vec<&Value> = found["data"].as_array()?.iter().filter_map(|folder| folder["hooks"].as_array()).flatten()
        .filter(|hook| hook["source"] == "sessionFlags" && hook["eventName"] == "preToolUse").collect();
    let [hook] = hooks[..] else { return None };
    Some((hook["key"].as_str()?.to_owned(), hook["currentHash"].as_str()?.to_owned(), hook["trustStatus"] == "trusted" && hook["enabled"] == true))
}

/// `OPENCODE_PERMISSION` for an OpenCode that starts with every tool refused. OpenCode reads it after all
/// files, also those of a project, and only the plugin takes the rule away. A plugin that is missing or
/// broken is otherwise skipped without a word.
pub const OPENCODE_CLOSED: &str = r#"{"?*":"deny"}"#;

/// These three values describe the same turn, including when a session resumes.
pub(crate) struct CheckedOpenCode {
    pub agent: String,
    pub policy: String,
    pub plugin: String,
}

pub(crate) fn checked_opencode(dir: &Path, exe: &Path, permission: &Value) -> Result<CheckedOpenCode> {
    // Keep the checked turn separate from the owner's general "build" agent.
    // Retain the compatibility "mode" map used by the local client.
    let agent = format!("anton-{}", uuid::Uuid::new_v4());
    let policy = json!({"mode": { (agent.as_str()): {
        "mode": "primary", "disable": false, "permission": {"?*": "deny"}
    }}}).to_string();
    let path = dir.join("anton-check.js");
    let text = PLUGIN.replace("TURN_AGENT", &json!(&agent).to_string())
        .replace("LIMIT", &LIMIT.as_millis().to_string()).replace("RULES", &permission.to_string()).replace("EXE", &json!(exe).to_string());
    std::fs::write(&path, text).with_context(|| format!("Kunde inte skriva {}", path.display()))?;
    let path = path.to_string_lossy().replace('\\', "/").replace('%', "%25").replace('#', "%23").replace('?', "%3F").replace(' ', "%20");
    let plugin = format!("file:///{}", path.trim_start_matches('/'));
    Ok(CheckedOpenCode { agent, policy, plugin })
}

const PLUGIN: &str = r#"// Written by Anton for every turn. It asks him before each call.
import { spawn } from "node:child_process"

const ask = (call) => new Promise((done, fail) => {
  const closed = () => fail(new Error("Anton could not check this call, so it was not run."))
  const check = spawn(EXE, ["--check", "opencode"], { stdio: ["pipe", "pipe", "ignore"], windowsHide: true })
  const late = setTimeout(() => { closed(); check.kill() }, LIMIT)
  let said = ""
  check.stdout.setEncoding("utf8")
  check.stdout.on("data", (part) => { said += part })
  check.stdin.on("error", () => {})
  check.on("error", () => { clearTimeout(late); closed() })
  check.on("close", () => {
    clearTimeout(late)
    try {
      const answer = JSON.parse(said)
      if (answer.behavior === "allow") done()
      else fail(new Error(answer.message))
    } catch { closed() }
  })
  check.stdin.end(JSON.stringify(call))
})

let connectors = []

export const Anton = async ({ directory }) => ({
  config: async (config) => {
    connectors = Object.keys(config.mcp ?? {})
    const own = typeof config.permission === "object" && config.permission ? { ...config.permission } : {}
    delete own["?*"]
    // The last rule that fits wins: what Anton allows, then the rules of the owner and the project, then
    // what Anton refuses.
    for (const [name, rule] of Object.entries(RULES)) {
      const before = own[name]
      delete own[name]
      if (before === "deny" || rule === "deny") own[name] = "deny"
      else if (typeof before === "object" && before) {
        const { "*": all, ...rest } = typeof rule === "object" ? rule : { "*": rule }
        own[name] = { "*": before["*"] === "deny" ? "deny" : all }
        for (const [text, said] of Object.entries(before)) if (text !== "*" && !(text in rest)) own[name][text] = said
        Object.assign(own[name], rest)
      } else own[name] = rule
    }
    config.permission = own
    // The rules of an agent come after the ones above, so what Anton refuses is said once more, last. The name with
    // a star fits the same tool, and the agent's own rules keep their places.
    for (const [who, agent] of Object.entries(config.agent ?? {})) {
      const rules = { ...agent.permission }
      if (who === TURN_AGENT) delete rules["?*"]
      for (const [name, rule] of Object.entries(RULES)) {
        if (rule === "deny") {
          delete rules[name]
          rules[name] = "deny"
        } else if (typeof rule === "object") {
          const refused = Object.fromEntries(Object.entries(rule).filter(([, said]) => said === "deny"))
          const before = rules[name + "*"] ?? {}
          const kept = Object.entries(typeof before === "string" ? { "*": before } : before).filter(([text]) => !(text in refused))
          delete rules[name + "*"]
          rules[name + "*"] = { ...Object.fromEntries(kept), ...refused }
        }
      }
      agent.permission = rules
    }
  },
  "tool.execute.before": async (input, output) => {
    await ask({ tool: input.tool, args: output.args ?? {}, folder: directory, connectors })
  },
})
"#;
