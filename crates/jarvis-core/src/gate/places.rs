//! Which part of Anton's own data a path leads to. `org::touches_data` reads the text of a command
//! and refuses a full path. This looks at the folders themselves, so that a link, a short name, `..`
//! or another spelling makes no difference, and it covers tools that write files without a command.
//!
//! A refusal stops an agent for good, and Claude Code keeps its folder from one command to the next
//! without telling Anton. So a path that is not written in full only counts when it leads to
//! something that is really there. It is a guard for ordinary commands and not a sandbox: a path that
//! a program puts together while it runs is not seen, and neither is a folder above Anton's data.

use super::command::{self, Cmd};
use serde_json::Value;
use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// What a command or a file tool may do with the places it names. The strictest one counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Answer {
    Fine,
    /// It changes something in another team's work folder, or may take a whole folder of Anton's.
    Ask,
    /// Anton's own files.
    Stop,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Place {
    /// The member's own folder, or a folder in Anton's data that agents share.
    Free,
    /// A folder that holds the work folders, or the data folder itself.
    Holder,
    /// Inside a work folder of this team.
    Team(String),
    /// What decides which questions the owner gets. It can be read.
    Gate,
    /// In the folder of an account, with the name of the folder there.
    Account(String),
    Data,
}

/// A path that a word stands for.
struct Target {
    path: PathBuf,
    /// The parts from the first one that a shell would fill in.
    pattern: Vec<String>,
    /// Written in full, so that it does not matter where the shell stands.
    full: bool,
}

/// How a command uses a path.
#[derive(Clone, Copy, Default)]
struct Use<'a> {
    cmd: Option<&'a Cmd>,
    full: bool,
    /// Where the files go, and not one of them.
    to: bool,
    /// The path ends with a name and not with `..`.
    by_name: bool,
    /// The path goes up.
    up: bool,
    /// The file itself is written or removed, and not only read by a command that writes elsewhere.
    written: bool,
    /// The names that `find` and others list go on to a program that opens the files.
    opened: bool,
}

/// Programs that remove or move the folder they are given.
const REMOVES: &[&str] = &["mv", "move", "move-item", "mi", "ren", "rename-item", "rni", "rm", "del", "erase", "rd", "rmdir", "remove-item", "ri", "unlink"];
/// Programs that copy, link or fill the folder they are given.
const TAKES: &[&str] = &[
    "cp", "copy", "copy-item", "cpi", "xcopy", "robocopy", "rsync", "scp", "tar", "zip", "7z", "compress-archive", "ln", "mklink", "docker", "podman",
    "new-item", "ni", "mkdir", "touch", "tee", "set-content", "add-content", "out-file",
];
/// Programs whose last argument is where the files go, unless a switch names it.
const TO_LAST: &[&str] = &["cp", "copy", "copy-item", "cpi", "xcopy", "robocopy", "rsync", "scp", "ln", "mv", "move", "move-item", "mi"];
const WRITES: &[&str] = &["tee", "set-content", "add-content", "clear-content", "out-file", "touch", "truncate", "new-item", "ni", "mkdir", "mklink", "git"];
const LISTS: &[&str] = &["find", "get-childitem", "gci"];
const SEARCHES: &[&str] = &["rg", "grep", "egrep", "fgrep", "findstr", "select-string", "sls"];

pub struct Places {
    data: PathBuf,
    root: PathBuf,
    team: String,
    /// The parts of the member's own folder below the data folder.
    own: Option<Vec<String>>,
    /// The name of the member's folder for temporary files.
    temp: Option<String>,
    /// The same folders come back many times in one command.
    real: RefCell<HashMap<PathBuf, PathBuf>>,
    /// Folders on another drive or share that have been compared with the data folder.
    compared: RefCell<HashMap<PathBuf, bool>>,
    below: RefCell<HashMap<PathBuf, Option<Vec<String>>>>,
}

impl Places {
    /// `root` is the member's own work folder and `data` Anton's data folder.
    pub fn new(data: &Path, team: &str, root: &Path) -> Places {
        let mut places = Places {
            data: data.to_owned(), root: root.to_owned(), team: team.to_lowercase(), own: None, temp: None, real: RefCell::default(), compared: RefCell::default(), below: RefCell::default(),
        };
        places.data = places.real(data);
        places.own = places.below(root).filter(|parts| !parts.is_empty());
        places
    }

    /// `member` is the id that the member's folder for temporary files is named after.
    pub fn with_temp(mut self, member: Option<String>) -> Places {
        self.temp = member.map(|id| id.to_lowercase());
        self
    }

    pub fn command(&self, text: &str) -> Answer {
        let text = command::without_hidden_output(text);
        let text = ["$(pwd)", "`pwd`", "$(git rev-parse --show-toplevel)"].iter().fold(text, |text, here| text.replace(here, "$PWD"));
        let vars = assigned(&text);
        let opened = ["-exec", "xargs", "get-content", "select-string", "copy-item", "| gc", "|gc", "while read", "cat $("].iter().any(|word| text.to_lowercase().contains(word));
        let only_reads = OnceCell::new();
        // A change anywhere in the line counts as one in another team's folder.
        let others = || if *only_reads.get_or_init(|| command::only_reads(&text)) { Answer::Fine } else { Answer::Ask };
        // Every folder the line may stand in: a `cd` can be in a shell of its own, or not run at all.
        let mut every = vec![self.root.clone()];
        let enter = |folders: &mut Vec<PathBuf>, folder: PathBuf| if !folders.contains(&folder) {
            if folders.len() > 11 {
                folders.remove(1);
            }
            folders.push(folder);
        };
        let mut worst = Answer::Fine;
        let mut done: HashMap<String, Vec<PathBuf>> = HashMap::new();
        let moves = |cmd: &&Cmd| super::moves_to(cmd).is_some();
        let in_order = command::in_order(&text);
        // What stands on the lines of an `if` or in a function may never run.
        let blocks = has_blocks(&text);
        for commands in &command::readings(&text) {
            let back = commands.iter().any(|cmd| matches!(cmd.program.as_str(), "popd" | "pop-location") || super::moves_to(cmd) == Some("-"));
            let certain = !back && !blocks && commands.iter().filter(moves).eq(in_order.iter().filter(moves));
            let mut folders = vec![self.root.clone()];
            for cmd in commands {
                // Bash and PowerShell mostly read a line alike, and a script can say the same thing many times.
                let same = format!("{certain} {cmd:?} {folders:?}");
                if let Some(then) = done.get(&same) {
                    folders.clone_from(then);
                    continue;
                }
                let to = super::moves_to(cmd);
                for i in 0..cmd.args.len() {
                    let words = match to { Some(to) if cmd.args[i] == to => vec![to.to_owned()], Some(_) => continue, None => words_in(cmd, i) };
                    let enters = to.is_some() || i > 0 && matches!(cmd.args[i - 1].as_str(), "-C" | "--directory" | "--prefix" | "--cwd")
                        && matches!(cmd.program.as_str(), "git" | "tar" | "make" | "ninja" | "npm" | "pnpm" | "yarn" | "bun" | "cargo" | "uv" | "just");
                    for word in words {
                        let shown = fill_in(&word, None, &vars);
                        let end = shown.trim_end_matches(['/', '\\', '.']);
                        let by_name = !end.is_empty() && !is_here(end) && !shown.trim_end_matches(['/', '\\']).ends_with("..");
                        let used = Use { cmd: Some(cmd), full: false, to: goes_to(cmd) == Some(i), by_name, up: shown.contains(".."), written: writes_to(cmd, i, &word), opened };
                        let mut entered = Vec::new();
                        for here in &folders {
                            for target in self.targets(Some(here), &word, &vars, false) {
                                for path in self.filled(&target) {
                                    worst = worst.max(self.weigh(&path, Use { full: target.full, ..used }, &others));
                                    if enters {
                                        entered.push(path);
                                    }
                                }
                            }
                        }
                        // A folder that the line itself makes is not there yet. Then only the last place counts, and
                        // only the first time, or a line with many of them would lead deeper and deeper.
                        if entered.iter().any(|path| path.exists()) {
                            entered.retain(|path| path.exists());
                        } else if entered.iter().any(|path| folders.contains(path)) {
                            entered.clear();
                        } else {
                            entered.drain(..entered.len().saturating_sub(1));
                        }
                        // Then the line stands nowhere else.
                        if to.is_some() && certain && entered.iter().any(|path| path.exists()) {
                            folders.clear();
                        }
                        entered.into_iter().for_each(|path| enter(&mut folders, path));
                        worst = worst.max(self.climbs(&word, &vars, used, &others));
                    }
                }
                done.insert(same, folders.clone());
            }
            folders.into_iter().for_each(|folder| enter(&mut every, folder));
        }
        for word in in_code(&text) {
            for target in every.iter().flat_map(|here| self.targets(Some(here), &word, &vars, false)).filter(|target| target.pattern.is_empty()) {
                worst = worst.max(self.weigh(&target.path, Use::default(), &others));
            }
            worst = worst.max(self.climbs(&word, &vars, Use::default(), &others));
        }
        worst
    }

    /// A tool that takes a path instead of a command. One that is not known counts as a change.
    pub fn tool(&self, tool: &str, input: &Value) -> Answer {
        let tool = tool.to_lowercase();
        let verb = tool.rsplit("__").next().unwrap_or("");
        let reads = ["read", "view", "grep", "glob", "ls", "list", "lsp", "notebookread", "search", "get_"].iter().any(|word| verb.starts_with(word));
        let named = |key: &str| input.get(key).and_then(Value::as_str);
        let mut given = Vec::new();
        for key in ["file_path", "filePath", "path", "notebook_path", "source", "destination", "file", "files", "paths"] {
            let Some(value) = input.get(key) else { continue };
            for one in value.as_array().map_or(std::slice::from_ref(value), Vec::as_slice) {
                given.extend(one.as_str().or_else(|| ["path", "file_path", "filePath"].iter().find_map(|key| one.get(*key)?.as_str())));
            }
        }
        given.extend(named("url").and_then(|url| url.strip_prefix("file:///")));
        // Longer than any path. Some tools hold a whole text under such a name.
        let mut paths: Vec<PathBuf> = given.into_iter().filter(|path| path.len() < 2_000)
            .flat_map(|path| self.targets(Some(&self.root), path, &[], true)).map(|target| target.path).collect();
        if let Some(pattern) = named("pattern").filter(|_| tool == "glob") {
            let from = named("path").map_or_else(|| self.root.clone(), |path| self.root.join(path));
            paths.extend(self.targets(Some(&from), pattern, &[], false).iter().flat_map(|target| self.filled(target)));
        }
        paths.iter().filter_map(|path| self.below(path)).map(|parts| match self.place(&parts) {
            Place::Free => Answer::Fine,
            // It would look in every file of Anton's.
            Place::Holder if parts.is_empty() && (verb.starts_with("grep") || verb.starts_with("search")) => Answer::Stop,
            Place::Team(_) | Place::Holder | Place::Gate if reads => Answer::Fine,
            Place::Team(team) if crate::org::is_teams(&team, &self.team) => Answer::Fine,
            Place::Team(_) => Answer::Ask,
            // Claude Code keeps an agent's own plans, notes and long results there.
            Place::Account(kind) if kind == "plans" || kind == "projects" && (reads || parts.iter().any(|part| part == "memory")) => Answer::Fine,
            _ => Answer::Stop,
        }).max().unwrap_or(Answer::Fine)
    }

    fn weigh(&self, path: &Path, used: Use, others: &dyn Fn() -> Answer) -> Answer {
        let Some(parts) = self.below(path) else { return Answer::Fine };
        let program = used.cmd.map_or("", |cmd| cmd.program.as_str());
        let changes = used.cmd.is_some_and(command::changes);
        let to_file = used.cmd.is_some_and(|cmd| cmd.args.iter().any(|arg| arg.contains('>')));
        let takes = REMOVES.contains(&program) || TAKES.contains(&program) || to_file;
        match self.place(&parts) {
            Place::Free => Answer::Fine,
            Place::Team(team) if crate::org::is_teams(&team, &self.team) || !self.data.join(&parts[0]).join(&team).exists() => Answer::Fine,
            Place::Team(_) => others(),
            Place::Holder if REMOVES.contains(&program) && !used.to && path.exists()
                || parts.is_empty() && used.by_name && TAKES.contains(&program) => Answer::Stop,
            // All of Anton's data, or a folder of the project when the shell stands deeper.
            Place::Holder if parts.is_empty() && used.up && !used.by_name && (SEARCHES.contains(&program) || TAKES.contains(&program) && !used.to || used.opened && LISTS.contains(&program)) => Answer::Ask,
            Place::Holder => Answer::Fine,
            Place::Gate if used.cmd.is_some() && !changes => Answer::Fine,
            Place::Account(kind) if kind == "projects" && !used.written => Answer::Fine,
            _ if path.exists() => {
                if used.full || parts.len() > 1 || path.is_file() {
                    return Answer::Stop;
                }
                // `../../accounts` can be the name of a folder in the project, seen from where the shell stands.
                let searched = SEARCHES.contains(&program) && used.cmd.is_some_and(|cmd| cmd.args.iter().filter(|arg| !arg.starts_with('-')).count() > 1);
                if takes || searched || used.opened && LISTS.contains(&program) { Answer::Ask } else { Answer::Fine }
            }
            // A new file. Beside something of Anton's, or written in full, it is certainly in his data.
            _ if takes && (used.full || parts.len() > 2 && path.parent().is_some_and(Path::exists)) => Answer::Stop,
            _ => Answer::Fine,
        }
    }

    /// A path that goes up at least as far as from the member's folder to Anton's data. The shell can
    /// stand deeper than Anton knows, so what comes after the `..` is looked for in the data folder.
    fn climbs(&self, word: &str, vars: &[(String, String)], used: Use, others: &dyn Fn() -> Answer) -> Answer {
        let Some(own) = &self.own else { return Answer::Fine };
        let Some((_, parts, false)) = split(Some(&self.root), &fill_in(word, None, vars)) else { return Answer::Fine };
        let up = parts.iter().take_while(|part| *part == "..").count();
        let rest = &parts[up..];
        if up < own.len() || rest.is_empty() || rest.iter().any(|part| part == ".." || is_pattern(part)) {
            return Answer::Fine;
        }
        self.weigh(&rest.iter().fold(self.data.clone(), |path, part| path.join(part)), Use { full: false, ..used }, others)
    }

    fn place(&self, parts: &[String]) -> Place {
        if self.own.as_ref().is_some_and(|own| parts.starts_with(own)) {
            return Place::Free;
        }
        let Some((first, rest)) = parts.split_first() else { return Place::Holder };
        if let Some((_, depth)) = crate::org::TEAMS.iter().find(|(folder, _)| first == *folder) {
            return match rest.iter().take(*depth).any(|part| part.starts_with('.') && part.ends_with(".lock")) {
                // The files that lock the developers' copies.
                true => Place::Gate,
                false if rest.len() < *depth => Place::Holder,
                false => Place::Team(rest[0].clone()),
            };
        }
        match first.as_str() {
            "runtime" if rest.len() < 2 && rest.first().is_none_or(|part| part != "front") => Place::Holder,
            // Each agent has one of its own there, with any names in it. Another agent's is like another team's.
            "runtime" if rest[0] == "temp" && self.temp.as_ref() == Some(&rest[1]) => Place::Free,
            "runtime" if rest[0] == "temp" => Place::Team(rest[0].clone()),
            // Anton's programs in front of `gh` and others, his Git hooks, and OpenCode's rules.
            "runtime" if rest[0] == "front" || rest.get(2).is_some_and(|part| matches!(part.as_str(), "githooks" | "opencode.json" | "anton-check.js")) => Place::Gate,
            "runtime" => Place::Team(rest[0].clone()),
            "accounts" if rest.len() > 1 => Place::Account(rest[1].clone()),
            first if crate::org::SHARED.contains(&first) => Place::Free,
            _ => Place::Data,
        }
    }

    /// The parts of a path below the data folder, in lower case. None when it is not there.
    fn below(&self, path: &Path) -> Option<Vec<String>> {
        if let Some(known) = self.below.borrow().get(path) {
            return known.clone();
        }
        let real = self.real(path);
        let parts = real.ancestors().position(|folder| self.is_data(folder)).map(|depth| {
            let mut parts = names(&real);
            parts.split_off(parts.len().saturating_sub(depth))
        });
        self.below.borrow_mut().insert(path.to_owned(), parts.clone());
        parts
    }

    /// The path with every link followed, as far as it exists.
    fn real(&self, path: &Path) -> PathBuf {
        if let Some(known) = self.real.borrow().get(path) {
            return known.clone();
        }
        let real = std::fs::canonicalize(path).unwrap_or_else(|_| match (path.parent(), path.file_name()) {
            (Some(parent), Some(name)) => self.real(parent).join(name),
            _ => path.to_owned(),
        });
        self.real.borrow_mut().insert(path.to_owned(), real.clone());
        real
    }

    fn is_data(&self, folder: &Path) -> bool {
        // One drive has one real name for each folder.
        if same_drive(folder, &self.data) {
            return names(folder) == names(&self.data);
        }
        *self.compared.borrow_mut().entry(folder.to_owned()).or_insert_with(|| id(folder).is_some_and(|there| id(&self.data) == Some(there)))
    }

    /// The paths that a pattern stands for, as far as they can be in Anton's data.
    fn filled(&self, target: &Target) -> Vec<PathBuf> {
        if target.pattern.is_empty() {
            return vec![target.path.clone()];
        }
        // A name that is not known, such as `$file`.
        if target.pattern.iter().any(|part| is_pattern(&part.replace(['*', '?', '['], ""))) {
            return Vec::new();
        }
        let start = self.real(&target.path);
        let data = names(&self.data);
        match self.below(&start) {
            Some(parts) if self.own.as_ref().is_some_and(|own| parts.starts_with(own)) => return Vec::new(),
            None if !same_drive(&start, &self.data) || !data.starts_with(&names(&start)) => return Vec::new(),
            _ => {}
        }
        let fits = |part: &str, path: &Path| path.file_name().is_some_and(|name| matches(&part.to_lowercase(), &name.to_string_lossy().to_lowercase()));
        let mut found = vec![start];
        for part in &target.pattern {
            let mut next = Vec::new();
            for folder in found {
                if !part.contains(['*', '?', '[']) {
                    next.push(folder.join(part));
                } else if let Some(way) = self.data.ancestors().find(|way| way.parent().is_some_and(|parent| names(parent) == names(&folder))) {
                    // Above the data folder only the way to it matters.
                    next.extend(fits(part, way).then(|| way.to_owned()));
                } else {
                    next.extend(std::fs::read_dir(&folder).into_iter().flatten().flatten().map(|entry| entry.path()).filter(|path| fits(part, path)));
                }
            }
            next.truncate(200);
            found = next;
        }
        found
    }

    /// Where a word leads as a path from `here`. Windows takes `..` away before it follows a link and
    /// Git Bash afterwards, so there can be two answers. `literal` is for a path that no shell has read.
    fn targets(&self, here: Option<&Path>, word: &str, vars: &[(String, String)], literal: bool) -> Vec<Target> {
        let given = word;
        let word = if literal { word.to_owned() } else { fill_in(word, here, vars) };
        // The start is unknown.
        if word.is_empty() || !literal && word.starts_with(['$', '%', '`']) {
            return Vec::new();
        }
        let Some((start, parts, full)) = split(here, &word) else { return Vec::new() };
        let shown = fill_in(given, None, vars).to_lowercase();
        let full = full && !shown.contains("$pwd") && !shown.contains("${pwd}");
        let walk = |follow: bool| {
            let (mut path, mut pattern) = (start.clone(), Vec::<String>::new());
            for part in &parts {
                match part.as_str() {
                    "" | "." => {}
                    ".." if pattern.pop().is_some() => {}
                    ".." => {
                        if follow {
                            path = self.real(&path);
                        }
                        path.pop();
                    }
                    _ if !pattern.is_empty() || !literal && is_pattern(part) => pattern.push(part.clone()),
                    _ => path.push(part),
                }
            }
            Target { path, pattern, full }
        };
        let mut both = vec![walk(false)];
        if parts.iter().any(|part| part == "..") {
            both.push(walk(true));
        }
        both
    }
}

/// The folder a path starts from, its parts, and whether it is written in full. None when the start
/// is not known, or on another computer.
#[cfg(windows)]
fn split(here: Option<&Path>, word: &str) -> Option<(PathBuf, Vec<String>, bool)> {
    let mut word = word.replace('/', "\\");
    for (long, short) in [(r"\\?\unc\", r"\\"), (r"\\?\", ""), (r"\\.\", ""), (r"\??\", "")] {
        if word.get(..long.len()).is_some_and(|start| start.eq_ignore_ascii_case(long)) {
            word = format!("{short}{}", &word[long.len()..]);
            break;
        }
    }
    let drive = |text: &str| {
        let mut chars = text.chars();
        let letter = chars.next().filter(char::is_ascii_alphabetic)?;
        (chars.next() == Some(':')).then(|| (PathBuf::from(format!("{letter}:\\")), chars.as_str().to_owned()))
    };
    // A part can name a stream: `a.txt::$DATA`. Windows takes away dots and spaces at the end.
    let parts = |rest: &str| rest.split('\\').map(|part| {
        let part = part.split(':').next().unwrap_or("");
        let short = part.trim_end_matches(['.', ' ']);
        (if short.is_empty() { part } else { short }).to_owned()
    }).collect::<Vec<_>>();
    if let Some(rest) = word.strip_prefix(r"\\") {
        let mut words = rest.splitn(3, '\\');
        let (host, share, rest) = (words.next()?, words.next()?, words.next().unwrap_or(""));
        if !this_computer(host) {
            return None;
        }
        // `K$` is the whole of drive K.
        return Some(match share.strip_suffix('$').filter(|letter| letter.len() == 1) {
            Some(letter) => (PathBuf::from(format!("{letter}:\\")), parts(rest), true),
            None => (PathBuf::from(format!(r"\\{host}\{share}\")), parts(rest), true),
        });
    }
    if let Some((start, rest)) = drive(&word) {
        // `K:a` is seen from where the shell stands on K.
        let from = here.filter(|here| !rest.starts_with('\\') && !rest.is_empty() && same_drive(here, &start)).map(Path::to_owned);
        let full = from.is_none();
        return Some((from.unwrap_or(start), parts(&rest), full));
    }
    if let Some(rest) = word.strip_prefix('\\') {
        if let Some((start, rest)) = drive(rest) {
            return Some((start, parts(&rest), true));
        }
        // Git Bash, Cygwin and WSL write R:\ as /k/, /cygdrive/k/ and /mnt/k/.
        let unix = ["cygdrive\\", "mnt\\"].iter().find_map(|before| rest.strip_prefix(before)).unwrap_or(rest);
        // `/s` alone is a switch, and a whole drive is not in Anton's data.
        let (letter, after) = unix.split_once('\\')?;
        if letter.len() == 1 && letter.chars().all(|c| c.is_ascii_alphabetic()) {
            return Some((PathBuf::from(format!("{letter}:\\")), parts(after), true));
        }
        return Some((here?.ancestors().last()?.to_owned(), parts(rest), true));
    }
    Some((here?.to_owned(), parts(&word), false))
}

#[cfg(not(windows))]
fn split(here: Option<&Path>, word: &str) -> Option<(PathBuf, Vec<String>, bool)> {
    let full = word.starts_with('/');
    let start = if full { PathBuf::from("/") } else { here?.to_owned() };
    Some((start, word.replace('\\', "/").split('/').map(str::to_owned).collect(), full))
}

/// Another computer is never contacted just because a command names it.
#[cfg(windows)]
fn this_computer(host: &str) -> bool {
    let host = host.to_lowercase();
    host == "localhost" || host.parse::<std::net::Ipv4Addr>().is_ok_and(|address| address.is_loopback()) || host.ends_with("--1.ipv6-literal.net")
        || std::env::var("COMPUTERNAME").is_ok_and(|name| host.split('.').next() == Some(&name.to_lowercase()))
}

fn names(path: &Path) -> Vec<String> {
    path.components().filter_map(|part| match part {
        std::path::Component::Normal(name) => Some(name.to_string_lossy().to_lowercase()),
        _ => None,
    }).collect()
}

fn same_drive(a: &Path, b: &Path) -> bool {
    use std::path::{Component, Prefix};
    let drive = |path: &Path| match path.components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter.to_ascii_lowercase().to_string(),
            _ => prefix.as_os_str().to_string_lossy().to_lowercase(),
        },
        _ => String::new(),
    };
    drive(a) == drive(b)
}

/// What the drive itself calls a folder, the same through every share.
#[cfg(windows)]
fn id(folder: &Path) -> Option<(u64, u64)> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS};
    let file = std::fs::OpenOptions::new().access_mode(0).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(folder).ok()?;
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    (unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) } != 0)
        .then(|| (u64::from(info.dwVolumeSerialNumber), u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow)))
}

#[cfg(not(windows))]
fn id(folder: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(folder).ok().map(|about| (about.dev(), about.ino()))
}

/// Whether a shell can put something else in place of this part.
fn is_pattern(part: &str) -> bool {
    part.contains(['*', '?', '[', '{', '`', '%']) || part.char_indices().any(|(i, c)| c == '$' && part[i + 1..].starts_with(|c: char| c.is_alphabetic() || matches!(c, '_' | '{' | '(')))
}

/// Whether a part with `*`, `?` or `[ ]` can stand for `name`. A `[ ]` is taken as any character.
fn matches(pattern: &str, name: &str) -> bool {
    let (mut wanted, mut letters) = (Vec::new(), pattern.chars());
    while let Some(c) = letters.next() {
        match c {
            '[' if letters.as_str().contains(']') => {
                letters.by_ref().find(|c| *c == ']');
                wanted.push('?');
            }
            _ => wanted.push(c),
        }
    }
    if name.starts_with('.') && !pattern.starts_with('.') {
        return false;
    }
    let name: Vec<char> = name.chars().collect();
    let (mut w, mut n, mut star) = (0, 0, None);
    while n < name.len() {
        match wanted.get(w) {
            Some('*') => {
                star = Some((w, n));
                w += 1;
            }
            Some(c) if *c == '?' || *c == name[n] => (w, n) = (w + 1, n + 1),
            // The last `*` takes one more character.
            _ => match star {
                Some((at, from)) => {
                    star = Some((at, from + 1));
                    (w, n) = (at + 1, from + 1);
                }
                None => return false,
            },
        }
    }
    wanted[w..].iter().all(|c| *c == '*')
}

/// Every name that the text gives a value, as `A=b`, `export A=b` or `$a = 'b'`.
fn assigned(text: &str) -> Vec<(String, String)> {
    let mut vars: Vec<(String, String)> = Vec::new();
    for (at, _) in text.match_indices('=') {
        let before = &text[..at];
        let start = |text: &str| text.char_indices().rev().take_while(|(_, c)| c.is_ascii_alphanumeric() || *c == '_').last().map(|(i, _)| i);
        let spaced = before.trim_end_matches(' ');
        let Some(from) = start(spaced) else { continue };
        let powershell = spaced[..from].ends_with('$') || spaced[..from].to_lowercase().ends_with("$env:");
        if !powershell && (spaced.len() < before.len() || !spaced[..from].is_empty() && !spaced[..from].ends_with([' ', '\n', ';', '&', '('])) {
            continue;
        }
        let after = if powershell { text[at + 1..].trim_start_matches(' ') } else { &text[at + 1..] };
        let value = match after.chars().next().filter(|c| matches!(c, '"' | '\'')) {
            Some(quote) => after[1..].split(quote).next().unwrap_or(""),
            None => after.split([' ', '\t', '\n', ';', '&', '|', ')']).next().unwrap_or(""),
        };
        let value = fill_in(value, None, &vars);
        // `a=$a$a` can grow without end.
        if value.len() > 2_000 {
            continue;
        }
        vars.push((spaced[from..].to_lowercase(), value));
    }
    vars
}

/// Puts in the values of `~`, `$NAME`, `${NAME}`, `$env:NAME` and `%NAME%`. Unknown names stay.
fn fill_in(word: &str, here: Option<&Path>, vars: &[(String, String)]) -> String {
    let value = |name: &str| {
        let name = name.to_lowercase();
        if name.is_empty() {
            return None;
        }
        if let Some((_, value)) = vars.iter().rev().find(|(known, _)| *known == name) {
            // `ROOT=$PWD` was read before the folder was known.
            return Some(match here {
                Some(here) => ["$PWD", "${PWD}", "$pwd"].iter().fold(value.clone(), |value, name| value.replace(name, &here.to_string_lossy())),
                None => value.clone(),
            });
        }
        match name.as_str() {
            "pwd" => here.map(|here| here.to_string_lossy().into_owned()),
            "home" => home(),
            _ => std::env::var(&name).or_else(|_| std::env::var(name.to_uppercase())).ok(),
        }
    };
    let mut out = String::new();
    let mut rest = word;
    if let Some(after) = word.strip_prefix('~').filter(|after| after.is_empty() || after.starts_with(['/', '\\'])) {
        let Some(home) = home() else { return word.to_owned() };
        out.push_str(&home);
        rest = after;
    }
    while let Some(at) = rest.find(['$', '%']) {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let ident = |text: &str| text.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(text.len());
        // The name, and how much of the text it takes.
        let (name, len) = if rest[at..].starts_with('%') {
            match after.split_once('%') { Some((name, _)) => (name, name.len() + 1), None => ("", 0) }
        } else if let Some(inner) = after.strip_prefix('{') {
            match inner.split_once('}') { Some((name, _)) => (name, name.len() + 2), None => ("", 0) }
        } else if after.get(..4).is_some_and(|start| start.eq_ignore_ascii_case("env:")) {
            let len = 4 + ident(&after[4..]);
            (&after[..len], len)
        } else {
            (&after[..ident(after)], ident(after))
        };
        let plain = name.get(..4).filter(|start| start.eq_ignore_ascii_case("env:")).map_or(name, |_| &name[4..]);
        match value(plain) {
            Some(value) => {
                out.push_str(&value);
                rest = &after[len..];
            }
            None => {
                out.push_str(&rest[at..at + 1]);
                rest = after;
            }
        }
    }
    out + rest
}

/// `$PWD` alone is where the shell stands, as `.` is.
fn is_here(word: &str) -> bool {
    matches!(word.to_lowercase().as_str(), "$pwd" | "${pwd}")
}

fn home() -> Option<String> {
    std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).ok()
}

/// `a/{b,c}` as `a/b` and `a/c`.
fn braces(word: &str) -> Vec<String> {
    let found = word.find('{').filter(|at| !word[..*at].ends_with('$'))
        .and_then(|at| word[at + 1..].split_once('}').filter(|(inner, _)| inner.contains(',')).map(|(inner, after)| (&word[..at], inner, after)));
    match found {
        Some((before, inner, after)) => inner.split(',').flat_map(|one| braces(&format!("{before}{one}{after}"))).take(50).collect(),
        None => vec![word.to_owned()],
    }
}

/// What in argument `i` can be a path. A text that is printed, searched for or saved in a commit is not one.
fn words_in(cmd: &Cmd, i: usize) -> Vec<String> {
    let (arg, before) = (cmd.args[i].as_str(), i.checked_sub(1).map_or("", |i| cmd.args[i].as_str()));
    // Nobody writes a path like that, but a long text can hold anything.
    if arg.len() > 2_000 || arg.contains('\n') {
        return Vec::new();
    }
    // A file that the shell opens counts, whatever the program is.
    if !before.ends_with(['>', '<']) {
        match cmd.program.as_str() {
            "echo" | "printf" | "write-output" | "write-host" => return arg.rsplit_once('>').map(|(_, to)| to.to_owned()).into_iter().collect(),
            // `-am` too.
            "git" if before == "--message" || before.starts_with('-') && !before.starts_with("--") && before.ends_with('m') => return Vec::new(),
            "gh" if matches!(before, "-b" | "--body" | "-t" | "--title") => return Vec::new(),
            program if SEARCHES.contains(&program) || matches!(program, "sed" | "awk") => {
                let pattern = |i: usize| i > 0 && matches!(cmd.args[i - 1].to_lowercase().as_str(), "-e" | "--regexp" | "--expression" | "-pattern");
                // The first one that is neither an option, the value of one, nor a switch of `findstr`.
                let value = |i: usize| cmd.args[i].bytes().all(|b| b.is_ascii_digit()) || cmd.args[i].starts_with('/') && program == "findstr"
                    || i > 0 && matches!(cmd.args[i - 1].as_str(), "-t" | "-T" | "-g" | "--type" | "--glob" | "--include" | "--exclude" | "-Path");
                let given = (0..cmd.args.len()).any(pattern) || cmd.args.iter().any(|a| matches!(a.as_str(), "-f" | "--file"));
                if pattern(i) || !given && (0..cmd.args.len()).find(|i| !cmd.args[*i].starts_with('-') && !value(*i)) == Some(i) {
                    return Vec::new();
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for arg in braces(arg) {
        for piece in arg.split([',', ';', '<', '>']).chain([arg.as_str()]) {
            // `@` is a file for `curl`.
            let plain = |piece: &str| {
                let piece = piece.trim_start_matches('@');
                piece.strip_prefix("file://").unwrap_or(piece).to_owned()
            };
            out.push(plain(piece));
            out.extend(piece.split_once('=').map(|(_, value)| plain(value)));
            if piece.starts_with('-') {
                out.extend(piece.get(2..).map(plain));
                out.extend(piece.split_once(':').map(|(_, value)| plain(value)));
            }
            // `/a/b:/c`, as Docker writes it.
            out.extend(piece.char_indices().find(|(i, c)| *c == ':' && *i > 1).map(|(i, _)| piece[..i].to_owned()));
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Whether a command of the line begins an `if`, a loop or a function. Words in quotes do not count, but
/// quotes that do not add up do, and the two shells read `\"` differently.
fn has_blocks(text: &str) -> bool {
    [true, false].into_iter().any(|escapes| {
        let (mut plain, mut quote, mut skip) = (String::new(), None, false);
        for c in text.chars() {
            if std::mem::take(&mut skip) {
                plain.push('x');
                continue;
            }
            match quote {
                _ if c == '\\' && escapes && quote != Some('\'') => skip = true,
                Some(q) if c == q => quote = None,
                Some(_) => {}
                None if matches!(c, '"' | '\'') => {
                    quote = Some(c);
                    plain.push('x');
                }
                None => plain.push(c),
            }
        }
        let first = |part: &str| part.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-').next().unwrap_or("").to_lowercase();
        quote.is_some() || plain.replace(' ', "").contains("()")
            || plain.split(['\n', '\r', ';', '&', '|', '(', '{', '`']).any(|part| matches!(first(part.trim_start()).as_str(),
                "if" | "for" | "while" | "until" | "case" | "foreach" | "switch" | "function" | "try"))
    })
}

/// The argument that says where the files go, for a program that has one.
fn goes_to(cmd: &Cmd) -> Option<usize> {
    if !TO_LAST.contains(&cmd.program.as_str()) {
        return None;
    }
    let before = |i: usize| i.checked_sub(1).map_or("", |i| cmd.args[i].as_str()).to_lowercase();
    let named = |i: &usize| matches!(before(*i).as_str(), "-t" | "--target-directory" | "-destination" | "-dest")
        || ["--target-directory=", "-destination:"].iter().any(|start| cmd.args[*i].to_lowercase().starts_with(start));
    // A comment comes after it.
    let end = cmd.args.iter().position(|arg| arg.starts_with('#')).unwrap_or(cmd.args.len());
    (0..end).find(named).or_else(|| (0..end).rev().find(|i| {
        let arg = cmd.args[*i].as_str();
        // The end of a block or of `-exec`, a switch, and a file that the output goes to.
        !arg.starts_with('-') && !matches!(arg, "}" | "\\" | ";" | "\\;" | "+" | ")") && !arg.contains('>') && !before(*i).ends_with('>') && !matches!(before(*i).as_str(), "-erroraction" | "-ea")
    }))
}

/// Whether `word`, which is a part of argument `i`, is what the command writes to or removes.
fn writes_to(cmd: &Cmd, i: usize, word: &str) -> bool {
    let program = cmd.program.as_str();
    let switch = |letter: char| cmd.args.iter().any(|arg| arg.starts_with('-') && !arg.starts_with("--") && arg.contains(letter));
    i > 0 && cmd.args[i - 1].ends_with('>') || cmd.args[i].rsplit_once('>').is_some_and(|(_, to)| !to.is_empty() && to.contains(word))
        || REMOVES.contains(&program) || WRITES.contains(&program) || goes_to(cmd) == Some(i)
        || matches!(program, "sed" | "perl") && (switch('i') || cmd.args.iter().any(|arg| arg.starts_with("--in-place")))
        || program == "dd" && cmd.args[i].starts_with("of=")
        || program == "find" && cmd.args.iter().any(|arg| arg == "-delete" || REMOVES.contains(&arg.as_str()) || WRITES.contains(&arg.as_str()))
}

/// Paths that a piece of code opens, such as `open('../a')` or `p = '../a'`, files that the shell writes to, and the first of `{a,b}`.
fn in_code(text: &str) -> Vec<String> {
    let mut out: Vec<String> = text.char_indices().filter(|(_, c)| matches!(c, '(' | ',' | '>' | '{' | '[' | '=')).filter_map(|(at, c)| {
        let after = text[at + 1..].trim_start_matches([' ', '|', '>']);
        let quoted = after.trim_start_matches(['r', 'b', 'f', '@']);
        let word = match quoted.chars().next().filter(|c| matches!(c, '"' | '\'' | '`')) {
            Some(quote) => quoted[1..].split(quote).next()?,
            None if c == '>' => after.split(|c: char| c.is_whitespace() || matches!(c, ';' | '&' | '|' | ')')).next()?,
            // `{a,b}`, which `command` reads as a block.
            None if c == '{' => after.split(|c: char| c.is_whitespace() || matches!(c, ',' | '}')).next()?,
            None => return None,
        };
        (word.len() < 500 && word.contains(['/', '\\'])).then(|| word.replace("\\\\", "\\"))
    }).take(500).collect();
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests;
