//! A half-written message for each chat, so a restart or a crash does not lose it.
//! It is one row in `meta`. An older Anton leaves the row alone, and `delete_team` removes it
//! with the chat because the chat's id is part of the key.
use super::*;
use crate::connect::PhoneReplyCursor;

const PREFIX: &str = "draft:";

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Draft {
    pub text: String,
    /// Where the attached files are. They are not copied before the message is sent.
    pub files: Vec<String>,
    /// What a reply answers, as it is sent above the text.
    pub quote: Option<String>,
}

impl Draft {
    fn is_empty(&self) -> bool {
        self.text.is_empty() && self.files.is_empty() && self.quote.is_none()
    }
}

impl Store {
    /// Every saved draft with its chat. None stands for a row that cannot be read.
    pub fn drafts(&self) -> Result<Vec<(String, Option<Draft>)>> {
        let mut rows = self.conn.prepare("SELECT substr(key,?1),value FROM meta WHERE key GLOB 'draft:*'")?;
        let rows = rows.query_map([PREFIX.len() as i64 + 1], |r| Ok((r.get(0)?, r.get::<_, String>(1).ok())))?;
        rows.map(|row| {
            let (chat, raw) = row?;
            Ok((chat, raw.and_then(|raw| serde_json::from_str(&raw).ok())))
        }).collect()
    }

    /// False when another connection was still writing after `wait`. Try again later.
    /// A chat that was deleted meanwhile gets no draft back.
    pub fn save_draft(&self, chat: &str, draft: &Draft, wait: Duration) -> Result<bool> {
        self.save_draft_from_phone(chat, draft, wait, None)
    }

    /// The same, when the draft holds what the owner wrote on his phone. It has been taken from
    /// there once it is saved here.
    pub fn save_draft_from_phone(&self, chat: &str, draft: &Draft, wait: Duration, place: Option<&PhoneReplyCursor>) -> Result<bool> {
        Ok(self.write_within(wait, || {
            self.write_draft(chat, draft)?;
            place.map_or(Ok(()), |place| place.save(self))
        })?.is_some())
    }

    fn write_draft(&self, chat: &str, draft: &Draft) -> Result<()> {
        let key = format!("{PREFIX}{chat}");
        if draft.is_empty() {
            self.conn.execute("DELETE FROM meta WHERE key=?1", [key])?;
        } else {
            self.conn.execute(
                "INSERT INTO meta(key,value) SELECT ?1,?2 WHERE ?3=?4 OR EXISTS(SELECT 1 FROM teams WHERE id=?3)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![key, serde_json::to_string(draft)?, chat, crate::assistant::ID],
            )?;
        }
        Ok(())
    }

    fn saved_draft(&self, chat: &str) -> Option<Draft> {
        self.get_meta(&format!("{PREFIX}{chat}")).and_then(|raw| serde_json::from_str(&raw).ok())
    }

    /// The owner's next message to `chat` on this connection takes these drafts with it.
    pub fn take_drafts_when_sent(&mut self, chat: &str, drafts: Vec<Draft>) {
        self.sent_drafts = Some((chat.to_owned(), drafts));
    }

    /// The owner's next message on this connection came from his phone, up to this place.
    pub fn take_from_phone_when_sent(&mut self, place: PhoneReplyCursor) {
        self.phone_place = Some(place);
    }

    /// Saves the last of these drafts before the slow part of a delivery, when the window could
    /// not because another connection was writing. Stops at once when the delivery is cancelled.
    pub fn keep_draft_until_sent(&self) -> Result<()> {
        let Some((chat, drafts)) = &self.sent_drafts else { return Ok(()) };
        let Some(sent) = drafts.last() else { return Ok(()) };
        let start = Instant::now();
        while start.elapsed() < BUSY_DEADLINE {
            self.check_delivery()?;
            let saved = self.write_within(Duration::from_millis(50), || {
                // Something else is newer: the owner went on writing.
                if drafts.contains(&self.saved_draft(chat).unwrap_or_default()) {
                    self.write_draft(chat, sent)?;
                }
                Ok(())
            });
            match saved {
                Ok(None) => {}
                Ok(Some(())) => return Ok(()),
                // The message matters more than its draft.
                Err(error) => {
                    eprintln!("A draft could not be saved: {error:#}");
                    return Ok(());
                }
            }
        }
        bail!(super::NOT_SAVED)
    }

    /// Part of the write that stores the message, so a crash leaves either the draft or the
    /// message, never both. What was written while it was on its way stays. A message from the
    /// phone counts as taken from here on.
    pub(super) fn drop_sent_drafts(&self, message: &Message) -> Result<()> {
        if let Some(place) = self.phone_place.as_ref().filter(|_| message.from == USER) {
            place.save(self)?;
        }
        let Some((chat, sent)) = &self.sent_drafts else { return Ok(()) };
        if message.from != USER || *chat != message.team_id {
            return Ok(());
        }
        let Some(mut left) = self.saved_draft(chat) else { return Ok(()) };
        if sent.iter().any(|draft| draft.text == left.text) {
            left.text.clear();
        }
        if sent.iter().any(|draft| draft.quote == left.quote) {
            left.quote = None;
        }
        left.files.retain(|file| !sent.iter().any(|draft| draft.files.contains(file)));
        self.write_draft(chat, &left)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: Duration = Duration::ZERO;

    fn draft(text: &str, files: &[&str]) -> Draft {
        Draft { text: text.into(), files: files.iter().map(|f| f.to_string()).collect(), quote: None }
    }

    fn profile() -> (tempfile::TempDir, Store, String) {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("jarvis.db")).unwrap();
        let team = Team {
            id: new_id(), name: "Fjord".into(), description: String::new(), project_path: String::new(),
            permission_mode: PermissionMode::Ask, isolate_plugins: false, created_at: 0,
        };
        store.create_team(&team, &[Member::new(&team.id, "lead", true)]).unwrap();
        (dir, store, team.id)
    }

    fn sender(store: &Store, stop: bool) -> Store {
        Store::open_delivery(store.path(), Arc::new(AtomicBool::new(stop))).unwrap()
    }

    #[test]
    fn a_sent_message_takes_its_draft_and_leaves_what_was_written_meanwhile() {
        let (_dir, store, team) = profile();
        // The database was busy when the last letters were typed, so an older text is saved.
        let sent = vec![draft("Bygg", &["a.txt"]), draft("Bygg kartan", &["a.txt", "b.txt"])];
        for (saved, left) in [
            (draft("Bygg", &["a.txt"]), None),
            (draft("Bygg kartan", &["a.txt", "b.txt"]), None),
            (draft("Bygg kartan", &["a.txt", "b.txt", "c.txt"]), Some(draft("", &["c.txt"]))),
            (draft("Nästa sak", &["a.txt", "b.txt"]), Some(draft("Nästa sak", &[]))),
        ] {
            assert!(store.save_draft(&team, &saved, NOW).unwrap());
            let mut worker = sender(&store, false);
            worker.take_drafts_when_sent(&team, sent.clone());
            worker.send_owner_message(&team, "lead", "Bygg kartan").unwrap();
            assert_eq!(store.drafts().unwrap().pop().map(|(_, d)| d.unwrap()), left, "saved: {saved:?}");
            store.save_draft(&team, &Draft::default(), NOW).unwrap();
        }
    }

    #[test]
    fn a_reply_takes_its_quote_and_an_older_row_has_none() {
        let (_dir, store, team) = profile();
        store.conn.execute(r#"INSERT INTO meta(key,value) VALUES('draft:'||?1,'{"text":"Ja","files":[]}')"#, [&team]).unwrap();
        assert_eq!(store.drafts().unwrap(), [(team.clone(), Some(draft("Ja", &[])))]);
        let reply = Draft { quote: Some("lead: Klart?".into()), ..draft("Ja", &[]) };
        store.save_draft(&team, &reply, NOW).unwrap();
        assert_eq!(store.drafts().unwrap(), [(team.clone(), Some(reply.clone()))]);
        let mut worker = sender(&store, false);
        worker.take_drafts_when_sent(&team, vec![Draft::default(), reply]);
        worker.send_owner_message(&team, "lead", "> lead: Klart?\n\nJa").unwrap();
        assert!(store.drafts().unwrap().is_empty());
    }

    #[test]
    fn the_delivery_saves_what_the_window_could_not_but_nothing_newer_is_lost() {
        let (_dir, store, team) = profile();
        let versions = vec![draft("Bygg", &[]), draft("Bygg kartan", &[])];
        let saved = || store.drafts().unwrap().pop().and_then(|(_, d)| d);
        for (before, after) in [("", "Bygg kartan"), ("Bygg", "Bygg kartan"), ("Nästa sak", "Nästa sak")] {
            store.save_draft(&team, &draft(before, &[]), NOW).unwrap();
            let mut worker = sender(&store, false);
            worker.take_drafts_when_sent(&team, [vec![Draft::default()], versions.clone()].concat());
            worker.keep_draft_until_sent().unwrap();
            assert_eq!(saved(), Some(draft(after, &[])));
        }
        // It waits for another writer, but not once the delivery is cancelled.
        store.save_draft(&team, &Draft::default(), NOW).unwrap();
        let writer = Connection::open(store.path()).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        let mut cancelled = sender(&store, true);
        cancelled.take_drafts_when_sent(&team, versions.clone());
        let start = Instant::now();
        assert!(cancelled.keep_draft_until_sent().is_err());
        assert!(start.elapsed() < Duration::from_millis(500));
        let mut worker = sender(&store, false);
        worker.take_drafts_when_sent(&team, [vec![Draft::default()], versions].concat());
        std::thread::scope(|scope| {
            let kept = scope.spawn(move || worker.keep_draft_until_sent());
            std::thread::sleep(Duration::from_millis(200));
            writer.execute_batch("ROLLBACK").unwrap();
            kept.join().unwrap().unwrap();
        });
        assert_eq!(saved(), Some(draft("Bygg kartan", &[])));
    }

    #[test]
    fn a_message_that_was_not_sent_keeps_its_draft() {
        let (_dir, store, team) = profile();
        let text = draft("Bygg kartan", &[]);
        store.save_draft(&team, &text, NOW).unwrap();
        // The message is written and then rolled back with everything else.
        let mut worker = sender(&store, false);
        worker.take_drafts_when_sent(&team, vec![text.clone()]);
        assert!(worker.send_owner_with(&team, "lead", "Bygg kartan", |_| bail!("no agent")).is_err());
        assert!(worker.try_interactive_write::<()>(|| {
            worker.post_display_message(&team, USER, "lead", "Bygg kartan")?;
            assert!(worker.drafts()?.is_empty());
            bail!("no answer")
        }).is_err());
        assert!(store.messages(&team, 10).unwrap().is_empty());
        assert_eq!(store.drafts().unwrap(), [(team.clone(), Some(text.clone()))]);
        // An agent's message says nothing about the owner's draft.
        worker.post_display_message(&team, "lead", USER, "Bygg kartan").unwrap();
        assert_eq!(store.drafts().unwrap(), [(team, Some(text))]);
    }

    #[test]
    fn a_deleted_chat_has_no_draft_and_does_not_get_one_back() {
        let (_dir, store, team) = profile();
        store.save_draft(&team, &draft("Bygg", &[]), NOW).unwrap();
        store.save_draft(crate::assistant::ID, &draft("Hej", &[]), NOW).unwrap();
        store.delete_team(&team).unwrap();
        assert!(store.save_draft(&team, &draft("Bygg kartan", &[]), NOW).unwrap());
        assert_eq!(store.drafts().unwrap(), [(crate::assistant::ID.to_owned(), Some(draft("Hej", &[])))]);
    }

    #[test]
    fn a_busy_or_damaged_database_never_blocks_the_other_drafts() {
        let (_dir, store, team) = profile();
        store.save_draft(&team, &draft("Bygg", &[]), NOW).unwrap();
        for (chat, raw) in [("blob", "x'ff'"), ("json", "'{\"text\":'"), ("kind", "'[1]'")] {
            store.conn.execute(&format!("INSERT INTO meta(key,value) VALUES('draft:{chat}',{raw})"), []).unwrap();
        }
        let found = store.drafts().unwrap();
        assert_eq!(found.len(), 4);
        assert_eq!(found.iter().filter(|(_, d)| d.is_some()).count(), 1);

        let writer = Connection::open(store.path()).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        let start = Instant::now();
        assert!(!store.save_draft(&team, &draft("Bygg kartan", &[]), NOW).unwrap());
        assert!(start.elapsed() < Duration::from_millis(100), "typing waited for another writer");
    }
}
