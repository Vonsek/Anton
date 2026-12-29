//! A continued session keeps the instructions it began with: Codex, OpenCode and Antigravity only
//! get them once, and Claude Code records its system prompt per conversation. What the owner or an
//! update of the app has changed since then therefore goes with the next message.
use super::*;
use std::collections::BTreeMap;

/// The app's own instructions to Anton, which only an update changes.
pub(super) const BASE: &str = "How Anton works";

fn key(member: &str) -> String {
    format!("instructions:{member}")
}

/// The changed sections, and what to remember once the turn has started.
/// A session from before a section was recorded only gets later changes of it. The app's own
/// instructions are sent to it, because they have changed since then.
pub(super) fn changed(s: &Store, member: &str, resuming: bool, sections: &[(&str, &str)]) -> Result<(String, String)> {
    let now: BTreeMap<&str, String> = sections.iter()
        .map(|(title, text)| (*title, crate::archive::sha256_hex(text.trim().as_bytes()))).collect();
    let before: Option<BTreeMap<String, String>> = s.get_meta(&key(member)).and_then(|raw| serde_json::from_str(&raw).ok());
    let mut news = String::new();
    if resuming {
        let before = before.unwrap_or_default();
        for (title, text) in sections {
            if before.get(*title).map_or(*title == BASE, |old| *old != now[title]) {
                let text = if text.trim().is_empty() { "Nothing. The earlier text no longer applies." } else { text.trim() };
                news.push_str(&format!("\n## {title}\n{text}\n"));
            }
        }
        if !news.is_empty() {
            news = format!("# Updated instructions\nThese have changed since this session began. They replace the earlier text.\n{news}");
        }
    }
    Ok((news, serde_json::to_string(&now)?))
}

pub(super) fn save(s: &Store, member: &str, state: &str) -> Result<()> {
    if s.get_meta(&key(member)).as_deref() != Some(state) {
        s.set_meta(&key(member), state)?;
    }
    Ok(())
}

#[test]
fn an_update_of_the_app_reaches_a_continued_conversation_once() {
    let s = Store::open_in_memory().unwrap();
    let turn = |resuming, base: &str, rules: &str| {
        let (news, state) = changed(&s, "anton", resuming, &[(BASE, base), ("House rules", rules)]).unwrap();
        save(&s, "anton", &state).unwrap();
        news
    };
    // A conversation from before this was recorded.
    let news = turn(true, "New ways", "Swedish");
    assert!(news.contains("New ways") && !news.contains("Swedish"), "{news}");
    assert_eq!(turn(true, "New ways", "Swedish"), "");
    assert!(turn(true, "Newer ways", "Swedish").contains("Newer ways"));
    assert_eq!(turn(false, "Newest ways", "English"), "", "a new session has it in its system prompt");
    // The version before this one saved the other sections.
    s.set_meta(&key("anton"), &serde_json::json!({"House rules": "old"}).to_string()).unwrap();
    let news = turn(true, "New ways", "Swedish");
    assert!(news.contains("New ways") && news.contains("Swedish"), "{news}");
}
