//! The names a speech model cannot know: the owner's word list, projects, teams and threads,
//! and the English terms that developers mix into their own language. They never leave the computer.

use jarvis_core::{prefs::Prefs, store::Store};
use std::sync::Mutex;

/// More phrases than this start to pull ordinary words towards them.
const MOST: usize = 200;
const TERMS: &[&str] = &[
    "API", "backend", "frontend", "branch", "build", "bugg", "cache", "code review", "commit", "container", "dashboard",
    "debugga", "deploy", "deploya", "Docker", "endpoint", "feature", "Figma", "JavaScript", "JSON", "Kubernetes", "Linux",
    "localhost", "login", "merge", "merga", "merge conflict", "MCP", "Node", "npm", "OpenAI", "pipeline", "Playwright",
    "Postgres", "prompt", "pull request", "push", "pusha", "Python", "React", "refaktorera", "release", "repo", "RunPod",
    "Rust", "server", "sidebar", "SQLite", "staging", "Tailscale", "terminal", "token", "TypeScript", "Vercel", "webhook",
    "Windows", "workflow", "worktree",
];

/// What the model writes for a few terms, and what was said. Only spellings that are never ordinary Swedish.
const MISHEARD: &[(&str, &str)] = &[
    ("kod review", "code review"),
    ("märga-konflikt", "merge-konflikt"),
    ("da vinci resolver", "DaVinci Resolve"),
    ("da vinci resolve", "DaVinci Resolve"),
    ("superbasen", "Supabase"),
    ("superbase", "Supabase"),
    ("work tre", "worktree"),
    ("work3", "worktree"),
    ("rundbod", "RunPod"),
    ("rumpod", "RunPod"),
];

static NAMES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Reads the names of today's projects, teams and threads, the newest first.
pub fn learn(store: &Store) {
    let mut names: Vec<String> = store.projects().unwrap_or_default().into_iter().map(|p| p.name).collect();
    for team in store.workspaces().unwrap_or_default().iter().rev() {
        let name = jarvis_core::assistant::chat_name(store, team);
        if name != jarvis_core::threads::UNTITLED {
            names.push(name.to_owned());
        }
    }
    *NAMES.lock().unwrap_or_else(|e| e.into_inner()) = names;
}

pub fn list(prefs: &Prefs) -> Vec<String> {
    let names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    pick(prefs.voice_glossary.iter().map(String::as_str).chain(TERMS.iter().copied()).chain(names.iter().map(String::as_str)))
}

fn pick<'a>(all: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    all.map(str::trim)
        .filter(|w| (3..=40).contains(&w.chars().count()) && w.chars().any(char::is_alphabetic))
        .filter(|w| seen.insert(w.to_lowercase()))
        .take(MOST).map(str::to_owned).collect()
}

/// Corrects the known mishearings and keeps a capital at the start of a sentence.
pub fn tidy(text: &str) -> String {
    let mut text: Vec<char> = text.chars().collect();
    for (wrong, right) in MISHEARD {
        let wrong: Vec<char> = wrong.chars().collect();
        let mut at = 0;
        while at + wrong.len() <= text.len() {
            let end = at + wrong.len();
            let alone = (at == 0 || !text[at - 1].is_alphanumeric()) && text.get(end).is_none_or(|c| !c.is_alphanumeric());
            if alone && text[at..end].iter().zip(&wrong).all(|(a, b)| a.to_lowercase().eq(b.to_lowercase())) {
                let mut new: Vec<char> = right.chars().collect();
                if text[at].is_uppercase() {
                    new[0] = new[0].to_uppercase().next().unwrap_or(new[0]);
                }
                let length = new.len();
                text.splice(at..end, new);
                at += length;
            } else {
                at += 1;
            }
        }
    }
    text.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_mishearings_are_corrected_and_ordinary_words_are_left() {
        assert_eq!(tidy("Kod review är klar, öppna da vinci resolver."), "Code review är klar, öppna DaVinci Resolve.");
        assert_eq!(tidy("Kolla superbase och superbaserna."), "Kolla Supabase och superbaserna.");
        assert_eq!(tidy("Vi har en bransch."), "Vi har en bransch.");
        assert_eq!(tidy(""), "");
    }

    #[test]
    fn names_come_once_and_the_list_has_an_end() {
        assert_eq!(pick(["Anton", " anton ", "x", "2026", "Min sida"].into_iter()), ["Anton", "Min sida"]);
        let many: Vec<String> = (0..500).map(|i| format!("projekt {i}")).collect();
        assert_eq!(pick(many.iter().map(String::as_str)).len(), MOST);
    }
}
