//! Anton's own `gh`, `npm`, `ssh` and so on, first on the PATH of every agent. Each one is
//! jarvis-mcp under another name. It asks the owner before a command that publishes and lets
//! everything else straight through to the real program.
//!
//! An agent that may run commands can still reach the network in other ways, such as `curl`. This
//! is a question at the usual doors, not a sandbox.

use super::command::{self, Cmd, Publish};
use super::{ask_owner, check_policy, may_publish, take_grant, without_login, Words, HOOK_WAIT};
use crate::mcp::McpContext;
use crate::model::{new_id, now_ms};
use crate::store::Store;
use anyhow::{bail, ensure, Context, Result};
use serde_json::json;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

/// Who the agent is, as the JSON list of jarvis-mcp's own arguments. Codex removes variables whose
/// names contain KEY, SECRET or TOKEN.
const WHO: &str = "ANTON_GATE";
/// Set for everything that an approved program starts.
const COVERED: &str = "ANTON_GATE_YES";
/// Marks a folder of these programs, so that none of them takes another one for the real program.
const MARK: &str = ".anton-front";
const COPY: &str = if cfg!(windows) { "jarvis-mcp.exe" } else { "jarvis-mcp" };
/// How long the list of installed programs is used before the disk is asked again.
const FRESH: Duration = Duration::from_secs(600);
/// A yes that was never taken back, because the computer stopped, ends by itself.
const COVERED_MS: i64 = 6 * 3_600_000;

// Setting it up

/// What was found for one PATH and one version of jarvis-mcp.
type Found = (OsString, PathBuf, Instant);

/// The variables that put the programs first. Empty when there is no jarvis-mcp to use.
pub(super) fn environment(shared: &Path, exe: &Path, args: &[String], git_too: bool) -> Result<Vec<(String, String)>> {
    if !exe.is_file() {
        return Ok(Vec::new());
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let folder = folder(shared, exe, &path)?;
    let mut dirs = Vec::new();
    // Claude Code and OpenCode find Git Bash from where git.exe is, so only Codex gets this one.
    if git_too && folder.join("git").is_dir() {
        dirs.push(folder.join("git"));
    }
    dirs.push(folder.clone());
    dirs.extend(real_folders(&path));
    let path = std::env::join_paths(dirs).context("PATH kunde inte läsas")?;
    let mut env = vec![("PATH".into(), path.to_string_lossy().into_owned()), (WHO.into(), serde_json::to_string(args)?)];
    env.extend(for_git_bash(&folder));
    Ok(env)
}

/// Git Bash puts its own programs before everything on PATH, and it has these. A function goes
/// before any program, and every kind of Bash takes this one from its environment.
fn for_git_bash(folder: &Path) -> Vec<(String, String)> {
    let programs = ["ssh", "scp", "sftp", "rsync"].iter().filter(|_| cfg!(windows))
        .map(|name| (name, folder.join(format!("{name}.exe")))).filter(|(_, path)| path.is_file());
    programs.map(|(name, path)| {
        let path = path.to_string_lossy().replace('\\', "/").replace('\'', r"'\''");
        // Without the variable, Git Bash would turn `/var/www` on the server into a folder here.
        (format!("BASH_FUNC_{name}%%"), format!("() {{ MSYS2_ARG_CONV_EXCL='*' '{path}' \"$@\"; }}"))
    }).collect()
}

/// Everything on PATH except folders like ours.
fn real_folders(path: &OsString) -> Vec<PathBuf> {
    std::env::split_paths(path).filter(|d| !d.as_os_str().is_empty() && !d.join(MARK).is_file()).collect()
}

/// The arguments that say who the agent is.
pub(super) fn who() -> Result<Vec<String>> {
    serde_json::from_str(&std::env::var(WHO).context("the agent is unknown")?).context("the agent is unknown")
}

/// The folder with one program for each known one that is installed.
fn folder(shared: &Path, exe: &Path, path: &OsString) -> Result<PathBuf> {
    static DONE: Mutex<Option<Found>> = Mutex::new(None);
    // A new version of Anton gets a folder of its own, because running programs cannot be replaced.
    let meta = std::fs::metadata(exe)?;
    let changed = meta.modified().ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis());
    let folder = shared.join(format!("{:x}-{changed:x}", meta.len()));
    let mut done = DONE.lock().unwrap_or_else(|e| e.into_inner());
    if done.as_ref().is_some_and(|(p, f, at)| p == path && *f == folder && at.elapsed() < FRESH && f.join(COPY).is_file()) {
        return Ok(folder);
    }
    let dirs = real_folders(path);
    // The first time after a start, because a power cut can leave files with the right name and size but no content.
    let compare = done.as_ref().is_none_or(|(_, f, _)| *f != folder);
    fill(&folder, exe, command::PUBLISHERS, &dirs, compare)?;
    fill(&folder.join("git"), exe, &["git"], &dirs, compare)?;
    remove_old(shared, &folder);
    *done = Some((path.clone(), folder.clone(), Instant::now()));
    Ok(folder)
}

/// Writes under another name first and all the way to the disk, so that half a file never gets the real name.
fn place(file: &Path, write: impl FnOnce(&Path) -> std::io::Result<()>) -> std::io::Result<()> {
    let part = file.with_file_name(format!("{}.part", new_id()));
    let done = write(&part)
        .and_then(|()| std::fs::File::options().write(true).open(&part)?.sync_all())
        .and_then(|()| std::fs::rename(&part, file));
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done
}

/// With `compare`, programs that are not what they should be are made again.
pub(super) fn fill(folder: &Path, exe: &Path, names: &[&str], dirs: &[PathBuf], compare: bool) -> Result<()> {
    let failed = || format!("Kunde inte skapa {}", folder.display());
    std::fs::create_dir_all(folder).with_context(failed)?;
    std::fs::write(folder.join(MARK), "Written by Anton. These programs ask the owner before they publish.\n").with_context(failed)?;
    let whole = if compare { Some(std::fs::read(exe).with_context(failed)?) } else { None };
    let clear = |file: &Path| match &whole {
        // One that cannot be read now is not known to be broken. A broken one cannot be running.
        Some(whole) if std::fs::read(file).is_ok_and(|found| found != *whole) => std::fs::remove_file(file).with_context(failed),
        _ => Ok(()),
    };
    let copy = folder.join(COPY);
    clear(&copy)?;
    if !copy.is_file() {
        let copied = place(&copy, |part| std::fs::copy(exe, part).map(drop));
        ensure!(copied.is_ok() || copy.is_file(), "{}: {}", failed(), copied.unwrap_err());
    }
    for name in names {
        let link = folder.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        let script = folder.join(format!("{name}.cmd"));
        let Some(program) = real(name, dirs) else {
            // Without the real program, ours would only be in the way.
            let _ = std::fs::remove_file(&link);
            let _ = std::fs::remove_file(&script);
            continue;
        };
        clear(&link)?;
        if !link.is_file() {
            let made = std::fs::hard_link(&copy, &link).or_else(|_| place(&link, |part| std::fs::copy(&copy, part).map(drop)));
            ensure!(made.is_ok() || link.is_file(), "{}: {}", failed(), made.unwrap_err());
        }
        // Many write `npm.cmd` in PowerShell, which would find the real one.
        if program.extension().is_some_and(|e| e.eq_ignore_ascii_case("cmd")) {
            let line = format!("@\"%~dp0{name}.exe\" %*\r\n");
            if std::fs::read(&script).map_or(true, |found| found != line.as_bytes()) {
                place(&script, |part| std::fs::write(part, &line)).with_context(failed)?;
            }
        }
    }
    Ok(())
}

/// Folders of earlier versions, once nothing can be running from them.
fn remove_old(shared: &Path, now: &Path) {
    for old in std::fs::read_dir(shared).into_iter().flatten().flatten().map(|e| e.path()) {
        let unused = std::fs::metadata(old.join(MARK)).and_then(|m| m.modified()).ok()
            .and_then(|t| t.elapsed().ok()).is_some_and(|age| age > Duration::from_secs(2 * 86_400));
        if old != now && unused {
            let _ = std::fs::remove_dir_all(old);
        }
    }
}

/// The installed program, found the way Windows does: folder by folder.
fn real(name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    let endings: &[&str] = if cfg!(windows) { &[".exe", ".cmd", ".bat"] } else { &[""] };
    dirs.iter().filter(|d| d.is_absolute())
        .find_map(|d| endings.iter().map(|end| d.join(format!("{name}{end}"))).find(|p| p.is_file()))
}

// Running as one of the programs

/// The name this program was started under, when it is not its own.
pub fn called_as() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let name = exe.file_stem()?.to_string_lossy().to_lowercase();
    (name == "git" || command::PUBLISHERS.contains(&name.as_str())).then_some(name)
}

/// Runs the real program, after a question when it publishes. Returns its exit code.
pub fn run(name: &str, args: Vec<OsString>) -> i32 {
    let cmd = Cmd { program: name.into(), args: args.iter().map(|a| a.to_string_lossy().into_owned()).collect() };
    let yes = match publishes(&cmd) {
        None => None,
        Some(what) => match ask(&cmd, &what) {
            Ok(yes) => yes,
            Err(e) => {
                eprintln!("Anton: {e:#}");
                return 1;
            }
        },
    };
    let result = start(name, &args, yes.as_ref().map(|(_, id)| id.as_str()));
    if let Some((s, id)) = yes {
        let _ = s.conn().execute("DELETE FROM meta WHERE key=?1", [id]);
    }
    result.unwrap_or_else(|e| {
        eprintln!("Anton: {e:#}");
        127
    })
}

/// What the project's own script publishes, such as `npm run ship`. `folder` is where it was started.
pub(super) fn scripted(cmd: &Cmd, folder: &Path) -> Option<Publish> {
    let script = command::package_script(cmd)?;
    let folder = script.folder.map_or(folder.to_owned(), |below| folder.join(below));
    let holds = |d: &&Path| d.join("package.json").is_file();
    let mut files: Vec<_> = folder.ancestors().find(holds).map(|d| d.join("package.json")).into_iter().collect();
    if script.elsewhere {
        // Which package it is can be written in many ways, so each one with that script counts.
        // The command can be started in one package and mean another.
        let root = folder.ancestors().find(|d| d.join("pnpm-workspace.yaml").is_file()
            || std::fs::read_to_string(d.join("package.json")).is_ok_and(|text| text.contains("\"workspaces\"")));
        files.extend(packages(root.unwrap_or(&folder)));
    }
    let texts = files.iter().filter_map(|file| {
        let text = std::fs::read_to_string(file).ok()?;
        let package: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
        // The words before and after it run too.
        Some(script.names.iter().flat_map(|name| ["pre", "", "post"].map(|when| package["scripts"][format!("{when}{name}")].as_str().map(str::to_owned)))
            .flatten().collect::<Vec<_>>())
    });
    command::strictest(texts.flatten().flat_map(|line| command::readings(&line)).flatten().filter_map(|c| match c.program.as_str() {
        // An ordinary push in it meets the hook, which asks with the right branch and commit.
        "git" => skips_hook(&c, true).then_some(Publish::Push { plain: false }),
        _ => command::publishes(&c, None),
    }))
}

/// The packages of a project with several of them.
fn packages(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut open = vec![(folder.to_owned(), 0)];
    let mut left = 4000;
    while let Some((dir, depth)) = open.pop().filter(|_| left > 0) {
        left -= 1;
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name == "package.json" {
                found.push(entry.path());
            } else if depth < 4 && name != "node_modules" && !name.starts_with('.') && entry.file_type().is_ok_and(|t| t.is_dir()) {
                open.push((entry.path(), depth + 1));
            }
        }
    }
    found
}

/// For jarvis-mcp when it is the agent's own tools. They have asked for what they do, so they use
/// the real programs. Codex does not tell them who the agent is, so ours would refuse everything.
pub fn step_aside() {
    if let Some(Ok(path)) = std::env::var_os("PATH").map(|path| std::env::join_paths(real_folders(&path))) {
        std::env::set_var("PATH", path);
    }
}

/// Git has its own hook for a push, so only a push that goes around the hook counts here.
fn publishes(cmd: &Cmd) -> Option<Publish> {
    if cmd.program != "git" {
        return command::publishes(cmd, None).or_else(|| scripted(cmd, &std::env::current_dir().ok()?));
    }
    let hooked = std::env::var("GIT_CONFIG_PARAMETERS").is_ok_and(|v| v.contains("core.hooksPath="));
    skips_hook(cmd, hooked).then_some(Publish::Push { plain: false })
}

/// Git's own commands that never send anything. Anything else can be an alias.
const STAYS: &[&str] = &[
    "add", "am", "apply", "archive", "bisect", "blame", "branch", "bundle", "cat-file", "check-attr", "check-ignore", "checkout", "cherry",
    "cherry-pick", "clean", "clone", "commit", "commit-tree", "config", "count-objects", "describe", "diff", "diff-files", "diff-index", "diff-tree",
    "fetch", "for-each-ref", "format-patch", "fsck", "gc", "grep", "hash-object", "help", "index-pack", "init", "log", "ls-files", "ls-remote",
    "ls-tree", "merge", "merge-base", "merge-tree", "mv", "name-rev", "notes", "prune", "pull", "read-tree", "rebase", "reflog", "remote", "repack",
    "reset", "restore", "rev-list", "rev-parse", "revert", "rm", "shortlog", "show", "show-ref", "sparse-checkout", "stash", "status", "submodule",
    "switch", "symbolic-ref", "tag", "update-index", "update-ref", "var", "version", "worktree", "write-tree",
];

pub(super) fn skips_hook(cmd: &Cmd, hooked: bool) -> bool {
    let (sub, rest) = command::git(cmd).unwrap_or(("", &[]));
    // Git takes every part of an option that has only one meaning.
    let unverified = |args: &[String]| args.iter().any(|a| a.starts_with("--no-ver"));
    let before = &cmd.args[..cmd.args.len() - rest.len()];
    let moved = before.iter().any(|a| a.to_lowercase().contains("hookspath"));
    let alias = before.iter().any(|a| a.to_lowercase().contains("alias.") && a.contains("push"));
    match sub {
        "send-pack" => true,
        "push" => !hooked || moved || unverified(rest),
        // These run another command, such as `git submodule foreach git push`.
        "submodule" if rest.iter().any(|a| a == "foreach") => moved,
        "bisect" if rest.first().is_some_and(|a| a == "run") => moved,
        "rebase" if rest.iter().any(|a| a.starts_with("--ex") || !a.starts_with("--") && a.starts_with('-') && a.contains('x')) => moved,
        // Git never takes an alias for a command of its own, so these cannot be a push.
        sub if sub.is_empty() || STAYS.contains(&sub) => false,
        _ => moved || alias && (!hooked || unverified(&cmd.args) || before.iter().any(|a| a.contains("--no-ver"))),
    }
}

/// Ok with the key of a yes that covers what the program starts. None when no question was needed.
fn ask(cmd: &Cmd, what: &Publish) -> Result<Option<(Store, String)>> {
    let args = std::env::var(WHO).ok().and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
        .context("The command was not run. It publishes something, and Anton cannot see which agent runs it, so nobody could ask the owner")?;
    let ctx = McpContext::from_args(&args)?;
    let s = Store::open(&ctx.db).context(
        "The command was not run. It publishes something, and Anton could not be reached to ask the owner. A sandbox can cause this. \
         Tell the owner that the command is ready, or that the project can use \"Anton bestämmer\" in its settings")?;
    let key = decide(&s, &ctx, cmd, what, &std::env::current_dir()?, HOOK_WAIT)?;
    Ok(key.map(|key| (s, key)))
}

pub(super) fn decide(s: &Store, ctx: &McpContext, cmd: &Cmd, what: &Publish, folder: &Path, wait: Duration) -> Result<Option<String>> {
    ensure!(s.member_by_name(&ctx.team_id, &ctx.member)?.is_some(), "Unknown member");
    if !matches!(what, Publish::Remote(_)) {
        check_policy(s)?;
    } else if may_publish(s, &ctx.team_id, what, folder)? {
        return Ok(None);
    }
    if command::overwrites_main(cmd) {
        bail!("Anton stoppade pushen: den skriver över eller tar bort huvudgrenen. Pusha en ny commit i stället.");
    }
    if covered(s, &ctx.team_id) {
        return Ok(None);
    }
    if !take_grant(s, ctx, cmd)? {
        let input = json!({"command": shown(cmd), "folder": folder.display().to_string()}).to_string();
        ask_owner(s, ctx, &cmd.program, &input, wait, &Words {
            stopped: "The command was not run.",
            again: "Then run exactly the same command again. Do not do the same thing another way.",
        })?;
    }
    let key = covered_key(&ctx.team_id, &new_id());
    s.set_meta(&key, &now_ms().to_string())?;
    Ok(Some(key))
}

fn covered_key(team: &str, id: &str) -> String {
    format!("gate_yes:{team}:{id}")
}

/// Whether an approved program started this one, such as `npx wrangler deploy` in `npm run deploy`.
pub(super) fn covered(s: &Store, team: &str) -> bool {
    std::env::var(COVERED).is_ok_and(|key| covers(s, team, &key))
}

pub(super) fn covers(s: &Store, team: &str, key: &str) -> bool {
    key.starts_with(&covered_key(team, "")) && s.get_meta(key).and_then(|at| at.parse::<i64>().ok())
        .is_some_and(|at| (0..COVERED_MS).contains(&(now_ms() - at)))
}

/// The command as the owner sees it, without passwords.
pub(super) fn shown(cmd: &Cmd) -> String {
    let secret = |name: &str| {
        let name = name.to_lowercase();
        ["token", "password", "passwd", "secret", "otp", "apikey", "api-key", "api_key"].iter().any(|w| name.contains(w))
    };
    let hidden = "•••";
    // Short options that hold a password in these programs, also behind `uv run` or `npx`.
    let short: Vec<&str> = std::iter::once(&cmd.program).chain(&cmd.args).flat_map(|word| match word.as_str() {
        "twine" | "poetry" => &["-p"][..],
        "uv" => &["-p", "-t"],
        "dotnet" | "nuget" => &["-k"],
        _ => &[],
    }).copied().collect();
    // `gh secret set NAME --body value`
    let body = cmd.program == "gh" && cmd.args.iter().take(4).any(|a| a == "secret");
    let mut out = vec![cmd.program.clone()];
    let mut hide = false;
    for a in &cmd.args {
        let text = match a.split_once('=') {
            _ if std::mem::take(&mut hide) => hidden.to_owned(),
            // A header, such as `Authorization: Bearer abc`.
            _ if a.split_once(':').is_some_and(|(name, _)| !name.contains('/') && (secret(name) || name.to_lowercase().contains("authorization"))) =>
                format!("{}: {hidden}", a.split(':').next().unwrap_or("")),
            _ if short.contains(&a.as_str()) => {
                hide = true;
                a.clone()
            }
            _ if short.iter().any(|s| a.starts_with(s)) => format!("{}{hidden}", &a[..2]),
            Some((name, _)) if secret(name) || body && matches!(name, "--body" | "-b") => format!("{name}={hidden}"),
            _ => {
                hide = a.starts_with('-') && !a.contains('=') && (secret(a) || body && matches!(a.as_str(), "--body" | "-b"));
                if body && a.starts_with("-b") && a.len() > 2 { format!("-b{hidden}") } else { without_login(a) }
            }
        };
        out.push(if text.is_empty() || text.contains(char::is_whitespace) { format!("\"{}\"", text.replace('"', "\\\"")) } else { text });
    }
    out.join(" ")
}

fn start(name: &str, args: &[OsString], covered: Option<&str>) -> Result<i32> {
    let dirs = real_folders(&std::env::var_os("PATH").unwrap_or_default());
    let program = real(name, &dirs).with_context(|| format!("{name} is not installed"))?;
    // cmd.exe changes some characters, so a script from npm is started without it when possible.
    let script = program.extension().is_some_and(|e| e.eq_ignore_ascii_case("cmd"));
    let mut c = match script.then(|| crate::providers::unwrap_npm_shim(&program, &dirs)).flatten() {
        Some(cli) => {
            let mut c = Command::new(cli.program);
            c.args(cli.prefix_args);
            c
        }
        None => Command::new(&program),
    };
    if let Some(key) = covered {
        c.env(COVERED, key);
    }
    // A program that belongs to Git Bash reads its arguments in its own way.
    #[cfg(windows)]
    if program.with_file_name("msys-2.0.dll").is_file() {
        use std::os::windows::process::CommandExt;
        for a in args {
            c.raw_arg(for_msys(&a.to_string_lossy()));
        }
        let status = c.status().with_context(|| format!("{} could not start", program.display()))?;
        return Ok(status.code().unwrap_or(1));
    }
    let status = c.args(args).status().with_context(|| format!("{} could not start", program.display()))?;
    Ok(status.code().unwrap_or(1))
}

/// Always inside quotes, because `*`, `~`, `'` and `{a,b}` mean something outside them. Every
/// backslash is doubled, unlike in other Windows programs.
#[cfg(windows)]
pub(super) fn for_msys(arg: &str) -> String {
    format!("\"{}\"", arg.replace('\\', "\\\\").replace('"', "\\\""))
}
