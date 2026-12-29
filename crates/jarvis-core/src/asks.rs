//! A question to the owner with its answers as buttons. Anton asks it in a direct conversation,
//! and the choice comes back as the owner's own message.
use crate::assistant::{is_direct, NAME};
use crate::model::*;
use crate::store::Store;
use crate::supervisor::Supervisor;
use anyhow::{anyhow, ensure, Result};
use rusqlite::{Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;

/// More open questions than this in one conversation is a form, not a question.
const OPEN: usize = 5;
const LABEL: usize = 60;
const DETAIL: usize = 160;
const QUESTION: usize = 400;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Choice {
    pub label: String,
    #[serde(default)]
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum State {
    #[default]
    Open,
    /// The owner pressed this answer.
    Chosen(usize),
    /// It was settled in words, or no longer matters.
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Ask {
    pub question: String,
    pub options: Vec<Choice>,
    /// The first answer is the one Anton recommends.
    #[serde(default)]
    pub recommended: bool,
    #[serde(default)]
    pub state: State,
}

impl Ask {
    /// The whole question as text, for the phone and for Anton's own history.
    fn text(&self) -> String {
        let mut out = format!("{}\n", self.question);
        for (n, option) in self.options.iter().enumerate() {
            out.push_str(&format!("\n{}. {}", n + 1, option.label));
            if !option.detail.is_empty() { out.push_str(&format!(": {}", option.detail)); }
        }
        out
    }

    /// The owner's message when they press answer `index`.
    fn sent(&self, index: usize) -> Option<String> {
        let label = &self.options.get(index)?.label;
        Some(format!("> {}\n\n{label}", crate::threads::links::plain(&self.question)))
    }
}

fn key(chat: &str, message: &str) -> String {
    format!("ask:{chat}:{message}")
}

/// The team or thread that each answer starts at once, saved beside the question.
fn starts_key(chat: &str, message: &str) -> String {
    format!("ask_starts:{chat}:{message}")
}

/// Every question in a conversation, by the message that shows it.
pub fn all(store: &Store, chat: &str) -> Result<HashMap<String, Ask>> {
    let start = key(chat, "");
    let mut st = store.conn().prepare_cached("SELECT key,value FROM meta WHERE key>=?1 AND key<?2")?;
    // ';' is the sign after ':', so this is every key that begins with `start`.
    let rows = st.query_map([&start, &format!("ask:{chat};")], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut out = HashMap::new();
    for row in rows {
        let (key, raw) = row?;
        // One unreadable question must not take the whole conversation with it.
        if let Ok(ask) = serde_json::from_str(&raw) { out.insert(key[start.len()..].to_owned(), ask); }
    }
    Ok(out)
}

pub(crate) fn waiting(store: &Store, chat: &str) -> Result<usize> {
    Ok(all(store, chat)?.values().filter(|ask| ask.state == State::Open).count())
}

fn save(store: &Store, chat: &str, message: &str, ask: &Ask) -> Result<()> {
    store.set_meta(&key(chat, message), &serde_json::to_string(ask)?)
}

/// The owner pressed answer `index`. Anton gets it as a message that quotes the question,
/// so approving something says what was approved.
pub fn answer(store: &mut Store, sup: &Supervisor, chat: &str, message: &str, index: usize) -> Result<()> {
    store.check_delivery()?;
    let read = |store: &Store| all(store, chat)?.remove(message).filter(|ask| ask.state == State::Open)
        .ok_or_else(|| anyhow!("Frågan är redan besvarad"));
    let text = read(store)?.sent(index).ok_or_else(|| anyhow!("Frågan är redan besvarad"))?;
    // Saved with the message, so a question is never answered twice and never without a message.
    sup.deliver_personal_with(store, chat, text, &|store| {
        save(store, chat, message, &Ask { state: State::Chosen(index), ..read(store)? })?;
        let starts: Vec<Option<String>> = store.get_meta(&starts_key(chat, message)).map_or_else(Vec::new, |raw| serde_json::from_str(&raw).unwrap_or_default());
        match starts.into_iter().nth(index).flatten() {
            Some(team) => crate::supervisor::owner_job::press(store, &team, chat),
            None => Ok(()),
        }
    })?;
    sup.signal_work();
    Ok(())
}

/// The same from the phone, which sends the whole message that the button stands for.
pub fn answer_as(store: &mut Store, sup: &Supervisor, chat: &str, message: &str, text: &str) -> Result<()> {
    let index = all(store, chat)?.get(message)
        .and_then(|ask| (0..ask.options.len()).find(|n| ask.sent(*n).as_deref() == Some(text)))
        .ok_or_else(|| anyhow!("Frågan är redan besvarad"))?;
    answer(store, sup, chat, message, index)
}

/// The owner pressed this text instead of writing it. It answers the question it quotes, but
/// Anton chose the words, so they are not a quote from the owner.
pub(crate) fn is_answer(store: &Store, chat: &str, text: &str) -> Result<bool> {
    Ok(all(store, chat)?.values().any(|ask| matches!(ask.state, State::Chosen(n) if ask.sent(n).as_deref() == Some(text))))
}

/// Run inside the delivery transaction. A written reply can retire buttons, never press one.
pub(crate) fn on_written_reply<'a>(chat: &'a str, text: &str) -> impl Fn(&Store) -> Result<()> + 'a {
    let quote = text.trim_start().strip_prefix("> ").and_then(|text| text.split_once("\n\n"))
        .filter(|(question, reply)| !question.is_empty() && !question.contains('\n') && !reply.trim().is_empty())
        .map(|(question, _)| question.to_owned());
    move |store| {
        let Some(question) = quote.as_deref() else { return Ok(()) };
        let mut matches = all(store, chat)?.into_iter().filter(|(_, ask)| {
            ask.state == State::Open && crate::threads::links::plain(&ask.question) == question
        });
        let Some((id, ask)) = matches.next() else { return Ok(()) };
        // Different links can have the same title in the owner's quote.
        if matches.next().is_some() { return Ok(()); }
        save(store, chat, &id, &Ask { state: State::Closed, ..ask })
    }
}

/// The owner does not want to answer. The buttons go away and nothing is sent.
pub fn dismiss(store: &Store, chat: &str, message: &str) -> Result<()> {
    store.try_interactive_write(|| close(store, chat, Some(message))).map(|_| ())
}

/// Call this inside a transaction.
fn close(store: &Store, chat: &str, only: Option<&str>) -> Result<usize> {
    let mut closed = 0;
    for (id, ask) in all(store, chat)? {
        if ask.state == State::Open && only.is_none_or(|only| only == id) {
            save(store, chat, &id, &Ask { state: State::Closed, ..ask })?;
            closed += 1;
        }
    }
    Ok(closed)
}

pub(crate) fn handles(name: &str) -> bool {
    matches!(name, "ask_owner" | "close_questions")
}

pub(crate) fn schemas() -> Vec<Value> {
    vec![
        json!({"name":"ask_owner","description":"Ask the owner to choose, with the answers as buttons in this conversation. Use it for every decision or approval that is the owner's. The choice arrives as the owner's message, which quotes the question.",
            "inputSchema":{"type":"object","properties":{
                "question":{"type":"string","description":"One plain sentence in the owner's language that names exactly what is decided and what happens."},
                "options":{"type":"array","minItems":2,"maxItems":4,"items":{"type":"object","properties":{
                    "label":{"type":"string","description":"A short answer in the owner's language. For approval name the action in both choices, e.g. \"No, do not publish\" and \"Yes, publish\"."},
                    "detail":{"type":"string","description":"What it leads to, in one short sentence."},
                    "starts":{"type":"string","description":"The id from the link of a project or thread that waits because the last of a limit is kept for the owner. Its waiting work starts at once if the owner picks this answer. Name it in the question or the answer, and let the answer say that it starts now."}},"required":["label"]}},
                "recommended":{"type":"boolean","description":"True if the first option is the one you recommend. Put it first."}},
                "required":["question","options"]}}),
        json!({"name":"close_questions","description":"Remove the buttons from your open questions in this conversation, when the owner has answered in words or the choice no longer matters.",
            "inputSchema":{"type":"object","properties":{"question":{"type":"string","description":"The id from ask_owner. Leave it out to close all."}}}}),
    ]
}

/// One line without quote marks at the start, so it stays inside the quote it is sent in.
fn line(value: &Value, field: &str, max: usize) -> Result<String> {
    let text = value.as_str().unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
    let text = text.trim_start_matches(['>', ' ']);
    ensure!(!text.is_empty(), "{field} required");
    ensure!(text.chars().count() <= max, "{field} can have at most {max} characters");
    Ok(text.to_owned())
}

pub(crate) fn call(store: &Store, chat: &str, name: &str, args: &Value) -> Result<String> {
    ensure!(is_direct(chat), "Only Anton's own conversations can ask the owner");
    if name == "close_questions" {
        let wanted = args["question"].as_str().map(str::trim).filter(|id| !id.is_empty());
        let tx = Transaction::new_unchecked(store.conn(), TransactionBehavior::Immediate)?;
        let closed = close(store, chat, wanted)?;
        tx.commit()?;
        return Ok(format!("{closed} open questions closed."));
    }
    ensure!(!crate::threads::is_thread(chat) || !crate::threads::has_brief(store, chat)?,
        "The main conversation gave you this work and asks the owner there. Start your final answer with the question, the options and your recommendation.");
    let (mut options, mut starts) = (Vec::new(), Vec::new());
    for option in args["options"].as_array().map_or(&[][..], Vec::as_slice) {
        let detail = match &option["detail"] {
            Value::Null => String::new(),
            detail if detail.as_str().is_some_and(|text| text.trim().is_empty()) => String::new(),
            detail => line(detail, "detail", DETAIL)?,
        };
        let label = line(&option["label"], "label", LABEL)?;
        ensure!(options.iter().all(|o: &Choice| o.label != label), "Two options have the same label");
        starts.push(match option["starts"].as_str().map(str::trim).filter(|name| !name.is_empty()) {
            Some(name) => {
                let team = store.team(crate::threads::links::id(name))?;
                ensure!(team.id != chat && team.id != crate::assistant::ID, "`starts` is for another project or thread");
                let called = crate::assistant::chat_name(store, &team);
                ensure!(!crate::delegation::is_owner_stopped(store, &team.id), "The owner stopped {called}. Only the owner can start it, on its own page.");
                let shown = format!("{} {label} {detail}", args["question"].as_str().unwrap_or_default()).to_lowercase();
                ensure!(shown.contains(&called.to_lowercase()) || shown.contains(&format!("(#{})", team.id)), "Name {called} in the question or the answer, so the owner sees what starts");
                Some(team.id)
            }
            None => None,
        });
        options.push(Choice { label, detail });
    }
    ensure!((2..=4).contains(&options.len()), "Give two to four options");
    let ask = Ask {
        question: line(&args["question"], "question", QUESTION)?,
        options,
        recommended: args["recommended"].as_bool().unwrap_or(false),
        state: State::Open,
    };
    let tx = Transaction::new_unchecked(store.conn(), TransactionBehavior::Immediate)?;
    let open: Vec<(String, Ask)> = all(store, chat)?.into_iter().filter(|(_, old)| old.state == State::Open).collect();
    // The owner may already have pressed a button by its position in the original question.
    if let Some((id, old)) = open.iter().find(|(_, old)| old.question == ask.question) {
        let same_starts = match store.read_meta(&starts_key(chat, id))? {
            Some(raw) => serde_json::from_str::<Vec<Option<String>>>(&raw)? == starts,
            None => starts.iter().all(Option::is_none),
        };
        ensure!(old == &ask && same_starts,
            "This conflicts with open question {id}. Its answers, recommendation and actions remain unchanged.");
        return Ok(format!("The owner already sees this question (id {id})."));
    }
    ensure!(open.len() < OPEN, "{OPEN} questions are already open here. Close those that no longer matter.");
    let message = Message { id: new_id(), team_id: chat.into(), from: NAME.into(), to: USER.into(), text: ask.text(), created_at: now_ms() };
    store.insert_display_message(&message)?;
    save(store, chat, &message.id, &ask)?;
    if starts.iter().any(Option::is_some) { store.set_meta(&starts_key(chat, &message.id), &serde_json::to_string(&starts)?)?; }
    tx.commit()?;
    Ok(format!("The owner sees the question with buttons (id {}). The choice arrives as a message from the owner. \
        Do not repeat or explain it in your answer: at most one sentence, with what it lacks, and the whole list if something would be deleted, sent or paid. Go on with what does not depend on it, or end the turn.", message.id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::ID;
    use std::sync::Arc;

    fn open() -> (tempfile::TempDir, Store, Supervisor) {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("jarvis.db");
        let mut store = Store::open(&db).unwrap();
        crate::assistant::ensure(&mut store, dir.path()).unwrap();
        let sup = Supervisor::new(db, dir.path().into(), "fixture".into(), Arc::new(|_| {
            Some(crate::providers::CliCommand::plain("fake-cli"))
        }));
        (dir, store, sup)
    }

    fn publish() -> Value {
        json!({"question":"> Publish 2.0\nnow?","recommended":true,
            "options":[{"label":"Publish now","detail":"Everyone gets it today."},{"label":"Wait"}]})
    }

    fn publish_with_start(store: &mut Store, dir: &std::path::Path) -> (String, String) {
        let target = crate::threads::create(store, dir, "Publish", None).unwrap();
        let mut question = publish();
        question["options"][0]["starts"] = json!(target.id);
        call(store, ID, "ask_owner", &question).unwrap();
        let id = all(store, ID).unwrap().into_keys().next().unwrap();
        (id, format!("owner_job:{}", target.id))
    }

    fn check_late_press(press: impl FnOnce(&mut Store, &Supervisor, &str) -> Result<()>) {
        let (dir, mut store, sup) = open();
        let (id, job) = publish_with_start(&mut store, dir.path());
        let wait = "> Publish 2.0 now?\n\nWait";
        crate::assistant::send_to(&mut store, &sup, dir.path(), ID, wait, &[]).unwrap();
        let result = press(&mut store, &sup, &id);
        let said: Vec<_> = store.messages(ID, 10).unwrap().into_iter()
            .filter(|m| m.from == USER).map(|m| m.text).collect();
        assert_eq!((store.read_meta(&job).unwrap(), said), (None, vec![wait.to_owned()]),
            "a stale button must not start work or send another answer");
        assert!(result.is_err(), "the stale button reported success");
        assert_eq!(all(&store, ID).unwrap()[&id].state, State::Closed);
    }

    #[test]
    fn quoted_owner_wait_blocks_a_later_phone_approval() {
        check_late_press(|store, sup, id| answer_as(store, sup, ID, id, "> Publish 2.0 now?\n\nPublish now"));
    }

    #[test]
    fn quoted_owner_wait_blocks_a_later_desktop_approval() {
        check_late_press(|store, sup, id| answer(store, sup, ID, id, 0));
    }

    #[test]
    fn quoted_owner_words_matching_a_start_button_are_not_a_press() {
        let (dir, mut store, sup) = open();
        let (id, job) = publish_with_start(&mut store, dir.path());
        let text = "> Publish 2.0 now?\n\nPublish now";
        crate::assistant::send_to(&mut store, &sup, dir.path(), ID, text, &[]).unwrap();
        assert_eq!(store.read_meta(&job).unwrap(), None);
        assert!(!is_answer(&store, ID, text).unwrap());
        assert_eq!(all(&store, ID).unwrap()[&id].state, State::Closed);
    }

    #[test]
    fn quoted_owner_reply_only_settles_the_current_question_in_this_chat() {
        let (dir, mut store, sup) = open();
        let thread = crate::threads::create(&mut store, dir.path(), "Release", None).unwrap().id;
        call(&store, ID, "ask_owner", &publish()).unwrap();
        call(&store, &thread, "ask_owner", &publish()).unwrap();
        let first = all(&store, ID).unwrap().into_keys().next().unwrap();
        let mut other = publish();
        other["question"] = json!("Publish 2.0 now? Include the beta?");
        call(&store, ID, "ask_owner", &other).unwrap();
        crate::assistant::send_to(&mut store, &sup, dir.path(), ID, "> Publish 2.0 now?\n\nAfter review", &[]).unwrap();
        assert_eq!(waiting(&store, &thread).unwrap(), 1);
        call(&store, ID, "ask_owner", &publish()).unwrap();
        let questions = all(&store, ID).unwrap();
        assert_eq!(questions.len(), 3, "the old answer prevented asking the same question again");
        assert_eq!(questions[&first].state, State::Closed);
        let (fresh, _) = questions.iter().find(|(id, ask)| *id != &first && ask.question == "Publish 2.0 now?").unwrap();
        answer(&mut store, &sup, ID, fresh, 0).unwrap();
        assert_eq!(all(&store, ID).unwrap()[fresh].state, State::Chosen(0));
        assert_eq!(waiting(&store, ID).unwrap(), 1, "the longer question only shared the quoted prefix");
    }

    #[test]
    fn quoted_owner_reply_needs_one_unambiguous_displayed_question() {
        let (dir, mut store, sup) = open();
        for target in ["123456abcdef", "654321abcdef"] {
            let mut question = publish();
            question["question"] = json!(format!("Publish [2.0](#{target}) now?"));
            call(&store, ID, "ask_owner", &question).unwrap();
        }
        let wait = "> Publish 2.0 now?\n\nWait";
        crate::assistant::send_to(&mut store, &sup, dir.path(), ID, wait, &[]).unwrap();
        assert_eq!(waiting(&store, ID).unwrap(), 2, "the quote did not identify either link");
        let first = all(&store, ID).unwrap().into_keys().next().unwrap();
        dismiss(&store, ID, &first).unwrap();
        crate::assistant::send_to(&mut store, &sup, dir.path(), ID, wait, &[]).unwrap();
        assert_eq!(waiting(&store, ID).unwrap(), 0, "the remaining title now identifies one question");
    }

    #[test]
    fn quoted_owner_reply_rolls_back_if_the_question_cannot_close() {
        let (dir, mut store, sup) = open();
        call(&store, ID, "ask_owner", &publish()).unwrap();
        store.conn().execute_batch("CREATE TRIGGER reject_close BEFORE UPDATE ON meta WHEN NEW.key GLOB 'ask:*'
            BEGIN SELECT RAISE(ABORT, 'fixture close failure'); END").unwrap();
        let wait = "> Publish 2.0 now?\n\nWait";
        let result = crate::assistant::send_to(&mut store, &sup, dir.path(), ID, wait, &[]);
        assert!(result.is_err(), "the composer was told the reply was saved");
        assert_eq!(waiting(&store, ID).unwrap(), 1);
        assert!(store.messages(ID, 10).unwrap().iter().all(|m| m.from != USER));
    }

    #[test]
    fn a_choice_reaches_anton_as_the_owners_words_and_only_once() {
        let (_dir, mut store, sup) = open();
        assert!(call(&store, ID, "ask_owner", &publish()).unwrap().contains("buttons"));
        assert!(call(&store, ID, "ask_owner", &publish()).unwrap().contains("already"));
        let shown = store.messages(ID, 10).unwrap();
        assert_eq!(shown.len(), 1, "the same question was asked twice");
        assert_eq!(shown[0].text, "Publish 2.0 now?\n\n1. Publish now: Everyone gets it today.\n2. Wait");
        let id = shown[0].id.clone();
        assert!(answer(&mut store, &sup, ID, &id, 7).is_err());
        assert_eq!(waiting(&store, ID).unwrap(), 1);

        answer(&mut store, &sup, ID, &id, 0).unwrap();
        assert_eq!(all(&store, ID).unwrap()[&id].state, State::Chosen(0));
        assert!(answer(&mut store, &sup, ID, &id, 1).is_err(), "a second press changed the answer");
        let sent = store.messages(ID, 10).unwrap();
        let last = sent.iter().max_by_key(|m| m.created_at).unwrap();
        assert_eq!((sent.len(), last.from.as_str(), last.text.as_str()), (2, USER, "> Publish 2.0 now?\n\nPublish now"));
        assert!(is_answer(&store, ID, &last.text).unwrap(), "words Anton chose count as the owner's own");
        assert!(!is_answer(&store, ID, "Publish now").unwrap());

        // Nor does a pressed answer become a lesson, unless the owner writes it.
        let rule = json!({"question":"How should reports look?","options":[{"label":"Always write short reports"},{"label":"As now"}]});
        call(&store, ID, "ask_owner", &rule).unwrap();
        let id = all(&store, ID).unwrap().into_iter().find(|(_, ask)| ask.state == State::Open).unwrap().0;
        answer(&mut store, &sup, ID, &id, 0).unwrap();
        let anton = store.member_by_name(ID, NAME).unwrap().unwrap();
        let pressed = store.messages(ID, 1).unwrap();
        crate::brain::taught::observe(&store, &anton, &pressed).unwrap();
        assert!(crate::brain::taught::all(&store).unwrap().is_empty());
        store.send_owner_message(ID, NAME, "Always write short reports").unwrap();
        crate::brain::taught::observe(&store, &anton, &store.messages(ID, 1).unwrap()).unwrap();
        assert_eq!(crate::brain::taught::all(&store).unwrap().len(), 1);
    }

    #[test]
    fn retrying_an_open_question_must_keep_the_same_buttons_and_actions() {
        let (dir, mut store, _sup) = open();
        let thread = crate::threads::create(&mut store, dir.path(), "Photos", None).unwrap();
        let start = json!({"label":"Start now", "detail":"Use the reserve.", "starts":thread.id});
        let wait = json!({"label":"Wait"});
        let ask = |options: Value| call(&store, ID, "ask_owner", &json!({"question":"Start Photos now?", "options":options}));
        ask(json!([start, wait])).unwrap();
        let before = all(&store, ID).unwrap();
        let id = before.keys().next().unwrap();
        let starts = store.get_meta(&starts_key(ID, id)).unwrap();

        assert!(ask(json!([start, wait])).unwrap().contains(id));
        assert!(ask(json!([start, {"label":"Cancel"}])).is_err(), "different answer");
        assert!(ask(json!([wait, start])).is_err(), "different button order");
        let mut changed = start.clone();
        changed["detail"] = json!("Use today's budget.");
        assert!(ask(json!([changed, wait])).is_err(), "different consequence");
        let mut manual = start.clone();
        manual.as_object_mut().unwrap().remove("starts");
        assert!(ask(json!([manual, wait])).is_err(), "the original button still starts a thread");

        assert_eq!(all(&store, ID).unwrap(), before);
        assert_eq!(store.get_meta(&starts_key(ID, id)).unwrap(), starts);
        assert_eq!(store.messages(ID, 10).unwrap().len(), 1);
    }

    #[test]
    fn questions_can_be_closed_and_stay_in_their_own_conversation() {
        let (dir, mut store, sup) = open();
        let thread = crate::threads::create(&mut store, dir.path(), "Resa", None).unwrap().id;
        call(&store, ID, "ask_owner", &publish()).unwrap();
        call(&store, &thread, "ask_owner", &publish()).unwrap();
        assert_eq!((waiting(&store, ID).unwrap(), waiting(&store, &thread).unwrap()), (1, 1), "one chat sees the other's");
        call(&store, ID, "close_questions", &json!({})).unwrap();
        assert_eq!((waiting(&store, ID).unwrap(), waiting(&store, &thread).unwrap()), (0, 1));
        let id = all(&store, ID).unwrap().into_keys().next().unwrap();
        assert!(answer(&mut store, &sup, ID, &id, 0).is_err(), "a closed question was answered");
        assert!(answer_as(&mut store, &sup, ID, &id, "> Publish 2.0 now?\n\nPublish now").is_err(), "a closed question was answered from the phone");
        assert!(call(&store, "abc123def456", "ask_owner", &publish()).is_err(), "a project team asked the owner");
        for bad in [json!({"question":"Which?","options":[{"label":"A"}]}), json!({"question":"","options":[{"label":"A"},{"label":"B"}]}),
            json!({"question":"Which?","options":[{"label":"A"},{"label":"A"}]}), json!({"question":"Which?","options":[{"label":"A"},{"label":"b".repeat(61)}]})] {
            assert!(call(&store, ID, "ask_owner", &bad).is_err(), "{bad}");
        }
    }
}
