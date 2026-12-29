//! The messages that match the search in the sidebar. Reading every loaded message takes
//! milliseconds with many threads, so it waits until the query or a conversation has changed.
use crate::language::Words;
use crate::state::{Snapshot, TeamView};
use jarvis_core::model::{Message, USER};
use std::{rc::Rc, sync::Arc};

pub struct Hit {
    pub at: i64,
    /// None for the main chat.
    pub target: Option<String>,
    pub label: String,
    pub who: String,
    pub snippet: String,
    pub message: String,
}

#[derive(Default)]
pub struct Found {
    query: String,
    words: Option<Words>,
    /// The messages, chat name and lead of each chat that was read.
    read: Vec<(Arc<Vec<Message>>, String, String)>,
    hits: Rc<Vec<Hit>>,
}

impl Found {
    /// The latest messages that contain `query`, which is in lower case.
    pub fn look(&mut self, snap: &Snapshot, words: Words, query: &str) -> Rc<Vec<Hit>> {
        if query.is_empty() {
            *self = Self::default();
        } else if self.query != query || self.words != Some(words) || !self.is_current(snap) {
            *self = Self {
                query: query.to_owned(),
                words: Some(words),
                read: snap.chats().map(|t| (t.messages.clone(), t.chat_name.clone(), lead(t).to_owned())).collect(),
                hits: Rc::new(search(snap, words, query)),
            };
        }
        self.hits.clone()
    }

    fn is_current(&self, snap: &Snapshot) -> bool {
        let mut chats = snap.chats();
        self.read.iter().all(|(messages, name, was)| chats.next()
            .is_some_and(|t| Arc::ptr_eq(messages, &t.messages) && *name == t.chat_name && was == lead(t)))
            && chats.next().is_none()
    }
}

fn lead(t: &TeamView) -> &str {
    t.lead().map_or("", |m| m.name.as_str())
}

fn search(snap: &Snapshot, words: Words, query: &str) -> Vec<Hit> {
    let mut hits = Vec::new();
    for t in snap.chats() {
        let is_j = jarvis_core::assistant::is_direct(t.id());
        let label = crate::home::title(words, &t.chat_name);
        let target = if t.id() == jarvis_core::assistant::ID { None } else { Some(t.id().to_string()) };
        let lead_label = if is_j { "Anton" } else { "Lead" };
        for m in t.messages.iter() {
            if !t.owner_message(m) {
                continue;
            }
            let text = jarvis_core::threads::links::plain(&m.text);
            if text.to_lowercase().contains(query) {
                let who = if m.from == USER { words.text("You").to_owned() } else { crate::conv::speaker(m, lead_label) };
                let snippet = jarvis_core::supervisor::one_line(&text, 72);
                hits.push(Hit { at: m.created_at, target: target.clone(), label: label.clone(), who, snippet, message: m.id.clone() });
            }
        }
    }
    hits.sort_by_key(|h| std::cmp::Reverse(h.at));
    hits.truncate(12);
    hits
}

#[test]
fn a_search_reads_the_messages_again_only_when_something_has_changed() {
    use jarvis_core::{assistant, model::LogKind, supervisor::Supervisor};
    let dir = tempfile::tempdir().unwrap();
    let sup = Supervisor::new(dir.path().join("jarvis.db"), dir.path().into(), "fixture".into(), Arc::new(|_| None));
    let mut app = super::JarvisApp::headless(&egui::Context::default(), dir.path().into(), sup).unwrap();
    let id = assistant::ensure(&mut app.store, dir.path()).unwrap().id;
    app.store.post_display_message(&id, assistant::NAME, USER, "The Lighthouse is ready").unwrap();
    app.refresh();
    let en = Words::new("en");
    let mut found = Found::default();
    let first = found.look(&app.snap, en, "lighthouse");
    assert_eq!(first.len(), 1);
    assert!(Rc::ptr_eq(&first, &found.look(&app.snap, en, "lighthouse")), "nothing changed");

    // An agent that works writes to the log many times a second.
    app.store.add_log(&id, assistant::NAME, LogKind::Tool, "Read: lighthouse.rs").unwrap();
    app.refresh();
    assert!(Rc::ptr_eq(&first, &found.look(&app.snap, en, "lighthouse")), "no conversation changed");

    app.store.post_display_message(&id, USER, assistant::NAME, "Paint the lighthouse").unwrap();
    app.refresh();
    assert_eq!(found.look(&app.snap, en, "lighthouse").len(), 2);
    assert_eq!(found.look(&app.snap, en, "ready").len(), 1);
    assert!(found.look(&app.snap, en, "").is_empty());
}
