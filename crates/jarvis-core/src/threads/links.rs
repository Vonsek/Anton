//! Links between conversations: `[title](#conversation)`, or `[title](#conversation/message)`.
//! Anton writes them, the window opens them, and lists show only the title.
use super::*;
use std::borrow::Cow;

/// The longest address that is read as a link.
const ADDRESS: usize = 160;

/// The conversation an address leads to, and the message in it.
pub fn target(address: &str) -> Option<(&str, Option<&str>)> {
    let rest = address.strip_prefix('#').filter(|rest| rest.len() < ADDRESS)?;
    let (chat, message) = rest.split_once('/').map_or((rest, None), |(chat, message)| (chat, Some(message)));
    // A heading on a web page is written the same way, such as #install. IDs of projects are 12 signs.
    let known = is_direct(chat) || chat.len() == 12 && chat.bytes().all(|b| b.is_ascii_hexdigit());
    let plain = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    (known && plain(chat) && message.is_none_or(plain)).then_some((chat, message))
}

/// A link to a conversation. Brackets in the title would end it too early.
pub fn link(title: &str, chat: &str) -> String {
    let title: String = title.chars().map(|c| match c { '[' => '(', ']' => ')', '\\' | '`' => ' ', c => c }).collect();
    format!("[{}](#{chat})", title.trim())
}

/// The text with the title in place of each link to a conversation, for lists, speech and copies.
pub fn plain(text: &str) -> Cow<'_, str> {
    if !text.contains("](#") { return text.into(); }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(middle) = rest.find("](#") {
        let (before, address) = (&rest[..middle], &rest[middle + 2..]);
        let end = address.bytes().take(ADDRESS).position(|b| b == b')').filter(|&end| target(&address[..end]).is_some());
        if let Some((end, open)) = end.zip(before.rfind('[')) {
            out.push_str(&before[..open]);
            out.push_str(&before[open + 1..]);
            rest = &address[end + 1..];
        } else {
            out.push_str(&rest[..middle + 2]);
            rest = address;
        }
    }
    out.push_str(rest);
    out.into()
}

/// One line for a list: what the text says, without its links, headings, marks and quotes.
pub fn preview(text: &str, most: usize) -> String {
    let text = plain(text);
    let mut code = false;
    let said: Vec<String> = text.lines().map(str::trim).filter_map(|line| {
        if line.starts_with("```") {
            code = !code;
            return None;
        }
        if code { return Some(line.to_owned()); }
        // A quote says what is answered. A row of signs is a line or a part of a table.
        if line.starts_with('>') || line.chars().all(|c| "-*_=|: ".contains(c)) { return None; }
        let head = line.trim_start_matches('#');
        let line = if head.starts_with(' ') { head } else { line };
        let line = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")).unwrap_or(line);
        Some(line.replace("**", "").replace('`', ""))
    }).collect();
    let said = said.join(" ");
    crate::supervisor::one_line(if said.trim().is_empty() { &text } else { &said }, most)
}

/// The conversations a text links to, in the order they are named.
pub fn linked(text: &str) -> Vec<&str> {
    text.match_indices("](#").filter_map(|(at, _)| {
        let address = &text[at + 2..];
        let end = address.bytes().take(ADDRESS).position(|b| b == b')')?;
        Some(target(&address[..end])?.0)
    }).collect()
}

/// The ID in what an agent calls a conversation: the ID itself, `#id` or the whole link.
pub(crate) fn id(name: &str) -> &str {
    linked(name).first().copied().unwrap_or(name.trim().trim_start_matches('#'))
}

/// Work the main chat gave a thread.
pub struct Brief {
    pub id: String,
    pub at: i64,
    pub answered: Option<i64>,
}

/// Every brief this thread got, oldest first.
pub fn briefs(store: &Store, thread: &str) -> Result<Vec<Brief>> {
    let mut st = store.conn().prepare_cached(
        "SELECT m.id,m.created_at,(SELECT r.created_at FROM messages r WHERE r.id='result-'||m.id)
         FROM messages m WHERE m.team_id=?1 AND m.sender=?2 ORDER BY m.created_at,m.rowid",
    )?;
    let rows = st.query_map([thread, REQUEST], |r| Ok(Brief { id: r.get(0)?, at: r.get(1)?, answered: r.get(2)? }))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_addresses_of_conversations_are_links() {
        let id = format!("{ID}-0a1b2c3d4e5f");
        assert_eq!(target(&format!("#{id}")), Some((id.as_str(), None)));
        assert_eq!(target(&format!("#{id}/result-9")), Some((id.as_str(), Some("result-9"))));
        assert_eq!(target(&format!("#{ID}")), Some((ID, None)));
        assert_eq!(target("#0a1b2c3d4e5f"), Some(("0a1b2c3d4e5f", None)));
        for other in ["", "#", "#install", "https://a.example/#anton-direct", "#anton-directory", "#anton-direct/", "#anton-direct/a b", "#anton-direct-å", "#../x"] {
            assert_eq!(target(other), None, "{other}");
        }
        assert_eq!(target(&format!("#{ID}-{}", "a".repeat(400))), None);
    }

    #[test]
    fn a_preview_holds_the_words_and_not_the_marks() {
        assert_eq!(preview("> Which day?\n\n## So it *hangs*\n\n- **Build** `a_b.rs`\n- [Rome](#anton-direct)\n\n| A | B |\n|---|---|", 90),
            "So it *hangs* Build a_b.rs Rome | A | B |");
        assert_eq!(preview("```sh\nrm -- **\n```\n#1 is done", 90), "rm -- ** #1 is done");
        assert_eq!(preview("one two three", 7), "one two…");
        for only in ["> quoted", "---", "**"] { assert_eq!(preview(only, 90), only); }
        assert_eq!(preview("", 90), "");
    }

    #[test]
    fn a_preview_has_words_and_no_marks() {
        let text = format!("## Klart\n- Den **måste föras över** till {} först.\n- Kör `a_b * 2`.", link("Kassan", ID));
        assert_eq!(preview(&text, 200), "Klart Den måste föras över till Kassan först. Kör a_b * 2.");
        assert_eq!(preview("5 * 5 = 25, #1 och 3-4", 200), "5 * 5 = 25, #1 och 3-4");
        assert_eq!(preview("**abcdef**", 3), "abc…", "a mark was cut in half");
    }

    #[test]
    fn a_link_reads_back_as_its_title() {
        let made = link("Fix [the] export\\", &format!("{ID}-1"));
        assert_eq!(made, "[Fix (the) export](#anton-direct-1)");
        let text = format!("I started {made} and [the guide](https://a.example/x). See [that](#top) and {}.", link("Rome", ID));
        assert_eq!(plain(&text), "I started Fix (the) export and [the guide](https://a.example/x). See [that](#top) and Rome.");
        assert_eq!(linked(&text), ["anton-direct-1", ID]);
        assert!(matches!(plain("no links [here]"), Cow::Borrowed(_)));
        // Unfinished or damaged text stays as it was written.
        for odd in ["[a](#anton-direct", "](#anton-direct)", "[a](#anton-direct-å)", "å](#"] { assert_eq!(plain(odd), odd); }
        let many = "](#".repeat(50_000);
        assert_eq!(plain(&many), many);
    }
}
