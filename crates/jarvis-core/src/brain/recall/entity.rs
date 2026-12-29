//! A contradiction in an explicit role can disqualify an automatic source.
//! Keep prepositions, case and accents that ordinary word matching discards.
use super::{text, Doc};

fn single(question: &str) -> Option<&str> {
    let body = question.trim().strip_suffix('?')?.trim_end();
    if question.len() > 320 || body.contains(['?', ';', ',', '\n']) || text::forbids(body)
        || body.split_whitespace().any(|w| matches!(w, "och" | "eller" | "om" | "and" | "or" | "if")) {
        return None;
    }
    Some(body)
}

// Only an explicitly marked, quoted label at the end of the question.
fn label(body: &str) -> Option<&str> {
    let mut parts = body.split(['"', '“', '”']);
    let cue = parts.next()?.split_whitespace().next_back()?;
    let value = parts.next()?.trim();
    if value.is_empty() || !parts.next()?.is_empty() || parts.next().is_some() { return None; }
    matches!(cue, "märkt" | "etiketten" | "marked" | "labelled" | "labeled" | "label")
        .then_some(value)
}

fn name(word: &str) -> bool {
    let mut letters = word.chars();
    letters.next().is_some_and(char::is_uppercase) && !letters.as_str().is_empty() && letters.all(char::is_lowercase)
}

pub(super) fn conflicts(query: &str, doc: &Doc) -> bool {
    if doc.extra.trim().is_empty() || query == doc.main { return false; }
    let (Some(asked), Some(previous)) = (single(query), single(&doc.main)) else { return false };
    if let (Some(a), Some(b)) = (label(asked), label(previous)) {
        let wanted = a.to_lowercase();
        return wanted != b.to_lowercase() && !doc.extra.to_lowercase().contains(&wanted);
    }

    // Outside quoted labels, require the same wording in the same order
    // except for a recipient or an exact exchange of origin and destination.
    let a: Vec<_> = asked.split_whitespace().collect();
    let b: Vec<_> = previous.split_whitespace().collect();
    if a.len() != b.len() { return false; }
    let mut changed = (0..a.len()).filter(|&i| a[i] != b[i]);
    let Some(i) = changed.next() else { return false };
    if i == 0 || !name(a[i]) || !name(b[i]) { return false; }
    let Some(j) = changed.next() else {
        // An answer may explicitly mention another name for the same person.
        return matches!(a[i - 1], "till" | "åt" | "to")
            && a.iter().skip(1).filter(|word| name(word)).count() == 1
            && !doc.extra.to_lowercase().contains(&a[i].to_lowercase());
    };
    changed.next().is_none() && a[i] == b[j] && a[j] == b[i]
        && matches!((a[i - 1], a[j - 1]), ("från", "till") | ("from", "to"))
}
