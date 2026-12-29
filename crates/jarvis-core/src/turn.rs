//! What an agent does in its latest turn, read from its log. The result holds a
//! kind of step and at most a file or tool name. Commands, search words, web
//! addresses and message texts stay in the log.
use crate::model::LogKind;
use crate::store::Store;
use anyhow::Result;
use rusqlite::{params, OptionalExtension};

/// Starts the log line the supervisor writes when a turn begins.
pub const STARTED: &str = "Ny tur, meddelanden från ";
/// How many of the latest steps to keep for the expanded list.
pub const SHOWN: usize = 12;
// ponytail: a longer turn reads as "at least". Keep running totals if turns grow past this.
const ROWS: usize = 4000;
/// Anton thinks again this long after the last tool result. Quick tools stay readable.
const SETTLED_MS: i64 = 2_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What { Read, Edit, Search, Web, Page, Test, Build, Git, Run, Thread, Team, Message, Plan, Status, Notes, Helper, Other }

impl What {
    /// English catalog key. `{object}` is the file or tool name.
    pub fn key(self, object: bool) -> &'static str {
        match (self, object) {
            (What::Read, true) => "Reading {object}",
            (What::Read, false) => "Reading files",
            (What::Edit, true) => "Editing {object}",
            (What::Edit, false) => "Editing files",
            (What::Search, _) => "Searching the files",
            (What::Web, _) => "Searching the web",
            (What::Page, _) => "Reading a web page",
            (What::Test, _) => "Running tests",
            (What::Build, _) => "Building the program",
            (What::Git, _) => "Working with Git",
            (What::Run, _) => "Running a command",
            (What::Thread, _) => "Starting a thread",
            (What::Team, _) => "Starting a team",
            (What::Message, _) => "Sending a message",
            (What::Plan, _) => "Updating the plan",
            (What::Status, _) => "Checking the status",
            (What::Notes, _) => "Using the notes",
            (What::Helper, _) => "Asking a helper",
            (What::Other, true) => "Using {object}",
            (What::Other, false) => "Using a tool",
        }
    }

    /// Stable name for other clients.
    pub fn id(self) -> &'static str {
        match self {
            What::Read => "read",
            What::Edit => "edit",
            What::Search => "search",
            What::Web => "web",
            What::Page => "page",
            What::Test => "test",
            What::Build => "build",
            What::Git => "git",
            What::Run => "run",
            What::Thread => "thread",
            What::Team => "team",
            What::Message => "message",
            What::Plan => "plan",
            What::Status => "status",
            What::Notes => "notes",
            What::Helper => "helper",
            What::Other => "tool",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub what: What,
    pub object: Option<String>,
    pub at: i64,
    /// It came back with an error.
    pub failed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Turn {
    pub started: i64,
    /// When the log last had something new.
    pub last: i64,
    pub count: usize,
    /// The turn has more rows than were read, so `count` is a lower bound.
    pub more: bool,
    /// The latest steps, oldest first.
    pub steps: Vec<Step>,
    /// A tool call has not returned.
    running: bool,
    /// The latest row is a tool result.
    returned: bool,
}

impl Turn {
    /// The step to name now. None means the agent is thinking.
    pub fn current(&self, now: i64) -> Option<&Step> {
        self.steps.last().filter(|_| self.running || self.returned && now - self.last < SETTLED_MS)
    }
}

/// Read a member's latest turn, newest row first, and stop where it began. Only the
/// team's latest rows are read, so a member who has been quiet for long returns None.
pub fn latest(store: &Store, team: &str, member: &str) -> Result<Option<Turn>> {
    let mut query = store.conn().prepare_cached(
        "SELECT member=?2,kind,substr(text,1,400),created_at FROM logs WHERE team_id=?1 ORDER BY id DESC LIMIT ?3")?;
    let mut rows = query.query(params![team, member, ROWS as i64])?;
    let mut turn = Turn::default();
    let (mut scanned, mut read, mut open) = (0, 0, 0i32);
    // Text or thoughts after a tool call mean that it has returned.
    let mut settled = false;
    // The results that wait for their call, newest first. Those of calls that ran at the same
    // time come in any order, so then nobody can tell which one failed.
    let (mut results, mut mixed) = (Vec::new(), false);
    while let Some(row) = rows.next()? {
        scanned += 1;
        if !row.get::<_, bool>(0)? { continue; }
        let (kind, text, at) = (LogKind::parse(&row.get::<_, String>(1)?), row.get::<_, String>(2)?, row.get(3)?);
        if read == 0 {
            turn.last = at;
            turn.returned = matches!(kind, LogKind::ToolResult | LogKind::Error);
        }
        read += 1;
        turn.started = at;
        match kind {
            LogKind::System if text.starts_with(STARTED) => {
                turn.steps.reverse();
                return Ok(Some(turn));
            }
            LogKind::Text | LogKind::Thinking => {
                settled = true;
                // An error after this is not from a call before it, such as a lost connection
                // after a command that wrote nothing.
                results.clear();
                mixed = false;
            }
            LogKind::ToolResult | LogKind::Error => {
                open -= 1;
                results.push(kind == LogKind::Error);
                mixed |= results.len() > 1;
            }
            LogKind::Tool => {
                open += 1;
                turn.running |= !settled && open > 0;
                turn.count += 1;
                let failed = results.pop().unwrap_or(false) && !mixed;
                mixed &= !results.is_empty();
                if turn.steps.len() < SHOWN {
                    let (what, object) = describe(&text);
                    turn.steps.push(Step { what, object, at, failed });
                }
            }
            LogKind::System | LogKind::Stderr => {}
        }
    }
    // An agent that never started a turn has nothing to show.
    if read == 0 || scanned < ROWS { return Ok(None); }
    turn.more = true;
    turn.steps.reverse();
    Ok(Some(turn))
}

/// Whether the turn that began at `started` ended before it was done: stopped, closed with Anton,
/// lost in a crash or failed. The log does not say, but the turn's run does. Ask only when nobody
/// works, because a turn that goes on is not done either.
pub fn cut_off(store: &Store, team: &str, member: &str, started: i64) -> Result<bool> {
    // A turn is reserved before it is logged. A start that came to nothing later has no turn in the log.
    Ok(store.conn().prepare_cached(
        "SELECT status<>'completed' FROM org_runs WHERE team_id=?1 AND member=?2 AND started_at<=?3
         ORDER BY started_at DESC, rowid DESC LIMIT 1")?
        .query_row(params![team, member, started], |r| r.get(0)).optional()?.unwrap_or(false))
}

/// A log line is "tool: detail". Everything except a file or tool name is dropped here.
pub fn describe(line: &str) -> (What, Option<String>) {
    let (name, detail) = line.split_once(": ").or_else(|| line.split_once(" → ")).unwrap_or((line, ""));
    let name = name.trim();
    let tool = name.rsplit("__").next().unwrap_or(name);
    let tool = tool.rsplit('.').next().unwrap_or(tool);
    let lower = tool.to_lowercase();
    // OpenCode joins the server and tool name with one underscore.
    let known = ["jarvis_", "anton_"].iter().fold(lower.as_str(), |t, p| t.strip_prefix(p).unwrap_or(t));
    let shell = matches!(known, "bash" | "shell" | "powershell" | "run_command" | "run_shell_command" | "exec" | "exec_command" | "ssh_run");
    let what = match known {
        _ if shell => command(detail),
        "read" | "read_file" | "view" | "view_file" | "notebookread" | "read_many_files" => What::Read,
        "edit" | "write" | "multiedit" | "notebookedit" | "write_file" | "edit_file" | "replace" | "patch" | "apply_patch"
        | "write_to_file" | "replace_file_content" | "multi_replace_file_content" | "file_change" => What::Edit,
        "grep" | "glob" | "ls" | "list" | "search" | "grep_search" | "codebase_search" | "find_by_name" | "list_dir"
        | "list_directory" | "search_file_content" | "search_files" | "toolsearch" | "search_history" => What::Search,
        "websearch" | "web_search" | "google_web_search" | "search_web" => What::Web,
        "webfetch" | "web_fetch" | "fetch" | "read_url_content" => What::Page,
        "git" => What::Git,
        "start_thread" => What::Thread,
        "start_team" => What::Team,
        "send_to_thread" | "send_message" | "send_to_team" | "report_to_jarvis" | "report_to_anton" | "notify_owner" | "ask_owner"
        | "discord_post" | "send_email" => What::Message,
        "create_task" | "update_task" | "claim_task" | "release_task" | "comment_task" | "set_roadmap" | "todowrite"
        | "update_plan" | "write_todos" => What::Plan,
        "list_threads" | "read_thread" | "list_team" | "list_teams" | "list_tasks" | "get_task" | "get_roadmap" | "status_of"
        | "system_status" | "service_status" | "health" => What::Status,
        "note" | "private_context" | "remember" | "forget" => What::Notes,
        "task" | "agent" => What::Helper,
        _ => What::Other,
    };
    let object = match what {
        // A command that reads files is not taken apart for their names.
        What::Read | What::Edit if !shell => files(detail),
        What::Other => Some(tool).filter(|t| {
            (1..=40).contains(&t.len()) && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        }).map(str::to_owned),
        _ => None,
    };
    (what, object)
}

/// "main.rs", or "main.rs +2" when one step changes several files.
fn files(detail: &str) -> Option<String> {
    let mut paths = detail.split(", ");
    let name = paths.next()?.trim().trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next()?;
    // A cut path has lost its file name, and anything else here is not a path.
    if name.is_empty() || name.chars().count() > 60 || name.ends_with('…')
        || name.contains(|c: char| c.is_control() || "{}\"'<>|*?=:;".contains(c)) {
        return None;
    }
    let more = paths.count();
    Some(if more == 0 { name.to_owned() } else { format!("{name} +{more}") })
}

/// What a command is for, never what it says. Reads the program name of each part.
pub fn command(text: &str) -> What {
    let plain = text.replace(['"', '\'', '(', ')'], " ").to_lowercase();
    let mut first = None;
    let mut build = false;
    for part in plain.split(['&', '|', ';', '\n']) {
        let mut words = part.split_whitespace().skip_while(|w| {
            w.starts_with('-') || w.contains('=') || w.parse::<f32>().is_ok()
                || matches!(program(w), "bash" | "sh" | "zsh" | "cmd" | "c" | "pwsh" | "powershell" | "sudo" | "timeout"
                    | "time" | "env" | "call" | "npx" | "uv" | "uvx")
        });
        let Some(word) = words.next() else { continue };
        let args: Vec<&str> = words.collect();
        // `cargo +nightly test -p app` and `npm run test:unit` both name the job as a word.
        let job = |names: &[&str]| args.iter().take(6).any(|w| {
            names.iter().any(|n| w == n || w.strip_prefix(n).is_some_and(|rest| rest.starts_with(':')))
        });
        let what = match program(word) {
            "pytest" | "vitest" | "jest" | "ctest" | "playwright" | "mocha" | "tox" => What::Test,
            tool @ ("cargo" | "npm" | "pnpm" | "yarn" | "bun" | "go" | "dotnet" | "mvn" | "gradle" | "gradlew" | "make" | "swift" | "flutter" | "just") => {
                if job(&["test", "nextest"]) { What::Test }
                else if job(&["build", "check", "clippy", "compile"]) || matches!(tool, "make" | "gradle" | "gradlew") { What::Build }
                else { What::Run }
            }
            "node" | "python" | "python3" | "py" | "deno" => {
                let script = args.iter().find(|w| !w.starts_with('-')).map_or("", |w| program(w));
                if job(&["--test", "pytest", "unittest", "test"]) || script.starts_with("test_") || script.starts_with("test-") { What::Test }
                else { What::Run }
            }
            "tsc" | "msbuild" | "cmake" | "rustc" | "ninja" => What::Build,
            "git" | "gh" => What::Git,
            "cat" | "type" | "head" | "tail" | "less" | "get-content" | "gc" => What::Read,
            "rg" | "grep" | "findstr" | "find" | "fd" | "ls" | "dir" | "tree" | "select-string" | "get-childitem" => What::Search,
            "cd" | "set-location" | "pushd" | "export" | "set" | "echo" => continue,
            _ => What::Run,
        };
        match what {
            What::Test => return What::Test,
            What::Build => build = true,
            other => { first.get_or_insert(other); }
        }
    }
    if build { What::Build } else { first.unwrap_or(What::Run) }
}

fn program(word: &str) -> &str {
    let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
    [".exe", ".cmd", ".bat"].iter().find_map(|e| name.strip_suffix(e)).unwrap_or(name)
}

#[cfg(test)]
mod tests;
