//! Recipes: a job that went well, kept as a button. Running one starts an ordinary conversation with
//! the text as the owner's own message, so every question and permission works as if they had typed it.
use crate::model::*;
use crate::store::Store;
use anyhow::{ensure, Result};
use rusqlite::{params, OptionalExtension, Row};
use std::collections::BTreeMap;

const NAME_MOST: usize = 60;
const TEXT_MOST: usize = 8000;
const RECIPES: i64 = 100;
/// The heading above what the owner said after the first message.
const ALSO: &str = "Tänk också på det här från förra gången:";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Recipe {
    /// Empty until it is saved.
    pub id: String,
    pub name: String,
    /// What Anton is told. `{word}` is asked for before each run.
    pub text: String,
    /// The project folder, or empty.
    pub project: String,
    /// Which picture it has.
    pub icon: i64,
    /// What the owner answered the last time, by word.
    pub values: BTreeMap<String, String>,
    pub runs: i64,
    pub last_run: Option<i64>,
}

fn row(r: &Row) -> rusqlite::Result<Recipe> {
    Ok(Recipe {
        id: r.get(0)?, name: r.get(1)?, text: r.get(2)?, project: r.get(3)?, icon: r.get(4)?,
        values: serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or_default(), runs: r.get(6)?, last_run: r.get(7)?,
    })
}

const COLUMNS: &str = "id,name,text,project,icon,answers,runs,last_run";

/// The one used last comes first.
pub fn list(s: &Store) -> Result<Vec<Recipe>> {
    let mut st = s.conn().prepare_cached(&format!("SELECT {COLUMNS} FROM recipes ORDER BY coalesce(last_run,created) DESC, last_run IS NULL, rowid DESC"))?;
    let rows = st.query_map([], row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn get(s: &Store, id: &str) -> Result<Option<Recipe>> {
    Ok(s.conn().query_row(&format!("SELECT {COLUMNS} FROM recipes WHERE id=?1"), [id], row).optional()?)
}

/// Adds the recipe, or changes the one with its id. Returns the id.
pub fn save(s: &Store, r: &Recipe) -> Result<String> {
    let (name, text) = (r.name.trim(), r.text.trim());
    ensure!(!name.is_empty() && name.chars().count() <= NAME_MOST, "Skriv ett namn på receptet, högst 60 tecken.");
    ensure!(!text.is_empty() && text.chars().count() <= TEXT_MOST, "Skriv vad Anton ska göra, högst 8 000 tecken.");
    let id = if r.id.is_empty() { new_id() } else { r.id.clone() };
    s.retry_write(|| {
        let n = s.conn().execute("UPDATE recipes SET name=?2,text=?3,project=?4,icon=?5 WHERE id=?1", params![id, name, text, r.project.trim(), r.icon])?;
        if n == 0 {
            let all: i64 = s.conn().query_row("SELECT count(*) FROM recipes", [], |r| r.get(0))?;
            ensure!(all < RECIPES, "Det finns redan 100 recept. Ta bort ett först.");
            s.conn().execute("INSERT INTO recipes(id,name,text,project,icon,created) VALUES(?1,?2,?3,?4,?5,?6)", params![id, name, text, r.project.trim(), r.icon, now_ms()])?;
        }
        Ok(())
    })?;
    Ok(id)
}

pub fn remove(s: &Store, id: &str) -> Result<()> {
    s.retry_write(|| Ok(s.conn().execute("DELETE FROM recipes WHERE id=?1", [id])?))?;
    Ok(())
}

/// Remembers the answers for the next time.
pub fn ran(s: &Store, id: &str, values: &BTreeMap<String, String>) -> Result<()> {
    let values = serde_json::to_string(values)?;
    s.retry_write(|| Ok(s.conn().execute("UPDATE recipes SET runs=runs+1,last_run=?2,answers=?3 WHERE id=?1", params![id, now_ms(), values])?))?;
    Ok(())
}

/// Where the words in braces are. Code often has braces too, so only short names on one line count.
fn slots(text: &str) -> Vec<(std::ops::Range<usize>, &str)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(open) = text[from..].find('{').map(|i| from + i) {
        let Some(len) = text[open + 1..].find(['{', '}', '\n']) else { break };
        let end = open + 1 + len;
        let name = &text[open + 1..end];
        let good = text[end..].starts_with('}') && name.chars().next().is_some_and(char::is_alphabetic)
            && name.chars().count() <= 40 && !name.ends_with(' ')
            && name.chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
            // `${name}` belongs to a script.
            && !text[..open].ends_with('$');
        if good { out.push((open..end + 1, name)); }
        from = if good { end + 1 } else { end.max(open + 1) };
    }
    out
}

/// What must be answered before the recipe runs, in the order it is written.
pub fn asks(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (_, name) in slots(text) {
        if !out.iter().any(|n| n == name) { out.push(name.to_owned()); }
    }
    out
}

/// The text with the answers in it. An answer is never read as another question.
pub fn fill(text: &str, values: &BTreeMap<String, String>) -> String {
    let mut out = String::new();
    let mut from = 0;
    for (at, name) in slots(text) {
        out.push_str(&text[from..at.start]);
        out.push_str(values.get(name).map_or(&text[at.clone()], |v| v.trim()));
        from = at.end;
    }
    out + &text[from..]
}

/// Words that only say yes or thanks. They mean nothing the next time.
fn is_small_talk(text: &str) -> bool {
    let plain: String = text.to_lowercase().chars().filter(|c| c.is_alphanumeric() || c.is_whitespace()).collect();
    let words: Vec<&str> = plain.split_whitespace().collect();
    words.len() <= 4 && words.iter().all(|w| matches!(*w,
        "ja" | "jo" | "japp" | "nej" | "ok" | "okej" | "tack" | "bra" | "fint" | "perfekt" | "snyggt" | "gör" | "det" | "kör" | "fortsätt" | "hela" | "så" | "mycket"
        | "yes" | "no" | "okay" | "thanks" | "thank" | "you" | "good" | "great" | "perfect" | "nice" | "go" | "on" | "ahead" | "continue" | "do" | "it"))
}

/// A recipe made from a conversation: what the owner asked for, and what they corrected on the way.
pub fn from_chat(s: &Store, chat: &str) -> Result<Recipe> {
    let team = s.team(chat)?;
    // Files that were attached are not there the next time.
    let said: Vec<String> = s.messages(chat, 2000)?.into_iter().filter(|m| m.from == USER)
        .map(|m| m.text.lines().filter(|l| !l.starts_with("Bifogad fil: ")).collect::<Vec<_>>().join("\n").trim().to_owned())
        .filter(|t| !t.is_empty()).collect();
    let (first, rest) = said.split_first().ok_or_else(|| anyhow::anyhow!("Det finns inget jobb att spara i den här tråden än."))?;
    let mut text = first.clone();
    let rest: Vec<&String> = rest.iter().filter(|t| !is_small_talk(t)).collect();
    if !rest.is_empty() {
        text.push_str(&format!("\n\n{ALSO}"));
        for more in rest { text.push_str(&format!("\n- {}", more.replace('\n', "\n  "))); }
    }
    let project = if std::path::Path::new(&team.project_path).ends_with(chat) { String::new() } else { team.project_path };
    Ok(Recipe {
        name: crate::supervisor::one_line(if team.description.is_empty() { first } else { &team.description }, NAME_MOST - 1),
        text: text.chars().take(TEXT_MOST).collect(), project, ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recipe_is_saved_changed_used_and_removed() {
        let s = Store::open_in_memory().unwrap();
        assert!(save(&s, &Recipe { name: " ".into(), text: "x".into(), ..Default::default() }).is_err());
        let first = save(&s, &Recipe { name: "Nyheter".into(), text: "Skriv om {version}".into(), ..Default::default() }).unwrap();
        let second = save(&s, &Recipe { name: "Städa".into(), text: "Städa".into(), icon: 3, ..Default::default() }).unwrap();
        let values: BTreeMap<_, _> = [("version".to_owned(), "2.0".to_owned())].into();
        ran(&s, &first, &values).unwrap();
        let mut r = get(&s, &first).unwrap().unwrap();
        assert_eq!((r.runs, &r.values), (1, &values));
        r.name = "Nyheter i programmet".into();
        assert_eq!(save(&s, &r).unwrap(), first);
        let all = list(&s).unwrap();
        assert_eq!(all.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["Nyheter i programmet", "Städa"]);
        assert_eq!((all[0].runs, all[1].icon), (1, 3));
        remove(&s, &first).unwrap();
        assert_eq!(list(&s).unwrap().iter().map(|r| r.id.clone()).collect::<Vec<_>>(), [second]);
    }

    #[test]
    fn only_plain_words_in_braces_are_questions() {
        let text = "Skriv nyheter för {version} på {språk}, och {version} igen. fn a() { b } ${HOME} {0} {} {a\nb} {x";
        assert_eq!(asks(text), ["version", "språk"]);
        let values = [("version", "{språk}"), ("språk", " svenska ")].map(|(a, b)| (a.to_owned(), b.to_owned())).into();
        assert_eq!(fill("{version} på {språk}: { b } ${HOME} {annat}", &values), "{språk} på svenska: { b } ${HOME} {annat}");
        assert_eq!(asks("{{namn}}"), ["namn"]);
    }

    #[test]
    fn a_conversation_becomes_the_first_message_and_the_corrections() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Store::open(&dir.path().join("jarvis.db")).unwrap();
        let project = dir.path().join("shop");
        std::fs::create_dir(&project).unwrap();
        let own = crate::threads::create(&mut s, dir.path(), "", None).unwrap();
        assert!(from_chat(&s, &own.id).is_err());
        let chat = crate::threads::create(&mut s, dir.path(), "Nyheter", Some(&project.display().to_string())).unwrap();
        for (from, to, text) in [
            (USER, crate::assistant::NAME, "Skriv nyheter för version 2.\nBifogad fil: C:\\bild.png"), (crate::assistant::NAME, USER, "Klart."),
            (USER, crate::assistant::NAME, "Kortare.\nOch utan utropstecken."), (USER, crate::assistant::NAME, "Tack, perfekt!"),
        ] {
            s.post_display_message(&chat.id, from, to, text).unwrap();
        }
        let r = from_chat(&s, &chat.id).unwrap();
        assert_eq!(r.name, "Nyheter");
        assert_eq!(r.text, format!("Skriv nyheter för version 2.\n\n{ALSO}\n- Kortare.\n  Och utan utropstecken."));
        assert_eq!(std::path::Path::new(&r.project), project);
        s.post_display_message(&own.id, USER, crate::assistant::NAME, "Vad är klockan i Tokyo?").unwrap();
        assert_eq!(from_chat(&s, &own.id).unwrap().project, "");
    }
}
