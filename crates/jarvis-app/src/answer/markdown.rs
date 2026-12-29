//! Reads the markdown of an answer into blocks.
//!
//! Own code, because no markdown parser is in Cargo.lock and the usual ones drop text here:
//! unknown HTML, link definitions and extra table cells. Answers can come from the web and
//! can stop anywhere while they are written, so three things always hold: every word ends up
//! in a block, damaged markup is shown as it was written, and the work grows with the length.
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Mutex;
use url::Url;

pub const BOLD: u8 = 1;
pub const ITALIC: u8 = 2;
pub const STRIKE: u8 = 4;
pub const CODE: u8 = 8;

/// Quotes and lists inside each other. Deeper ones are shown as plain text.
const DEPTH: usize = 8;
/// A table with more columns than this is shown as plain text.
const COLUMNS: usize = 64;
/// Longer addresses are shown but cannot be opened.
const ADDRESS: usize = 2_000;
/// The most code that is laid out in one piece, in bytes and in lines.
pub const PART: usize = 20_000;
const PART_LINES: usize = 200;

#[derive(Debug, PartialEq)]
pub struct Link {
    /// Characters of the text, not bytes.
    pub chars: Range<usize>,
    /// The address as the browser will read it.
    pub url: String,
    /// The text itself, for screen readers.
    pub label: String,
}

/// Text with its styles. `spans` cover all of it.
#[derive(Debug, Default, PartialEq)]
pub struct Inline {
    pub text: String,
    pub spans: Vec<(Range<usize>, u8)>,
    pub links: Vec<Link>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Align { Left, Center, Right }

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tint { Plain, Comment, Text, Number, Keyword, Added, Removed }

/// The height of each block, for the shape it was drawn in.
pub type Heights = Mutex<(u64, Vec<Option<f32>>)>;

#[derive(Debug, PartialEq)]
pub struct Item {
    /// The number as shown. None is a bullet.
    pub number: Option<u64>,
    pub blocks: Vec<Block>,
}

#[derive(Debug)]
pub struct Table {
    /// The first row holds the headings. A row has as many cells as were written.
    pub rows: Vec<Vec<Inline>>,
    pub align: Vec<Align>,
    /// Column widths and row heights, for the shape they were measured in.
    pub fit: Mutex<(u64, Vec<f32>, Vec<f32>)>,
}

/// Whole lines of code that are laid out together.
#[derive(Debug)]
pub struct Part { pub bytes: Range<usize>, pub lines: usize }

#[derive(Debug)]
pub struct Parts {
    pub all: Vec<Part>,
    /// The line that decides how wide the code is.
    pub widest: Range<usize>,
}

/// Compares what the tables say, not how they were measured.
impl PartialEq for Table {
    fn eq(&self, other: &Table) -> bool {
        self.rows == other.rows && self.align == other.align
    }
}

/// Compares what the blocks say, not how they were measured.
impl PartialEq for Block {
    fn eq(&self, other: &Block) -> bool {
        match (self, other) {
            (Block::Text(a), Block::Text(b)) => a == b,
            (Block::Heading(n, a), Block::Heading(m, b)) => n == m && a == b,
            // The language and the text decide the colors.
            (Block::Code { lang, code, .. }, Block::Code { lang: other, code: text, .. }) => lang == other && code == text,
            (Block::Quote(a, _), Block::Quote(b, _)) => a == b,
            (Block::List(a, _), Block::List(b, _)) => a == b,
            (Block::Table(a), Block::Table(b)) => a == b,
            (Block::Rule, Block::Rule) => true,
            _ => false,
        }
    }
}

#[derive(Debug)]
pub enum Block {
    Text(Inline),
    Heading(usize, Inline),
    Code { lang: String, code: String, tints: Vec<(Range<usize>, Tint)>, parts: Parts },
    Quote(Vec<Block>, Heights),
    List(Vec<Item>, Heights),
    Table(Table),
    Rule,
}

pub fn parse(text: &str) -> Vec<Block> {
    blocks(&text.lines().collect::<Vec<_>>(), 0)
}

/// The words of a block without markup, for screen readers.
pub fn plain(block: &Block) -> String {
    let all = |blocks: &[Block]| blocks.iter().map(plain).collect::<Vec<_>>().join("\n");
    match block {
        Block::Text(t) | Block::Heading(_, t) => t.text.clone(),
        Block::Code { lang, code, .. } => format!("{lang}\n{code}"),
        Block::Quote(inner, _) => all(inner),
        Block::List(items, _) => items.iter().map(plain_item).collect::<Vec<_>>().join("\n"),
        Block::Table(table) => table.rows.iter().map(|row| cells_text(row)).collect::<Vec<_>>().join("\n"),
        Block::Rule => String::new(),
    }
}

pub fn plain_item(item: &Item) -> String {
    format!("{} {}", item.number.map_or("•".into(), |n| format!("{n}.")), item.blocks.iter().map(plain).collect::<Vec<_>>().join("\n"))
}

pub fn cells_text(row: &[Inline]) -> String {
    row.iter().map(|cell| cell.text.as_str()).collect::<Vec<_>>().join(", ")
}

// ---------------- blocks ----------------

fn blank(line: &str) -> bool {
    line.trim().is_empty()
}

/// Columns of space before the text. A tab reaches the next fourth column.
fn indent(line: &str) -> usize {
    let mut at = 0;
    for c in line.chars() {
        match c { ' ' => at += 1, '\t' => at += 4 - at % 4, _ => break }
    }
    at
}

/// The line without its first `columns` of space.
fn strip(line: &str, columns: usize) -> &str {
    let mut at = 0;
    for (i, c) in line.char_indices() {
        if at >= columns { return &line[i..]; }
        match c { ' ' => at += 1, '\t' => at += 4 - at % 4, _ => return &line[i..] }
    }
    ""
}

#[derive(Clone, Copy)]
struct Fence<'a> { mark: char, len: usize, indent: usize, info: &'a str }

fn fence(line: &str) -> Option<Fence<'_>> {
    let t = line.trim_start();
    let mark = t.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let info = t.trim_start_matches(mark);
    let len = t.len() - info.len();
    (len >= 3 && !(mark == '`' && info.contains('`'))).then(|| Fence { mark, len, indent: indent(line), info: info.trim() })
}

/// The fence that starts on this line, also behind list signs, such as "- ```sh".
fn opens(mut line: &str) -> Option<Fence<'_>> {
    for _ in 0..=DEPTH {
        if let Some(open) = fence(line) { return Some(open); }
        line = marker(line)?.rest;
    }
    None
}

fn closes(open: Fence<'_>, line: &str) -> bool {
    let t = line.trim();
    t.len() >= open.len && t.chars().all(|c| c == open.mark)
}

fn heading(line: &str) -> Option<(usize, &str)> {
    let t = line.trim();
    let rest = t.trim_start_matches('#');
    let level = t.len() - rest.len();
    if !(1..=6).contains(&level) || !rest.starts_with([' ', '\t']) { return None; }
    // "## Title ##" may close with the same signs. "C#" keeps its own.
    let title = rest.trim_end_matches('#');
    Some((level, if title.ends_with([' ', '\t']) { title.trim() } else { rest.trim() })).filter(|(_, title)| !title.is_empty())
}

fn rule(line: &str) -> bool {
    let mut marks = line.chars().filter(|c| !c.is_whitespace());
    let Some(first) = marks.next().filter(|c| matches!(c, '-' | '*' | '_')) else { return false };
    let mut count = 1;
    marks.all(|c| { count += 1; c == first }) && count >= 3
}

fn quoted(line: &str) -> Option<&str> {
    line.trim_start().strip_prefix('>').map(|rest| rest.strip_prefix(' ').unwrap_or(rest))
}

struct Marker<'a> { indent: usize, content: usize, kind: char, number: Option<u64>, rest: &'a str }

fn marker(line: &str) -> Option<Marker<'_>> {
    if rule(line) { return None; }
    let (at, t) = (indent(line), line.trim_start());
    let digits = t.bytes().take_while(u8::is_ascii_digit).count();
    let kind = t[digits..].chars().next()?;
    let number = match (digits, kind) {
        (0, '-' | '*' | '+') => None,
        (1..=9, '.' | ')') => Some(t[..digits].parse().ok()?),
        _ => return None,
    };
    let rest = &t[digits + 1..];
    if !(rest.is_empty() || rest.starts_with([' ', '\t'])) { return None; }
    let space = indent(rest);
    // Five spaces or more are code inside the item.
    let space = if blank(rest) || space > 4 { 1 } else { space };
    Some(Marker { indent: at, content: at + digits + 1 + space, kind, number, rest: strip(rest, space) })
}

/// The cells of a table row, divided at each `|` that is not written `\|`.
fn cells(line: &str) -> Vec<String> {
    let t = line.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let mut out = vec![String::new()];
    let mut chars = t.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => out.last_mut().unwrap().extend(chars.next()),
            '|' if chars.peek().is_none() => {}
            '|' => out.push(String::new()),
            _ => out.last_mut().unwrap().push(c),
        }
    }
    out
}

fn row(line: &str) -> Vec<Inline> {
    let mut all = cells(line);
    // Too many cells for the window share the last place.
    if all.len() > COLUMNS {
        let rest = all.split_off(COLUMNS - 1).join(" | ");
        all.push(rest);
    }
    all.iter().map(|cell| inline(cell.trim())).collect()
}

/// The alignment of each column if a table starts at the first of these lines.
fn table_head(lines: &[&str]) -> Option<Vec<Align>> {
    let [head, line, ..] = lines else { return None };
    if !head.contains('|') || !line.contains(['|', ':']) || !line.contains('-') { return None; }
    if !line.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t')) { return None; }
    let align = cells(line).iter().map(|cell| {
        let cell = cell.trim();
        let dashes = cell.trim_start_matches(':').trim_end_matches(':');
        (!dashes.is_empty() && dashes.chars().all(|c| c == '-')).then_some(match (cell.starts_with(':'), cell.ends_with(':')) {
            (true, true) => Align::Center,
            (false, true) => Align::Right,
            _ => Align::Left,
        })
    }).collect::<Option<Vec<_>>>()?;
    // The last line can still be on its way.
    let width = cells(head).len();
    ((align.len() == width || lines.len() == 2 && align.len() < width) && width <= COLUMNS).then_some(align)
}

/// Whether the first line starts something other than text, also right below text.
fn interrupts(lines: &[&str], depth: usize) -> bool {
    let line = lines[0];
    blank(line) || fence(line).is_some() || heading(line).is_some() || rule(line) || table_head(lines).is_some()
        || depth < DEPTH && (quoted(line).is_some()
            || marker(line).is_some_and(|m| !blank(m.rest) && m.number.is_none_or(|n| n == 1)))
}

fn blocks(lines: &[&str], depth: usize) -> Vec<Block> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if blank(line) {
            i += 1;
        } else if let Some(open) = fence(line) {
            let end = lines[i + 1..].iter().position(|l| closes(open, l)).map_or(lines.len(), |n| i + 1 + n);
            let code = lines[i + 1..end].iter().map(|l| strip(l, open.indent)).collect::<Vec<_>>().join("\n");
            out.push(code_block(open.info, code));
            i = end + 1;
        } else if let Some(m) = marker(line).filter(|_| depth < DEPTH) {
            out.push(list(lines, &mut i, m, depth));
        } else if indent(line) >= 4 {
            let mut end = i;
            for (n, l) in lines.iter().enumerate().skip(i) {
                if indent(l) >= 4 && !blank(l) { end = n + 1; } else if !blank(l) { break; }
            }
            let code = lines[i..end].iter().map(|l| strip(l, 4)).collect::<Vec<_>>().join("\n");
            out.push(code_block("", code));
            i = end;
        } else if let Some((level, title)) = heading(line) {
            out.push(Block::Heading(level, inline(title)));
            i += 1;
        } else if rule(line) {
            out.push(Block::Rule);
            i += 1;
        } else if quoted(line).is_some() && depth < DEPTH {
            let inner: Vec<_> = lines[i..].iter().map_while(|l| quoted(l)).collect();
            i += inner.len();
            out.push(Block::Quote(blocks(&inner, depth + 1), Default::default()));
        } else if let Some(align) = table_head(&lines[i..]) {
            let body = lines[i + 2..].iter().take_while(|l| l.contains('|'));
            let rows: Vec<_> = std::iter::once(&line).chain(body)
                .map(|l| row(l)).collect();
            i += rows.len() + 1;
            out.push(Block::Table(Table { rows, align, fit: Default::default() }));
        } else {
            let start = i;
            i += 1;
            while i < lines.len() && !interrupts(&lines[i..], depth) { i += 1; }
            out.push(Block::Text(inline(&lines[start..i].iter().map(|l| l.trim()).collect::<Vec<_>>().join("\n"))));
        }
    }
    out
}

fn code_block(info: &str, code: String) -> Block {
    let tints = tints(info, &code);
    let parts = parts(&code);
    Block::Code { lang: info.to_owned(), code, tints, parts }
}

/// Every line is equally high, so the place of a part is known before it is laid out.
fn parts(code: &str) -> Parts {
    let mut all: Vec<Part> = Vec::new();
    let (mut at, mut width, mut widest) = (0, 0, 0..0);
    for line in code.split_inclusive('\n') {
        let end = at + line.len();
        match all.last_mut() {
            Some(part) if part.lines < PART_LINES && end - part.bytes.start <= PART => {
                part.bytes.end = end;
                part.lines += 1;
            }
            _ => all.push(Part { bytes: at..end, lines: 1 }),
        }
        let line = line.trim_end_matches('\n');
        let wide: usize = line.chars().map(|c| match c { '\t' => 4, '\u{1100}'.. => 2, _ => 1 }).sum();
        if wide > width { (width, widest) = (wide, at..at + line.len()); }
        at = end;
    }
    // A line break at the end starts one more line.
    if let Some(last) = all.last_mut().filter(|_| code.ends_with('\n')) { last.lines += 1; }
    Parts { all, widest }
}

fn list<'a>(lines: &[&'a str], i: &mut usize, first: Marker<'a>, depth: usize) -> Block {
    let kind = first.kind;
    let mut items: Vec<Item> = Vec::new();
    let mut next = Some(first);
    while let Some(m) = next.take() {
        let mut body = vec![m.rest];
        let mut open = opens(m.rest);
        // Models often indent a nested list less than the text it belongs to.
        let inside = |l: &str| indent(l) >= m.content || indent(l) > m.indent && marker(l).is_some();
        *i += 1;
        while *i < lines.len() {
            let line = lines[*i];
            if let Some(fence) = open {
                if closes(fence, line) { open = None; }
            } else if blank(line) {
                let after = lines[*i..].iter().position(|l| !blank(l)).map_or(lines.len(), |n| *i + n);
                if after == lines.len() || !inside(lines[after]) { break; }
                body.push("");
                *i = after;
                continue;
            } else if inside(line) {
                open = opens(line);
            } else {
                break;
            }
            body.push(strip(line, m.content));
            *i += 1;
        }
        // "1. 1. 1." counts up, and numbers that were written with gaps keep them.
        let number = m.number.map(|n| items.last().and_then(|item| item.number).map_or(n, |last| n.max(last + 1)));
        items.push(Item { number, blocks: blocks(&body, depth + 1) });
        let after = lines[*i..].iter().position(|l| !blank(l)).map_or(lines.len(), |n| *i + n);
        next = lines.get(after).and_then(|l| marker(l)).filter(|m| m.kind == kind);
        if next.is_some() { *i = after; }
    }
    Block::List(items, Default::default())
}

// ---------------- text ----------------

#[derive(Clone, Copy, PartialEq)]
enum Mark { None, Open(usize), Close }

struct Piece<'a> { text: &'a str, code: bool, before: [i32; 3], after: [i32; 3], link: Mark }

impl<'a> Piece<'a> {
    fn new(text: &'a str) -> Self {
        Self { text, code: false, before: [0; 3], after: [0; 3], link: Mark::None }
    }
}

/// A run of `*`, `_` or `~~` that may start or end a style.
struct Run { piece: usize, mark: u8, left: usize, len: usize, opens: bool, ends: bool }

/// Chinese, Japanese and Korean have no spaces around words, so `**` works next to them too.
fn edge(c: Option<char>) -> (bool, bool) {
    c.map_or((true, false), |c| (c.is_whitespace(), !c.is_alphanumeric() || c as u32 >= 0x2e80))
}

fn escapable(prev: Option<char>, c: u8) -> bool {
    // A backslash in a Windows path stays, such as in C:\.git and \\server.
    matches!(c, b'*' | b'_' | b'`' | b'~' | b'[' | b']' | b'#' | b'|')
        || c == b'.' && prev.is_some_and(|p| p.is_ascii_digit())
}

/// Where the address in `(address "title")` ends up and how long the whole part is.
fn destination(src: &str) -> Option<(&str, usize)> {
    let rest = src.strip_prefix('(')?;
    let lead = rest.len() - rest.trim_start().len();
    let body = &rest[lead..];
    let (address, mut at) = if let Some(inner) = body.strip_prefix('<') {
        let end = inner.bytes().take(ADDRESS).position(|b| matches!(b, b'>' | b'\n')).filter(|&n| inner.as_bytes()[n] == b'>')?;
        (&inner[..end], end + 2)
    } else {
        let mut open = 0;
        let end = body.bytes().take(ADDRESS).position(|b| match b {
            b'(' => { open += 1; false }
            b')' if open > 0 => { open -= 1; false }
            b')' => true,
            _ => b.is_ascii_whitespace(),
        })?;
        (&body[..end], end)
    };
    at += body[at..].len() - body[at..].trim_start().len();
    if let Some(quote) = body[at..].chars().next().filter(|c| matches!(c, '"' | '\'')) {
        at += 2 + body.as_bytes()[at + 1..].iter().take(ADDRESS).position(|&b| b == quote as u8)?;
        at += body[at..].len() - body[at..].trim_start().len();
    }
    body[at..].starts_with(')').then_some((address, 1 + lead + at + 1))
}

/// How long a bare address at the start of `src` is.
fn bare(src: &str) -> Option<usize> {
    let head = src.as_bytes();
    let scheme = [&b"https://"[..], b"http://"].into_iter().find(|s| head.len() > s.len() && head[..s.len()].eq_ignore_ascii_case(s))?.len();
    let stop = |c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '`' | '[' | ']' | '|' | '\\')
        || matches!(c as u32, 0x3000..=0x303f | 0xff00..=0xff65);
    let mut end = src.find(stop).unwrap_or(src.len());
    let mut open = src[..end].bytes().filter(|&b| b == b'(').count() as i64 - src[..end].bytes().filter(|&b| b == b')').count() as i64;
    // The full stop after an address belongs to the sentence.
    while let Some(last) = src[..end].chars().next_back() {
        match last {
            '.' | ',' | ':' | ';' | '!' | '?' | '*' | '_' | '~' | '\'' => {}
            ')' if open < 0 => open += 1,
            _ => break,
        }
        end -= last.len_utf8();
    }
    (end > scheme).then_some(end)
}

pub fn inline(src: &str) -> Inline {
    let bytes = src.as_bytes();
    // For each run of backticks, where the next run of the same length starts.
    let mut ticks = HashMap::new();
    let mut later = HashMap::new();
    let mut end = bytes.len();
    while let Some(last) = src[..end].rfind('`') {
        let start = src[..last].trim_end_matches('`').len();
        if let Some(next) = later.insert(last + 1 - start, start) { ticks.insert(start, next); }
        end = start;
    }
    let mut pieces: Vec<Piece<'_>> = Vec::new();
    let mut runs: Vec<Run> = Vec::new();
    let mut brackets: Vec<usize> = Vec::new();
    let mut targets: Vec<String> = Vec::new();
    let (mut i, mut from) = (0, 0);
    // Whether this word is a Windows path. Its backslashes are part of it.
    let mut path = false;
    while i < bytes.len() {
        let prev = src[..i].chars().next_back();
        if bytes[i].is_ascii_whitespace() { path = false; }
        if bytes[i] == b'\\' && !path {
            let drive = i >= 2 && bytes[i - 1] == b':' && bytes[i - 2].is_ascii_alphabetic() && (i == 2 || !bytes[i - 3].is_ascii_alphanumeric());
            path = drive || bytes.get(i + 1) == Some(&b'\\') && bytes.get(i + 2).is_some_and(u8::is_ascii_alphanumeric) && !prev.is_some_and(|c| c.is_alphanumeric() || c == '\\');
        }
        let (mut add, mut next): (Vec<Piece<'_>>, usize) = (Vec::new(), i);
        match bytes[i] {
            b'\\' if path && bytes.get(i + 1).is_some_and(|&c| c != b'`' && escapable(prev, c)) => {
                i += 2;
                continue;
            }
            b'\\' if bytes.get(i + 1).is_some_and(|&c| escapable(prev, c)) => {
                // The sign itself starts the next piece of text.
                if from < i { pieces.push(Piece::new(&src[from..i])); }
                from = i + 1;
                i += 2;
                continue;
            }
            b'`' => {
                let len = bytes[i..].iter().take_while(|&&b| b == b'`').count();
                next = i + len;
                if let Some(&close) = ticks.get(&i) {
                    let code = &src[next..close];
                    let inner = code.strip_prefix(' ').and_then(|c| c.strip_suffix(' ')).filter(|c| !blank(c)).unwrap_or(code);
                    add.push(Piece { code: true, ..Piece::new(inner) });
                    next = close + len;
                }
            }
            mark @ (b'*' | b'_' | b'~') => {
                let len = bytes[i..].iter().take_while(|&&b| b == mark).count();
                next = i + len;
                let ((space_a, sign_a), (space_b, sign_b)) = (edge(prev), edge(src[next..].chars().next()));
                let left = !space_b && (!sign_b || space_a || sign_a);
                let right = !space_a && (!sign_a || space_b || sign_b);
                let (opens, ends) = if mark == b'_' { (left && (!right || sign_a), right && (!left || sign_b)) } else { (left, right) };
                if (mark != b'~' || len == 2) && (opens || ends) {
                    runs.push(Run { piece: pieces.len() + usize::from(from < i), mark, left: len, len, opens, ends });
                    add.push(Piece::new(&src[i..next]));
                }
            }
            b'[' | b'!' if brackets.len() < 32 && (bytes[i] == b'[' || bytes.get(i + 1) == Some(&b'[')) => {
                next = i + if bytes[i] == b'!' { 2 } else { 1 };
                brackets.push(pieces.len() + usize::from(from < i));
                add.push(Piece::new(&src[i..next]));
            }
            b']' => {
                next = i + 1;
                if let Some((open, (address, len))) = brackets.pop().and_then(|open| Some((open, destination(&src[next..])?))) {
                    if from < i { pieces.push(Piece::new(&src[from..i])); }
                    // A link holds no other links. A picture is a link to the picture: nothing is fetched.
                    for piece in &mut pieces[open + 1..] { piece.link = Mark::None; }
                    if pieces[open].text == "[" { brackets.clear(); }
                    pieces[open].text = "";
                    pieces[open].link = Mark::Open(targets.len());
                    targets.push(address.to_owned());
                    pieces.push(Piece { link: Mark::Close, ..Piece::new("") });
                    i = next + len;
                    from = i;
                    continue;
                }
            }
            b'<' => {
                next = i + 1;
                let tag = src[next..].bytes().take(ADDRESS).position(|b| matches!(b, b'>' | b'<' | b' ' | b'\n')).map(|n| &src[next..next + n]);
                if let Some(rest) = ["<br>", "<br/>", "<br />"].iter().find(|t| src[i..].get(..t.len()).is_some_and(|s| s.eq_ignore_ascii_case(t))) {
                    add.push(Piece::new("\n"));
                    next = i + rest.len();
                } else if let Some(address) = tag.filter(|t| src.as_bytes().get(next + t.len()) == Some(&b'>') && safe(t).is_some()) {
                    add.extend([Piece { link: Mark::Open(targets.len()), ..Piece::new("") }, Piece::new(address), Piece { link: Mark::Close, ..Piece::new("") }]);
                    targets.push(address.to_owned());
                    next += address.len() + 1;
                }
            }
            b'h' | b'H' if !prev.is_some_and(char::is_alphanumeric) => {
                if let Some(len) = bare(&src[i..]) {
                    next = i + len;
                    let address = &src[i..next];
                    add.extend([Piece { link: Mark::Open(targets.len()), ..Piece::new("") }, Piece::new(address), Piece { link: Mark::Close, ..Piece::new("") }]);
                    targets.push(address.to_owned());
                }
            }
            _ => {}
        }
        if !add.is_empty() {
            if from < i { pieces.push(Piece::new(&src[from..i])); }
            pieces.append(&mut add);
            from = next;
        }
        i = if next > i { next } else { i + src[i..].chars().next().map_or(1, char::len_utf8) };
    }
    if from < bytes.len() { pieces.push(Piece::new(&src[from..])); }
    pair(&mut runs, &mut pieces);
    write(&pieces, &targets)
}

/// Pairs the marks the way CommonMark does. What has no partner stays as text.
fn pair(runs: &mut [Run], pieces: &mut [Piece<'_>]) {
    let mut open: Vec<usize> = Vec::new();
    // Below this place there is no partner for this kind of mark, so a long row of them is not searched twice.
    let mut floor: HashMap<(u8, bool, usize), usize> = HashMap::new();
    for n in 0..runs.len() {
        while runs[n].ends && runs[n].left > 0 {
            let run = &runs[n];
            let key = (run.mark, run.opens, run.len % 3);
            let least = floor.get(&key).copied().unwrap_or(0);
            let partner = open.iter().rposition(|&o| {
                let o_run = &runs[o];
                o < least || o_run.mark == run.mark
                    && !((o_run.ends || run.opens) && (o_run.len + run.len) % 3 == 0 && !(o_run.len % 3 == 0 && run.len % 3 == 0))
            }).filter(|&at| open[at] >= least);
            let Some(at) = partner else {
                floor.insert(key, n);
                break;
            };
            let o = open[at];
            let (style, used) = match runs[n].mark {
                b'~' => (2, 2),
                _ if runs[n].left >= 2 && runs[o].left >= 2 => (0, 2),
                _ => (1, 1),
            };
            pieces[runs[o].piece].after[style] += 1;
            pieces[runs[n].piece].before[style] -= 1;
            for r in [o, n] {
                runs[r].left -= used;
                let piece = &mut pieces[runs[r].piece];
                piece.text = &piece.text[..runs[r].left];
            }
            open.truncate(at + usize::from(runs[o].left > 0));
        }
        if runs[n].opens && runs[n].left > 0 { open.push(n); }
    }
}

fn write(pieces: &[Piece<'_>], targets: &[String]) -> Inline {
    let mut out = Inline::default();
    let mut chars = 0;
    let mut push = |out: &mut Inline, text: &str, style: u8| {
        if text.is_empty() { return chars; }
        let start = out.text.len();
        out.text.push_str(text);
        chars += text.chars().count();
        match out.spans.last_mut() {
            Some((range, last)) if *last == style => range.end = out.text.len(),
            _ => out.spans.push((start..out.text.len(), style)),
        }
        chars
    };
    let mut on = [0; 3];
    let mut link = None;
    for piece in pieces {
        for (now, by) in on.iter_mut().zip(piece.before) { *now += by; }
        let style = [BOLD, ITALIC, STRIKE].iter().zip(on).filter(|(_, n)| *n > 0).map(|(flag, _)| flag).sum::<u8>();
        let at = push(&mut out, piece.text, style | if piece.code { CODE } else { 0 });
        for (now, by) in on.iter_mut().zip(piece.after) { *now += by; }
        match (piece.link, link) {
            (Mark::Open(target), _) => link = Some((target, at, out.text.len())),
            (Mark::Close, Some((target, start, byte))) => {
                link = None;
                let address = targets[target].as_str();
                let label = out.text[byte..].to_owned();
                if !label.trim().is_empty() && jarvis_core::threads::links::target(address).is_some() {
                    out.links.push(Link { chars: start..at, url: address.to_owned(), label });
                    continue;
                }
                match safe(address) {
                    Some(url) if !label.trim().is_empty() && !misleads(&label, &url) => out.links.push(Link { chars: start..at, url: url.into(), label }),
                    // The text names another address, or nothing. Show where the link really leads.
                    Some(url) => {
                        let start = push(&mut out, if label.is_empty() { "" } else { " (" }, 0);
                        let end = push(&mut out, url.as_str(), 0);
                        out.links.push(Link { chars: start..end, url: url.to_string(), label: url.to_string() });
                        push(&mut out, if label.is_empty() { "" } else { ")" }, 0);
                    }
                    None if label == address || address.is_empty() => {}
                    None => { push(&mut out, &format!(" ({address})"), 0); }
                }
            }
            _ => {}
        }
    }
    out
}

// ---------------- links ----------------

/// The address if it may be opened: a web page, or a new mail to someone.
pub fn safe(address: &str) -> Option<Url> {
    let address = address.trim();
    if address.len() > ADDRESS || address.chars().any(|c| c.is_control() || c.is_whitespace() || c == '\\') { return None; }
    let (scheme, rest) = address.split_once(':')?;
    let url = Url::parse(address).ok()?;
    let ok = match url.scheme() {
        // https://bank.example@other.example leads to the other one.
        "http" | "https" => rest.starts_with("//") && url.host_str().is_some_and(|h| !h.is_empty())
            && url.username().is_empty() && url.password().is_none(),
        // Some mail programs attach files or run options that are written in the address.
        "mailto" => url.path().split_once('@').is_some_and(|(name, host)| !name.is_empty() && host.contains('.') && !host.contains('@'))
            && url.path().chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '@' | '.' | '_' | '-' | '+'))
            && !url.path().starts_with('-')
            && url.fragment().is_none()
            && url.query_pairs().all(|(key, _)| matches!(&*key.to_ascii_lowercase(), "subject" | "body")),
        _ => false,
    };
    (ok && !scheme.is_empty() && url.as_str().len() <= ADDRESS).then_some(url)
}

/// Whether the text of a link looks like an address other than the one it leads to.
fn misleads(label: &str, url: &Url) -> bool {
    // Letters from another script can look like Latin ones. The real address has only plain letters.
    if url.host_str().is_some_and(|h| h.split('.').any(|part| part.starts_with("xn--")))
        && label.chars().any(|c| c > '\u{24f}' && c.is_alphabetic()) { return true; }
    let edges = |c: char| !c.is_alphanumeric() && c != '/';
    // Only whole words: the parser of addresses ignores line breaks, and a reader does not.
    let same = |word: &str| Url::parse(word).or_else(|_| Url::parse(&format!("https://{word}")))
        .is_ok_and(|shown| shown.as_str().trim_end_matches('/') == url.as_str().trim_end_matches('/'));
    label.split_whitespace().any(|word| {
        if same(word) || same(word.trim_matches(edges)) { return false; }
        if word.contains("://") { return true; }
        word.split([',', ';', '|', '\'', '’', '"', '(', ')', '<', '>', '[', ']', '=']).any(|part| names_another(part.trim_matches(edges), url))
    })
}

fn names_another(word: &str, url: &Url) -> bool {
    let bare = |host: &str| host.strip_prefix("www.").unwrap_or(host).to_owned();
    let host = url.host_str().map(bare).unwrap_or_default();
    if let Some((_, domain)) = word.split_once('@') {
        return domain.contains('.') && !(url.scheme() == "mailto" && url.path().eq_ignore_ascii_case(word));
    }
    let slash = |c: char| matches!(c, '/' | '\\');
    // "https:/bank.example" is an address to a reader.
    let word = ["https:", "http:"].iter().find_map(|s| word.get(..s.len()).filter(|w| w.eq_ignore_ascii_case(s)).map(|_| &word[s.len()..])).unwrap_or(word).trim_start_matches(slash);
    // These are read as full stops too.
    let named = word.split(['/', '\\', ':', '?', '#']).next().unwrap_or_default().replace(['\u{3002}', '\u{ff0e}', '\u{ff61}', '\u{2024}'], ".");
    if !named.contains('.') { return false; }
    if named.parse::<std::net::Ipv4Addr>().is_ok() { return named != host; }
    let shown = Url::parse(&format!("https://{named}")).ok().and_then(|shown| shown.host_str().map(str::to_owned));
    let name = shown.clone().unwrap_or_else(|| named.to_lowercase());
    let (front, end) = name.rsplit_once('.').unwrap_or(("", &name));
    // "bank.example-login" names bank.example.
    let end = if end.starts_with("xn--") { end } else { end.split(|c: char| !c.is_alphanumeric()).next().unwrap_or_default() };
    if end.chars().count() < 2 || !(end.starts_with("xn--") || end.chars().all(char::is_alphabetic)) { return false; }
    // File and product names, such as settings.json and Node.js. Those that are also domains
    // must be the file the link leads to.
    const FILES: &str = " js json ts tsx jsx toml yaml yml txt html htm css cpp hpp cs lock log csv pdf png jpg svg xml ini sql php exe dll ";
    const EITHER: &str = " rs md py sh ";
    let kind = format!(" {end} ");
    if !named.starts_with("www.") && (FILES.contains(&kind) || EITHER.contains(&kind) && url.path().to_ascii_lowercase().ends_with(&named.to_ascii_lowercase())) {
        return false;
    }
    if shown.is_none() || bare(&format!("{front}.{end}")) != host { return true; }
    let path = |url: &Url| url.path().trim_end_matches('/').to_owned();
    Url::parse(&format!("https://{word}")).map_or(true, |shown| shown.port().is_some_and(|port| url.port() != Some(port)) || !path(&shown).is_empty() && path(&shown) != path(url))
}

// ---------------- code ----------------

const C_LIKE: &str = " abstract as async await bool boolean break case catch char class const continue crate default defer delete do double else enum export extends extern false final finally float fn for foreach from func function go goto if impl implements import in instanceof int interface internal is let long loop match mod move mut namespace new nil null of override package private protected pub public range readonly ref return self static string struct super switch this throw throws trait true try type typeof undefined union unsafe use using var virtual void where while yield ";
const PYTHON: &str = " and as assert async await break class continue def del elif else except False finally for from global if import in is lambda None nonlocal not or pass raise return self True try while with yield end begin do then module require unless until nil true false ";
const SHELL: &str = " begin break case catch cd continue do done echo elif else elseif end esac exit export false fi finally for foreach function if in local param process return set shift source sudo switch then throw trap true try until while ";
const SQL: &str = " add alter and as asc begin between by case check commit create default delete desc distinct drop else end exists foreign from group having if in index inner insert into is join key left like limit not null offset on or order outer primary references returning right rollback select set table then union unique update values view when where with ";

/// Simple colours: comments, strings, numbers and common words. Unknown languages stay plain.
fn tints(info: &str, code: &str) -> Vec<(Range<usize>, Tint)> {
    let lang = info.split([' ', ',', '{', ':']).next().unwrap_or_default().to_ascii_lowercase();
    let (line, block, words, quotes): (&str, Option<(&str, &str)>, &str, &str) = match lang.as_str() {
        "rust" | "rs" => ("//", Some(("/*", "*/")), C_LIKE, "\""),
        "js" | "javascript" | "jsx" | "mjs" | "cjs" | "ts" | "typescript" | "tsx" | "go" | "golang" => ("//", Some(("/*", "*/")), C_LIKE, "\"'`"),
        "c" | "h" | "cpp" | "c++" | "cc" | "hpp" | "cs" | "csharp" | "c#" | "java" | "kotlin" | "kt" | "swift" | "php" | "dart" | "scala" | "zig" | "glsl" | "wgsl" | "hlsl"
            => ("//", Some(("/*", "*/")), C_LIKE, "\"'"),
        "css" | "scss" | "less" => ("", Some(("/*", "*/")), "", "\"'"),
        "python" | "py" | "ruby" | "rb" => ("#", None, PYTHON, "\"'"),
        "sh" | "bash" | "zsh" | "shell" | "powershell" | "ps1" | "pwsh" | "dockerfile" | "docker" => ("#", Some(("<#", "#>")), SHELL, "\"'"),
        "toml" | "yaml" | "yml" | "ini" | "conf" => ("#", None, " true false null ", "\"'"),
        "json" | "jsonc" | "json5" => ("//", None, " true false null ", "\""),
        "sql" | "sqlite" | "postgres" | "postgresql" | "mysql" => ("--", Some(("/*", "*/")), SQL, "'\""),
        "lua" | "haskell" | "hs" => ("--", None, PYTHON, "\"'"),
        "html" | "xml" | "svg" | "vue" => ("", Some(("<!--", "-->")), "", "\""),
        "diff" | "patch" => {
            let mut at = 0;
            return merge(code.split_inclusive('\n').map(|l| {
                let tint = match l.as_bytes()[0] { b'+' => Tint::Added, b'-' => Tint::Removed, b'@' => Tint::Comment, _ => Tint::Plain };
                at += l.len();
                (at - l.len()..at, tint)
            }));
        }
        _ => return merge(std::iter::once((0..code.len(), Tint::Plain))),
    };
    let mut out = Vec::new();
    let mut i = 0;
    let mut before = ' ';
    while let Some(c) = code[i..].chars().next() {
        let rest = &code[i..];
        let end_of_line = || rest.find('\n').unwrap_or(rest.len());
        let (len, tint) = if !line.is_empty() && rest.starts_with(line) && (line != "#" || !before.is_alphanumeric() && !matches!(before, '$' | '{')) {
            (end_of_line(), Tint::Comment)
        } else if let Some((open, close)) = block.filter(|(open, _)| rest.starts_with(open)) {
            (rest[open.len()..].find(close).map_or(rest.len(), |n| open.len() + n + close.len()), Tint::Comment)
        } else if rest.starts_with("\"\"\"") && words == PYTHON {
            (rest[3..].find("\"\"\"").map_or(rest.len(), |n| n + 6), Tint::Text)
        } else if quotes.contains(c) {
            let mut skip = false;
            let end = rest.char_indices().skip(1).find(|&(_, x)| {
                let stop = !skip && x == c || x == '\n' && c != '`';
                skip = !skip && x == '\\';
                stop
            });
            (end.map_or(rest.len(), |(n, x)| if x == c { n + 1 } else { n }), Tint::Text)
        } else if c.is_alphabetic() || c == '_' {
            let len = rest.find(|x: char| !x.is_alphanumeric() && x != '_').unwrap_or(rest.len());
            let word = &rest[..len];
            let known = len < 16 && if words == SQL { words.contains(&format!(" {} ", word.to_ascii_lowercase())) } else { words.contains(&format!(" {word} ")) };
            (len, if known { Tint::Keyword } else { Tint::Plain })
        } else if c.is_ascii_digit() {
            (rest.find(|x: char| !x.is_ascii_alphanumeric() && x != '_' && x != '.').unwrap_or(rest.len()), Tint::Number)
        } else {
            (c.len_utf8(), Tint::Plain)
        };
        before = rest[..len].chars().next_back().unwrap_or(c);
        out.push((i..i + len, tint));
        i += len;
    }
    merge(out.into_iter())
}

fn merge(parts: impl Iterator<Item = (Range<usize>, Tint)>) -> Vec<(Range<usize>, Tint)> {
    let mut out: Vec<(Range<usize>, Tint)> = Vec::new();
    for (range, tint) in parts {
        match out.last_mut() {
            Some((last, same)) if *same == tint => last.end = range.end,
            _ => out.push((range, tint)),
        }
    }
    out
}
