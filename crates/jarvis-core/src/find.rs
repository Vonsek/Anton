//! One search over everything the owner has: conversations, messages, tasks, project files and what
//! Anton remembers. It reads the database and the disk only, asks no model and changes nothing.
//!
//! The result is for the owner's own window. Agents search through `brain`, which knows what each may read.
use crate::model::{Task, Team, USER};
use crate::store::Store;
use crate::threads::changes;
use anyhow::Result;
use std::collections::HashSet;
use std::io::Read;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Weak;
use std::time::{Duration, Instant};

/// Shown of each kind. The rest is only counted.
pub const SHOWN: usize = 30;
const MESSAGES: usize = 50_000;
const FILES: usize = 100_000;
/// Longer files are found by name only.
const FILE_BYTES: u64 = 1024 * 1024;
/// Reading the text of all files ends here, so that a very large project never keeps the disk busy.
const FILE_TIME: Duration = Duration::from_secs(8);
const AROUND: usize = 1_200;
const LINES: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind { Chat, Message, Task, File, Memory }

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Chat, Kind::Message, Kind::Task, Kind::File, Kind::Memory];
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub kind: Kind,
    /// The conversation, message, task or note. For a file its full path.
    pub id: String,
    /// The conversation or project it belongs to. A private note has none.
    pub team: Option<String>,
    pub title: String,
    /// Where it is: the conversation, the project or the folder.
    pub place: String,
    /// The row around the first match.
    pub text: String,
    /// More of the same text, to read before opening it.
    pub around: String,
    /// The first line of `around`, for a file.
    pub line: usize,
    pub at: i64,
    score: u8,
}

impl Hit {
    /// A conversation that is already known, such as one of the latest.
    pub fn chat(id: &str, title: &str, last: &str, at: i64) -> Hit {
        Hit { kind: Kind::Chat, id: id.into(), team: Some(id.into()), title: title.into(), place: String::new(),
            text: cut(&last.split_whitespace().collect::<Vec<_>>().join(" "), 0, 0, 220), around: cut(last, 0, 0, AROUND), line: 0, at, score: 0 }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Found {
    pub hits: Vec<Hit>,
    counts: [usize; 5],
    /// The text of the files is still being read.
    pub more: bool,
    /// Not every file could be read in time.
    pub cut: bool,
}

impl Found {
    pub fn of(hits: Vec<Hit>) -> Found {
        let mut found = Found::default();
        found.add(hits);
        found
    }

    pub fn count(&self, kind: Kind) -> usize { self.counts[kind as usize] }

    fn add(&mut self, mut hits: Vec<Hit>) {
        let Some(kind) = hits.first().map(|h| h.kind) else { return };
        hits.sort_by(|a, b| b.score.cmp(&a.score).then(b.at.cmp(&a.at)).then_with(|| a.title.len().cmp(&b.title.len())).then_with(|| a.id.cmp(&b.id)));
        self.counts[kind as usize] = hits.len();
        hits.truncate(SHOWN);
        self.hits.retain(|h| h.kind != kind);
        self.hits.extend(hits);
        self.hits.sort_by_key(|h| Kind::ALL.iter().position(|k| *k == h.kind));
    }
}

/// One letter for one letter, so a place in the folded text is a place in the text.
fn fold(c: char) -> char {
    match c.to_lowercase().next().unwrap_or(c) {
        'å' | 'ä' | 'à' | 'á' | 'â' | 'ã' => 'a',
        'ö' | 'ø' | 'ò' | 'ó' | 'ô' | 'õ' => 'o',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'ü' | 'ù' | 'ú' | 'û' => 'u',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'ç' => 'c',
        'ñ' => 'n',
        '\\' => '/',
        c => c,
    }
}

/// The words that all must be there, in any order. Text in quotation marks is one word.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query(Vec<String>);

impl Query {
    pub fn new(text: &str) -> Option<Query> {
        let mut words = Vec::new();
        for (at, part) in text.split('"').enumerate() {
            if at % 2 == 1 { words.push(part.trim()); } else { words.extend(part.split_whitespace()); }
        }
        let mut words: Vec<String> = words.into_iter().map(|w| w.chars().map(fold).collect()).filter(|w: &String| !w.is_empty()).collect();
        words.dedup();
        (!words.is_empty()).then_some(Query(words))
    }

    fn matches(&self, folded: &str) -> bool { self.0.iter().all(|w| folded.contains(w.as_str())) }

    /// The parts of `text` to mark, in order and never over each other.
    pub fn marks(&self, text: &str) -> Vec<Range<usize>> {
        let mut folded = String::with_capacity(text.len());
        // For each byte of the folded text, where its letter begins in `text`.
        let mut from = Vec::with_capacity(text.len() + 1);
        for (at, c) in text.char_indices() {
            let c = fold(c);
            folded.push(c);
            from.extend(std::iter::repeat_n(at, c.len_utf8()));
        }
        from.push(text.len());
        let mut found: Vec<Range<usize>> = self.0.iter()
            .flat_map(|w| folded.match_indices(w.as_str()).map(|(at, w)| from[at]..from[at + w.len()]).collect::<Vec<_>>()).collect();
        found.sort_by_key(|r| (r.start, r.end));
        let mut out: Vec<Range<usize>> = Vec::new();
        for next in found {
            match out.last_mut() {
                Some(last) if next.start <= last.end => last.end = last.end.max(next.end),
                _ => out.push(next),
            }
        }
        out
    }

    /// 3 when the text begins with the first word, 2 when a word does, 1 anywhere.
    fn rank(&self, folded: &str) -> u8 {
        let first = self.0[0].as_str();
        if folded.starts_with(first) { return 3; }
        let word = folded.match_indices(first).any(|(at, _)| !folded[..at].ends_with(char::is_alphanumeric));
        if word { 2 } else { 1 }
    }

    fn first(&self, text: &str) -> usize { self.marks(text).first().map_or(0, |r| r.start) }
}

fn folded(text: &str) -> String { text.chars().map(fold).collect() }

/// At most `most` letters around `at`, cut between letters.
fn cut(text: &str, at: usize, before: usize, most: usize) -> String {
    let start = text[..at].char_indices().rev().take(before).last().map_or(at, |(i, _)| i);
    let end = text[start..].char_indices().nth(most).map_or(text.len(), |(i, _)| start + i);
    let mut out = String::new();
    if start > 0 { out.push('…'); }
    out.push_str(text[start..end].trim());
    if end < text.len() { out.push('…'); }
    out
}

fn row(text: &str, q: &Query) -> String {
    let one = text.split_whitespace().collect::<Vec<_>>().join(" ");
    cut(&one, q.first(&one), 40, 220)
}

struct File { root: usize, path: String, folded: String }

struct Root { dir: PathBuf, team: String, name: String }

/// Reads the list of files once, so that every new letter in the box is quick.
pub struct Finder {
    store: Store,
    files: Option<(Vec<Root>, Vec<File>)>,
}

impl Finder {
    pub fn open(db: &Path) -> Result<Finder> { Ok(Finder { store: Store::open(db)?, files: None }) }

    /// Calls `show` as soon as there is something new: first what the database has, then files by name and
    /// last their text. Stops without a word when nobody holds the other end of `wanted` any more.
    pub fn find(&mut self, text: &str, wanted: &Weak<()>, mut show: impl FnMut(&Found)) -> Result<()> {
        let mut found = Found::default();
        let Some(q) = Query::new(text) else { show(&found); return Ok(()) };
        let gone = || wanted.strong_count() == 0;
        let teams = self.store.workspaces()?;
        self.saved(&q, &teams, &mut found, &gone)?;
        if gone() { return Ok(()); }
        found.more = true;
        show(&found);
        if self.files.is_none() {
            self.files = list(&self.store, &teams, wanted)?;
        }
        let Some((roots, files)) = &self.files else { return Ok(()) };
        let mut named = Vec::new();
        for file in files.iter().filter(|f| q.matches(&f.folded)) {
            let name = file.folded.rsplit('/').next().unwrap_or_default();
            named.push(hit_file(&roots[file.root], file, if q.matches(name) { 1 + q.rank(name) } else { 1 }));
        }
        // Git also names files that were removed and not committed yet.
        if named.len() <= 2_000 { named.retain(|h| Path::new(&h.id).is_file()); }
        let have: HashSet<String> = named.iter().map(|h| h.id.clone()).collect();
        found.add(named);
        // Only what is shown is read. The names are enough to count the others.
        for hit in found.hits.iter_mut().filter(|h| h.kind == Kind::File) {
            if gone() { return Ok(()); }
            if let Some(text) = read(&hit.id) { hit.around = text.lines().take(LINES * 2).collect::<Vec<_>>().join("\n"); }
        }
        show(&found);
        let until = Instant::now() + FILE_TIME;
        let (mut inside, mut told) = (Vec::new(), 0);
        for file in files {
            if gone() { return Ok(()); }
            if Instant::now() >= until { found.cut = true; break; }
            let root = &roots[file.root];
            let full = root.dir.join(&file.path);
            if have.contains(&*full.to_string_lossy()) { continue; }
            let Some(text) = read(&full) else { continue };
            if !q.matches(&folded(&text)) { continue; }
            // All words on one line say more than the same words spread over the file.
            let lines: Vec<&str> = text.lines().collect();
            let whole = lines.iter().position(|l| q.matches(&folded(l)));
            let Some(at) = whole.or_else(|| lines.iter().position(|l| !q.marks(l).is_empty())) else { continue };
            let from = at.saturating_sub(LINES / 2);
            let mut hit = hit_file(root, file, 0);
            hit.text = cut(lines[at].trim(), q.first(lines[at].trim()), 40, 220);
            hit.around = lines[from..lines.len().min(at + LINES)].iter().map(|l| l.chars().take(400).collect::<String>()).collect::<Vec<_>>().join("\n");
            hit.line = from + 1;
            inside.push(hit);
            // Show the first ones at once, then now and then.
            if inside.len() == 1 || inside.len() >= told * 2 {
                told = inside.len();
                let mut now = found.clone();
                with(&mut now, &inside);
                show(&now);
            }
        }
        with(&mut found, &inside);
        found.more = false;
        show(&found);
        Ok(())
    }

    fn saved(&self, q: &Query, teams: &[Team], found: &mut Found, gone: &impl Fn() -> bool) -> Result<()> {
        let (mut chats, mut messages, mut tasks, mut notes) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for team in teams {
            if gone() { return Ok(()); }
            let name = crate::assistant::chat_name(&self.store, team).to_owned();
            let all = self.store.owner_messages(&team.id, None, MESSAGES)?;
            let title = folded(&name);
            if q.matches(&title) {
                let last = all.last();
                chats.push(Hit {
                    kind: Kind::Chat, id: team.id.clone(), team: Some(team.id.clone()), title: name.clone(), place: folder(team),
                    text: last.map(|m| row(&crate::threads::links::plain(&m.text), q)).unwrap_or_default(),
                    around: last.map(|m| cut(&crate::threads::links::plain(&m.text), 0, 0, AROUND)).unwrap_or_default(),
                    line: 0, at: last.map_or(team.created_at, |m| m.created_at), score: q.rank(&title),
                });
            }
            for m in &all {
                let text = crate::threads::links::plain(&m.text);
                if !q.matches(&folded(&text)) { continue; }
                messages.push(Hit {
                    kind: Kind::Message, id: m.id.clone(), team: Some(team.id.clone()),
                    title: if m.from == USER { USER.into() } else { m.from.clone() }, place: name.clone(),
                    text: row(&text, q), around: cut(&text, q.first(&text), AROUND / 3, AROUND), line: 0, at: m.created_at, score: 0,
                });
            }
            for t in self.store.tasks(&team.id)? {
                let Task { id, number, title, description, updated_at, .. } = t;
                let (head, body) = (folded(&title), folded(&description));
                if !q.matches(&format!("#{number} {head}\n{body}")) { continue; }
                tasks.push(Hit {
                    kind: Kind::Task, id, team: Some(team.id.clone()), title: format!("#{number} {title}"), place: name.clone(),
                    text: row(&description, q), around: cut(&description, q.first(&description), AROUND / 3, AROUND),
                    line: 0, at: updated_at, score: u8::from(q.matches(&head)),
                });
            }
        }
        let place = |team: &Option<String>| team.as_ref().and_then(|id| teams.iter().find(|t| t.id == *id))
            .map(|t| crate::assistant::chat_name(&self.store, t).to_owned()).unwrap_or_default();
        let shared = crate::memory::all(&self.store)?.into_iter().map(|m| (m.id, place(&m.source_team_id), m.text, m.updated_at));
        let private = crate::memory::private::all(&self.store)?.into_iter().map(|n| (n.id, String::new(), n.text, n.updated_at));
        for (id, place, text, at) in shared.chain(private) {
            if !q.matches(&folded(&text)) { continue; }
            notes.push(Hit { kind: Kind::Memory, id, team: None, title: row(&text, q), place, text: String::new(), around: text, line: 0, at, score: 0 });
        }
        for hits in [chats, messages, tasks, notes] { found.add(hits); }
        Ok(())
    }
}

/// The files found by name, already in `found`, and below them those that only hold the words.
fn with(found: &mut Found, inside: &[Hit]) {
    if inside.is_empty() { return; }
    let named = found.count(Kind::File);
    let mut all: Vec<Hit> = found.hits.iter().filter(|h| h.kind == Kind::File).cloned().collect();
    all.extend(inside.iter().cloned());
    found.add(all);
    found.counts[Kind::File as usize] = named + inside.len();
}

/// The project's folder. A conversation without a project has a folder named by its id, which says nothing.
fn folder(team: &Team) -> String {
    Path::new(&team.project_path).file_name().filter(|n| *n != team.id.as_str()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn hit_file(root: &Root, file: &File, score: u8) -> Hit {
    let (dir, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
    Hit {
        kind: Kind::File, id: root.dir.join(&file.path).to_string_lossy().into_owned(), team: Some(root.team.clone()), title: name.into(),
        place: if dir.is_empty() { root.name.clone() } else { format!("{} · {dir}", root.name) },
        text: String::new(), around: String::new(), line: 1, at: 0, score,
    }
}

/// The text of a file that is short and not a program or a picture, and does not look like passwords or keys.
fn read(path: impl AsRef<Path>) -> Option<String> {
    let path = path.as_ref();
    let end = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if matches!(end.as_str(), "exe" | "dll" | "pdb" | "lib" | "obj" | "png" | "jpg" | "jpeg" | "gif" | "webp" | "ico" | "bmp" | "tga" | "dds" | "psd"
        | "mp3" | "ogg" | "wav" | "flac" | "mp4" | "mkv" | "mov" | "webm" | "zip" | "7z" | "gz" | "rar" | "pdf" | "ttf" | "otf" | "woff" | "woff2"
        | "db" | "sqlite" | "bin" | "pak" | "fbx" | "glb" | "blend")
        || changes::looks_secret(&path.to_string_lossy().replace('\\', "/")) { return None; }
    // A link can lead out of the project.
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > FILE_BYTES { return None; }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    std::fs::File::open(path).ok()?.take(FILE_BYTES).read_to_end(&mut bytes).ok()?;
    if bytes[..bytes.len().min(8_000)].contains(&0) { return None; }
    Some(String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
}

/// Every project folder once, with the files Git would show, or all of them where there is no Git.
/// None when nobody waits any more.
fn list(store: &Store, teams: &[Team], wanted: &Weak<()>) -> Result<Option<(Vec<Root>, Vec<File>)>> {
    let mut dirs: Vec<Root> = Vec::new();
    // A thread without a project has a folder of its own, with what it made there. The main chat's folder is Anton's.
    for team in teams.iter().filter(|t| t.id != crate::assistant::ID) {
        let dir = PathBuf::from(&team.project_path);
        if team.project_path.trim().is_empty() || !dir.is_absolute() || !dir.is_dir() || crate::archive::is_filesystem_root(&dir) { continue; }
        let own = dir.file_name().is_some_and(|n| n.to_string_lossy() == team.id);
        let name = if own { crate::assistant::chat_name(store, team).to_owned() } else { folder(team) };
        dirs.push(Root { name, team: team.id.clone(), dir });
    }
    // The outermost folder has the files of those inside it.
    dirs.sort_by_key(|r| r.dir.components().count());
    let mut roots: Vec<Root> = Vec::new();
    let mut files = Vec::new();
    let key = |p: &Path| p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase() + "\\";
    for root in dirs {
        if wanted.strong_count() == 0 { return Ok(None); }
        if roots.iter().any(|r| key(&root.dir).starts_with(&key(&r.dir))) { continue; }
        let at = roots.len();
        // A repository that Git cannot read is still a folder.
        let names = match changes::files(&root.dir, wanted.clone()) {
            Ok(Some(names)) => names,
            _ if wanted.strong_count() == 0 => return Ok(None),
            _ => walk(&root.dir, wanted),
        };
        let room = FILES.saturating_sub(files.len());
        files.extend(names.into_iter().take(room).map(|path| File { root: at, folded: folded(&path), path }));
        roots.push(root);
    }
    Ok(Some((roots, files)))
}

fn walk(root: &Path, wanted: &Weak<()>) -> Vec<String> {
    let (mut out, mut open) = (Vec::new(), vec![PathBuf::new()]);
    while let Some(dir) = open.pop() {
        if wanted.strong_count() == 0 || out.len() >= FILES { break; }
        let Ok(entries) = std::fs::read_dir(root.join(&dir)) else { continue };
        for entry in entries.flatten() {
            // Never through a link. This is the kind of the link itself.
            let Ok(kind) = entry.file_type() else { continue };
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = dir.join(&name);
            if kind.is_dir() {
                if !name.starts_with('.') && !matches!(name.as_str(), "node_modules" | "target" | "__pycache__" | "venv") { open.push(path); }
            } else if kind.is_file() {
                out.push(path.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    out.sort();
    out
}

#[cfg(test)]
mod tests;
