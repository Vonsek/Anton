//! Which parts of a change only the owner may allow. The list belongs to the running
//! program, so a change cannot shorten it for itself.
use super::source::git;
use anyhow::{Context, Result};
use std::collections::BTreeSet;
use std::path::Path;

/// What a change may touch without a question: texts, pictures, looks and new tests. Everything
/// that is not listed waits for the owner, so a new or forgotten file is never open by mistake.
/// A name with "/" at the end means the folder. In a Rust file only `routine` changes are open.
const OPEN: &[&str] = &[
    "crates/jarvis-app/src/fx.rs", "crates/jarvis-app/src/horizon.rs", "crates/jarvis-app/src/motion.rs",
    "crates/jarvis-app/src/theme.rs", "crates/jarvis-app/src/ui_tests.rs", UI_TESTS,
    "locales/", "assets/", "docs/design/", "docs/patch-notes/", "docs/feature-map.md",
];
const UI_TESTS: &str = "crates/jarvis-app/src/ui_tests/";

fn open(path: &str) -> bool {
    OPEN.iter().any(|p| if p.ends_with('/') { path.starts_with(p) } else { path == *p })
        // A font can draw one word as another.
        && (!path.starts_with("assets/") || [".png", ".svg", ".ico"].iter().any(|end| path.ends_with(end)))
}

fn only_tests(path: &str) -> bool { path.starts_with(UI_TESTS) || path.ends_with("ui_tests.rs") }

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind { Word, Number, Text, Mark }
type Token<'a> = (Kind, &'a str);

/// Rust source without spaces and comments. None if it cannot be read with certainty.
fn tokens(text: &str) -> Option<Vec<Token<'_>>> {
    let b = text.as_bytes();
    let at = |i: usize| b.get(i).copied().unwrap_or(0);
    let word = |c: u8| c == b'_' || c.is_ascii_alphanumeric() || c >= 128;
    // The place after a string that starts with its quote at `i`.
    let string = |mut i: usize| { i += 1; while i < b.len() && b[i] != b'"' { i += if b[i] == b'\\' { 2 } else { 1 }; } (i < b.len()).then_some(i + 1) };
    // The place after a character that starts at `i`, or None for a lifetime.
    let character = |i: usize| {
        if at(i + 1) == b'\\' { return b.get(i + 3..)?.iter().position(|c| *c == b'\'').map(|n| i + 4 + n); }
        let n = text.get(i + 1..)?.chars().next()?.len_utf8();
        (at(i + 1 + n) == b'\'').then_some(i + 2 + n)
    };
    let (mut out, mut i) = (Vec::<Token>::new(), 0);
    while i < b.len() {
        let start = i;
        let kind = match b[i] {
            c if c.is_ascii_whitespace() => { i += 1; continue }
            b'/' if at(i + 1) == b'/' => { while i < b.len() && b[i] != b'\n' { i += 1; } continue }
            b'/' if at(i + 1) == b'*' => {
                let mut depth = 0;
                loop {
                    match (at(i), at(i + 1)) {
                        (b'/', b'*') => { depth += 1; i += 2; }
                        (b'*', b'/') => { depth -= 1; i += 2; }
                        _ if i >= b.len() => return None,
                        _ => i += 1,
                    }
                    if depth == 0 { break; }
                }
                continue
            }
            b'"' => { i = string(i)?; Kind::Text }
            b'\'' => { i = character(i).unwrap_or(i + 1); Kind::Mark }
            c if c.is_ascii_digit() => {
                while word(at(i)) { i += 1; }
                let field = out.last().is_some_and(|t| t.1 == ".");
                if !field && at(i) == b'.' && at(i + 1).is_ascii_digit() { i += 1; while word(at(i)) { i += 1; } }
                Kind::Number
            }
            c if word(c) => {
                while word(at(i)) { i += 1; }
                let hashes = b[i..].iter().take_while(|c| **c == b'#').count();
                match (&text[start..i], at(i)) {
                    ("r" | "br" | "cr", b'"' | b'#') if at(i + hashes) == b'"' => {
                        let end = format!("\"{}", "#".repeat(hashes));
                        i += hashes + 1;
                        i += text.get(i..)?.find(&end)? + end.len();
                        Kind::Mark
                    }
                    ("b" | "c", b'"') => { i = string(i)?; Kind::Mark }
                    ("b", b'\'') => { i = character(i)?; Kind::Mark }
                    (_, b'"') => return None,
                    _ => Kind::Word,
                }
            }
            _ => { i += 1; Kind::Mark }
        };
        out.push((kind, text.get(start..i)?));
    }
    Some(out)
}

/// The place after the bracket that closes the one at `i`.
fn closed(t: &[Token], i: usize) -> usize {
    let mut depth = 0;
    for (n, (kind, text)) in t.iter().enumerate().skip(i) {
        if *kind != Kind::Mark { continue; }
        match *text { "(" | "[" | "{" => depth += 1, ")" | "]" | "}" => depth -= 1, _ => {} }
        if depth <= 0 { return n + 1; }
    }
    t.len()
}

/// Every plain `#[test] fn name() { ... }` that stands directly in the file or in a module.
fn tests_in(t: &[Token]) -> Vec<std::ops::Range<usize>> {
    let (mut out, mut i) = (Vec::new(), 0);
    let is = |i: usize, text: &str| t.get(i).is_some_and(|x| x.1 == text && x.0 != Kind::Text);
    while i < t.len() {
        if ["#", "[", "test", "]", "fn"].iter().enumerate().all(|(n, x)| is(i + n, x))
            && t.get(i + 5).is_some_and(|x| x.0 == Kind::Word) && is(i + 6, "(") && is(i + 7, ")") && is(i + 8, "{")
        {
            let end = closed(t, i + 8);
            out.push(i..end);
            i = end;
        } else if is(i, "mod") && is(i + 2, "{") {
            i += 3;
        } else if is(i, "(") || is(i, "[") || is(i, "{") {
            i = closed(t, i);
        } else {
            i += 1;
        }
    }
    out
}

/// The tokens with every value blanked that a change of looks may touch: numbers and texts, but
/// not in attributes, tests or macros that read files or build code.
fn blanked<'a>(t: &[Token<'a>], exact: bool) -> Vec<&'a str> {
    let (mut out, mut keep) = (Vec::with_capacity(t.len()), if exact { t.len() } else { 0 });
    let is = |i: usize, text: &str| t.get(i).is_some_and(|x| x.1 == text && x.0 != Kind::Text);
    for (i, &(kind, text)) in t.iter().enumerate() {
        if is(i, "#") {
            let open = i + 1 + usize::from(is(i + 1, "!"));
            let mut end = closed(t, open);
            if t[open.min(end)..end].iter().any(|x| x.1 == "test") {
                if open > i + 1 { end = t.len(); }
                while is(end, "#") { end = closed(t, end + 1); }
                while end < t.len() && !is(end, ";") {
                    let block = is(end, "{");
                    end = if block || is(end, "(") || is(end, "[") { closed(t, end) } else { end + 1 };
                    if block { break; }
                }
            }
            keep = keep.max(end);
        }
        if kind == Kind::Word && is(i + 1, "!") && !matches!(text, "format" | "vec") { keep = keep.max(closed(t, i + 2)); }
        out.push(match kind {
            _ if i < keep => text,
            Kind::Number if i == 0 || !is(i - 1, ".") => "0",
            Kind::Text => "\"\"",
            _ => text,
        });
    }
    out
}

/// What a new test may call without a question. It runs before anybody has read it, so everything
/// that is not listed stops for the owner: files, processes, the network, clicks and helpers.
const MACROS: &str = " assert assert_eq assert_ne format matches vec ";
const FUNCTIONS: &str = " Some Ok Err pal mix alpha wash contrast lum status_color task_color name_color waiting_badge reading_font \
    display semibold medium heading title small primary danger secondary ghost card_frame \
    from_rgb from_gray from_rgba_unmultiplied from_rgba_premultiplied from_black_alpha vec2 pos2 same new_ui ";
const PATHS: &str = " super theme egui kittest egui_kittest f32 f64 u8 i32 usize ";
const METHODS: &str = " abs min max clamp powf powi sqrt round floor ceil hypot len iter into_iter chars bytes lines rev take skip \
    enumerate zip sum count contains starts_with ends_with is_empty is_some is_none is_ok is_err unwrap expect to_string trim \
    clone cloned copied r g b a to_array width height center left right top bottom size expand \
    label add rect run step get_by_label query_by_label map all any filter find position ";
/// These take a function. It has to be written on the spot, where its words are read too.
const WITH_CLOSURE: &str = " map all any filter find position new_ui ";
const PLAIN: &str = " let mut const fn for in if else match true false as ref return break continue move _ ";
const FORBIDDEN: &str = " unsafe extern use mod impl trait struct enum union type static where dyn async await loop while macro_rules asm pub crate self Self ";

/// The names that a test gives its own values: the places where they are written, and each name with
/// the part of the test where it stands for that value. Anywhere else it can be a function.
type Names<'a> = (Vec<std::ops::Range<usize>>, Vec<(&'a str, std::ops::Range<usize>)>);
fn names<'a>(t: &[Token<'a>]) -> Names<'a> {
    let is = |i: usize, text: &str| t.get(i).is_some_and(|x| x.1 == text && x.0 != Kind::Text);
    // The next of these outside brackets, or the end of the block that this is in.
    let next = |from: usize, ends: &[&str]| {
        let mut i = from;
        while i < t.len() && !(t[i].0 != Kind::Text && ends.contains(&t[i].1)) && !matches!(t[i], (Kind::Mark, ")" | "]" | "}")) {
            i = if matches!(t[i], (Kind::Mark, "(" | "[" | "{")) { closed(t, i) } else { i + 1 };
        }
        i
    };
    let (mut places, mut found) = (Vec::new(), Vec::new());
    for i in 0..t.len() {
        // The words from `start` to `end` are names between `from` and `to`.
        let (start, end, from, to) = if is(i, "let") {
            let end = next(i + 1, &["=", ";", ":"]);
            let end = if is(end, ":") && is(end + 1, ":") { return (Vec::new(), Vec::new()) } else { end };
            if is(i.wrapping_sub(1), "if") {
                let block = next(end, &["{"]);
                (i + 1, end, block, closed(t, block))
            } else {
                let from = next(end, &[";"]);
                (i + 1, end, from, next(from, &[]))
            }
        } else if is(i, "for") {
            let end = next(i + 1, &["in"]);
            let block = next(end, &["{"]);
            (i + 1, end, block, closed(t, block))
        } else if is(i, "|") && i > 0 && (matches!(t[i - 1], (Kind::Mark, "(" | "," | "=" | "{" | ";" | "[")) || is(i - 1, "move")) {
            let end = next(i + 1, &["|"]);
            (i + 1, end, end, next(end + 1, &[",", ";"]))
        } else { continue };
        let closure = is(i, "|");
        let (mut depth, mut typed) = (0, false);
        for n in start..end.min(t.len()) {
            match t[n].1 {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => depth -= 1,
                "," if depth == 0 => typed = false,
                ":" if depth == 0 => typed = true,
                word if t[n].0 == Kind::Word && !typed && (closure && depth == 0 || !is(n + 1, ":")) => found.push((word, from..to)),
                _ => {}
            }
        }
        places.push(start..end);
    }
    (places, found)
}

/// Whether a new test does nothing but compare values and draw.
fn harmless(test: &[Token]) -> bool {
    let (places, names) = names(test);
    let is = |i: usize, text: &str| test.get(i).is_some_and(|x| x.1 == text && x.0 == Kind::Mark);
    let listed = |list: &str, word: &str| list.split_ascii_whitespace().any(|x| x == word);
    // After `#[test] fn name() {`.
    (8..test.len()).all(|i| {
        let (kind, text) = test[i];
        if text.contains('"') {
            // A place on this computer or another one.
            let inside = text.trim_start_matches(|c: char| c != '"').trim_start_matches('"');
            return !(inside.starts_with(['/', '\\']) && !inside.starts_with("\\u{") || text.contains(":/") || text.contains(":\\"));
        }
        match kind {
            // Attributes can bring in other files. A bracket after a value calls it.
            Kind::Mark => text != "#" && !(text == "(" && (is(i - 1, ")") || is(i - 1, "]") || is(i - 1, "}") || is(i - 1, "?") || test[i - 1].0 == Kind::Number)),
            Kind::Word if listed(PLAIN, text) => true,
            Kind::Word if listed(FORBIDDEN, text) => false,
            Kind::Word => {
                let (path, after_path) = (is(i + 1, ":") && is(i + 2, ":"), is(i - 1, ":") && is(i - 2, ":"));
                let called = is(i + 1, "(");
                if listed(WITH_CLOSURE, text) && called && !is(i + 2, "|") { return false; }
                if is(i - 1, ".") && !is(i - 2, ".") { return !(called || path) || listed(METHODS, text); }
                if is(i + 1, "!") && !is(i + 2, "=") { return listed(MACROS, text); }
                let kind_name = text.starts_with(|c: char| c.is_ascii_uppercase());
                if path && listed(PATHS, text) { return true; }
                if called || (path || after_path) && !kind_name { return listed(FUNCTIONS, text); }
                if path || after_path || kind_name || listed(PATHS, text) { return true; }
                // A listed name must not come to mean something else, and a bare name can be a helper.
                !listed(FUNCTIONS, text) && (places.iter().any(|p| p.contains(&i)) || names.iter().any(|(name, part)| *name == text && part.contains(&i)))
            }
            _ => true,
        }
    })
}

/// Every test that is new or changed is harmless.
fn tests_are_harmless(before: &str, after: &str) -> bool {
    let (Some(old), Some(new)) = (tokens(before), tokens(after)) else { return false };
    let known: Vec<_> = tests_in(&old).into_iter().map(|r| &old[r]).collect();
    tests_in(&new).into_iter().all(|r| known.contains(&&new[r.clone()]) || harmless(&new[r]))
}

/// Only values are different, or tests were added. A call, a name, an import or a changed test is
/// more than that. `exact` is for files with nothing but tests, where a value counts too.
fn routine(before: &str, after: &str, exact: bool) -> bool {
    let (Some(old), Some(mut new)) = (tokens(before), tokens(after)) else { return false };
    let known: Vec<_> = tests_in(&old).into_iter().map(|r| &old[r]).collect();
    for test in tests_in(&new).into_iter().rev() {
        if !known.contains(&&new[test.clone()]) { new.drain(test); }
    }
    blanked(&old, exact) == blanked(&new, exact) && tests_are_harmless(before, after)
}

/// Everything that belongs to tests: what stands under an attribute with that word.
fn test_code<'a>(t: &[Token<'a>]) -> Vec<&'a str> {
    let is = |i: usize, text: &str| t.get(i).is_some_and(|x| x.1 == text && x.0 != Kind::Text);
    let (mut out, mut i) = (Vec::new(), 0);
    while i < t.len() {
        let open = i + 1 + usize::from(is(i + 1, "!"));
        if !is(i, "#") || !is(open, "[") { i += 1; continue; }
        let mut end = closed(t, open);
        if !t[open..end].iter().any(|x| x.1 == "test") { i = end; continue; }
        if open > i + 1 { end = t.len(); }
        while is(end, "#") { end = closed(t, end + 1); }
        while end < t.len() && !is(end, ";") {
            let block = is(end, "{");
            end = if block || is(end, "(") || is(end, "[") { closed(t, end) } else { end + 1 };
            if block { break; }
        }
        out.extend(t[i..end.min(t.len())].iter().map(|x| x.1));
        i = end;
    }
    out
}

/// Whether tests would run something new that nobody has read. A new test that only compares is
/// not that. A removed one is left to `scan`. `exact` is for files with nothing but tests.
fn reaches(before: &str, after: &str, exact: bool) -> bool {
    let (Some(mut old), Some(mut new)) = (tokens(before), tokens(after)) else { return true };
    let known: Vec<Vec<Token>> = tests_in(&old).into_iter().map(|r| old[r].to_vec()).collect();
    for test in tests_in(&old).into_iter().rev() { old.drain(test); }
    for test in tests_in(&new).into_iter().rev() {
        if known.iter().any(|k| *k == new[test.clone()]) || harmless(&new[test.clone()]) { new.drain(test); }
    }
    if exact { old != new } else { test_code(&old) != test_code(&new) }
}

/// Open files where the tests do more than before. Asked before anything is run. Every other file
/// needs the owner anyway, once the change has been tested and reviewed.
pub(super) fn reaching_tests(dir: &Path, base: &str, commit: &str) -> Result<Vec<String>> {
    let source = |revision: &str, path: &str| git(dir, &["cat-file", "blob", &format!("{revision}:{path}")]);
    let mut found = Vec::new();
    for path in git(dir, &["diff", "--name-only", "-z", "--no-renames", "--no-ext-diff", "--diff-filter=AMT", base, commit, "--"])?.split('\0') {
        let lower = path.to_lowercase();
        if !lower.ends_with(".rs") || !open(&lower) { continue; }
        if reaches(&source(base, path).unwrap_or_default(), &source(commit, path)?, only_tests(&lower)) { found.push(path.to_owned()); }
    }
    Ok(found)
}

/// Files that need the owner, each once. Empty means the change is routine.
pub(super) fn scan(dir: &Path, base: &str, commit: &str) -> Result<Vec<String>> {
    let raw = git(dir, &["diff", "--raw", "-z", "--no-renames", "--no-abbrev", "--no-ext-diff", "--ignore-submodules=none", base, commit, "--"])?;
    let mut parts = raw.split('\0').filter(|p| !p.is_empty());
    let mut found = BTreeSet::new();
    while let Some(meta) = parts.next() {
        let path = parts.next().context("Unreadable diff")?;
        let fields: Vec<&str> = meta.trim_start_matches(':').split(' ').collect();
        let status = fields.get(4).copied().unwrap_or("X");
        let lower = path.to_lowercase();
        let name = lower.rsplit('/').next().unwrap_or_default();
        // Links and submodules can point a harmless name at something else.
        let special = fields.iter().take(2).any(|mode| matches!(*mode, "120000" | "160000"));
        if special || !matches!(status, "A" | "M" | "D")
            || !open(&lower) || matches!(name, "cargo.toml" | "cargo.lock" | "build.rs" | "rust-toolchain" | "rust-toolchain.toml" | ".gitattributes" | ".gitignore"
                | "agents.md" | "claude.md" | "gemini.md")
            || lower.contains("/.")
        {
            found.insert(path.to_owned());
            continue;
        }
        if lower.starts_with("locales/") {
            // New texts may be added. The ones the owner reads before he says yes stay as they are.
            let texts = |revision: &str| -> Result<serde_json::Value> {
                Ok(serde_json::from_str(&git(dir, &["cat-file", "blob", &format!("{revision}:{path}")])?)?)
            };
            let known: Vec<_> = ["translations", "english"].iter()
                .filter_map(|name| serde_json::from_str(&git(dir, &["cat-file", "blob", &format!("{base}:locales/{name}.json")]).ok()?).ok()).collect();
            if !texts(base).ok().zip(texts(commit).ok()).is_some_and(|(old, new)| only_adds(&old, &new) && !rewords(&old, &new, &known)) { found.insert(path.to_owned()); }
        }
        if !lower.ends_with(".rs") { continue; }
        let source = |revision: &str| git(dir, &["cat-file", "blob", &format!("{revision}:{path}")]);
        if status != "M" || !routine(&source(base)?, &source(commit)?, only_tests(&lower)) { found.insert(path.to_owned()); }
    }
    Ok(found.into_iter().collect())
}

/// Everything in the old value is still there, unchanged.
fn only_adds(old: &serde_json::Value, new: &serde_json::Value) -> bool {
    match (old.as_object(), new.as_object()) {
        (Some(old), Some(new)) => old.iter().all(|(key, value)| new.get(key).is_some_and(|now| only_adds(value, now))),
        _ => old == new,
    }
}

/// The Swedish text of every entry, with its key.
fn swedish(texts: &serde_json::Value) -> Vec<(&str, &str)> {
    match texts.get("messages").and_then(|m| m.as_object()) {
        Some(rows) => rows.iter().filter_map(|(key, row)| Some((key.as_str(), row.get(1)?.as_str()?))).collect(),
        None => texts.as_object().into_iter().flatten().map(|(key, _)| (key.as_str(), key.as_str())).collect(),
    }
}

/// The desktop looks up its older texts by the Swedish words. A new entry with the same words, or
/// with a pattern that fits them, would replace what an existing button or message says.
fn rewords(old: &serde_json::Value, new: &serde_json::Value, known: &[serde_json::Value]) -> bool {
    let before: BTreeSet<&str> = swedish(old).into_iter().map(|x| x.0).collect();
    let texts: Vec<&str> = known.iter().flat_map(swedish).map(|x| x.1).collect();
    swedish(new).into_iter().filter(|(key, _)| !before.contains(key))
        .any(|(_, text)| texts.iter().any(|known| text == *known || fits(text, known) || fits(known, text) || overlap(text, known)))
}

/// The fixed parts of a pattern. One without "{name}" has a single part.
fn literals(pattern: &str) -> Vec<&str> {
    let (mut parts, mut rest) = (Vec::new(), pattern);
    while let Some((before, after)) = rest.split_once('{') {
        let Some((_, tail)) = after.split_once('}') else { break };
        parts.push(before);
        rest = tail;
    }
    parts.push(rest);
    parts
}

/// Whether one message can be read both as the new pattern and as the known text, or as the known
/// text with a reason after it: "what failed: why". A known pattern that starts with a value fits
/// almost anything, so `fits` alone judges those.
fn overlap(new: &str, known: &str) -> bool {
    let (a, b) = (literals(new), literals(known));
    let letters = |parts: &[&str]| parts.iter().flat_map(|p| p.chars()).filter(|c| c.is_alphabetic()).count();
    if a.len() == 1 { return b.len() == 1 && new.strip_prefix(known).is_some_and(|rest| rest.starts_with(": ")); }
    if letters(&a) < 6 || b[0].is_empty() || b.len() > 1 && letters(&b) < 6 { return false; }
    // None stands for any value.
    let steps = |parts: &[&str]| {
        let mut out = Vec::new();
        for (i, part) in parts.iter().enumerate() {
            if i > 0 { out.push(None); }
            out.extend(part.chars().map(Some));
        }
        out
    };
    let (a, mut b) = (steps(&a), steps(&b));
    if b.iter().all(Option::is_some) { b.extend([Some(':'), Some(' '), None]); }
    let (mut todo, mut seen) = (vec![(0, 0)], BTreeSet::new());
    while let Some((i, j)) = todo.pop() {
        if !seen.insert((i, j)) { continue; }
        match (a.get(i), b.get(j)) {
            (None, None) => return true,
            (Some(None), other) => { todo.push((i + 1, j)); if other.is_some() { todo.push((i, j + 1)); } }
            (other, Some(None)) => { todo.push((i, j + 1)); if other.is_some() { todo.push((i + 1, j)); } }
            (Some(x), Some(y)) if x == y => todo.push((i + 1, j + 1)),
            _ => {}
        }
    }
    false
}

/// Whether the text can be read as this pattern with "{name}" for anything.
fn fits(pattern: &str, text: &str) -> bool {
    let mut parts = literals(pattern);
    let rest = parts.pop().unwrap_or_default();
    // The desktop does not use shorter patterns either.
    if parts.is_empty() || parts.iter().chain([&rest]).flat_map(|p| p.chars()).filter(|c| c.is_alphabetic()).count() < 6 { return false; }
    let Some(mut text) = text.strip_prefix(parts[0]) else { return false };
    for part in &parts[1..] {
        let Some((_, after)) = text.split_once(part) else { return false };
        text = after;
    }
    text.ends_with(rest)
}

/// Added and removed lines, without the lock file.
pub(super) fn lines(dir: &Path, base: &str, commit: &str) -> Result<i64> {
    let stat = git(dir, &["diff", "--text", "--numstat", "--no-renames", "--no-ext-diff", base, commit, "--"])?;
    Ok(stat.lines().filter(|l| !l.ends_with("Cargo.lock"))
        .map(|l| l.split('\t').take(2).filter_map(|n| n.parse::<i64>().ok()).sum::<i64>()).sum())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "fn work() -> u8 {\n    1\n}\n\n#[cfg(test)]\nmod tests {\n    use super::*;\n\n    #[test]\n    fn one() {\n        assert_eq!(work(), 1);\n    }\n}\n";

    #[test]
    fn a_test_may_be_added_but_not_changed_or_removed() {
        for (from, to, open) in [
            ("    1\n", "    2\n", true),
            ("    }\n}\n", "    }\n    #[test]\n    fn two() {}\n}\n", true),
            ("assert_eq!(work(), 1);", "work();", false),
            ("assert_eq!(work(), 1);", "assert_eq!(work(), 2);", false),
            ("one() {\n", "one() {\n        return;\n", false),
            ("#[test]\n    fn one() {\n        assert_eq!(work(), 1);\n    }\n", "", false),
            ("#[cfg(test)]\nmod tests", "mod tests", false),
        ] {
            assert!(FILE.contains(from));
            assert_eq!(routine(FILE, &FILE.replacen(from, to, 1), false), open, "{to}");
        }
        assert!(!routine("fn helper() { a(1) }\n", "fn helper() { a(2) }\n", true));
    }

    #[test]
    fn a_new_test_may_only_compare_and_draw() {
        let open = |body: &str| routine(FILE, &FILE.replacen("    }\n}\n", &format!("    }}\n    #[test]\n    fn two() {{ {body} }}\n}}\n"), 1), false);
        for body in [
            "assert_eq!(work(), 1);".replace("work()", "super::theme::S1").as_str(),
            "let c = pal(); for ink in [c.red, c.ochre] { assert!(contrast(ink, wash(c.ochre)) >= 4.5, \"{ink:?} \\u{e4a6}\"); }",
            "let mut h = Harness::new_ui(|ui| { ui.add(primary(\"Allow\")); }); h.run(); assert!(h.get_by_label(\"Allow\").rect().height() != 0.0);",
            "let size = [1.0_f32, 2.0].iter().map(|x| x.max(1.5)).sum::<f32>(); assert!((size - 3.5).abs() < 0.1);",
            "if !(2 > 1) { assert_ne!(egui::Color32::WHITE, egui::Color32::from_gray(3)); }",
        ] { assert!(open(body), "{body}"); }
        for body in [
            "std::fs::read(\"a\").unwrap();", "std::process::Command::new(\"a\");", "std::env::var(\"A\").unwrap();",
            "std::net::TcpStream::connect(\"a\");", "unsafe { danger(\"a\") }", "let p = \"C:/Users\";", "let p = \"C:\\\\Users\";", "let p = r\"C:\\Users\";",
            "let p = \"/etc\";", "let p = \"\\\\\\\\server\";", "include_str!(\"../../a\");", "helper();", "work();", "use std::fs as theme;",
            "let pal = remove; pal();", "[1].iter().map(remove);", "(remove)(1);", "[remove][0](1);", "let h = seed(); h.run();",
            "h.get_by_label(\"a\").click();", "extern \"C\" { fn f(); }", "#[path = \"a.rs\"] mod x;", "loop {}", "r#fs::read(1);", "x.r#remove();",
            "<Store as Default>::open(1);", "Store::open(1);", "macro_rules! assert { () => {} }",
            "let t = (seed,); t.0();", "let t = (1, 2); t.0();", "ui.add(helper);", "let seed = seed; ui.add(seed);", "[1].iter().map(|seed| 1); ui.add(seed);",
            "let Foo { seed: _ } = x; ui.add(seed);", "for seed in [1] {} ui.add(seed);", "{ let seed = 1; } ui.add(seed);", "let x: seed = 1; ui.add(seed);",
        ] { assert!(!open(body), "{body}"); }
    }

    #[test]
    fn tests_that_are_written_another_way_are_seen_too() {
        let add = |more: &str| FILE.replacen("    }\n}\n", &format!("    }}\n{more}\n}}\n"), 1);
        for (text, found) in [
            (add("#[test] fn two() { assert!(1 < 2); }"), false),
            (FILE.replacen("    1\n", "    std::process::id() as u8\n", 1), false), // Left to `scan`.
            (FILE.replace("assert_eq!(work(), 1);", ""), false),
            (add("#[test] fn two() { std::fs::read(\"a\").unwrap(); }"), true),
            (add("#[test] fn two() -> std::io::Result<()> { std::fs::remove_dir_all(\"a\") }"), true),
            (add("#[test] #[cfg(windows)] fn two() { std::fs::read(\"a\").unwrap(); }"), true),
            (add("#[cfg(windows)] #[test] fn two() { std::fs::read(\"a\").unwrap(); }"), true),
            (add("fn helper() { std::fs::read(\"a\").unwrap(); }"), true),
            (format!("{FILE}#[cfg(test)]\nmod more {{ static A: u8 = b(); }}\n"), true),
            (format!("{FILE}make! {{ #[test] fn two() {{ a() }} }}\n"), true),
            ("fn broken(\"".to_owned(), true),
        ] { assert_eq!(reaches(FILE, &text, false), found, "{text}"); }
        let helper = "fn settle(n: u8) { assert!(n > 1); }\n#[test] fn it() { settle(2); }\n";
        for (text, found) in [
            (helper.replace("assert!(n > 1);", "std::fs::read(\"a\");"), true),
            (helper.replace("settle(2)", "settle(3)"), true),
            (format!("{helper}#[test] fn two() {{ assert!(1 < 2); }}\n"), false),
        ] { assert_eq!(reaches(helper, &text, true), found, "{text}"); }
        assert!(reaches("", helper, true), "a new file");
    }

    #[test]
    fn a_new_text_may_not_replace_the_words_of_an_old_one() {
        let of = |text: &str| -> serde_json::Value { serde_json::from_str(text).unwrap() };
        let (rows, english) = (r#"{"messages":{"Allow":["Allow","Tillåt"],"Started {n}":["Started {n}","Startade {n} agenter"],"Could not {n}":["Could not {n}","Det gick inte. {n}"],"No backup":["No backup","Kunde inte spara. Avbröts."],"Tests off {n}":["Tests off {n}","Kunde inte tillåta tester: {n}"]}}"#, r#"{"nej":"no"}"#);
        let known = [of(rows), of(english)];
        for (text, found) in [("Tillåt alltid", false), ("Tillåt", true), ("nej", true), ("Startade {x} agenter", true), ("Startade {x}", true),
            ("Det gick inte. Disken är full", true), ("Startade", false),
            ("Kunde inte spara. Avbröts.: {x}", true), ("Kunde inte spara. Avbröts.: disken", true), ("Kunde inte t{x}llåta tester: disk{y}", true),
            ("Kunde inte läsa {x}", false), ("Sparade {x} filer", false)] {
            let mut new = of(rows);
            new["messages"]["New"] = serde_json::json!(["New", text]);
            assert_eq!(rewords(&known[0], &new, &known), found, "{text}");
            assert_eq!(rewords(&known[1], &serde_json::json!({"nej": "no", text: "new"}), &known), found && text != "nej", "{text}");
        }
    }

    #[test]
    fn open_files_read_nothing_from_the_computer() {
        for (name, file) in [("theme", include_str!("../../../jarvis-app/src/theme.rs")), ("horizon", include_str!("../../../jarvis-app/src/horizon.rs")),
            ("motion", include_str!("../../../jarvis-app/src/motion.rs")), ("fx", include_str!("../../../jarvis-app/src/fx.rs"))] {
            let file = file.replace("\r\n", "\n").replace("#[cfg(test)]\npub(crate) mod ", "#[cfg(test)]\nmod ");
            let words: Vec<_> = tokens(file.split("#[cfg(test)]\nmod ").next().unwrap()).unwrap().into_iter().map(|t| t.1).collect();
            for word in ["fs", "env", "process", "net", "unsafe"] { assert!(!words.contains(&word), "{name}: {word}"); }
        }
    }

    #[test]
    fn source_is_read_as_the_compiler_reads_it() {
        let text = r##"let a = 'a'; /* { /* */ " */ let s = "\"{"; let r = r#"" {"#; let c = ['"', '\'', '\u{7d}']; x.0.1; 1.5e3; b"\"{"; f::<'a>()"##;
        let list: Vec<_> = tokens(text).unwrap().into_iter().map(|t| t.1).collect();
        for part in ["'a'", r#""\"{""#, r##"r#"" {"#"##, "'\"'", r"'\''", r"'\u{7d}'", "1.5e3", r#"b"\"{""#] { assert!(list.contains(&part), "{part}: {list:?}"); }
        assert_eq!(list.iter().filter(|t| **t == "{").count(), 0, "{list:?}");
        assert!(tokens("\"open").is_none() && tokens("/* open").is_none());
        // Every open file can be read, or each change in it would stop without need.
        for file in [include_str!("../../../jarvis-app/src/theme.rs"), include_str!("../../../jarvis-app/src/horizon.rs"),
            include_str!("../../../jarvis-app/src/motion.rs"), include_str!("../../../jarvis-app/src/fx.rs"), include_str!("../../../jarvis-app/src/ui_tests.rs")] {
            let t = tokens(file).unwrap();
            for open in ["(", "[", "{"] {
                let close = match open { "(" => ")", "[" => "]", _ => "}" };
                let count = |x: &str| t.iter().filter(|t| t.0 == Kind::Mark && t.1 == x).count();
                assert_eq!(count(open), count(close));
            }
        }
    }
}
