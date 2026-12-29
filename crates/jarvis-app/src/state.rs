//! A read-only snapshot of everything the UI shows, rebuilt when the database changes.

use jarvis_core::asks::{Ask, State};
use jarvis_core::model::*;
use jarvis_core::threads::links::Brief;
use jarvis_core::review_proof::automatic::{self, Access};
use jarvis_core::store::Store;
use std::collections::HashMap;

#[cfg(test)]
thread_local! {
    pub(crate) static RUNTIME_CLONES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(Clone, Default)]
pub struct TeamView {
    pub team: Option<Team>,
    pub chat_name: String,
    pub members: Vec<Member>,
    pub runtime: HashMap<String, MemberRuntime>,
    /// Who has stopped or retired an agent, by its ID. One that nobody has touched is not here.
    pub control: HashMap<String, String>,
    /// Agents that the owner stopped when there was nothing left to go on with.
    pub at_rest: Vec<String>,
    /// The one interrupted owner request that can be closed without a retry.
    pub interrupted_request: Option<Message>,
    pub tasks: std::sync::Arc<Vec<Task>>,
    pub messages: std::sync::Arc<Vec<Message>>,
    /// Answers that were stopped or interrupted before they were finished.
    pub cut: std::sync::Arc<Vec<jarvis_core::stream::Row>>,
    pub seen_user: jarvis_core::receipts::Receipt,
    pub logs: std::sync::Arc<Vec<LogEntry>>,
    pub perms: Vec<PermissionRequest>,
    /// Anton's questions with buttons, by the message that shows them.
    pub asks: HashMap<String, Ask>,
    /// Facts Anton saved by himself, by the message they were said in.
    pub saved: jarvis_core::memory::private::InChat,
    pub inbox: HashMap<String, i64>,
    pub launched: bool,
    pub quick_answering: bool,
    pub review_tests: bool,
    pub review_access: Access,
    pub lab_queued: bool,
    pub lab_result: Option<String>,
    /// Anton wants to know whether it may run this project's tests, with a suggested command.
    pub test_question: Option<String>,
    /// The owner's own test command, where that is what runs.
    pub test_command: Option<String>,
    /// Why the project cannot be read. Everything but its name is then missing.
    pub problem: Option<String>,
    /// What the owner of a thread should know about a merge or discard that was cut off.
    pub changes_note: Option<String>,
    /// The note is why the thread waits, and not only something to read.
    pub changes_waits: bool,
    /// The other thread when this is one of two proposals.
    pub pair: Option<jarvis_core::pairs::Pair>,
    /// The latest turn of the agent the owner talks to.
    pub turn: Option<std::sync::Arc<jarvis_core::turn::Turn>>,
    /// Nobody works, and `turn` ended before it was done.
    pub cut_off: bool,
    /// In a project, the agent (by ID) that last did something in a running turn.
    pub worker: Option<(String, Option<std::sync::Arc<jarvis_core::turn::Turn>>)>,
    #[cfg(test)]
    #[allow(dead_code)]
    pub clones: CloneProbe,
    /// Model of each member's latest turn (the router may pick a cheaper one than configured).
    pub used_models: HashMap<String, jarvis_core::store::LastTurnModel>,
}

#[cfg(test)]
thread_local! {
    pub(crate) static VIEW_CLONES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
#[derive(Default)]
pub struct CloneProbe;

#[cfg(test)]
impl Clone for CloneProbe {
    fn clone(&self) -> Self {
        VIEW_CLONES.with(|count| count.set(count.get() + 1));
        Self
    }
}

/// So many of a chat's latest messages are always loaded, and so many before them are read at a time.
const WINDOW: usize = 400;
const OLDER: usize = 200;
/// How many messages an opened search result comes with.
const PAGE: usize = 60;

/// Keep a search result stable as background messages rotate out of the snapshot.
#[derive(Default)]
pub struct Reading {
    /// And whether the chat has messages before it.
    page: Option<(std::sync::Arc<Vec<Message>>, bool)>,
    pub(crate) source: Option<crate::memory_map::source::Jump>,
    pub(crate) pending_source: Option<crate::memory_map::source::Pending>,
    older: Older,
    pub generation: u64,
}

/// What the owner has read back to in this chat, from before the loaded messages. Kept until he
/// leaves it.
#[derive(Default)]
struct Older {
    /// The loaded messages that these come before, and the first of them that is shown.
    next: std::sync::Arc<Vec<Message>>,
    first: Option<(String, String)>,
    messages: std::sync::Arc<Vec<Message>>,
    more: bool,
    asked: bool,
    /// The chat in the latest view, how often it has changed, and how often it had when these
    /// messages were read. They can be edited or removed like all others.
    chat: std::sync::Arc<Vec<Message>>,
    changes: usize,
    read: usize,
}

/// The latest `limit` messages with the owner in a chat up to one of them, that one included.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct OlderRequest {
    pub chat: String,
    pub until: String,
    pub limit: usize,
    /// The owner waits for it.
    pub asked: bool,
    pub changes: usize,
}

impl OlderRequest {
    pub fn read(&self, store: &Store) -> anyhow::Result<Vec<Message>> {
        store.owner_messages(&self.chat, Some(&self.until), self.limit)
    }
}

pub(crate) struct OlderPage {
    pub request: OlderRequest,
    pub rows: anyhow::Result<Vec<Message>>,
}

fn place(m: &Message) -> (String, String) {
    (m.team_id.clone(), m.id.clone())
}

/// The database may hold more messages with the owner than these.
fn full(messages: &[Message]) -> bool {
    use jarvis_core::{assistant::DISCORD, delegation::REQUEST};
    messages.iter().filter(|m| m.to == USER || [USER, DISCORD, REQUEST].contains(&m.from.as_str())).count() >= WINDOW
}

impl Reading {
    pub fn open(&mut self, view: &TeamView, id: &str) {
        let Some(end) = view.messages.iter().position(|m| m.id == id) else {return};
        let mut page: Vec<_> = view.messages[..=end].iter().rev()
            .filter(|m| view.owner_message(m)).take(PAGE).cloned().collect();
        page.reverse();
        let more = page.len() == PAGE || full(&view.messages);
        self.show(page, more);
    }

    /// The page to stay on. Its last message is the one that was looked for,
    /// and `more` says that the chat has messages before it.
    pub fn show(&mut self, page: Vec<Message>, more: bool) {
        if page.is_empty() { return; }
        self.source = None;
        self.pending_source = None;
        self.generation = self.generation.wrapping_add(1);
        self.older = Default::default();
        self.page = Some((std::sync::Arc::new(page), more));
    }

    /// Only the owner transcript supports reading back from an exact source.
    pub(crate) fn source_page(&mut self, message: Message, owner: bool) {
        self.generation = self.generation.wrapping_add(1);
        self.older = Default::default();
        self.page = Some((std::sync::Arc::new(vec![message]), owner));
    }

    pub fn latest(&mut self) {
        self.source = None;
        self.pending_source = None;
        let older = std::mem::take(&mut self.older);
        if self.page.take().is_some() || !older.messages.is_empty() {
            self.generation = self.generation.wrapping_add(1);
        }
    }

    pub fn page(&self, team: &str) -> Option<std::sync::Arc<Vec<Message>>> {
        self.page.as_ref().map(|(page, _)| page).filter(|v| v.last().is_some_and(|m| m.team_id == team)).cloned()
    }

    /// The messages before `loaded`, as far back as the owner has asked for.
    pub fn older(&mut self, view: &TeamView, loaded: &std::sync::Arc<Vec<Message>>) -> std::sync::Arc<Vec<Message>> {
        if !std::sync::Arc::ptr_eq(&self.older.next, loaded) { self.follow(view, loaded); }
        if !std::sync::Arc::ptr_eq(&self.older.chat, &view.messages) {
            self.older.chat = view.messages.clone();
            self.older.changes += 1;
        }
        self.older.messages.clone()
    }

    fn follow(&mut self, view: &TeamView, loaded: &std::sync::Arc<Vec<Message>>) {
        let shown = |m: &&Message| view.owner_message(m);
        let first = loaded.iter().find(shown);
        let older = &mut self.older;
        let mut asked = false;
        if older.asked || !older.messages.is_empty() {
            // Each new message pushes the oldest loaded one out. It then belongs to the older
            // ones. When one is removed, the newest of the older ones is loaded instead.
            let all = || older.messages.iter().chain(older.next.iter().filter(shown));
            if let Some(count) = first.and_then(|first| all().position(|m| m.id == first.id)) {
                if count != older.messages.len() {
                    let messages = all().take(count).cloned().collect();
                    older.messages = std::sync::Arc::new(messages);
                }
                older.first = first.map(place);
                older.next = loaded.clone();
                return;
            }
            // When nothing has been read back yet, nothing is missing in between. The owner stays
            // where he is and gets what he asked for.
            asked = older.messages.is_empty()
                && first.zip(older.first.as_ref()).is_some_and(|(first, (chat, _))| first.team_id == *chat);
            // Another chat, or so many new messages that some in between were never loaded.
            if !asked { self.generation = self.generation.wrapping_add(1); }
        }
        let more = match &self.page {
            Some((page, more)) if std::sync::Arc::ptr_eq(page, loaded) => *more,
            _ => full(loaded),
        };
        let chat = view.messages.clone();
        self.older = Older { first: first.map(place), next: loaded.clone(), chat, more, asked: asked && more, ..Default::default() };
    }

    /// Whether the database can hold messages before `older`.
    pub fn more(&self) -> bool {
        self.older.more
    }

    pub fn ask(&mut self) {
        self.older.asked = self.older.more;
    }

    /// The opened search result, if that is what is shown.
    fn opened(&self) -> Option<&std::sync::Arc<Vec<Message>>> {
        self.page.as_ref().map(|(page, _)| page).filter(|page| std::sync::Arc::ptr_eq(page, &self.older.next))
    }

    /// What to read: more when the owner has asked for it, and the same again when the chat has
    /// changed. The loaded messages come with each view, but an opened search result does not.
    pub(crate) fn wanted(&self) -> Option<OlderRequest> {
        let (older, opened) = (&self.older, self.opened());
        let shown = opened.is_some() || !older.messages.is_empty();
        if !older.asked && (!shown || older.read == older.changes) { return None; }
        let (chat, until) = opened.map_or_else(|| older.first.clone(), |page| page.last().map(place))?;
        // With the message it is asked by, and one more to see if there are more.
        let limit = older.messages.len() + opened.map_or(1, |page| page.len()) + if older.asked { OLDER } else { 0 } + 1;
        Some(OlderRequest { chat, until, limit, asked: older.asked, changes: older.changes })
    }

    pub(crate) fn receive(&mut self, page: OlderPage) -> anyhow::Result<()> {
        // The owner can have left the chat meanwhile, or the chat can have changed.
        if self.wanted().as_ref() != Some(&page.request) { return Ok(()); }
        let opened = self.opened().cloned();
        let older = &mut self.older;
        let mut rows = match page.rows {
            Ok(rows) => rows,
            Err(error) => {
                older.asked = false;
                // Nothing is missing on screen when only the reading again failed. It is tried
                // again until it works.
                return if page.request.asked { Err(error) } else { Ok(()) };
            }
        };
        if rows.is_empty() {
            // The message it was asked by has been removed. Ask by the one beside it.
            match opened {
                Some(page) => self.reopen(page[..page.len() - 1].to_vec()),
                None => older.first = older.next.iter().skip_while(|m| m.id != page.request.until).nth(1).map(place),
            }
            return Ok(());
        }
        older.more = rows.len() == page.request.limit;
        if older.more { rows.remove(0); }
        let start = opened.as_ref().and_then(|page| page.iter().find_map(|m| rows.iter().position(|row| row.id == m.id)));
        let page = rows.split_off(start.unwrap_or(rows.len() - 1));
        older.messages = std::sync::Arc::new(rows);
        (older.asked, older.read) = (false, older.changes);
        if opened.is_some() { self.reopen(page); }
        Ok(())
    }

    /// Shows these as the opened search result, with the same older messages before them.
    fn reopen(&mut self, rows: Vec<Message>) {
        if rows.is_empty() { return self.latest(); }
        let rows = std::sync::Arc::new(rows);
        self.older.first = rows.first().map(place);
        self.older.next = rows.clone();
        if let Some((page, _)) = &mut self.page { *page = rows; }
    }

    /// An edit in the window shows at once.
    pub(crate) fn edited(&mut self, id: &str, text: &str) {
        for rows in self.page.iter_mut().map(|(page, _)| page).chain([&mut self.older.messages]) {
            if let Some(at) = rows.iter().position(|m| m.id == id) {
                std::sync::Arc::make_mut(rows)[at].text = text.trim().to_owned();
            }
        }
    }
}

#[cfg(test)]
mod reading_tests {
    use super::*;
    use jarvis_core::{assistant::NAME, threads};

    fn chat(count: usize) -> (tempfile::TempDir, Store, String) {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("jarvis.db")).unwrap();
        let id = threads::create(&mut store, dir.path(), "Long", None).unwrap().id;
        let db = rusqlite::Connection::open(store.path()).unwrap();
        db.execute("WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i+1 FROM n WHERE i+1<?2)
            INSERT INTO messages(id,team_id,sender,recipient,text,created_at)
            SELECT 'm'||i, ?1, CASE i%2 WHEN 0 THEN 'user' ELSE ?3 END, CASE i%2 WHEN 0 THEN ?3 ELSE 'user' END, 'Text '||i, 1000+i FROM n",
            rusqlite::params![id, count as i64, NAME]).unwrap();
        (dir, store, id)
    }

    fn read(store: &Store, reading: &mut Reading) {
        let request = reading.wanted().expect("nothing was asked for");
        let rows = request.read(store);
        reading.receive(OlderPage { request, rows }).unwrap();
    }

    #[test]
    fn the_whole_chat_can_be_read_back_while_new_messages_arrive() {
        let (_dir, store, id) = chat(1_000);
        let (mut reading, mut arrived) = (Reading::default(), 0);
        loop {
            let snap = Snapshot::load(&store, &[], &[]).unwrap();
            let view = snap.team(&id).unwrap();
            let older = reading.older(view, &view.messages);
            let ids: Vec<_> = older.iter().chain(view.messages.iter()).map(|m| m.text.clone()).collect();
            let want: Vec<_> = (1_000 + arrived - ids.len()..1_000 + arrived).map(|n| format!("Text {n}")).collect();
            assert_eq!(ids, want, "a message is missing, twice there or in the wrong place");
            if !reading.more() {
                assert_eq!(ids[0], "Text 0");
                break;
            }
            assert!(arrived < 100, "the beginning of the chat was never reached");
            reading.ask();
            for _ in 0..3 {
                store.post_display_message(&id, NAME, USER, &format!("Text {}", 1_000 + arrived)).unwrap();
                arrived += 1;
            }
            // Some arrive before the answer from the database, and some after.
            if arrived % 2 == 0 {
                let snap = Snapshot::load(&store, &[], &[]).unwrap();
                let view = snap.team(&id).unwrap();
                reading.older(view, &view.messages);
            }
            read(&store, &mut reading);
        }
        assert_eq!(reading.generation, 0, "the reader was thrown out of his place");
        // An edit shows in what was read earlier.
        reading.edited("m0", " Edited ");
        assert_eq!(reading.older.messages[0].text, "Edited");
        // Leaving the chat gives the memory back.
        reading.latest();
        assert!(reading.older.messages.is_empty() && reading.older.next.is_empty());
        assert_eq!(reading.generation, 1);
    }

    #[test]
    fn a_search_result_can_be_read_back_and_a_short_chat_has_nothing_older() {
        let (_dir, store, id) = chat(450);
        let snap = Snapshot::load(&store, &[], &[]).unwrap();
        let view = snap.team(&id).unwrap();
        let mut reading = Reading::default();
        reading.open(view, "m300");
        let page = reading.page(&id).unwrap();
        assert!(reading.older(view, &page).is_empty() && reading.more());
        reading.ask();
        read(&store, &mut reading);
        let older = reading.older(view, &page);
        assert_eq!((older[0].text.as_str(), older.last().unwrap().text.as_str(), page[0].text.as_str()), ("Text 41", "Text 240", "Text 241"));
        // An answer that comes after the owner has left is not shown in another chat.
        reading.ask();
        let request = reading.wanted().unwrap();
        reading.latest();
        reading.older(view, &view.messages);
        reading.receive(OlderPage { request, rows: Ok(page.to_vec()) }).unwrap();
        assert!(reading.older(view, &view.messages).is_empty());

        let (_dir, store, id) = chat(50);
        let snap = Snapshot::load(&store, &[], &[]).unwrap();
        let view = snap.team(&id).unwrap();
        let mut reading = Reading::default();
        reading.older(view, &view.messages);
        assert!(!reading.more());
    }

    #[test]
    fn what_was_read_back_is_read_again_until_it_works() {
        let (_dir, store, id) = chat(1_000);
        let mut reading = Reading::default();
        for again in [false, true] {
            let snap = Snapshot::load(&store, &[], &[]).unwrap();
            let view = snap.team(&id).unwrap();
            reading.older(view, &view.messages);
            if again { break; }
            reading.ask();
            read(&store, &mut reading);
        }
        rusqlite::Connection::open(store.path()).unwrap().execute("UPDATE messages SET text='New' WHERE id='m500'", []).unwrap();
        let request = reading.wanted().expect("the chat has changed");
        reading.receive(OlderPage { request, rows: Err(anyhow::anyhow!("busy")) }).expect("the owner was told about something he did not ask for");
        assert!(!reading.older.messages.iter().any(|m| m.text == "New"));
        read(&store, &mut reading);
        assert!(reading.older.messages.iter().any(|m| m.text == "New"), "the old text stays");
        assert!(reading.wanted().is_none());
    }

    #[test]
    fn a_click_for_earlier_messages_survives_that_a_loaded_one_is_removed() {
        let (_dir, store, id) = chat(1_000);
        let mut reading = Reading::default();
        let step = |reading: &mut Reading| {
            let snap = Snapshot::load(&store, &[], &[]).unwrap();
            let view = snap.team(&id).unwrap();
            reading.older(view, &view.messages);
        };
        step(&mut reading);
        reading.ask();
        // The view now begins with a message that was not loaded before.
        rusqlite::Connection::open(store.path()).unwrap().execute("DELETE FROM messages WHERE id='m700'", []).unwrap();
        step(&mut reading);
        assert_eq!(reading.generation, 0, "the owner was thrown to the end");
        read(&store, &mut reading);
        let older = &reading.older.messages;
        assert_eq!((older.len(), older.last().unwrap().id.as_str()), (OLDER, "m598"));
        // Another chat does not get what was asked for here.
        reading.ask();
        reading.older.messages = Default::default();
        assert!(reading.wanted().is_some());
        let (_other_dir, other, other_id) = chat(1_000);
        let snap = Snapshot::load(&other, &[], &[]).unwrap();
        let view = snap.team(&other_id).unwrap();
        // The chats of these tests have the same IDs. This one begins with the one that was removed.
        reading.older(view, &std::sync::Arc::new(view.messages[100..].to_vec()));
        assert!(reading.wanted().is_none());
    }

    #[test]
    fn an_opened_search_result_follows_its_chat_and_stays_where_it_is() {
        let (_dir, store, id) = chat(450);
        let db = rusqlite::Connection::open(store.path()).unwrap();
        let mut reading = Reading::default();
        let step = |reading: &mut Reading| {
            let snap = Snapshot::load(&store, &[], &[]).unwrap();
            let view = snap.team(&id).unwrap();
            if reading.page.is_none() { reading.open(view, "m300"); }
            let page = reading.page(&id).unwrap();
            let older = reading.older(view, &page);
            older.iter().chain(page.iter()).map(|m| m.text.clone()).collect::<Vec<_>>()
        };
        let numbers = |numbers: std::ops::RangeInclusive<usize>, gone: &[usize]| numbers.filter(|n| !gone.contains(n))
            .map(|n| if n == 250 { "New".to_owned() } else { format!("Text {n}") }).collect::<Vec<_>>();
        step(&mut reading);
        assert!(reading.wanted().is_none(), "read although nothing has changed");
        let generation = reading.generation;

        // The first and the last message are removed, and one in between is edited.
        db.execute("DELETE FROM messages WHERE id IN ('m241','m300')", []).unwrap();
        db.execute("UPDATE messages SET text='New' WHERE id='m250'", []).unwrap();
        step(&mut reading);
        read(&store, &mut reading);
        read(&store, &mut reading);
        assert!(reading.wanted().is_none(), "the same messages are read again and again");
        assert_eq!(reading.page(&id).unwrap().first().unwrap().id, "m242", "an older message was taken for a part of the result");
        assert_eq!(step(&mut reading), numbers(240..=299, &[241]));

        // The same with older messages before it.
        reading.ask();
        read(&store, &mut reading);
        db.execute("DELETE FROM messages WHERE id IN ('m100','m260')", []).unwrap();
        step(&mut reading);
        read(&store, &mut reading);
        let texts = step(&mut reading);
        assert_eq!(texts, numbers(299 + 1 - texts.len() - 3..=299, &[100, 241, 260]));
        assert!(texts.len() > PAGE + OLDER - 5 && reading.more());
        assert_eq!(reading.generation, generation, "the owner was thrown out of his place");

        // All of it is removed.
        db.execute("DELETE FROM messages WHERE CAST(substr(id,2) AS INTEGER) BETWEEN 200 AND 299", []).unwrap();
        step(&mut reading);
        while reading.page.is_some() { read(&store, &mut reading); }
        assert!(reading.page(&id).is_none() && reading.older.messages.is_empty());
    }

    #[test]
    fn a_removed_message_does_not_end_the_way_back_and_an_edited_one_shows_its_new_text() {
        let (_dir, store, id) = chat(1_000);
        let db = rusqlite::Connection::open(store.path()).unwrap();
        let mut reading = Reading::default();
        let step = |reading: &mut Reading| {
            let snap = Snapshot::load(&store, &[], &[]).unwrap();
            let view = snap.team(&id).unwrap();
            let older = reading.older(view, &view.messages);
            older.iter().chain(view.messages.iter()).map(|m| m.text.clone()).collect::<Vec<_>>()
        };
        step(&mut reading);
        // The first loaded message is removed after the view was read.
        reading.ask();
        db.execute("DELETE FROM messages WHERE id='m600'", []).unwrap();
        read(&store, &mut reading);
        assert!(reading.more() && reading.wanted().is_some(), "a removed message was taken for the beginning");
        read(&store, &mut reading);
        assert_eq!(reading.older.messages.len(), OLDER);

        // Removed and edited where the owner has read back to, for example from the phone.
        db.execute("DELETE FROM messages WHERE id IN ('m450','m601')", []).unwrap();
        db.execute("UPDATE messages SET text='New' WHERE id='m500'", []).unwrap();
        step(&mut reading);
        read(&store, &mut reading);
        assert!(reading.wanted().is_none(), "the same messages are read again and again");
        let texts = step(&mut reading);
        let mut want: Vec<_> = (1_000 - texts.len() - 3..1_000).filter(|n| ![450, 600, 601].contains(n))
            .map(|n| if n == 500 { "New".to_owned() } else { format!("Text {n}") }).collect();
        assert_eq!(texts, want);

        // The way back still ends at the first message.
        while reading.more() {
            reading.ask();
            read(&store, &mut reading);
        }
        want = step(&mut reading);
        assert_eq!((want[0].as_str(), want.len()), ("Text 0", 997));
        assert_eq!(reading.generation, 0, "the reader was thrown out of his place");
    }
}

impl TeamView {
    pub fn open_asks(&self) -> impl Iterator<Item = (&String, &Ask)> {
        self.asks.iter().filter(|(_, ask)| ask.state == State::Open)
    }

    /// How many things here wait for the owner's answer.
    pub fn waits(&self) -> usize {
        self.perms.len() + self.open_asks().count()
    }

    pub fn owner_message(&self, m: &Message) -> bool {
        if jarvis_core::assistant::is_direct(self.id()) {
            m.to == USER || m.from == USER || m.from == jarvis_core::assistant::DISCORD
                || m.from == jarvis_core::delegation::REQUEST
        } else {
            let lead = self.lead().map_or("lead", |m| m.name.as_str());
            crate::chat::show_in_chat(m, lead, lead)
        }
    }

    fn control_of(&self, member: &str) -> &str {
        self.control.get(member).map_or("active", String::as_str)
    }

    /// Whether the owner has something to decide when this agent stands still. A retired one never
    /// goes on, and one that the lead stopped is the lead's to start.
    pub fn asks_owner(&self, member: &str) -> bool {
        !matches!(self.control_of(member), "retired" | "stopped_by_lead")
    }

    /// Whether the agent has a card with a button among what waits for the owner.
    pub fn has_card(&self, member: &str) -> bool {
        self.asks_owner(member) && !self.at_rest.iter().any(|id| id == member)
    }

    /// A phone notification cannot show the private request for review. A later
    /// message can hide the dismissal option without invalidating the old button.
    pub(crate) fn notification_retry(&self, member: &str) -> Option<&MemberRuntime> {
        self.runtime.get(member).filter(|rt| !jarvis_core::supervisor::recover::is_private_interruption(self.id(), rt))
    }

    /// What the agent's row shows. One that stands still has its button also when the project is
    /// not started, and the click then starts it. A retired one has none.
    pub fn status_of(&self, m: &Member) -> RunStatus {
        let status = self.rt(&m.id).status;
        let halted = matches!(status, RunStatus::Error | RunStatus::Paused);
        if !(halted && self.control_of(&m.id) != "retired" || self.launched && !halted) { return RunStatus::Offline; }
        // The state follows a moment after the question to the owner.
        if status.is_busy() && self.perms.iter().any(|p| p.member == m.name) { RunStatus::NeedsApproval } else { status }
    }

    /// The last matching turn or the model a saved setting currently resolves to.
    pub fn model_of<'a>(&'a self, m: &'a Member) -> &'a str {
        match self.used_models.get(&m.name) {
            Some(last) if last.fits(m) => &last.model,
            _ if m.provider == Provider::Antigravity => jarvis_core::adaptive::neon_id(&m.model, m.effort),
            _ if m.provider == Provider::OpenCode => match jarvis_core::adaptive::flash_only(&m.model) {
                Ok(model) => model,
                // Keep an unsupported custom ID visible so it can be corrected in settings.
                Err(_) => &m.model,
            },
            _ => &m.model,
        }
    }

    /// Hover label: the used model, with the configured one when they differ.
    pub fn model_hover(&self, m: &Member) -> String {
        let used = self.model_of(m);
        if used != m.model {
            format!("{used} (inställd: {})", m.model)
        } else {
            used.to_string()
        }
    }

    pub fn team(&self) -> &Team {
        self.team.as_ref().expect("team view always has a team")
    }

    pub fn id(&self) -> &str {
        &self.team().id
    }

    /// A thread without a project has its own folder named exactly after its id.
    pub fn project_path(&self) -> Option<&str> {
        let path = self.team().project_path.as_str();
        let own = jarvis_core::threads::is_thread(self.id()) && std::path::Path::new(path).ends_with(self.id());
        (!path.is_empty() && !own && self.id() != jarvis_core::assistant::ID).then_some(path)
    }

    pub fn rt(&self, member_id: &str) -> MemberRuntime {
        let runtime = self.runtime.get(member_id);
        #[cfg(test)]
        if runtime.is_some() {
            RUNTIME_CLONES.with(|count| count.set(count.get() + 1));
        }
        runtime.cloned().unwrap_or_default()
    }

    fn member_status(&self, member_id: &str) -> RunStatus {
        self.runtime.get(member_id).map_or(RunStatus::Offline, |rt| rt.status)
    }

    pub fn lead(&self) -> Option<&Member> {
        self.members.iter().find(|m| m.is_lead)
    }

    /// The lead is in the middle of a turn, so the owner's chat shows it is thinking.
    pub fn lead_busy(&self) -> bool {
        if self.team.as_ref().is_some_and(|t| jarvis_core::assistant::is_direct(&t.id)) {
            return self.working() > 0;
        }
        self.lead().is_some_and(|m| self.member_status(&m.id).is_busy())
    }

    #[allow(dead_code)]
    pub fn member(&self, name: &str) -> Option<&Member> {
        self.members.iter().find(|m| m.name == name)
    }

    pub fn count(&self, s: RunStatus) -> usize {
        self.members.iter().filter(|m| self.member_status(&m.id) == s).count()
    }

    pub fn working(&self) -> usize {
        self.members.iter().filter(|m| self.member_status(&m.id).is_busy()).count()
    }

    pub fn tasks_in(&self, s: TaskStatus) -> usize {
        self.tasks.iter().filter(|t| t.status == s).count()
    }

    pub fn tokens(&self) -> i64 {
        self.runtime.values().map(|r| r.input_tokens + r.output_tokens).sum()
    }

    /// Work is queued but can not start now.
    pub fn waiting(&self) -> Option<jarvis_core::supervisor::Waiting> {
        self.members.iter().filter(|_| self.launched)
            .find_map(|m| self.runtime.get(&m.id).and_then(jarvis_core::supervisor::Waiting::of))
    }

    /// Why an agent that could work stands still, such as a quota that opens at a certain time.
    pub fn held(&self) -> Option<&str> {
        self.members.iter().filter(|_| self.launched).filter_map(|m| self.runtime.get(&m.id))
            .find(|rt| rt.status == RunStatus::Idle && jarvis_core::supervisor::accounts::is_waiting(&rt.activity))
            .map(|rt| rt.activity.as_str())
    }

    /// One phrase that says what the team is doing.
    pub fn headline(&self, words: crate::language::Words) -> (RunStatus, String) {
        if self.problem.is_some() {
            return (RunStatus::Error, words.text("Could not be read").into());
        }
        if let Some(why) = self.waiting() {
            return (RunStatus::Paused, words.sv(why.text()).into());
        }
        if self.team.as_ref().is_some_and(|t| jarvis_core::assistant::is_direct(&t.id)) {
            let status = self.members.first().map(|m| self.member_status(&m.id)).unwrap_or(RunStatus::Idle);
            return match status {
                RunStatus::Error => (status, words.text("Could not answer").into()),
                RunStatus::NeedsApproval => (status, words.text("Waiting for your answer").into()),
                RunStatus::Paused => (status, words.text("Paused").into()),
                s if s.is_busy() => (s, words.text("Thinking…").into()),
                _ if self.held().is_some() => (RunStatus::Idle, words.message(self.held().unwrap_or_default())),
                _ if jarvis_core::threads::is_thread(self.id()) => (RunStatus::Idle, words.text("Ready for work").into()),
                _ => (RunStatus::Idle, words.text("Main chat").into()),
            };
        }
        let counted = |key, count: usize| words.text(key).replace("{count}", &count.to_string());
        if !self.launched {
            return (RunStatus::Offline, words.text("Off").into());
        }
        if !self.perms.is_empty() {
            return (RunStatus::NeedsApproval, counted("{count} waiting for your OK", self.perms.len()));
        }
        let errors = self.count(RunStatus::Error);
        if errors > 0 {
            return (RunStatus::Error, counted(if errors == 1 { "{count} agent has an error" } else { "{count} agents have errors" }, errors));
        }
        let w = self.working();
        if w > 0 {
            return (RunStatus::Working, words.text("{working} of {total} working")
                .replace("{working}", &w.to_string()).replace("{total}", &self.members.len().to_string()));
        }
        let paused = self.members.iter()
            .filter(|m| self.asks_owner(&m.id) && self.member_status(&m.id) == RunStatus::Paused).count();
        if paused > 0 {
            return (RunStatus::Paused, counted(if paused == 1 { "{count} agent paused" } else { "{count} agents paused" }, paused));
        }
        (RunStatus::Idle, self.held().map_or_else(|| words.text("Ready for work").into(), |why| words.message(why)))
    }
}

pub(crate) fn at_rest(store: &Store, runtime: &HashMap<String, MemberRuntime>) -> Vec<String> {
    runtime.values().filter(|rt| jarvis_core::supervisor::recover::nothing_left(store, rt)).map(|rt| rt.member_id.clone()).collect()
}

#[cfg(test)]
pub struct SnapshotReleaseProbe(pub std::sync::mpsc::Sender<std::thread::ThreadId>);

#[cfg(test)]
impl Drop for SnapshotReleaseProbe {
    fn drop(&mut self) {
        self.0.send(std::thread::current().id()).expect("receiver is alive");
    }
}

#[derive(Clone, Default)]
pub struct Snapshot {
    pub user_name: Option<String>,
    pub last_closed: Option<i64>,
    pub patch_seen: Option<i64>,
    pub automation_paused: bool,
    pub roadmaps: HashMap<String,Result<jarvis_core::roadmap::Roadmap,String>>,
    pub assistant: Option<TeamView>,
    /// The owner's open threads with Anton, most recently used first.
    pub threads: Vec<TeamView>,
    pub archived_threads: Vec<(String, String)>,
    /// Which threads each reply in the main chat is about: those it gave work to, and those
    /// whose answer it tells of without a link.
    pub handed: HashMap<String, Vec<String>>,
    /// When each thread's latest brief was answered. None while it is open.
    pub answered: HashMap<String, Option<i64>>,
    /// Threads whose latest brief stopped before it was done.
    pub cut_off: std::collections::HashSet<String>,
    /// Work without an answer that Anton has asked the owner about.
    pub unanswered: crate::unanswered::Open,
    pub teams: Vec<TeamView>,
    pub accounts: Vec<Account>,
    pub templates: Vec<Template>,
    pub recipes: Vec<jarvis_core::recipes::Recipe>,
    pub secrets: Vec<SecretInfo>,
    pub projects: Vec<Project>,
    /// This month's use, and what it means for the owner's budget.
    pub spend: Vec<jarvis_core::store::Spend>,
    pub budget: jarvis_core::supervisor::Budget,
    pub night: crate::night::View,
    /// "team/agent" for everyone, in lower case.
    pub names: std::sync::Arc<std::collections::HashSet<String>>,
    pub cache: ReadCache,
    #[cfg(test)]
    pub release_probe: Option<std::sync::Arc<SnapshotReleaseProbe>>,
}

/// Activity rows already read, with the newest row's number. Most chats are quiet, so a refresh
/// only reads the ones that wrote something.
pub type LogCache = HashMap<String, (i64, std::sync::Arc<Vec<LogEntry>>)>;

/// What the previous refresh read. The rows are shared with the snapshot, not copied.
#[derive(Clone, Default)]
pub struct ReadCache {
    logs: LogCache,
    chats: HashMap<String, (i64, std::sync::Arc<Vec<Message>>)>,
    tasks: HashMap<String, (i64, std::sync::Arc<Vec<Task>>)>,
    models: HashMap<String, (i64, HashMap<String, jarvis_core::store::LastTurnModel>)>,
    turns: HashMap<String, (TurnKey, Turns)>,
    briefs: HashMap<String, (i64, Briefs)>,
}

type Briefs = std::sync::Arc<Vec<Brief>>;
/// The newest activity row, and the ID and name of each agent whose turn is shown.
type TurnKey = (i64, [Option<(String, String)>; 2]);
type LastTurn = Option<std::sync::Arc<jarvis_core::turn::Turn>>;
/// `turn` and `worker` of a view.
type Turns = (LastTurn, Option<(String, LastTurn)>);

/// Place each brief, and each answer without a link, under the reply that followed it in the main chat.
fn handed(main: &[Message], briefs: &[(String, Briefs)]) -> (HashMap<String, Vec<String>>, HashMap<String, Option<i64>>, std::collections::HashSet<String>) {
    use jarvis_core::threads::links::linked;
    let replies: Vec<&Message> = main.iter()
        .filter(|m| m.from == jarvis_core::assistant::NAME && m.to == USER && !jarvis_core::reminders::is_reminder(m)).collect();
    let reports: HashMap<&str, i64> = main.iter().filter(|m| m.from == jarvis_core::delegation::RESULT)
        .map(|m| (m.id.as_str(), m.created_at)).collect();
    let after = |at: i64| replies.get(replies.partition_point(|m| m.created_at < at));
    let first = main.first().map_or(i64::MAX, |m| m.created_at);
    let mut rows: Vec<(&Message, i64, &String)> = Vec::new();
    let mut answered = HashMap::new();
    let mut cut_off = std::collections::HashSet::new();
    for (thread, briefs) in briefs {
        if briefs.last().is_some_and(|b| b.answered.is_none() && reports.contains_key(format!("failed-{}", b.id).as_str())) {
            cut_off.insert(thread.clone());
        }
        for Brief { id, at, answered: done } in briefs.iter() {
            // Older ones belong to replies that are not loaded.
            if *at >= first { rows.extend(after(*at).map(|m| (*m, *at, thread))); }
            for at in done.filter(|at| *at >= first).into_iter().chain(reports.get(format!("failed-{id}").as_str()).copied()) {
                rows.extend(after(at).filter(|m| !linked(&m.text).contains(&thread.as_str())).map(|m| (*m, at, thread)));
            }
            answered.insert(thread.clone(), *done);
        }
    }
    rows.sort_by_key(|(_, at, _)| *at);
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    for (m, _, thread) in rows {
        let threads = out.entry(m.id.clone()).or_default();
        if !threads.contains(thread) { threads.push(thread.clone()); }
    }
    (out, answered, cut_off)
}

#[test]
fn a_reply_in_the_main_chat_shows_the_threads_it_is_about() {
    let say = |id: &str, from: &str, to: &str, text: &str, at: i64| Message {
        id: id.into(), team_id: jarvis_core::assistant::ID.into(), from: from.into(), to: to.into(), text: text.into(), created_at: at,
    };
    let (anton, report) = (jarvis_core::assistant::NAME, jarvis_core::delegation::RESULT);
    let main = [
        say("ask", USER, anton, "Fix both", 10),
        say("reminder-1", anton, USER, "Reminder: tea", 16),
        say("started", anton, USER, "I started both.", 20),
        say("result-1", report, anton, "Done", 30),
        say("linked", anton, USER, "[A](#anton-direct-a) is done.", 40),
        say("failed-2", report, anton, "It stopped", 50),
        say("bare", anton, USER, "The other one stopped.", 60),
    ];
    let briefs = |rows: &[(&str, i64, Option<i64>)]| Briefs::new(rows.iter()
        .map(|(id, at, answered)| Brief { id: (*id).to_owned(), at: *at, answered: *answered }).collect());
    let (a, b) = ("anton-direct-a".to_owned(), "anton-direct-b".to_owned());
    let (rows, answered, cut_off) = handed(&main, &[(b.clone(), briefs(&[("0", 5, Some(6)), ("2", 15, None)])), (a.clone(), briefs(&[("1", 12, Some(30)), ("3", 70, None)]))]);
    assert_eq!(rows["started"], [a.clone(), b.clone()], "not in the order they were started");
    assert!(!rows.contains_key("linked"), "the link in the text is enough");
    assert_eq!(rows["bare"], [b.clone()]);
    assert_eq!(rows.len(), 2, "a brief that is too old, or not answered yet, was placed somewhere");
    assert_eq!((answered[&a], answered[&b]), (None, None));
    assert!(cut_off.contains(&b) && !cut_off.contains(&a), "only the thread that stopped");
    let again = handed(&main, &[(b.clone(), briefs(&[("2", 15, None), ("4", 70, None)]))]).2;
    assert!(again.is_empty(), "it has new work after the stop");
    assert_eq!(handed(&main, &[(a.clone(), briefs(&[("1", 12, Some(30))]))]).1[&a], Some(30));
}

/// The value from last time, or a new one when the version has changed since.
fn cached<K: PartialEq, T: Clone>(cache: &mut HashMap<String, (K, T)>, team: &str, version: K, read: impl FnOnce() -> anyhow::Result<T>) -> anyhow::Result<T> {
    if let Some((_, value)) = cache.get(team).filter(|(old, _)| *old == version) {
        return Ok(value.clone());
    }
    let value = read()?;
    cache.insert(team.to_owned(), (version, value.clone()));
    Ok(value)
}

fn cached_logs(store: &Store, cache: &mut LogCache, team: &str, limit: usize) -> anyhow::Result<std::sync::Arc<Vec<LogEntry>>> {
    cached(cache, team, store.last_log_id(team)?, || Ok(store.recent_logs(team, limit)?.into()))
}

#[test]
fn a_refresh_only_reads_the_activity_that_changed() {
    let store = Store::open_in_memory().unwrap();
    let mut cache = LogCache::new();
    for team in ["quiet", "busy"] {
        store.add_log(team, "lead", LogKind::System, "first").unwrap();
    }
    let quiet = cached_logs(&store, &mut cache, "quiet", 600).unwrap();
    assert_eq!(cached_logs(&store, &mut cache, "busy", 600).unwrap().len(), 1);
    store.add_log("busy", "lead", LogKind::System, "second").unwrap();
    assert_eq!(cached_logs(&store, &mut cache, "busy", 600).unwrap().len(), 2);
    assert!(std::sync::Arc::ptr_eq(&quiet, &cached_logs(&store, &mut cache, "quiet", 600).unwrap()));
    store.clear_logs("quiet").unwrap();
    assert!(cached_logs(&store, &mut cache, "quiet", 600).unwrap().is_empty());
}

#[test]
fn one_unreadable_project_does_not_hide_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("jarvis.db");
    let mut store = Store::open(&db).unwrap();
    for name in ["Good", "Damaged"] {
        let id = new_id();
        let team = Team {
            id: id.clone(), name: name.into(), description: String::new(), created_at: now_ms(),
            project_path: dir.path().display().to_string(), permission_mode: PermissionMode::Ask, isolate_plugins: true,
        };
        store.create_team(&team, &[Member::new(&id, "lead", true), Member::new(&id, "developer", false)]).unwrap();
        store.create_task(&id, "Build", "Plan", Some("developer"), "lead").unwrap();
    }
    let damaged = store.team_by_name("Damaged").unwrap().unwrap().id;
    rusqlite::Connection::open(&db).unwrap()
        .execute("UPDATE tasks SET created_at='yesterday' WHERE team_id=?1", [&damaged]).unwrap();
    let snap = Snapshot::load(&store, &[], &[]).unwrap();
    let view = |name: &str| snap.teams.iter().find(|t| t.team().name == name).unwrap();
    assert_eq!(view("Good").tasks.len(), 1);
    assert!(view("Good").problem.is_none());
    assert!(view("Damaged").problem.is_some());
    assert_eq!(view("Damaged").headline(crate::language::Words::new("sv")).0, RunStatus::Error);
    assert!(snap.names.contains("good/developer"));
}

#[test]
fn a_refresh_only_reads_the_chats_that_changed() {
    use jarvis_core::{assistant::NAME, threads};
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("jarvis.db")).unwrap();
    let [quiet, busy] = ["Quiet", "Busy"].map(|name| threads::create(&mut store, dir.path(), name, None).unwrap().id);
    for id in [&quiet, &busy] {
        store.post_display_message(id, USER, NAME, "first").unwrap();
        store.add_log(id, NAME, LogKind::System, &format!("{}user", jarvis_core::turn::STARTED)).unwrap();
    }
    let mut cache = Default::default();
    let mut load = || Snapshot::load_with(&store, &[], &[], &mut cache).unwrap();
    let texts = |snap: &Snapshot, id: &str| snap.team(id).unwrap().messages.iter().map(|m| m.text.clone()).collect::<Vec<_>>();
    let before = load();
    let reply = store.post_display_message(&busy, NAME, USER, "second").unwrap();
    store.add_log(&busy, NAME, LogKind::Tool, "Read: a.rs").unwrap();
    let after = load();
    assert_eq!(texts(&after, &busy), ["first", "second"]);
    assert_eq!(after.team(&busy).unwrap().turn.as_ref().unwrap().count, 1);
    let same = |a: &Snapshot, b: &Snapshot, id: &str| std::sync::Arc::ptr_eq(&a.team(id).unwrap().messages, &b.team(id).unwrap().messages);
    assert!(same(&before, &after, &quiet), "read a chat again although nothing in it changed");
    let turn = |snap: &Snapshot| snap.team(&quiet).unwrap().turn.clone().unwrap();
    assert!(std::sync::Arc::ptr_eq(&turn(&before), &turn(&after)), "looked for the same turn again");
    // An edit keeps the number of rows, their order and the newest one.
    let first = after.team(&busy).unwrap().messages[0].clone();
    store.edit_user_message(&busy, &first.id, "first", "edited").unwrap();
    let edited = load();
    assert_eq!(texts(&edited, &busy), ["edited", "second"]);
    assert_eq!(edited.team(&busy).unwrap().messages[1].id, reply.id);
    assert!(same(&edited, &load(), &busy));
}

#[test]
fn a_refresh_only_reads_the_work_of_the_project_that_changed() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("jarvis.db")).unwrap();
    let mut projects = vec![];
    for n in 0..20 {
        let id = new_id();
        let team = Team {
            id: id.clone(), name: format!("Project {n}"), description: String::new(), created_at: now_ms(),
            project_path: dir.path().display().to_string(), permission_mode: PermissionMode::Ask, isolate_plugins: true,
        };
        let members = [Member::new(&id, "lead", true), Member::new(&id, "developer", false)];
        store.create_team(&team, &members).unwrap();
        store.create_task(&id, "Build", "Plan", Some("developer"), "lead").unwrap();
        store.record_turn_usage(&id, "developer", "claude", "balanced", 3, "model-a", "default", 1, 1).unwrap();
        for m in &members {
            store.add_log(&id, &m.name, LogKind::System, &format!("{}user", jarvis_core::turn::STARTED)).unwrap();
            store.add_log(&id, &m.name, LogKind::Tool, "Read: a.rs").unwrap();
            store.put_runtime(&MemberRuntime { member_id: m.id.clone(), status: RunStatus::Working, ..Default::default() }).unwrap();
        }
        projects.push((id, members));
    }
    let mut cache = Default::default();
    let mut load = || Snapshot::load_with(&store, &[], &[], &mut cache).unwrap();
    let (id, [lead, developer]) = &projects[7];
    let same = |a: &Snapshot, b: &Snapshot, id: &str| {
        let [a, b] = [a, b].map(|snap| snap.team(id).unwrap());
        std::sync::Arc::ptr_eq(&a.tasks, &b.tasks) && std::sync::Arc::ptr_eq(a.turn.as_ref().unwrap(), b.turn.as_ref().unwrap())
    };
    let first = load();
    let task = store.create_task(id, "Second", "", None, "lead").unwrap();
    store.record_turn_usage(id, "developer", "claude", "balanced", 3, "model-b", "default", 1, 1).unwrap();
    store.add_log(id, "lead", LogKind::Tool, "Read: b.rs").unwrap();
    let second = load();
    let reused = projects.iter().filter(|(id, _)| same(&first, &second, id)).count();
    assert_eq!(reused, projects.len() - 1, "a quiet project was read again");
    let view = second.team(id).unwrap();
    assert_eq!(view.tasks.len(), 2);
    assert_eq!(view.used_models["developer"].model, "model-b");
    assert_eq!(view.turn.as_ref().unwrap().count, 2);
    // Neither who works nor the state of a task writes a row of activity.
    store.put_runtime(&MemberRuntime { member_id: lead.id.clone(), ..Default::default() }).unwrap();
    store.set_task_status(&task.id, TaskStatus::InProgress).unwrap();
    let third = load();
    let view = third.team(id).unwrap();
    assert!(view.turn.is_none(), "the lead stopped but its turn is still shown");
    let (who, turn) = view.worker.as_ref().unwrap();
    assert_eq!((who, turn.as_ref().unwrap().count), (&developer.id, 1));
    assert!(view.tasks.iter().any(|t| t.id == task.id && t.status == TaskStatus::InProgress));
}

impl Snapshot {
    #[cfg(test)]
    pub fn load(store: &Store, launched: &[String], quick_answering: &[String]) -> anyhow::Result<Snapshot> {
        Self::load_with(store, launched, quick_answering, &mut ReadCache::default())
    }

    pub fn load_with(store: &Store, launched: &[String], quick_answering: &[String], cache: &mut ReadCache) -> anyhow::Result<Snapshot> {
        let mut teams = vec![];
        let mut assistant = None;
        let mut threads: Vec<TeamView> = vec![];
        let mut archived_threads = vec![];
        let mut roadmaps = HashMap::new();
        let mut cut = jarvis_core::stream::all_saved(store)?;
        let mut saved = jarvis_core::memory::private::saved(store)?;
        let mut briefs: Vec<(String, Briefs)> = vec![];
        for team in store.workspaces()? {
            if jarvis_core::threads::is_thread(&team.id) {
                // The answers are in the main chat. Both numbers are random.
                let version = store.chat_revision(&team.id)?.wrapping_add(store.chat_revision(jarvis_core::assistant::ID)?);
                let given = cached(&mut cache.briefs, &team.id, version, || {
                    Ok(jarvis_core::threads::links::briefs(store, &team.id)?.into())
                })?;
                if !given.is_empty() { briefs.push((team.id.clone(), given)); }
            }
            if jarvis_core::threads::is_thread(&team.id) && jarvis_core::threads::archived(store, &team.id) {
                archived_threads.push((team.id.clone(), jarvis_core::assistant::chat_name(store, &team).to_owned()));
                continue;
            }
            if let Some(result)=jarvis_core::roadmap::read(store,&team.id).transpose() {
                roadmaps.insert(team.id.clone(),result.map_err(|e|e.to_string()));
            }
            let unsent = cut.remove(&team.id).unwrap_or_default();
            let notes = saved.remove(&team.id).unwrap_or_default();
            let view = match Self::team_view(store, team.clone(), launched, quick_answering, unsent.into(), notes, cache) {
                Ok(view) => view,
                // The whole window keeps what it has and reads again soon.
                Err(e) if jarvis_core::store::is_busy_anyhow(&e) || team.id == jarvis_core::assistant::ID => return Err(e),
                // Damaged rows in one project must not hide the others.
                Err(e) => TeamView {
                    chat_name: jarvis_core::assistant::chat_name(store, &team).to_owned(),
                    launched: launched.contains(&team.id),
                    problem: Some(format!("{e:#}")),
                    team: Some(team),
                    ..Default::default()
                },
            };
            if view.id() == jarvis_core::assistant::ID {
                assistant = Some(view);
            } else if jarvis_core::threads::is_thread(view.id()) {
                threads.push(view);
            } else {
                teams.push(view);
            }
        }
        let shown: std::collections::HashSet<&str> = assistant.iter().chain(&threads).chain(&teams).map(|t| t.id()).collect();
        cache.logs.retain(|id, _| shown.contains(id.as_str()));
        cache.chats.retain(|id, _| shown.contains(id.as_str()));
        cache.tasks.retain(|id, _| shown.contains(id.as_str()));
        cache.models.retain(|id, _| shown.contains(id.as_str()));
        cache.turns.retain(|id, _| shown.contains(id.as_str()));
        cache.briefs.retain(|id, _| shown.contains(id.as_str()) || archived_threads.iter().any(|(old, _)| old == id));
        let (handed, answered, cut_off) = handed(assistant.as_ref().map_or(&[][..], |main: &TeamView| &main.messages[..]), &briefs);
        threads.sort_by_key(|t| std::cmp::Reverse(t.messages.last().map_or(t.team().created_at, |m| m.created_at)));
        let names = teams.iter().flat_map(|t| t.members.iter().map(|m| format!("{}/{}", t.team().name, m.name).to_lowercase())).collect();
        let mut templates = jarvis_core::templates::builtin_templates();
        templates.extend(store.custom_templates()?);
        Ok(Snapshot {
            user_name: store.get_meta("user_name"),
            last_closed: store.get_meta("last_closed").and_then(|s| s.parse().ok()),
            patch_seen: store.get_meta("patch_seen").and_then(|s| s.parse().ok()),
            roadmaps,
            automation_paused: jarvis_core::monitor::anton_paused(store)?,
            unanswered: crate::unanswered::load(store, assistant.iter().chain(&threads).flat_map(|t| t.messages.iter()))?,
            assistant,
            threads,
            archived_threads,
            handed,
            answered,
            cut_off,
            teams,
            accounts: store.accounts()?,
            templates,
            recipes: jarvis_core::recipes::list(store)?,
            secrets: store.secrets()?,
            projects: store.projects()?,
            spend: store.spend(&jarvis_core::store::this_month())?,
            budget: jarvis_core::supervisor::budget_state(store, &jarvis_core::prefs::Prefs::load(store)),
            night: crate::night::View::load(store)?,
            names: std::sync::Arc::new(names),
            cache: cache.clone(),
            #[cfg(test)]
            release_probe: None,
        })
    }

    fn team_view(store: &Store, team: Team, launched: &[String], quick_answering: &[String], cut: std::sync::Arc<Vec<jarvis_core::stream::Row>>, saved: jarvis_core::memory::private::InChat, cache: &mut ReadCache) -> anyhow::Result<TeamView> {
        let thread = jarvis_core::threads::is_thread(&team.id);
        let direct = jarvis_core::assistant::is_direct(&team.id);
        let members = store.members(&team.id)?;
        let runtime = members.iter().map(|m| (m.id.clone(), store.runtime(&m.id))).collect();
        let review_access = automatic::access(store, &team.id)?;
        let work = store.work_revision(&team.id)?;
        let mut view = TeamView {
            chat_name: jarvis_core::assistant::chat_name(store, &team).to_owned(),
            tasks: cached(&mut cache.tasks, &team.id, work, || Ok(store.tasks(&team.id)?.into()))?,
            messages: cached(&mut cache.chats, &team.id, store.chat_revision(&team.id)?, || Ok(store.conversation_window(&team.id, WINDOW)?.into()))?,
            cut,
            seen_user: jarvis_core::receipts::Receipt::load(store, &team.id)?,
            logs: cached_logs(store, &mut cache.logs, &team.id, if thread { 120 } else { 600 })?,
            perms: store.pending_permissions(Some(&team.id))?,
            asks: if direct { jarvis_core::asks::all(store, &team.id)? } else { HashMap::new() },
            saved,
            inbox: store.inbox_counts(&team.id)?,
            launched: launched.contains(&team.id),
            quick_answering: quick_answering.contains(&team.id),
            review_tests: matches!(review_access, Access::Allowed(_)),
            review_access,
            lab_queued: store.get_meta(&format!("lab:queued:{}",team.id)).is_some(),
            lab_result: store.get_meta(&format!("lab_result:{}",team.id)),
            test_question: automatic::question(store, &team.id)?,
            test_command: automatic::own_command(store, &team.id),
            changes_note: direct.then(|| jarvis_core::threads::changes::note(store, &team.id)).flatten(),
            changes_waits: direct && jarvis_core::threads::changes::waits(store, &team.id),
            used_models: cached(&mut cache.models, &team.id, work, || store.last_member_models(&team.id)).unwrap_or_default(),
            control: jarvis_core::control::states(store, &team.id)?,
            at_rest: at_rest(store, &runtime),
            pair: thread.then(|| jarvis_core::pairs::of(store, &team.id)).flatten(),
            members,
            runtime,
            team: Some(team),
            ..Default::default()
        };
        // Only the activity rows, and whose they are, decide a turn. Finding its start can take thousands of them.
        let id = view.id().to_owned();
        let newest = cache.logs.get(&id).map_or(0, |(newest, _)| *newest);
        let (lead, worker) = view.followed();
        let of = [lead, worker].map(|m| m.map(|m| (m.id.clone(), m.name.clone())));
        (view.turn, view.worker) = cached(&mut cache.turns, &id, (newest, of), || {
            view.read_turns(store)?;
            Ok((view.turn.take(), view.worker.take()))
        })?;
        // The end of a turn writes no activity row, so it is not among what was read before.
        view.read_end(store)?;
        if direct {
            if let Some(anton) = view.members.iter().find(|m| m.name == jarvis_core::assistant::NAME && view.member_status(&m.id) == RunStatus::Error) {
                view.interrupted_request = jarvis_core::supervisor::recover::dismissible_request(store, &anton.id)?
                    .filter(|m| m.team_id == id);
            }
        }
        Ok(view)
    }

    pub fn chats(&self) -> impl Iterator<Item = &TeamView> {
        self.assistant.iter().chain(self.threads.iter()).chain(self.teams.iter())
    }

    pub fn team(&self, id: &str) -> Option<&TeamView> {
        self.chats().find(|t| t.id() == id)
    }

    pub fn team_name(&self, id: &str) -> Option<String> {
        self.team(id).map(|t| t.team().name.clone())
    }

    /// Keep just enough parent folders to tell recent projects and night jobs apart.
    pub fn project_label<'a>(&self, path: &'a str) -> &'a str {
        let jobs = self.night.queue.iter().chain(&self.night.jobs);
        let paths = self.projects.iter().map(|p| p.path.as_str()).chain(jobs.map(|j| j.project.as_str()));
        let folder = std::path::Path::new(path);
        for parent in folder.ancestors().skip(1) {
            let Ok(suffix) = folder.strip_prefix(parent) else { continue };
            if !paths.clone().any(|other| other != path && std::path::Path::new(other).ends_with(suffix)) {
                return suffix.to_str().unwrap_or(path);
            }
        }
        path
    }

    /// What the owner calls the chat or team that a cost row belongs to. A chat is stored as "Anton · <id>".
    pub fn spender(&self, stored: &str) -> String {
        let Some(id) = stored.strip_prefix("Anton · ").filter(|id| jarvis_core::assistant::is_direct(id)) else { return stored.to_owned() };
        let title = self.team(id).map(|t| t.chat_name.as_str())
            .or_else(|| self.archived_threads.iter().find(|(old, _)| old == id).map(|(_, name)| name.as_str()));
        title.unwrap_or(jarvis_core::assistant::NAME).to_owned()
    }

    pub fn pending_total(&self) -> usize {
        self.chats().map(|t| t.perms.len()).sum()
    }

    pub fn any_busy(&self) -> bool {
        self.chats().any(|t| t.working() > 0 || t.quick_answering)
    }

    pub fn account(&self, id: &Option<String>) -> Option<&Account> {
        id.as_ref().and_then(|id| self.accounts.iter().find(|a| &a.id == id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_status_reads_do_not_copy_every_workers_activity() {
        let teams: Vec<_> = (0..16).map(|id| {
            let mut view = TeamView { launched: true, ..Default::default() };
            for worker in 0..8 {
                let m = Member::new(&format!("team-{id}"), &format!("worker-{worker}"), worker == 0);
                view.runtime.insert(m.id.clone(), MemberRuntime {
                    member_id: m.id.clone(),
                    status: RunStatus::Working,
                    activity: "a".repeat(4096),
                    ..Default::default()
                });
                view.members.push(m);
            }
            view
        }).collect();
        RUNTIME_CLONES.with(|count| count.set(0));
        assert_eq!(teams[0].rt(&teams[0].members[0].id).activity.len(), 4096);
        assert_eq!(RUNTIME_CLONES.with(|count| count.replace(0)), 1);
        let start = std::time::Instant::now();
        for _ in 0..120 {
            for team in &teams {
                // Sidebar headline, then the active-team filter and headline on Home.
                let (status, line) = team.headline(crate::language::Words::new("sv"));
                assert_eq!(status, RunStatus::Working);
                assert_eq!(line, "8 av 8 jobbar");
                assert_eq!(team.working(), 8);
                assert_eq!(team.headline(crate::language::Words::new("sv")).1, line);
            }
        }
        let elapsed = start.elapsed();
        let copies = RUNTIME_CLONES.with(|count| count.replace(0));
        println!("120 status passes for 16 teams of 8 workers: {copies} runtime copies in {elapsed:?}");
        assert_eq!(copies, 0, "status lookup copied full runtime records");
    }

    #[test]
    fn desktop_status_counts_a_missing_worker_as_offline() {
        let mut team = TeamView { launched: true, ..Default::default() };
        team.members.push(Member::new("team", "lead", true));
        team.runtime.insert("removed".into(), MemberRuntime {
            status: RunStatus::Working, ..Default::default()
        });
        assert_eq!(team.count(RunStatus::Offline), 1);
        assert_eq!(team.count(RunStatus::Idle), 0);
        assert_eq!(team.working(), 0);
        assert!(!team.lead_busy());
        assert_eq!(team.headline(crate::language::Words::new("sv")), (RunStatus::Idle, "Redo, väntar på uppdrag".into()));
    }

    #[test]
    fn a_cost_belongs_to_a_chat_by_its_title() {
        let chat = |id: &str, name: &str| TeamView {
            team: Some(Team { id: id.into(), name: format!("Anton · {id}"), description: String::new(), project_path: String::new(),
                permission_mode: PermissionMode::Auto, isolate_plugins: false, created_at: 0 }),
            chat_name: name.into(), ..Default::default()
        };
        let snap = Snapshot {
            assistant: Some(chat("anton-direct", "Anton")), threads: vec![chat("anton-direct-1", "Laga knappen")],
            archived_threads: vec![("anton-direct-2".into(), "Gammal".into())], ..Default::default()
        };
        for (stored, shown) in [("Anton · anton-direct", "Anton"), ("Anton · anton-direct-1", "Laga knappen"),
            ("Anton · anton-direct-2", "Gammal"), ("Anton · anton-direct-3", "Anton"), ("Anton · utveckling", "Anton · utveckling"), ("Kassan", "Kassan")] {
            assert_eq!(snap.spender(stored), shown);
        }
    }

    /// The brief is there and the start is two days away. "Ready for work" hid both.
    #[test]
    fn work_that_waits_for_quota_says_so_instead_of_ready() {
        let why = "Sparar resten av kvoten åt det du skriver själv: 25/12 15:00";
        for (id, direct) in [("team", false), ("anton-direct-1", true)] {
            let m = Member::new(id, "Anton", true);
            let mut view = TeamView { launched: true, ..Default::default() };
            view.team = Some(Team { id: id.into(), name: id.into(), description: String::new(), project_path: String::new(),
                permission_mode: PermissionMode::Auto, isolate_plugins: false, created_at: 0 });
            view.runtime.insert(m.id.clone(), MemberRuntime { status: RunStatus::Idle, activity: why.into(), ..Default::default() });
            view.members.push(m.clone());
            let words = crate::language::Words::new("sv");
            assert_eq!(jarvis_core::assistant::is_direct(id), direct);
            assert_eq!(view.headline(words), (RunStatus::Idle, why.into()));
            view.runtime.get_mut(&m.id).unwrap().status = RunStatus::Working;
            assert_ne!(view.headline(words).1, why, "a turn that runs is not waiting");
        }
    }

    #[test]
    fn model_of_prefers_the_model_the_last_turn_ran_on() {
        let mut m = Member::new("t", "lead", true);
        m.model = "claude-opus-5-5".into();
        let mut tv = TeamView::default();
        assert_eq!(tv.model_of(&m), "claude-opus-5-5");
        tv.used_models.insert("lead".into(), last("claude", "haiku"));
        assert_eq!(tv.model_of(&m), "haiku");
        assert_eq!(tv.model_hover(&m), "haiku (inställd: claude-opus-5-5)");
    }

    #[test]
    fn model_of_ignores_a_stale_provider_or_model_change() {
        let mut m = Member::new("t", "lead", true);
        m.provider = Provider::Claude;
        m.model = "claude-sonnet-5-5".into();
        let mut tv = TeamView::default();
        // Provider switched away from Claude: old Claude turn row must not show.
        tv.used_models.insert("lead".into(), last("codex", "haiku"));
        assert_eq!(tv.model_of(&m), "claude-sonnet-5-5");
        // Claude configured model lowered from opus to sonnet: old opus row no longer fits.
        tv.used_models.insert("lead".into(), last("claude", "opus"));
        assert_eq!(tv.model_of(&m), "claude-sonnet-5-5");
        // A cheaper family still fits the configured sonnet and is shown.
        tv.used_models.insert("lead".into(), last("claude", "haiku"));
        assert_eq!(tv.model_of(&m), "haiku");
        // A legacy Pro setting now dispatches Flash on that same billing route.
        let mut dev = Member::new("t", "dev", false);
        dev.provider = Provider::OpenCode;
        dev.model = "deepseek/deepseek-v4-pro".into();
        tv.used_models.insert("dev".into(), last("opencode", "deepseek/deepseek-flash"));
        assert_eq!(tv.model_of(&dev), "deepseek/deepseek-flash");
        assert_eq!(tv.model_hover(&dev), "deepseek/deepseek-flash (inställd: deepseek/deepseek-v4-pro)");
        dev.model = jarvis_core::adaptive::FLASH.into();
        assert_eq!(tv.model_of(&dev), jarvis_core::adaptive::FLASH, "direct billing row is stale");
        // Gemini switched down to Low: a stale Neon High row must not show.
        let mut gem = Member::new("t", "gem", false);
        gem.provider = Provider::Antigravity;
        gem.model = "gemini-4-neon-low".into();
        tv.used_models.insert("gem".into(), last("antigravity", "gemini-4-neon-high"));
        assert_eq!(tv.model_of(&gem), "gemini-4-neon-low");
        // Hydrogen is a historical value. The current budget fallback is Neon Low.
        gem.model = "gemini-4-neon-high".into();
        tv.used_models.insert("gem".into(), last("antigravity", "gemini-4-hydrogen-low"));
        assert_eq!(tv.model_of(&gem), "gemini-4-neon-high");
        tv.used_models.insert("gem".into(), last("antigravity", "gemini-4-neon-low"));
        assert_eq!(tv.model_of(&gem), "gemini-4-neon-low");
    }

    #[test]
    fn model_badges_normalize_legacy_settings_even_without_a_current_turn() {
        let tv = TeamView::default();
        let mut m = Member::new("t", "dev", false);
        m.provider = Provider::OpenCode;
        m.model = "opencode-go/deepseek-v4-pro".into();
        assert_eq!(tv.model_of(&m), jarvis_core::adaptive::FLASH);
        assert!(tv.model_hover(&m).contains(&m.model));
        m.provider = Provider::Antigravity;
        m.model = "gemini-4-hydrogen-low".into();
        assert_eq!(tv.model_of(&m), "gemini-4-neon-low");
        assert!(tv.model_hover(&m).contains(&m.model));
    }

    fn last(provider: &str, model: &str) -> jarvis_core::store::LastTurnModel {
        jarvis_core::store::LastTurnModel { provider: provider.into(), model: model.into() }
    }
}
