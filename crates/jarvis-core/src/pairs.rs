//! Two proposals: two threads get the same job and solve it each in their own way, so that the
//! owner can put them side by side and go on with one. Each is an ordinary thread otherwise.
use crate::store::Store;
use crate::threads;
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

pub const LETTERS: [&str; 2] = ["A", "B"];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pair {
    pub other: String,
    /// "A" or "B".
    pub letter: String,
    /// What the owner wants this one to aim for.
    pub idea: String,
}

fn key(id: &str) -> String {
    format!("pair:{id}")
}

/// The pair this thread belongs to, until the owner has chosen.
pub fn of(store: &Store, id: &str) -> Option<Pair> {
    let raw = store.get_meta(&key(id)).filter(|raw| !raw.is_empty())?;
    serde_json::from_str(&raw).ok()
}

pub fn link(store: &Store, ids: [&str; 2], ideas: [&str; 2]) -> Result<()> {
    ensure!(ids[0] != ids[1] && ids.iter().all(|id| threads::is_thread(id)), "Det är ingen tråd");
    for n in 0..2 {
        let pair = Pair { other: ids[1 - n].into(), letter: LETTERS[n].into(), idea: ideas[n].trim().into() };
        store.set_meta(&key(ids[n]), &serde_json::to_string(&pair)?)?;
    }
    Ok(())
}

/// The owner has chosen. The thread is an ordinary one again, and so is the other.
/// Returns the one that was not chosen.
pub fn choose(store: &Store, id: &str) -> Result<Option<String>> {
    let Some(pair) = of(store, id) else { return Ok(None) };
    for id in [id, &pair.other] { store.set_meta(&key(id), "")?; }
    Ok(Some(pair.other))
}

/// What the agent needs to know, so that the two do not end up the same.
pub(crate) fn protocol(store: &Store, id: &str) -> String {
    let Some(pair) = of(store, id) else { return String::new() };
    let mut out = format!("\n\n# Two proposals\nThe owner gave the same job to two threads and compares the results side by side. You are proposal {}. \
        Work alone: do not read, message or copy the other thread. Make a complete result that can be judged as it is. \
        End with at most five short sentences: what you made, what sets it apart, and its greatest weakness.", pair.letter);
    if !pair.idea.is_empty() {
        out.push_str(&format!(" The owner wants this proposal to aim for: {}", serde_json::Value::from(pair.idea)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_threads_know_their_own_aim_until_the_owner_has_chosen() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Store::open(&dir.path().join("jarvis.db")).unwrap();
        let [a, b, c] = ["A", "B", "C"].map(|name| threads::create(&mut s, dir.path(), name, None).unwrap().id);
        assert!(link(&s, [&a, &a], ["", ""]).is_err() && link(&s, [&a, crate::assistant::ID], ["", ""]).is_err());
        link(&s, [&a, &b], ["Så enkelt som möjligt", " "]).unwrap();
        assert_eq!(of(&s, &a).unwrap(), Pair { other: b.clone(), letter: "A".into(), idea: "Så enkelt som möjligt".into() });
        assert!(protocol(&s, &a).contains("You are proposal A") && protocol(&s, &a).contains("Så enkelt som möjligt"));
        assert!(protocol(&s, &b).contains("You are proposal B") && !protocol(&s, &b).contains("aim for"));
        assert!(protocol(&s, &c).is_empty());
        assert_eq!(choose(&s, &b).unwrap(), Some(a.clone()));
        assert!(of(&s, &a).is_none() && of(&s, &b).is_none() && protocol(&s, &b).is_empty());
        assert_eq!(choose(&s, &b).unwrap(), None);
    }
}
