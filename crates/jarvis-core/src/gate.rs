//! One gate for what cannot be undone or that leaves the computer, for every service.
//! Claude asks before a command runs. Every service also gets a Git hook that asks before a push,
//! and Anton's own `gh`, `npm`, `ssh` and so on (`front`), because Codex and OpenCode run commands
//! without asking anyone.

use crate::mcp::McpContext;
use crate::model::{now_ms, LogKind, PermissionState};
use crate::store::Store;
use anyhow::{bail, ensure, Context, Result};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub mod calls;
pub mod command;
pub mod connectors;
pub mod front;
pub mod places;
use command::{Cmd, Publish};

#[cfg(test)]
mod tests;

/// What the owner has turned on for one project. Everything is off from the start.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rights {
    /// A push of a commit that a review approved needs no question.
    pub push_after_review: bool,
    /// Which of `OUTBOUND` the project's agents may use.
    pub tools: std::collections::BTreeSet<String>,
}

/// Anton's own tools that reach other people, other computers, or the owner's screen and calendar. The main
/// chat and its threads have them. A project gets each one from the owner.
pub const OUTBOUND: &[&str] = &["ssh_run", "discord_post", "send_email", "screenshot", "calendar"];

/// Fails when this conversation may not use the tool.
pub fn check_tool(s: &Store, team: &str, tool: &str) -> Result<()> {
    crate::night::check_tool(s, team, tool)?;
    ensure!(crate::assistant::is_direct(team) || !OUTBOUND.contains(&tool) || Rights::load(s, team).tools.contains(tool),
        "{tool} is turned off for this project. The owner can turn it on in the project's settings, under Outside the project. \
         You can also ask Anton's main chat to do it.");
    Ok(())
}

pub(crate) fn rights_key(team: &str) -> String {
    format!("project_rights:{team}")
}

impl Rights {
    /// Unreadable rights count as none.
    pub fn load(s: &Store, team: &str) -> Rights {
        s.get_meta(&rights_key(team)).and_then(|raw| serde_json::from_str(&raw).ok()).unwrap_or_default()
    }

    pub fn save(&self, s: &Store, team: &str) -> Result<()> {
        s.set_meta(&rights_key(team), &serde_json::to_string(self)?)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Normal,
    Owner(Publish),
    Deny(String),
}

/// The strictest answer for everything the command starts. `root` is the agent's own work folder.
pub fn decide(text: &str, root: &Path) -> Decision {
    let branch = branch(root);
    let mut asks = Vec::new();
    for commands in command::readings(text) {
        // Every folder the command may stand in.
        let mut folders = vec![Some(root.to_path_buf())];
        for cmd in &commands {
            if let Some(to) = moves_to(cmd) {
                let last = folders.last().cloned().flatten();
                folders.push(last.and_then(|at| command::resolve(&at, to)));
                continue;
            }
            if deletes_outside(cmd, root, &folders) {
                return Decision::Deny("Anton stoppade kommandot: det raderar en mapp utanför din egen arbetsmapp. Radera bara inne i din arbetsmapp, med hela sökvägen utskriven.".into());
            }
            asks.extend(command::publishes(cmd, branch.as_deref()));
        }
    }
    command::strictest(asks).map_or(Decision::Normal, Decision::Owner)
}

fn moves_to(cmd: &Cmd) -> Option<&str> {
    matches!(cmd.program.as_str(), "cd" | "chdir" | "pushd" | "set-location" | "sl" | "push-location")
        .then(|| cmd.args.iter().find(|a| !a.starts_with('-') && !a.eq_ignore_ascii_case("/d")).map(String::as_str).unwrap_or("~"))
}

/// Whether the command throws away files or unsaved work outside the agent's own folder `root`, for
/// example with `git reset --hard`. It can be what the owner wants, so the owner is asked.
pub fn discards_outside(text: &str, root: &Path) -> bool {
    let moves = |cmd: &&Cmd| moves_to(cmd).is_some();
    let in_order = command::in_order(text);
    command::readings(text).iter().any(|commands| {
        // A `cd` that may have been in a shell of its own, or not run at all, leaves every folder so far possible.
        let certain = commands.iter().filter(moves).eq(in_order.iter().filter(moves));
        let mut folders = vec![Some(root.to_path_buf())];
        commands.iter().any(|cmd| {
            let back = matches!(cmd.program.as_str(), "popd" | "pop-location");
            if let Some(to) = moves_to(cmd).or(back.then_some("")) {
                // A full path is known wherever the line was before.
                let last = folders.last().cloned().flatten().unwrap_or_default();
                if certain {
                    folders.clear();
                }
                folders.push(command::resolve(&last, to).filter(|now| now.is_absolute()));
                return false;
            }
            command::discards(cmd, &folders).is_some_and(|places| !places.iter().all(|place| command::within(root, &folders, place)))
        })
    })
}

/// The branch checked out in `root`, read without starting Git.
fn branch(root: &Path) -> Option<String> {
    let (root, dot) = root.ancestors().map(|p| (p, p.join(".git"))).find(|(_, dot)| dot.exists())?;
    let folder = match std::fs::read_to_string(&dot) {
        // A separate work copy has a file that points at its folder.
        Ok(text) => root.join(text.strip_prefix("gitdir:")?.trim()),
        Err(_) => dot,
    };
    Some(std::fs::read_to_string(folder.join("HEAD")).ok()?.trim().strip_prefix("ref: refs/heads/")?.to_owned())
}

/// Whether any reading of the command publishes something.
pub fn readings_publish(text: &str) -> bool {
    command::readings(text).iter().flatten().any(|cmd| matches!(command::publishes(cmd, None), Some(what) if !matches!(what, Publish::Remote(_))))
}

/// Whether the command does something with a saved sign-in, apart from naming the file.
pub fn uses_sign_in(text: &str) -> bool {
    text.to_lowercase().contains("credentials.json") && command::readings(text).iter().flatten().any(|cmd| {
        let line = cmd.line();
        line.contains("credentials.json") && !match cmd.program.as_str() {
            // Keeping the file out of Git, and looking for it.
            "git" => command::git(cmd).is_some_and(|(sub, _)| matches!(sub, "status" | "check-ignore" | "ls-files" | "log" | "commit" | "rm")),
            "echo" | "printf" | "ls" | "dir" | "find" | "test" | "[" | "stat" | "test-path" | "get-childitem" | "gci" | "which" => true,
            "rg" | "grep" => line.contains(" -l") || line.contains("--files") || cmd.args.last().is_some_and(|a| !a.to_lowercase().contains("credentials.json")),
            _ => false,
        }
    })
}

fn deletes_outside(cmd: &Cmd, root: &Path, folders: &[Option<PathBuf>]) -> bool {
    if let Some(targets) = command::recursive_delete(cmd) {
        return targets.is_empty() || !targets.iter().all(|t| command::inside(root, folders, t));
    }
    let line = cmd.line();
    // Text that is only printed, searched for or saved in a commit deletes nothing.
    !matches!(cmd.program.as_str(), "git" | "gh" | "echo" | "printf" | "rg" | "grep" | "findstr" | "select-string" | "write-host" | "write-output")
        && (["rm -rf", "rmdir /s", "del /s", "drop table"].iter().any(|t| line.contains(t))
            || line.contains("remove-item") && line.contains("-recurse"))
}

/// The folder this member works in.
pub fn work_folder(s: &Store, team: &str, member: &str) -> Result<PathBuf> {
    let own = s.conn().query_row(
        "SELECT w.path FROM org_workspaces w JOIN members m ON m.id=w.member_id
         WHERE m.team_id=?1 AND m.name=?2 AND m.worktree=1", [team, member], |r| r.get::<_, String>(0),
    ).optional()?;
    Ok(PathBuf::from(match own {
        Some(path) => path,
        None => s.team(team)?.project_path,
    }))
}

/// A finished task whose tested commit is exactly this one. Finishing it took another agent's review.
fn reviewed(s: &Store, team: &str, sha: &str) -> Result<bool> {
    Ok(s.conn().query_row(
        "SELECT EXISTS(SELECT 1 FROM org_task_test x JOIN tasks t ON t.id=x.task_id
         WHERE x.team_id=?1 AND t.status='done' AND x.tested_revision=?2 COLLATE NOCASE)", [team, sha], |r| r.get(0),
    )?)
}

/// Whether this command may publish without a question. Only an ordinary push can, and a computer
/// that the owner has allowed for this project.
pub fn may_publish(s: &Store, team: &str, what: &Publish, root: &Path) -> Result<bool> {
    if crate::night::unattended(s, team) { return Ok(false); }
    match what {
        Publish::Remote(hosts) => {
            if check_tool(s, team, "ssh_run").is_err() || crate::prefs::Prefs::check_connector(s, "ssh_run").is_err() {
                return Ok(false);
            }
            let allowed = crate::prefs::Prefs::load(s).ssh_hosts;
            return Ok(hosts.iter().all(|h| crate::connect::ssh_allowed(&allowed, h)));
        }
        Publish::Push { plain: true } if Rights::load(s, team).push_after_review => {}
        _ => return Ok(false),
    }
    match crate::org::read_git_head_readonly(root) {
        Some(head) => reviewed(s, team, &head),
        None => Ok(false),
    }
}

/// Fails when the owner's policy forbids publishing or cannot be read.
pub fn check_policy(s: &Store) -> Result<()> {
    ensure!(crate::org::lookup_policy_verdict(s, "deploy")? != crate::org::PolicyVerdict::Block,
        "Publishing is blocked by the owner's policy.");
    Ok(())
}

// The Git hook

/// The tool name on the owner's question.
pub const PUSH: &str = "git push";
/// Shell tools give up after about two minutes, so the hook answers before that.
const HOOK_WAIT: Duration = Duration::from_secs(90);
/// How long the owner's yes to a Claude command covers the programs it starts.
const GRANT_MS: i64 = 10 * 60_000;
/// ponytail: `reference-transaction` and `post-index-change` run on almost every Git command and
/// are not passed on. Add them here if a project needs them.
const HOOKS: &[&str] = &[
    "applypatch-msg", "pre-applypatch", "post-applypatch", "pre-commit", "pre-merge-commit", "prepare-commit-msg",
    "commit-msg", "post-commit", "pre-rebase", "post-checkout", "post-merge", "post-rewrite", "pre-auto-gc", "sendemail-validate",
];

fn grant_key(team: &str, member: &str) -> String {
    format!("push_granted:{team}:{member}")
}

fn left_key(team: &str, id: &str) -> String {
    format!("push_waiting:{team}:{id}")
}

/// What the owner's yes still covers, once each, and when it was given.
type Grants = Vec<(Vec<String>, i64)>;

fn read_grants(raw: Option<String>) -> Grants {
    let mut all: Grants = raw.and_then(|raw| serde_json::from_str(&raw).ok()).unwrap_or_default();
    all.retain(|(_, at)| (0..GRANT_MS).contains(&(now_ms() - at)));
    all
}

/// The owner said yes to a whole command, so the hook and the programs in front do not ask the
/// same thing again.
pub fn grant(s: &Store, ctx: &McpContext, command: &str) -> Result<()> {
    // Bash and PowerShell can read it differently. The longest list covers both.
    let programs = command::readings(command).into_iter().map(|commands| {
        // Nothing asks about a tag again, so a yes to it would be left for a push that nobody saw.
        commands.into_iter().filter(|c| command::publishes(c, None).is_some_and(|what| c.program != "git" || what != Publish::Release))
            .map(|c| (command::covers(&c), now_ms())).collect::<Vec<_>>()
    }).max_by_key(Vec::len).unwrap_or_default();
    s.with_meta(&grant_key(&ctx.team_id, &ctx.member), |raw| {
        let mut all = read_grants(raw);
        all.extend(programs);
        (serde_json::to_string(&all).ok(), ())
    })
}

fn take_grant(s: &Store, ctx: &McpContext, cmd: &Cmd) -> Result<bool> {
    let now = command::covers(cmd);
    s.with_meta(&grant_key(&ctx.team_id, &ctx.member), |raw| {
        let mut all = read_grants(raw);
        let Some(at) = all.iter().position(|(yes, _)| command::is_covered(yes, &now)) else { return (None, false) };
        all.remove(at);
        (serde_json::to_string(&all).ok(), true)
    })
}

/// Everything an agent's process needs in its environment to meet the gate. `hooks` is the turn's
/// own folder and `shared` one for all turns. `exe` is jarvis-mcp and `args` says who the agent is.
pub fn environment(hooks: &Path, shared: &Path, exe: &Path, args: &[String], git_too: bool) -> Result<Vec<(String, String)>> {
    let mut env = vec![install(hooks, exe, args)?];
    env.extend(front::environment(shared, exe, args, git_too)?);
    Ok(env)
}

/// Writes the hooks to `dir` and returns the environment that makes Git use them in every
/// repository. The project's own hooks still run.
pub fn install(dir: &Path, exe: &Path, args: &[String]) -> Result<(String, String)> {
    let quote = |t: &str| format!("'{}'", t.replace('\'', r"'\''"));
    let slash = |p: &Path| p.to_string_lossy().replace('\\', "/");
    std::fs::create_dir_all(dir).with_context(|| format!("Kunde inte skapa {}", dir.display()))?;
    let own = "#!/bin/sh\n# Written by Anton for every turn. The project's own hook runs from here.\n\
        hook=\"$(unset GIT_CONFIG_PARAMETERS; git rev-parse --git-path hooks)/$(basename \"$0\")\"\n";
    let pass = format!("{own}[ -f \"$hook\" ] || exit 0\nexec \"$hook\" \"$@\"\n");
    let ask: Vec<String> = std::iter::once(quote(&slash(exe))).chain(args.iter().map(|a| quote(a))).collect();
    let push = format!("{own}refs=\"$(cat)\"\nprintf '%s\\n' \"$refs\" | {} --pre-push \"$2\" || exit 1\n\
        [ -f \"$hook\" ] || exit 0\nprintf '%s\\n' \"$refs\" | \"$hook\" \"$@\"\n", ask.join(" "));
    for (name, text) in HOOKS.iter().map(|name| (*name, &pass)).chain([("pre-push", &push)]) {
        let path = dir.join(name);
        if std::fs::read_to_string(&path).ok().as_ref() == Some(text) {
            continue;
        }
        std::fs::write(&path, text).with_context(|| format!("Kunde inte skriva {}", path.display()))?;
        #[cfg(unix)]
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    }
    // Not GIT_CONFIG_KEY_0: Codex removes variables whose names contain KEY.
    let mine = format!("'core.hooksPath={}'", slash(dir).replace('\'', r"'\''"));
    let earlier = std::env::var("GIT_CONFIG_PARAMETERS").unwrap_or_default();
    Ok(("GIT_CONFIG_PARAMETERS".into(), format!("{earlier} {mine}").trim().to_owned()))
}

/// `jarvis-mcp ... --pre-push <address>`, started by the hook. Git gives the branches on stdin.
pub fn hook_main(args: &[String]) -> Result<()> {
    let ctx = McpContext::from_args(args)?;
    let url = args.iter().position(|a| a == "--pre-push").and_then(|i| args.get(i + 1)).cloned().unwrap_or_default();
    let refs = std::io::read_to_string(std::io::stdin())?;
    let s = Store::open(&ctx.db).context(
        "Anton could not be reached, so nobody could ask the owner and nothing was pushed. A sandbox can cause this. \
         Tell the owner that the push is ready, or that the project can use \"Anton bestämmer\" in its settings")?;
    pre_push(&s, &ctx, &url, &refs, HOOK_WAIT, &std::env::current_dir()?)
}

struct Ref<'a> {
    local: &'a str,
    sha: &'a str,
    remote: &'a str,
    old: &'a str,
}

impl Ref<'_> {
    fn deletes(&self) -> bool {
        self.sha.bytes().all(|b| b == b'0')
    }

    /// Adds commits to what the server has, without replacing any.
    fn extends(&self, repo: &Path) -> bool {
        !self.deletes() && (self.old.bytes().all(|b| b == b'0')
            || crate::storage::git_text(repo, &["merge-base", "--is-ancestor", self.old, self.sha]).is_ok())
    }
}

/// Ok lets Git go on with the push. An error stops it and is shown to the agent.
pub fn pre_push(s: &Store, ctx: &McpContext, url: &str, refs: &str, wait: Duration, repo: &Path) -> Result<()> {
    let refs: Vec<Ref> = refs.lines().filter(|l| !l.trim().is_empty()).map(|line| {
        match line.split_whitespace().collect::<Vec<_>>()[..] {
            [local, sha, remote, old] => Ok(Ref { local, sha, remote, old }),
            _ => bail!("Git described the push in an unknown way, so nothing was pushed."),
        }
    }).collect::<Result<_>>()?;
    // Everything is already on the server.
    if refs.is_empty() {
        return Ok(());
    }
    let (team, me) = (&ctx.team_id, &ctx.member);
    ensure!(s.member_by_name(team, me)?.is_some(), "Unknown member");
    check_policy(s)?;
    if refs.iter().any(|r| matches!(r.remote, "refs/heads/main" | "refs/heads/master") && !r.extends(repo)) {
        let why = "Anton stoppade pushen: den skriver över eller tar bort huvudgrenen. Pusha en ny commit i stället.";
        s.add_log(team, me, LogKind::System, why)?;
        bail!(why);
    }
    if !crate::night::unattended(s, team) && Rights::load(s, team).push_after_review && refs.iter().all(|r| r.remote.starts_with("refs/heads/") && r.extends(repo)) {
        let mut all = true;
        for r in &refs {
            all &= reviewed(s, team, r.sha)?;
        }
        if all {
            return Ok(());
        }
    }
    if front::covered(s, team) || take_grant(s, ctx, &Cmd { program: "git".into(), args: Vec::new() })? {
        return Ok(());
    }
    let what: Vec<String> = refs.iter().map(|r| {
        let to = r.remote.trim_start_matches("refs/heads/").trim_start_matches("refs/");
        if r.deletes() { format!("(delete) {to}") } else { format!("{} {}:{to}", &r.sha[..r.sha.len().min(10)], r.local.trim_start_matches("refs/heads/")) }
    }).collect();
    let input = json!({"command": format!("git push {} {}", without_login(url), what.join(" "))}).to_string();
    ask_owner(s, ctx, PUSH, &input, wait, &Words {
        stopped: "Nothing was pushed.",
        again: "Then run the same push again. Do not go around the question, for example with --no-verify.",
    })
}

/// What the agent is told when its command did not go through.
struct Words {
    stopped: &'static str,
    again: &'static str,
}

/// Asks the owner and waits for the answer. Ok when it is yes.
fn ask_owner(s: &Store, ctx: &McpContext, tool: &str, input: &str, wait: Duration, words: &Words) -> Result<()> {
    let (team, me, stopped) = (&ctx.team_id, &ctx.member, words.stopped);
    ensure!(!crate::night::unattended(s, team), "{stopped} {}", crate::night::ASLEEP);
    // The same command can be tried again while the owner thinks. A yes is used once.
    let earlier: Option<String> = s.conn().query_row(
        "SELECT id FROM permissions WHERE team_id=?1 AND member=?2 AND tool=?3 AND input=?4
         AND (state='pending' OR state='allowed' AND coalesce(reason,'')<>'used' AND created_at>?5)
         ORDER BY created_at DESC LIMIT 1",
        rusqlite::params![team, me, tool, input, now_ms() - 86_400_000], |r| r.get(0)).optional()?;
    let id = match earlier {
        Some(id) => id,
        None => {
            s.add_log(team, me, LogKind::System, &format!("Väntar på ditt OK: {tool}"))?;
            s.create_permission(team, me, tool, input)?.id
        }
    };
    // Written before the wait: a shell can stop this program at any time, and the agent must still
    // hear the answer. Until then the command itself passes it on.
    let left = left_key(team, &id);
    s.set_meta(&left, &format!("{} {me}", now_ms() + wait.as_millis() as i64 + 5_000))?;
    let start = Instant::now();
    loop {
        let p = s.permission(&id)?;
        if p.state != PermissionState::Pending {
            s.conn().execute("DELETE FROM meta WHERE key=?1", [&left])?;
        }
        match p.state {
            PermissionState::Allowed => {
                let used = s.conn().execute(
                    "UPDATE permissions SET reason='used' WHERE id=?1 AND coalesce(reason,'')<>'used'", [&id])?;
                ensure!(used == 1, "The owner's approval was already used.");
                return Ok(());
            }
            PermissionState::Denied => bail!("{stopped} {}", p.reason.unwrap_or_else(|| "The owner said no.".into())),
            PermissionState::Expired => bail!("{stopped} The question to the owner was closed. Run it again to ask once more."),
            PermissionState::Pending if start.elapsed() >= wait => {
                s.set_meta(&left, &format!("0 {me}"))?;
                bail!("{stopped} Anton has asked the owner and tells you when there is an answer. {}", words.again);
            }
            PermissionState::Pending => std::thread::sleep(Duration::from_millis(250).min(wait)),
        }
    }
}

/// Key, note, state, input and tool of each answer that a stopped command did not hear.
type Unheard = (String, String, String, String, String);

fn unheard(s: &Store, team: &str) -> Result<Vec<Unheard>> {
    let prefix = left_key(team, "");
    let mut q = s.conn().prepare(
        "SELECT m.key, m.value, p.state, p.input, p.tool FROM meta m JOIN permissions p ON p.id=substr(m.key, ?2)
         WHERE m.key>=?1 AND m.key<?1||'~' AND p.state<>'pending'")?;
    let rows = q.query_map(rusqlite::params![prefix, prefix.len() as i64 + 1], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Asked in every pass of the scheduler, so it only reads.
pub(crate) fn has_unheard(s: &Store, team: &str) -> Result<bool> {
    Ok(!unheard(s, team)?.is_empty())
}

/// Tells agents whose command stopped waiting that the owner has answered.
pub fn report_answers(s: &Store, team: &str) -> Result<()> {
    for (key, value, state, input, tool) in unheard(s, team)? {
        let (until, member) = value.split_once(' ').unwrap_or(("0", &value));
        if until.parse::<i64>().is_ok_and(|until| until > now_ms()) {
            continue;
        }
        let input = serde_json::from_str::<serde_json::Value>(&input).unwrap_or_default();
        let command = input["command"].as_str().unwrap_or_default();
        // The yes is for this folder only.
        let place = input["folder"].as_str().map(|f| format!(" in {f}")).unwrap_or_default();
        let text = match state.as_str() {
            "allowed" if tool == PUSH => format!("The owner approved this push. Run the same push again now: {command}"),
            "denied" if tool == PUSH => format!("The owner said no to this push. Do not push it: {command}"),
            "allowed" => format!("The owner approved this command. Run exactly the same command again now{place}: {command}"),
            "denied" => format!("The owner said no to this command. Do not run it or do the same thing another way: {command}"),
            // Anton started again, which closes every question.
            _ => format!("The question to the owner was closed without an answer, so this command was not run. Run it again if it is still needed{place}: {command}"),
        };
        // Together, or an answer whose letter could not be saved would never be told.
        s.write(|| {
            s.conn().execute("DELETE FROM meta WHERE key=?1", [&key])?;
            if let Some(to) = s.member_by_name(team, member)? {
                let told = s.send_with(team, "jarvis", member, &text, |_| Ok(()))?;
                if state == "allowed" { crate::supervisor::owner_job::approved(s, &to.id, &told.id)?; }
            }
            Ok(())
        })?;
    }
    Ok(())
}

/// An address can hold a name and a password. The owner's question must not.
fn without_login(url: &str) -> String {
    match url.split_once("://").and_then(|(kind, rest)| {
        let host = rest.find('/').unwrap_or(rest.len());
        rest[..host].rfind('@').map(|at| format!("{kind}://{}", &rest[at + 1..]))
    }) {
        Some(clean) => clean,
        None => url.to_owned(),
    }
}
