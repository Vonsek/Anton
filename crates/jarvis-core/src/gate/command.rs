//! Reads a shell command well enough to see every program it starts, also behind `&&`, pipes,
//! subshells and another shell. When Bash and PowerShell read it differently, both readings count.

use std::path::{Component, Path, PathBuf};

/// One started program: its name in lower case without folder and ending, and its arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cmd {
    pub program: String,
    pub args: Vec<String>,
}

impl Cmd {
    /// The command with single spaces, for comparing with fixed phrases.
    pub fn line(&self) -> String {
        std::iter::once(&self.program).chain(&self.args).map(String::as_str).collect::<Vec<_>>().join(" ").to_lowercase()
    }
}

/// Every reading of `text`: as Bash, as PowerShell, and without quotes when they do not add up.
pub fn readings(text: &str) -> Vec<Vec<Cmd>> {
    let mut all = Vec::new();
    for bash in [true, false] {
        let (commands, closed) = commands(text, bash, 0);
        all.push(commands);
        if !closed {
            all.push(text.split(['\n', '\r', ';', '|', '&', '`', '(', ')', '"', '\'']).flat_map(|part| programs(part, 0)).collect());
        }
    }
    all.dedup();
    all
}

/// The commands that certainly run in the shell itself, so that a `cd` among them applies to what
/// comes after. Not those in `( )`, a pipe, the background or another shell, and not those that
/// something before them can skip while the line goes on.
pub fn in_order(text: &str) -> Vec<Cmd> {
    // What stands before each part: `;` also for the first one and a new line, `&` for `&&`, `o` for `||`, and `|`.
    let mut parts = vec![(';', String::new())];
    let (mut quote, mut depth, mut i) = (None, 0usize, 0);
    let chars: Vec<char> = text.chars().collect();
    while i < chars.len() {
        let (c, twice) = (chars[i], chars.get(i + 1) == Some(&chars[i]));
        let mut before = None;
        match quote {
            Some(q) => if c == q { quote = None },
            None => match c {
                '"' | '\'' => quote = Some(c),
                '`' => return vec![],
                '(' => depth += 1,
                ')' => depth = depth.saturating_sub(1),
                // `2>&1` and `&>`.
                '&' if i > 0 && chars[i - 1] == '>' || chars.get(i + 1) == Some(&'>') => {}
                // One alone sends what is before it to the background.
                '&' if !twice && (i == 0 || chars[i - 1] != '&') => return vec![],
                '&' if depth == 0 => before = Some('&'),
                '|' if depth == 0 => before = Some(if twice { 'o' } else { '|' }),
                ';' | '\n' if depth == 0 => before = Some(';'),
                _ => {}
            },
        }
        if let Some(kind) = before {
            parts.push((kind, String::new()));
            i += usize::from(twice && matches!(c, '&' | '|'));
        } else if let Some((_, part)) = parts.last_mut() {
            part.push(c);
        }
        i += 1;
    }
    (0..parts.len()).filter_map(|n| {
        let after = parts.get(n + 1).map(|part| part.0);
        let certain = after != Some('|') && match parts[n].0 {
            ';' => after != Some('o'),
            '&' => parts[n + 1..].iter().all(|part| matches!(part.0, '&' | '|')),
            _ => false,
        };
        let mut found = programs(&parts[n].1, 0);
        // `if cd a` and `{ cd a` begin with something else.
        let first = words(&parts[n].1).first().map(|word| name(word));
        (certain && found.len() == 1 && first.as_ref() == Some(&found[0].program)).then(|| found.remove(0))
    }).collect()
}

/// Programs that can run the text they are given, so what is pasted into them counts as commands.
const RUNS_TEXT: &[&str] = &[
    "bash", "sh", "zsh", "dash", "pwsh", "powershell", "cmd", "wsl", "eval", "iex", "invoke-expression", "source", ".",
    "ssh", "xargs", "parallel", "chmod", "docker", "podman", "kubectl", "busybox",
    "python", "python3", "py", "node", "deno", "ruby", "perl", "php", "sqlite3", "psql", "mysql",
];

/// Every program the text starts, and whether its quotes add up.
fn commands(text: &str, bash: bool, depth: u8) -> (Vec<Cmd>, bool) {
    let Split { parts, mut closed, pasted } = split(text, bash);
    let mut all: Vec<Cmd> = parts.iter().flat_map(|part| programs(part, depth)).collect();
    let runs = all.iter().any(|c| RUNS_TEXT.contains(&c.program.as_str()) || c.program.ends_with(".sh") || c.program.ends_with(".ps1"));
    for (body, live) in pasted {
        if (runs || live) && depth < 5 {
            let (inner, whole) = commands(&body, bash, depth + 1);
            all.extend(inner);
            closed &= whole;
        }
    }
    (all, closed)
}

struct Split {
    parts: Vec<String>,
    /// Whether the quotes add up.
    closed: bool,
    /// The lines of every here-document, and whether the shell runs substitutions in them.
    pasted: Vec<(String, bool)>,
}

/// The word that ends a here-document, read right after `<<`.
struct Ending {
    word: String,
    /// `<<-` allows tabs in front of it.
    tabs: bool,
    /// A quoted word means that nothing in the lines is run.
    quoted: bool,
}

fn ending(rest: &[char]) -> Option<Ending> {
    let tabs = rest.first() == Some(&'-');
    let mut end = Ending { word: String::new(), tabs, quoted: false };
    let mut quote = None;
    for &c in rest[usize::from(tabs)..].iter().skip_while(|c| matches!(c, ' ' | '\t')) {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) if c != '\n' => end.word.push(c),
            None if matches!(c, '"' | '\'') => (quote, end.quoted) = (Some(c), true),
            None if c == '\\' => end.quoted = true,
            None if !c.is_whitespace() && !matches!(c, ';' | '|' | '&' | '<' | '>' | '(' | ')') => end.word.push(c),
            _ => break,
        }
    }
    (!end.word.is_empty() && quote.is_none()).then_some(end)
}

/// The lines of the here-document that starts at `from`, and where the next line begins.
/// None when it never ends.
fn pasted(chars: &[char], from: usize, end: &Ending) -> Option<(String, usize)> {
    let (mut body, mut at) = (String::new(), from);
    while at < chars.len() {
        let stop = chars[at..].iter().position(|c| *c == '\n').map_or(chars.len(), |n| at + n);
        let line: String = chars[at..stop].iter().collect();
        at = (stop + 1).min(chars.len());
        if (if end.tabs { line.trim_start_matches('\t') } else { &line }) == end.word {
            return Some((body, at));
        }
        body.push_str(&line);
        body.push('\n');
    }
    None
}

/// Splits at everything that starts a new command outside quotes. Quotes stay in the parts.
fn split(text: &str, bash: bool) -> Split {
    // A backslash or a backtick at the end of a line continues it.
    let text = text.replace("\r\n", "\n").replace(if bash { "\\\n" } else { "`\n" }, " ");
    let chars: Vec<char> = text.chars().collect();
    let (mut parts, mut part) = (Vec::new(), String::new());
    let mut quote: Option<char> = None;
    // What closes each open substitution, and the quote around it.
    let mut open: Vec<(char, Option<char>)> = Vec::new();
    let (mut endings, mut bodies) = (Vec::<Ending>::new(), Vec::new());
    // `<<` is a shift in `$((1<<n))` and only text in a comment.
    let (mut sums, mut comment, mut block) = (None::<usize>, false, false);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        let mut cut = false;
        if c == '$' && next == Some('(') && chars.get(i + 2) == Some(&'(') && quote != Some('\'') && sums.is_none() {
            sums = Some(open.len());
        }
        if quote.is_none() {
            if c == '(' && next == Some('(') && sums.is_none() {
                sums = Some(open.len());
            }
            if c == '#' {
                comment = true;
                block |= !bash && i > 0 && chars[i - 1] == '<';
            }
            if c == '<' && next == Some('<') {
                let three = chars.get(i + 2) == Some(&'<');
                if !three && !comment && !block && sums.is_none() {
                    endings.extend(ending(&chars[i + 2..]));
                }
                part.push_str(if three { "<<<" } else { "<<" });
                i += if three { 3 } else { 2 };
                continue;
            }
            if c == '\n' {
                comment = false;
                let mut at = i + 1;
                for end in endings.drain(..) {
                    // Without its last line, everything after it is read as commands.
                    let Some((body, after)) = pasted(&chars, at, &end) else { break };
                    let live = !end.quoted && (body.contains("$(") || body.contains('`'));
                    bodies.push((body, live));
                    at = after;
                }
                if at > i + 1 {
                    parts.push(std::mem::take(&mut part));
                    i = at;
                    continue;
                }
            }
        }
        if bash && c == '\\' && quote != Some('\'') && next.is_some() {
            part.extend([c, chars[i + 1]]);
            i += 2;
            continue;
        }
        if quote == Some(c) {
            quote = None;
            part.push(c);
        } else if quote == Some('\'') {
            part.push(c);
        } else if c == '$' && next == Some('(') {
            open.push((')', quote.take()));
            cut = true;
            i += 1;
        } else if bash && c == '`' {
            cut = true;
            match open.last() {
                Some(('`', _)) => quote = open.pop().and_then(|(_, q)| q),
                _ => open.push(('`', quote.take())),
            }
        } else if quote.is_some() {
            part.push(c);
        } else if matches!(c, '"' | '\'') {
            quote = Some(c);
            part.push(c);
        } else if c == ')' {
            cut = true;
            if matches!(open.last(), Some((')', _))) {
                quote = open.pop().and_then(|(_, q)| q);
            }
            if sums.is_some_and(|depth| open.len() <= depth) {
                sums = None;
            }
        } else if c == '(' {
            open.push((')', None));
            cut = true;
        } else if matches!(c, ';' | '|' | '&' | '\n')
            // A block, but not `HEAD@{1}`, `${NAME}` or the `{}` of find.
            || c == '{' && next != Some('}') && (i == 0 || chars[i - 1].is_whitespace())
        {
            cut = true;
        } else {
            part.push(c);
        }
        if cut {
            parts.push(std::mem::take(&mut part));
        }
        i += 1;
    }
    parts.push(part);
    Split { parts, closed: quote.is_none(), pasted: bodies }
}

fn words(part: &str) -> Vec<String> {
    let (mut out, mut word, mut quote, mut any) = (Vec::new(), String::new(), None, false);
    for c in part.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.push(c),
            None if c == '"' || c == '\'' => (quote, any) = (Some(c), true),
            None if c.is_whitespace() => {
                if any || !word.is_empty() {
                    out.push(std::mem::take(&mut word));
                }
                any = false;
            }
            None => word.push(c),
        }
    }
    if any || !word.is_empty() {
        out.push(word);
    }
    out
}

fn name(word: &str) -> String {
    let file = word.rsplit(['/', '\\']).next().unwrap_or(word).to_lowercase();
    [".exe", ".cmd", ".bat"].iter().find_map(|end| file.strip_suffix(end)).unwrap_or(&file).to_owned()
}

/// The program a part starts, without words such as `sudo` in front, or the programs that a
/// nested shell starts.
fn programs(part: &str, depth: u8) -> Vec<Cmd> {
    let mut words = words(part);
    while let Some(first) = words.first_mut() {
        let trimmed = first.trim_start_matches(['{', '(', '!', '&']).to_owned();
        if trimmed.is_empty() {
            words.remove(0);
            continue;
        }
        *first = trimmed;
        let assigns = |w: &str| w.split_once('=').is_some_and(|(k, _)| {
            let k = k.trim_start_matches('$');
            !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | ':'))
        });
        if first.starts_with('$') && words.get(1).is_some_and(|w| w == "=") {
            words.drain(..2);
            continue;
        }
        if assigns(&words[0]) {
            words.remove(0);
            continue;
        }
        let program = name(&words[0]);
        match program.as_str() {
            "sudo" | "doas" | "nohup" | "time" | "env" | "command" | "exec" | "builtin" | "then" | "do" | "else"
            | "elif" | "if" | "while" | "until" | "start" | "start-process" | "call" | "xargs" | "timeout" | "nice" | "winpty" => {
                words.remove(0);
                while let Some(w) = words.first() {
                    let value = matches!(w.as_str(), "-u" | "-g" | "-n" | "-I" | "-P" | "-FilePath");
                    if w.starts_with('-') {
                        words.remove(0);
                        if value && words.len() > 1 && w_is_value(&words[0]) {
                            words.remove(0);
                        }
                    } else if program == "timeout" && w.starts_with(|c: char| c.is_ascii_digit())
                        || program == "start" && w.is_empty()
                    {
                        words.remove(0);
                    } else {
                        break;
                    }
                }
            }
            "bash" | "sh" | "zsh" | "dash" | "pwsh" | "powershell" | "cmd" | "wsl" | "eval" | "iex" | "invoke-expression"
                if depth < 5 =>
            {
                let run = |w: &String| matches!(w.to_lowercase().as_str(), "-c" | "-lc" | "-ic" | "-command" | "/c" | "/k" | "//c");
                let from = words.iter().position(run).map_or_else(
                    || 1 + words[1..].iter().take_while(|w| w.starts_with('-')).count(), |i| i + 1);
                let inner = words[from.min(words.len())..].join(" ");
                let mut all = vec![Cmd { program, args: words[1..].to_vec() }];
                for bash in [true, false] {
                    for c in commands(&inner, bash, depth + 1).0 {
                        // Read twice, but it runs once.
                        if bash || !all.contains(&c) {
                            all.push(c);
                        }
                    }
                }
                return all;
            }
            _ => {
                words.remove(0);
                let mut all = Vec::new();
                if let Some(i) = words.iter().position(|w| matches!(w.as_str(), "-exec" | "-execdir" | "-ok")) {
                    all.extend(programs(&words[i + 1..].join(" "), depth + 1));
                }
                all.push(Cmd { program, args: words });
                return all;
            }
        }
    }
    Vec::new()
}

fn w_is_value(word: &str) -> bool {
    !word.starts_with('-')
}

/// The git subcommand with its arguments, after options such as `-C folder`.
pub fn git(cmd: &Cmd) -> Option<(&str, &[String])> {
    if cmd.program != "git" {
        return None;
    }
    let mut i = 0;
    while let Some(arg) = cmd.args.get(i) {
        if !arg.starts_with('-') {
            return Some((arg.as_str(), &cmd.args[i + 1..]));
        }
        i += if matches!(arg.as_str(), "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--config-env" | "--attr-source") { 2 } else { 1 };
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Publish {
    /// `plain` when it only sends the current branch, with nothing forced or skipped.
    Push { plain: bool },
    /// Logs in to these computers or copies files to or from them.
    Remote(Vec<String>),
    /// A tag, a release, a package, a deployment or a change on GitHub.
    Release,
}

/// The programs `publishes` knows, apart from Git. Anton puts its own version of each one in front
/// of the real one for every agent. Python is known but not here: it runs all the time, and a
/// program between it and what started it would do more harm than `python -m twine` is worth.
pub const PUBLISHERS: &[&str] = &[
    "gh", "cargo", "npm", "npx", "pnpm", "pnpx", "yarn", "bun", "bunx", "docker", "podman", "twine", "poetry", "uv", "uvx", "pipx", "hatch",
    "flit", "gem", "dotnet", "nuget", "mvn", "gradle", "helm", "vercel", "netlify", "wrangler", "firebase", "fly", "flyctl",
    "railway", "surge", "eas", "serverless", "sls", "terraform", "pulumi", "ssh", "scp", "sftp", "rsync",
];

/// The arguments that are not options, without the values of the options in `with_value`.
fn plain_args<'a>(args: &'a [String], with_value: &[&str]) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(a) = args.get(i) {
        if with_value.contains(&a.as_str()) {
            i += 1;
        } else if !a.starts_with('-') {
            out.push(a.as_str());
        }
        i += 1;
    }
    out
}

/// What the command makes public or changes on a server. `branch` is the one the agent works on.
pub fn publishes(cmd: &Cmd, branch: Option<&str>) -> Option<Publish> {
    if let Some((sub, rest)) = git(cmd) {
        let first = rest.first().map(String::as_str).unwrap_or("");
        return match sub {
            "push" if rest.iter().any(|a| a == "--dry-run" || a == "-n") => None,
            "push" => {
                let refs: Vec<&str> = rest.iter().filter(|a| !a.starts_with('-')).skip(1).map(String::as_str).collect();
                let flags = rest.iter().filter(|a| a.starts_with('-'))
                    .all(|a| matches!(a.as_str(), "-u" | "--set-upstream" | "-q" | "--quiet" | "-v" | "--verbose" | "--progress" | "--porcelain"));
                let own = match refs[..] {
                    [] | ["HEAD"] => true,
                    [name] => branch.is_some_and(|b| b == name || name.strip_prefix("refs/heads/") == Some(b)),
                    _ => false,
                };
                Some(Publish::Push { plain: cmd.args.first().is_some_and(|a| a == "push") && flags && own })
            }
            "send-pack" => Some(Publish::Push { plain: false }),
            "subtree" | "lfs" if first == "push" => Some(Publish::Push { plain: false }),
            "tag" if rest.is_empty() || matches!(first, "-l" | "--list" | "-n" | "-v" | "--verify" | "--contains" | "--no-contains"
                | "--merged" | "--no-merged" | "--points-at") || first.starts_with("--sort") || first.starts_with("--format") => None,
            "tag" => Some(Publish::Release),
            _ => None,
        };
    }
    if matches!(cmd.program.as_str(), "ssh" | "scp" | "sftp" | "rsync") {
        let hosts = remote_hosts(cmd);
        return (!hosts.is_empty()).then_some(Publish::Remote(hosts));
    }
    let args = plain_args(&cmd.args, &[]);
    let first = args.first().copied().unwrap_or("");
    let second = args.get(1).copied().unwrap_or("");
    // Only as an option of its own: in `-b --help` it is the value of `-b`.
    let alone = |a: &str| !a.starts_with('-') || a.starts_with("--") && (a.contains('=') || a.starts_with("--no-")) || SWITCHES.contains(&a);
    // npm reads `--dry-run false` as no.
    let flag = |name: &str| (0..cmd.args.len()).any(|i| cmd.args[i] == name && (i == 0 || alone(&cmd.args[i - 1]))
        && cmd.args.get(i + 1).is_none_or(|next| !matches!(next.to_lowercase().as_str(), "false" | "0" | "no" | "null")));
    let tries = first == "publish" || first == "deploy" && cmd.program == "wrangler";
    if !args.iter().any(|a| matches!(*a, "run" | "run-script" | "exec" | "x" | "dlx")) && !cmd.args.iter().any(|a| a == "--")
        && (flag("--help") || tries && flag("--dry-run"))
    {
        return None;
    }
    let has = |word: &str| args.contains(&word);
    let release = match cmd.program.as_str() {
        "gh" => github(&cmd.args),
        "cargo" => {
            // `cargo +nightly publish`
            let verbs: Vec<&str> = plain_args(&cmd.args, &["-Z", "-C", "--config", "--color", "--manifest-path"]).into_iter().filter(|a| !a.starts_with('+')).collect();
            matches!(verbs.first(), Some(&("publish" | "yank" | "owner" | "release")))
        }
        "npm" | "pnpm" | "yarn" | "bun" => return package(cmd, branch),
        // `npx wrangler deploy` is `wrangler deploy`.
        "npx" | "pnpx" | "bunx" | "uvx" => return started(&cmd.args, branch),
        "python" | "python3" | "py" => match cmd.args.iter().position(|a| a == "-m") {
            Some(i) => return started(&cmd.args[i + 1..], branch),
            None => false,
        },
        "docker" | "podman" => cmd.args.iter().any(|a| a == "--push" || a.starts_with("--push=")) || first == "push"
            || matches!(first, "image" | "manifest" | "compose" | "buildx" | "plugin") && args.iter().take(4).any(|a| *a == "push"),
        "twine" => first == "upload",
        "poetry" | "uv" | "hatch" | "flit" | "pipx" => match cmd.args.iter().position(|a| a == "run") {
            // `uv run --with twine twine upload`: the options differ, so look for a known program.
            Some(run) => {
                let rest = &cmd.args[run + 1..];
                return strictest((0..rest.len()).filter(|i| known(&name(&rest[*i]))).filter_map(|i| started(&rest[i..], branch)));
            }
            None => first == "publish",
        },
        "gem" => matches!(first, "push" | "yank" | "owner"),
        "dotnet" => first == "nuget" && matches!(second, "push" | "delete"),
        "nuget" => matches!(first, "push" | "delete"),
        "mvn" => has("deploy") || args.iter().any(|a| a.starts_with("release:")),
        "gradle" | "gradlew" => args.iter().any(|a| a.rsplit(':').next().is_some_and(|a| a.starts_with("publish") && !a.contains("ToMavenLocal"))),
        "helm" => first == "push",
        // Without a word it deploys.
        "vercel" => !matches!(first, "dev" | "build" | "link" | "login" | "logout" | "whoami" | "ls" | "list" | "inspect" | "logs"
            | "pull" | "help" | "switch" | "teams" | "init" | "telemetry") && !matches!(second, "ls" | "list" | "inspect" | "pull") && !cmd.args.iter().any(|a| matches!(a.as_str(), "-v" | "--version" | "-h")),
        "netlify" => matches!(first, "deploy" | "env:set" | "env:unset" | "sites:create" | "sites:delete"),
        "wrangler" => matches!(first, "deploy" | "publish" | "delete" | "rollback" | "triggers")
            || matches!(first, "secret" | "versions") && !matches!(second, "" | "list" | "view")
            || first == "pages" && args.iter().any(|a| matches!(*a, "deploy" | "publish" | "delete" | "create")),
        "firebase" => first == "deploy" || first.ends_with(":deploy") || first == "hosting:disable",
        "fly" | "flyctl" => matches!(first, "deploy" | "launch" | "destroy") || first == "secrets" && second != "list",
        "railway" => matches!(first, "up" | "deploy" | "redeploy" | "down"),
        "surge" => !matches!(first, "list" | "login" | "logout" | "whoami" | "token"),
        "eas" => matches!(first, "submit" | "update" | "deploy") || cmd.args.iter().any(|a| a.starts_with("--auto-submit")),
        "serverless" | "sls" => matches!(first, "deploy" | "remove" | "rollback"),
        "terraform" => matches!(first, "apply" | "destroy"),
        "pulumi" => matches!(first, "up" | "update" | "destroy"),
        // The project's own scripts.
        program => script(program),
    };
    release.then_some(Publish::Release)
}

/// Options without a value, so that what comes after them is an option of its own.
const SWITCHES: &[&str] = &[
    "--allow-dirty", "--all", "--all-features", "--force", "--frozen", "--ignore-scripts", "--json", "--locked", "--minify", "--offline",
    "--provenance", "--quiet", "--recursive", "--verbose", "--workspace", "--yes", "-q", "-r", "-v", "-y",
];

fn known(name: &str) -> bool {
    PUBLISHERS.contains(&name) || matches!(name, "python" | "python3" | "py")
}

/// Whether a script's name says that it publishes.
fn script(name: &str) -> bool {
    ["deploy", "release", "publish"].iter().any(|word| name.to_lowercase().starts_with(word))
}

/// The same for a script in package.json, such as `pages:deploy`. `build:release` only builds.
fn own_script(name: &str) -> bool {
    script(name) || name.to_lowercase().split([':', '-', '_', '.']).any(|part| matches!(part, "deploy" | "publish"))
}

/// The script in package.json that npm and the programs like it are asked to run.
pub struct Script<'a> {
    /// More than one when the options can be read in two ways.
    pub names: Vec<&'a str>,
    pub folder: Option<&'a str>,
    /// In other packages of the project.
    pub elsewhere: bool,
}

pub fn package_script(cmd: &Cmd) -> Option<Script<'_>> {
    if !matches!(cmd.program.as_str(), "npm" | "pnpm" | "yarn" | "bun") {
        return None;
    }
    const FOLDER: &[&str] = &["--prefix", "-C", "--dir", "--cwd"];
    const ELSEWHERE: &[&str] = &["-w", "--workspace", "--workspaces", "-ws", "--filter", "-F", "-r", "--recursive", "workspace", "workspaces"];
    let mut names: Vec<&str> = [plain_args(&cmd.args, WITH_VALUE), plain_args(&cmd.args, &[])].into_iter().filter_map(|args| {
        let args = match args.first() {
            Some(&"workspace") => args.get(2..)?,
            Some(&"workspaces") => &args[if args.get(1) == Some(&"foreach") { 2 } else { 1 }..],
            _ => &args[..],
        };
        match *args.first()? {
            "run" | "run-script" | "rum" | "urn" => args.get(1).copied(),
            name => Some(name),
        }
    }).collect();
    names.dedup();
    let folder = cmd.args.iter().enumerate().find_map(|(i, a)| match a.split_once('=') {
        Some((option, folder)) => FOLDER.contains(&option).then_some(folder),
        None => FOLDER.contains(&a.as_str()).then(|| cmd.args.get(i + 1).map(String::as_str)).flatten(),
    });
    let elsewhere = cmd.args.iter().take_while(|a| *a != "--").any(|a| ELSEWHERE.contains(&a.split('=').next().unwrap_or(a)));
    Some(Script { names, folder, elsewhere })
}

/// The options of npm and the programs like it that take the next word.
const WITH_VALUE: &[&str] = &["--prefix", "-C", "--dir", "--cwd", "--filter", "-F", "-w", "--workspace", "--config", "--registry", "--tag", "--otp",
    "--include", "--exclude", "--from"];

/// The options of npx, uvx and pipx that take the next word.
const TAKES: &[&str] = &["-p", "--package", "--python", "--from", "--with", "--with-editable", "--with-requirements", "--spec", "--extra", "--group",
    "--project", "--directory", "--index-url", "--index", "--env-file"];

/// A command written as the arguments of another program, such as `npx`.
fn started(args: &[String], branch: Option<&str>) -> Option<Publish> {
    let mut i = 0;
    while let Some(a) = args.get(i).filter(|a| a.starts_with('-')) {
        i += if TAKES.contains(&a.as_str()) { 2 } else { 1 };
        if matches!(a.as_str(), "-c" | "--call") {
            return args.get(i).and_then(|line| strictest(commands(line, true, 1).0.iter().filter_map(|c| publishes(c, branch))));
        }
    }
    // `wrangler@4` is `wrangler`.
    let program = args.get(i)?;
    let program = program.char_indices().skip(1).find(|(_, c)| *c == '@').map_or(program.as_str(), |(at, _)| &program[..at]);
    // Some packages have another name than their program.
    let program = match program.to_lowercase().as_str() {
        "firebase-tools" => "firebase".into(),
        "netlify-cli" => "netlify".into(),
        "eas-cli" => "eas".into(),
        "@railway/cli" => "railway".into(),
        "@cloudflare/wrangler" => "wrangler".into(),
        _ => name(program),
    };
    let rest = &args[i + 1..];
    // The first word can belong to an option that is not known here.
    let value = i > 0 && args[i - 1].starts_with('-') && !args[i - 1].contains('=') && !SWITCHES.contains(&args[i - 1].as_str());
    let next = if value && rest.first().is_some_and(|a| !a.starts_with('-')) { started(rest, branch) } else { None };
    let this = match program.as_str() {
        "gh-pages" | "semantic-release" | "release-it" | "np" => Some(Publish::Release),
        "lerna" | "changeset" | "nx" => rest.iter().any(|a| script(a)).then_some(Publish::Release),
        name if known(name) => publishes(&Cmd { program: name.to_owned(), args: rest.to_vec() }, branch),
        // A package can be called anything, and many tools of an agent start this way.
        _ => None,
    };
    strictest([this, next].into_iter().flatten())
}

/// npm and the programs that work like it.
fn package(cmd: &Cmd, branch: Option<&str>) -> Option<Publish> {
    // `-w` takes a value in npm but not in pnpm, so both ways to read the options count.
    strictest([plain_args(&cmd.args, WITH_VALUE), plain_args(&cmd.args, &[])].into_iter().filter_map(|args| {
        let (first, second) = (args.first().copied().unwrap_or(""), args.get(1).copied().unwrap_or(""));
        let release = match first {
            "owner" | "access" => !matches!(second, "" | "ls" | "list" | "get"),
            "publish" | "unpublish" | "deprecate" | "stage" => true,
            "dist-tag" | "dist-tags" => !matches!(second, "" | "ls" | "list"),
            "run" | "run-script" | "rum" | "urn" => own_script(second),
            "exec" | "x" | "dlx" => {
                let at = cmd.args.iter().position(|a| a == first)?;
                return started(&cmd.args[at + 1..], branch);
            }
            // `yarn npm publish` and `yarn workspace web publish`
            "npm" | "workspace" | "workspaces" => args[1..].iter().any(|a| script(a)),
            _ => cmd.program != "npm" && own_script(first),
        };
        release.then_some(Publish::Release)
    }))
}

/// GitHub's own program: everything that others see or that changes a repository, apart from
/// opening an issue or a pull request and writing in one.
fn github(args: &[String]) -> bool {
    let words = plain_args(args, &["-R", "--repo", "--hostname"]);
    let (group, action) = (words.first().copied().unwrap_or(""), words.get(1).copied().unwrap_or(""));
    let reads = matches!(action, "" | "list" | "ls" | "view" | "status" | "get" | "help");
    match group {
        "api" => github_api(&args[args.iter().position(|a| a == "api").map_or(0, |i| i + 1)..]),
        "release" => !reads && !matches!(action, "download" | "verify" | "verify-asset"),
        "pr" => matches!(action, "merge" | "close" | "reopen" | "lock" | "unlock")
            || action == "review" && args.iter().any(|a| a == "--approve" || a == "-a"),
        "issue" => matches!(action, "close" | "delete" | "transfer" | "lock" | "unlock" | "pin" | "unpin" | "reopen"),
        "repo" => !reads && !matches!(action, "clone" | "set-default" | "gitignore" | "license"),
        "secret" | "variable" | "workflow" | "ssh-key" | "gpg-key" | "org" | "ruleset" | "discussion" => !reads && action != "check",
        "gist" => !reads && action != "clone",
        "run" => matches!(action, "rerun" | "delete"),
        "label" | "cache" | "project" => action.contains("delete"),
        "codespace" | "cs" => matches!(action, "create" | "delete" | "ssh" | "cp"),
        "" | "alias" | "attestation" | "auth" | "browse" | "co" | "completion" | "config" | "copilot" | "extension" | "extensions" | "ext"
        | "help" | "licenses" | "preview" | "search" | "skill" | "status" | "version" | "agent-task" | "accessibility" | "a11y" => false,
        // An alias or an extension can do anything.
        _ => true,
    }
}

/// `gh api` changes something unless it only reads.
fn github_api(args: &[String]) -> bool {
    let (mut method, mut fields, mut graphql, mut changes) = (None::<String>, false, false, false);
    let mut i = 0;
    while let Some(a) = args.get(i) {
        i += 1;
        let (flag, mut value) = match a.split_once('=') {
            Some((flag, value)) if a.starts_with("--") => (flag, Some(value)),
            // `-XPOST`
            _ if a.starts_with('-') && !a.starts_with("--") && a.len() > 2 && a.is_char_boundary(2) => (&a[..2], Some(a[2..].trim_start_matches('='))),
            _ => (a.as_str(), None),
        };
        if value.is_none() && matches!(flag, "-X" | "--method" | "-f" | "--raw-field" | "-F" | "--field" | "--input" | "-H" | "--header"
            | "-q" | "--jq" | "-t" | "--template" | "-p" | "--preview" | "--cache" | "--hostname") {
            value = args.get(i).map(String::as_str);
            i += 1;
        }
        let value = value.unwrap_or("");
        match flag {
            "-X" | "--method" => method = Some(value.to_uppercase()),
            "-f" | "--raw-field" | "-F" | "--field" | "--input" => {
                fields = true;
                // A question to GraphQL reads unless it says mutation, or is in a file that nobody sees here.
                changes |= flag == "--input" || value.to_lowercase().contains("mutation") || value.starts_with("query=@") || value.starts_with("query=$");
            }
            _ if !flag.starts_with('-') => graphql |= flag.trim_matches('/') == "graphql",
            _ => {}
        }
    }
    if graphql {
        return changes;
    }
    match method.as_deref() {
        Some(method) => !matches!(method, "GET" | "HEAD"),
        None => fields,
    }
}

/// What a yes to the command covers when it runs: the program and its first words, or the computers
/// it reaches. A push is only `git`, because the hook does not see the command.
pub fn covers(cmd: &Cmd) -> Vec<String> {
    let mut words = vec![cmd.program.clone()];
    match cmd.program.as_str() {
        "git" => {}
        "ssh" | "scp" | "sftp" | "rsync" => words.extend(remote_hosts(cmd)),
        _ => words.extend(plain_args(&cmd.args, &[]).into_iter().take_while(|w| !w.contains(['<', '>'])).take(3).map(str::to_owned)),
    }
    words
}

/// Whether a program that starts as `now` is the one the owner said yes to. The shell has filled in
/// variables, patterns and folders by then, so a word with one of those ends the comparison.
pub fn is_covered(yes: &[String], now: &[String]) -> bool {
    for (i, word) in yes.iter().enumerate() {
        if word.contains(['$', '%', '`', '*', '?', '[', '{', '~']) || word.starts_with('/') {
            return true;
        }
        if now.get(i) != Some(word) {
            return false;
        }
    }
    yes.len() == now.len()
}

/// The computers that `ssh`, `scp`, `sftp` or `rsync` reaches, with the user when one is given.
/// Git's own use of ssh is left out: a push has its own question.
fn remote_hosts(cmd: &Cmd) -> Vec<String> {
    let host = |text: &str| {
        let text = text.split_once("://").map_or(text, |(_, rest)| rest);
        text.split('/').next().unwrap_or(text).to_lowercase()
    };
    const SSH: &[&str] = &["-b", "-B", "-c", "-D", "-E", "-e", "-F", "-I", "-i", "-J", "-L", "-l", "-m", "-O", "-o", "-P", "-p", "-Q", "-R", "-S", "-W", "-w"];
    // What follows the computer's name is a command there, with options of its own.
    let mut options = &cmd.args[..];
    if cmd.program == "ssh" {
        let (mut i, mut names) = (0, 0);
        while let Some(a) = cmd.args.get(i) {
            names += usize::from(!a.starts_with('-'));
            if names == 2 {
                options = &cmd.args[..i];
                break;
            }
            i += if SSH.contains(&a.as_str()) { 2 } else { 1 };
        }
    }
    // The value of a short option, written `-l root` or `-lroot`.
    let value = |name: &str| {
        let at = options.iter().position(|a| a.starts_with(name) && !a.starts_with("--"))?;
        if options[at].len() > name.len() { Some(options[at][name.len()..].to_owned()) } else { options.get(at + 1).cloned() }
    };
    let mut hosts = Vec::new();
    if cmd.program == "ssh" || cmd.program == "sftp" {
        let args = plain_args(&cmd.args, SSH);
        let Some(first) = args.first() else { return hosts };
        let remote = args[1..].join(" ");
        let git = ["git-upload-pack ", "git-receive-pack ", "git-upload-archive ", "git-lfs-authenticate ", "git-lfs-transfer "].iter().any(|g| remote.starts_with(g))
            && !remote.contains([';', '|', '&', '$', '`', '\n', '<', '>'])
            // `ssh -T git@github.com` only says who is signed in.
            || args.len() == 1 && ["git@github.com", "git@ssh.github.com", "git@gitlab.com", "git@bitbucket.org", "git@codeberg.org"].contains(&host(first).as_str());
        if !git {
            let name = host(first);
            // `ssh://host:22` and `sftp host:folder`
            let name = name.split(':').next().unwrap_or(&name).to_owned();
            hosts.push(match value("-l").filter(|_| cmd.program == "ssh" && !name.contains('@')) {
                Some(user) => format!("{}@{name}", user.to_lowercase()),
                None => name,
            });
        }
    } else {
        const SCP: &[&str] = &["-c", "-D", "-F", "-i", "-J", "-l", "-o", "-P", "-S", "-X"];
        const RSYNC: &[&str] = &["-B", "-e", "-f", "-M", "-T", "--rsh", "--exclude", "--include", "--exclude-from", "--include-from", "--files-from", "--filter"];
        for a in plain_args(&cmd.args, if cmd.program == "rsync" { RSYNC } else { SCP }) {
            let far = a.split_once(':').filter(|(host, _)| host.len() > 1 && !host.contains(['/', '\\']) || a.contains("://"));
            if let Some((name, _)) = far {
                let name = if a.contains("://") { host(a) } else { host(name) };
                hosts.push(name.split(':').next().unwrap_or(&name).to_owned());
            }
        }
    }
    // Another computer on the way counts too.
    if cmd.program != "rsync" {
        let on_the_way = options.iter().enumerate().filter_map(|(i, a)| match a.strip_prefix("-J")? {
            "" => options.get(i + 1).map(String::as_str),
            joined => Some(joined),
        });
        hosts.extend(on_the_way.flat_map(|hosts| hosts.split(',')).map(host).map(|h| h.split(':').next().unwrap_or("").to_owned()));
    }
    // These can turn an allowed name into another computer or another user.
    if cmd.program != "rsync" && !hosts.is_empty() {
        let changed = |a: &str| ["user=", "user ", "hostname", "proxy"].iter().any(|w| a.to_lowercase().trim_start_matches("-o").trim_start().starts_with(w));
        if value("-F").is_some() || options.iter().enumerate().any(|(i, a)| (a.starts_with("-o") || i > 0 && options[i - 1] == "-o") && changed(a)) {
            hosts.push("(options)".into());
        }
    }
    hosts.sort();
    hosts.dedup();
    hosts
}

/// The one that needs the most from the owner. Several computers count together.
pub fn strictest(all: impl IntoIterator<Item = Publish>) -> Option<Publish> {
    all.into_iter().reduce(|a, b| match (a, b) {
        (Publish::Release, _) | (_, Publish::Release) => Publish::Release,
        (p @ Publish::Push { plain: false }, _) | (_, p @ Publish::Push { plain: false }) => p,
        (Publish::Remote(mut a), Publish::Remote(b)) => {
            a.extend(b);
            a.sort();
            a.dedup();
            Publish::Remote(a)
        }
        // Each of them can be allowed on its own, but together nobody has looked at them.
        (Publish::Remote(_), Publish::Push { .. }) | (Publish::Push { .. }, Publish::Remote(_)) => Publish::Release,
        (a, _) => a,
    })
}

/// Whether a push rewrites or removes `main` or `master`.
pub fn overwrites_main(cmd: &Cmd) -> bool {
    let Some(("push" | "send-pack", rest)) = git(cmd) else { return false };
    let short = |a: &str, c: char| a.starts_with('-') && !a.starts_with("--") && a.contains(c);
    let forced = rest.iter().any(|a| a.starts_with("--force") || a == "--delete" || a == "--mirror" || short(a, 'f') || short(a, 'd'));
    rest.iter().filter(|a| !a.starts_with('-')).skip(1).any(|spec| {
        let target = spec.trim_start_matches('+').rsplit(':').next().unwrap_or("");
        matches!(target.trim_start_matches("refs/heads/"), "main" | "master") && (forced || spec.starts_with(['+', ':']))
    })
}

/// Whether a command only shows things, however it is read. A program that is not known here counts
/// as one that changes something.
pub fn only_reads(text: &str) -> bool {
    // Git starts the programs that these name.
    if ["GIT_", "PAGER="].iter().any(|name| text.contains(name)) {
        return false;
    }
    let text = without_hidden_output(text);
    !writes_a_file(&text, true) && !writes_a_file(&text, false) && readings(&text).iter().flatten().all(reads)
}

/// Whether a `>` stands outside quotes. Unclear quotes count as if it does.
fn writes_a_file(text: &str, bash: bool) -> bool {
    if !text.contains('>') {
        return false;
    }
    let (mut plain, mut quoted, mut quote) = (String::new(), String::new(), None);
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if bash && c == '\\' && quote != Some('\'') {
            chars.next();
            continue;
        }
        match quote {
            Some(q) if c == q => {
                // A substitution runs inside double quotes.
                if q == '"' && (quoted.contains("$(") || quoted.contains('`')) {
                    plain.push_str(&quoted);
                }
                quoted.clear();
                quote = None;
            }
            Some(_) => quoted.push(c),
            None if matches!(c, '"' | '\'') => quote = Some(c),
            None => plain.push(c),
        }
    }
    quote.is_some() || plain.contains('>')
}

/// The text without what only hides or joins messages. That writes no file.
pub fn without_hidden_output(text: &str) -> String {
    const NOWHERE: &[&str] = &["2>&1", ">&2", "&>/dev/null", "2>/dev/null", "2> /dev/null", "2>$null", "2> $null",
        ">>/dev/null", ">> /dev/null", ">/dev/null", "> /dev/null"];
    NOWHERE.iter().fold(text.to_owned(), |text, end| text.replace(end, " "))
}

/// Whether one program of a line can change a file.
pub fn changes(cmd: &Cmd) -> bool {
    let searches = matches!(cmd.program.as_str(), "rg" | "grep" | "egrep" | "fgrep" | "findstr" | "select-string" | "sls" | "echo" | "printf");
    !reads(cmd) || cmd.args.iter().any(|a| if searches { a.trim_start_matches(|c: char| c.is_ascii_digit()).starts_with('>') } else { a.contains('>') })
}

fn reads(cmd: &Cmd) -> bool {
    let has = |starts: &[&str]| cmd.args.iter().any(|a| starts.iter().any(|s| a.to_lowercase().starts_with(s)));
    match cmd.program.as_str() {
        "cd" | "chdir" | "pushd" | "popd" | "set-location" | "sl" | "push-location" | "pop-location" | "pwd" | "get-location"
        | "ls" | "dir" | "get-childitem" | "gci" | "cat" | "type" | "get-content" | "gc" | "head" | "tail" | "wc" | "grep" | "egrep" | "fgrep" | "findstr"
        | "select-string" | "sls" | "stat" | "file" | "diff" | "cmp" | "cut" | "tr" | "echo" | "printf" | "write-output" | "write-host"
        | "test" | "[" | "[[" | "test-path" | "get-item" | "gi" | "resolve-path" | "get-filehash" | "sha256sum" | "md5sum" | "du" | "jq"
        | "basename" | "dirname" | "realpath" | "readlink" | "true" | "select-object" | "select" | "measure-object" | "sort-object"
        | "format-table" | "ft" | "format-list" | "fl" | "out-string" | "for" | "done" | "fi" | "}" => true,
        "rg" => !has(&["--pre"]),
        "find" => !has(&["-delete", "-exec", "-ok", "-fprint", "-fls"]),
        "sort" => !cmd.args.iter().any(|a| a.starts_with("--o") || a.starts_with('-') && !a.starts_with("--") && a.contains('o')),
        // A second name is the file it writes to.
        "uniq" => cmd.args.iter().filter(|a| !a.starts_with('-')).count() < 2,
        // Only lines picked by number. Other scripts can write.
        "sed" => cmd.args.first().is_some_and(|a| a == "-n") && !has(&["-i", "--in-place", "-e", "-f", "--expression", "--file"])
            && cmd.args.get(1).is_some_and(|script| script.chars().all(|c| c.is_ascii_digit() || matches!(c, ',' | '$' | 'p' | ';' | ' '))),
        // `-c` can name a program to run.
        "git" if !cmd.args.iter().any(|a| a == "-c" || a.starts_with("-O")) && !has(&["--config-env", "--output", "--open-files", "--exec-path"]) => {
            let Some((sub, args)) = git(cmd) else { return true };
            let first = args.first().map(String::as_str);
            match sub {
                "status" | "log" | "diff" | "show" | "ls-files" | "ls-tree" | "rev-parse" | "rev-list" | "cat-file" | "blame" | "shortlog"
                | "describe" | "grep" | "merge-base" | "for-each-ref" | "show-ref" | "name-rev" | "diff-tree" => true,
                "worktree" => first == Some("list"),
                "stash" => matches!(first, Some("list" | "show")),
                "remote" => args.iter().all(|a| a == "-v"),
                "branch" => args.iter().all(|a| matches!(a.as_str(), "-a" | "-r" | "-v" | "-vv" | "--all" | "--remotes" | "--list" | "--show-current" | "--merged" | "--no-merged")),
                _ => false,
            }
        }
        _ => false,
    }
}

/// The targets of a command that deletes folders with everything in them.
pub fn recursive_delete(cmd: &Cmd) -> Option<Vec<&str>> {
    if !matches!(cmd.program.as_str(), "rm" | "remove-item" | "ri" | "del" | "erase" | "rd" | "rmdir") {
        return None;
    }
    let flag = |a: &str| {
        let l = a.to_lowercase();
        l == "--recursive" || l == "/s" || l == "//s" || (l.len() > 1 && "-recurse".starts_with(&l))
            || cmd.program == "rm" && l.starts_with('-') && !l.starts_with("--") && l.contains('r') && l.len() <= 5
    };
    if !cmd.args.iter().any(|a| flag(a)) {
        return None;
    }
    let mut targets = Vec::new();
    let mut skip = false;
    for a in &cmd.args {
        if std::mem::take(&mut skip) || a.starts_with('-') {
            continue;
        }
        if a.contains('>') {
            skip = a.ends_with('>');
            continue;
        }
        // Windows switches such as `/q`, also written `//q` in Git Bash.
        if a.trim_start_matches('/').len() == 1 && a.starts_with('/') && cmd.program != "rm" {
            continue;
        }
        targets.extend(a.split(',').filter(|t| !t.is_empty() && *t != "}"));
    }
    Some(targets)
}

/// The folders where a command throws away files or unsaved work in another way than by deleting a
/// folder. `from` is every folder it may stand in.
pub fn discards(cmd: &Cmd, from: &[Option<PathBuf>]) -> Option<Vec<String>> {
    let lower: Vec<_> = cmd.args.iter().map(|a| a.to_lowercase()).collect();
    let has = |names: &[&str]| lower.iter().any(|a| names.contains(&a.as_str()));
    match cmd.program.as_str() {
        "find" if has(&["-delete"]) => {
            let places: Vec<_> = cmd.args.iter().take_while(|a| !a.starts_with(['-', '(', '!', '\\'])).cloned().collect();
            Some(if places.is_empty() { vec![".".into()] } else { places })
        }
        "robocopy" if lower.iter().any(|a| matches!(a.trim_start_matches('/'), "mir" | "purge")) => Some(vec![cmd.args.get(1).cloned().unwrap_or_default()]),
        // A copy to another computer is asked about as such.
        "rsync" if lower.iter().any(|a| a.starts_with("--del")) =>
            cmd.args.iter().take_while(|a| !a.contains('>')).filter(|a| !a.starts_with('-')).last().filter(|to| !to.get(2..).is_some_and(|rest| rest.contains(':'))).map(|to| vec![to.clone()]),
        "git" => {
            let (sub, args) = git(cmd)?;
            let mut at = String::from(".");
            for (i, option) in cmd.args[..cmd.args.len() - args.len() - 1].iter().enumerate() {
                let folder = match option.as_str() {
                    "-C" | "--work-tree" => cmd.args.get(i + 1).map(String::as_str).unwrap_or(""),
                    other => match other.strip_prefix("--work-tree=") { Some(folder) => folder, None => continue },
                };
                // A second `-C` counts from the first.
                at = if at == "." || resolve(Path::new(""), folder).is_some_and(|p| p.is_absolute()) { folder.into() } else { format!("{at}/{folder}") };
            }
            let has = |names: &[&str]| args.iter().any(|a| names.contains(&a.as_str()));
            let forced = args.iter().any(|a| a == "--force" || a.starts_with('-') && !a.starts_with("--") && a.contains('f'));
            // `2>` and what follows it is not for Git.
            let own = args.iter().position(|a| a.contains('>')).unwrap_or(args.len());
            let plain = plain_args(&args[..own], &["-b", "-B", "--orphan", "-s", "--source"]);
            let loses = match sub {
                "clean" => !args.iter().any(|a| a == "--dry-run" || a.starts_with('-') && !a.starts_with("--") && a.contains('n')),
                "reset" => has(&["--hard"]),
                "restore" => !has(&["--staged", "-S"]) || has(&["--worktree", "-W"]),
                "switch" => forced || has(&["--discard-changes"]),
                // `git checkout name` changes branch, unless it is the name of a file.
                "checkout" => forced || has(&["--", "."]) || !has(&["-b", "-B", "--orphan", "-t", "--track"]) && (plain.len() > 1
                    || plain.first().is_some_and(|name| from.iter().flatten().any(|f| resolve(f, &format!("{at}/{name}")).is_some_and(|p| p.exists())))),
                // Without force, Git itself refuses when something is not saved.
                "worktree" if forced && plain.first() == Some(&"remove") =>
                    return Some(plain[1..].iter().map(|to| if at == "." || Path::new(to).is_absolute() || to.starts_with('/') { to.to_string() } else { format!("{at}/{to}") }).collect()),
                _ => false,
            };
            loses.then(|| vec![at])
        }
        _ => None,
    }
}

/// `path` as seen from `base`, without touching the disk. None when it holds a variable or a pattern.
pub fn resolve(base: &Path, path: &str) -> Option<PathBuf> {
    if path.is_empty() || path.starts_with('~') || path.contains(['$', '%', '`', '{', '}', '*', '?', '[', '<', '\0']) {
        return None;
    }
    let mut path = path.replace('/', "\\");
    let drive = path.strip_prefix('\\').and_then(|p| {
        let mut c = p.chars();
        let d = c.next().filter(char::is_ascii_alphabetic)?;
        matches!(c.next(), None | Some('\\')).then(|| format!("{d}:\\{}", p[1..].trim_start_matches('\\')))
    });
    if cfg!(windows) {
        // Git Bash writes R:\ as /k/.
        path = drive.unwrap_or(path);
    } else {
        path = path.replace('\\', "/");
    }
    let mut out = PathBuf::new();
    for part in base.join(path).components() {
        match part {
            Component::ParentDir => {
                if !out.pop() {
                    return None;
                }
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    Some(out)
}

/// Whether `target` is `root` or below it, seen from every folder in `from`.
pub fn within(root: &Path, from: &[Option<PathBuf>], target: &str) -> bool {
    let same = |a: &Path, b: &Path| a.to_string_lossy().trim_end_matches(['/', '\\']).to_lowercase() == b.to_string_lossy().trim_end_matches(['/', '\\']).to_lowercase();
    from.iter().all(|folder| {
        folder.as_deref().and_then(|f| resolve(f, target)).zip(resolve(root, ".")).is_some_and(|(path, root)| same(&path, &root))
            || inside(root, std::slice::from_ref(folder), target)
    })
}

/// Whether deleting `target` only removes something below `root`, seen from every folder in `from`.
pub fn inside(root: &Path, from: &[Option<PathBuf>], target: &str) -> bool {
    // `dist/*` empties a folder below the root. `*` alone would empty the root itself.
    let target = target.strip_suffix("/*").or_else(|| target.strip_suffix("\\*")).unwrap_or(target);
    let lower = |p: &Path| p.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect::<Vec<_>>();
    let below = |root: &Path, path: &Path| {
        let (root, path) = (lower(root), lower(path));
        path.len() > root.len() && path.starts_with(&root) && !path[root.len()..].iter().any(|c| c.trim_end_matches([' ', '.']) == ".git")
    };
    !root.as_os_str().is_empty() && root.is_absolute() && from.iter().all(|folder| {
        let Some(path) = folder.as_deref().and_then(|folder| resolve(folder, target)) else { return false };
        if !below(root, &path) {
            return false;
        }
        // A link in the path can lead somewhere else.
        let Some(real) = path.ancestors().find_map(|p| std::fs::canonicalize(p).ok()) else { return true };
        std::fs::canonicalize(root).is_ok_and(|root| lower(&real).starts_with(&lower(&root)))
    })
}
