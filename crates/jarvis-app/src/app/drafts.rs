//! Half-written messages are saved on this computer soon after the typing pauses, so a restart
//! or a crash does not lose them. `store::drafts` removes one together with the message sent.
use super::JarvisApp;
use crate::conv;
use crate::reviewed_png::Selection;
use egui::util::hash;
use jarvis_core::{assistant, connect::PhoneReplyCursor, store::drafts::Draft};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Save when the typing pauses, and now and then while it goes on.
const PAUSE: Duration = Duration::from_millis(500);
const LONGEST: Duration = Duration::from_secs(2);
/// Another program is writing to the database.
const RETRY: Duration = Duration::from_millis(350);
/// The write failed, for example because the disk is full.
const AGAIN: Duration = Duration::from_secs(2);
/// An update waits this long after the last change in a writing field.
const TYPING: Duration = Duration::from_secs(120);

struct Field {
    /// What the field itself held, which is another message while that one is edited.
    shown: u64,
    now: Draft,
    /// What the database holds, unless a delivery has taken it.
    saved: Draft,
    since: Instant,
    due: Option<Instant>,
}

impl Field {
    fn new(shown: u64, draft: Draft) -> Self {
        Self { shown, now: draft.clone(), saved: draft, since: Instant::now(), due: None }
    }
}

#[derive(Default)]
pub(super) struct Drafts {
    /// Per chat.
    fields: HashMap<String, Field>,
    typed: Option<Instant>,
    /// The owner knows that drafts cannot be saved now.
    told: bool,
    /// Restored attachments that are no longer on the disk.
    missing: Arc<Mutex<HashSet<PathBuf>>>,
    /// The main chat's field holds something from the phone, up to this place, that is not saved yet.
    phone: Option<PhoneReplyCursor>,
    /// The closing window has none of its own.
    ctx: egui::Context,
}

#[cfg(test)]
impl Drafts {
    pub(super) fn all_saved(&self) -> bool {
        self.fields.values().all(|field| field.due.is_none())
    }
}

fn composer_key(chat: &str) -> Cow<'_, str> {
    if chat == assistant::ID {
        "home".into()
    } else if assistant::is_direct(chat) {
        chat.into()
    } else {
        format!("team-{chat}").into()
    }
}

/// A reviewed crop lives in memory only. Its name is kept, so that it is not lost in silence.
fn names(files: &[PathBuf], crop: bool) -> impl Iterator<Item = Cow<'_, str>> {
    files.iter().map(|file| file.to_string_lossy()).chain(crop.then_some(Cow::Borrowed(Selection::NAME)))
}

pub(super) fn draft(text: &str, files: &[PathBuf], crop: bool, quote: Option<String>) -> Draft {
    Draft { text: text.to_owned(), files: names(files, crop).map(Cow::into_owned).collect(), quote }
}

impl JarvisApp {
    pub(super) fn restore_drafts(&mut self, ctx: &egui::Context) {
        let drafts = match self.store.drafts() {
            Ok(drafts) => drafts,
            Err(error) => return eprintln!("Saved drafts: {error:#}"),
        };
        let mut files: Vec<PathBuf> = Vec::new();
        for (chat, draft) in drafts {
            // Never print the content.
            let Some(draft) = draft else {
                eprintln!("The saved draft for {chat} could not be read.");
                continue;
            };
            let paths: Vec<PathBuf> = draft.files.iter().map(PathBuf::from).collect();
            files.extend_from_slice(&paths);
            if !paths.is_empty() {
                self.attachments.insert(composer_key(&chat).into_owned(), paths);
            }
            if let Some(quote) = &draft.quote {
                conv::restore_reply(ctx, &composer_key(&chat), quote.clone());
            }
            let field = if chat == assistant::ID { &mut self.idea } else { &mut self.ui_for(&chat).draft };
            field.clone_from(&draft.text);
            self.drafts.fields.insert(chat, Field::new(hash(&draft.text), draft));
        }
        if files.is_empty() {
            return;
        }
        // A disconnected network drive can take long to answer.
        let missing = self.drafts.missing.clone();
        std::thread::spawn(move || {
            files.retain(|file| !file.is_absolute() || !file.is_file());
            missing.lock().unwrap().extend(files);
        });
    }

    pub(super) fn poll_drafts(&mut self, ctx: &egui::Context) {
        self.drafts.ctx = ctx.clone();
        self.save_drafts(None);
    }

    /// A window that closes gives the time that all its drafts may take together.
    pub(super) fn save_drafts(&mut self, closing: Option<Instant>) {
        let now = Instant::now();
        let mut failed = false;
        let ctx = &self.drafts.ctx;
        for chat in std::iter::once(assistant::ID).chain(self.team_ui.keys().map(String::as_str)) {
            let key = composer_key(chat);
            let shown = if chat == assistant::ID { &self.idea } else { &self.team_ui[chat].draft };
            if !self.drafts.fields.contains_key(chat) {
                self.drafts.fields.insert(chat.to_owned(), Field::new(hash(""), Draft::default()));
            }
            let Some(field) = self.drafts.fields.get_mut(chat) else { continue };
            if field.shown != hash(shown) {
                field.shown = hash(shown);
                self.drafts.typed = Some(now);
            }
            let behind = conv::draft_behind_edit(ctx, &key);
            let text = behind.as_ref().unwrap_or(shown);
            let files = self.attachments.get(&*key).map_or(&[][..], Vec::as_slice);
            let crop = conv::has_crop(ctx, &key);
            let quote = conv::reply_quote(ctx, &key);
            let place = self.drafts.phone.clone().filter(|_| chat == assistant::ID);
            if field.now.text != *text || field.now.quote != quote || !names(files, crop).eq(field.now.files.iter().map(String::as_str)) {
                field.now = draft(text, files, crop, quote);
                self.drafts.typed = Some(now);
                if field.due.is_none() {
                    field.since = now;
                }
                // What came from the phone is nowhere else, so it does not wait for a pause.
                field.due = Some(if place.is_some() { now } else { (now + PAUSE).min(field.since + LONGEST) });
            }
            // Also if he has removed it already. Otherwise it comes back at the next start.
            if place.is_some() { field.due.get_or_insert(now); }
            let Some(due) = field.due.filter(|due| closing.is_some() || now >= *due) else { continue };
            // This text belongs to the message on its way, and its delivery may be done already.
            if self.outbox.carries(&key, &field.now) {
                continue;
            }
            let wait = closing.map_or(Duration::ZERO, |until| until.saturating_duration_since(Instant::now()));
            field.due = match self.store.save_draft_from_phone(chat, &field.now, wait, place.as_ref()) {
                Ok(true) => {
                    if place.is_some() { self.drafts.phone = None; }
                    self.drafts.told = false;
                    field.saved.clone_from(&field.now);
                    None
                }
                Ok(false) => Some(due.max(now) + RETRY),
                Err(error) => {
                    failed = true;
                    eprintln!("A draft could not be saved: {error:#}");
                    Some(now + AGAIN)
                }
            };
        }
        if failed && !std::mem::replace(&mut self.drafts.told, true) {
            let words = crate::language::Words::new(&self.prefs.ui_language);
            self.toast_err(words.text("Your unsent message could not be saved. It is lost if Anton closes now."));
        }
    }

    /// Text that was not sent goes back to the owner, after what he is writing now. While he edits an
    /// earlier message, the field holds that one and the draft waits behind it.
    pub(crate) fn return_to_field(&mut self, chat: &str, text: &str, gap: &str) {
        self.change_draft(chat, |draft| {
            if !draft.trim().is_empty() { draft.push_str(gap); }
            draft.push_str(text);
        });
    }

    /// Changes what is saved as the draft of this conversation, also while an earlier message is edited.
    pub(crate) fn change_draft(&mut self, chat: &str, mut change: impl FnMut(&mut String)) {
        if conv::change_behind_edit(&self.drafts.ctx, &composer_key(chat), &mut change) { return; }
        change(if chat == assistant::ID { &mut self.idea } else { &mut self.ui_for(chat).draft });
    }

    /// Something from the phone is only in the field so far.
    pub(crate) fn phone_text_waits(&self) -> bool {
        self.drafts.phone.is_some()
    }

    /// The same for what he wrote to Anton on his phone. It is taken from there when it is saved.
    pub(crate) fn return_from_phone(&mut self, text: &str, place: PhoneReplyCursor) {
        self.return_to_field(assistant::ID, text, "\n");
        self.drafts.phone = Some(place);
    }

    /// Saves what is being sent before the worker starts. Returns every version of it that the
    /// database can hold, and true if the worker has to save it instead.
    pub(super) fn send_draft(&mut self, chat: &str, sent: Draft) -> (Vec<Draft>, bool) {
        let field = self.drafts.fields.entry(chat.to_owned())
            .or_insert_with(|| Field::new(hash(&sent.text), Draft::default()));
        let before = field.saved.clone();
        field.now.clone_from(&sent);
        if before == sent {
            field.due = None;
            return (vec![sent], false);
        }
        field.due = match self.store.save_draft(chat, &sent, Duration::ZERO) {
            Ok(true) => {
                field.saved.clone_from(&sent);
                None
            }
            _ => Some(Instant::now() + RETRY),
        };
        (vec![before, sent], field.due.is_some())
    }

    /// The delivery took the saved draft with it, so the same text has to be saved again.
    pub(super) fn draft_delivered(&mut self, chat: &str, sent: &Draft) {
        if let Some(field) = self.drafts.fields.get_mut(chat).filter(|field| field.saved == *sent) {
            field.saved = Draft::default();
        }
    }

    /// An earlier message is open for a change, which is not saved before the owner says so.
    /// Nobody can finish one in a chat that is gone.
    pub(crate) fn editing(&self, ctx: &egui::Context) -> bool {
        std::iter::once(assistant::ID).chain(self.snap.chats().map(|chat| chat.id()))
            .any(|chat| conv::draft_behind_edit(ctx, &composer_key(chat)).is_some())
    }

    /// Someone is writing. An old draft that nobody touches does not count.
    pub(crate) fn typing(&self) -> bool {
        self.drafts.typed.is_some_and(|at| at.elapsed() < TYPING)
    }

    #[cfg(test)]
    pub(crate) fn set_typed(&mut self, at: Instant) {
        self.drafts.typed = Some(at);
    }

    pub(crate) fn file_missing(&self, file: &Path) -> bool {
        self.drafts.missing.lock().unwrap().contains(file)
    }

    /// The owner removed the attachment. The same file can be back when it is attached again.
    pub(crate) fn forget_missing(&self, file: &Path) {
        self.drafts.missing.lock().unwrap().remove(file);
    }
}

#[test]
fn an_update_waits_for_someone_who_types_but_not_for_an_old_draft() {
    use jarvis_core::supervisor::Supervisor;
    let dir = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let sup = Supervisor::new(dir.path().join("jarvis.db"), dir.path().into(), "fixture".into(), Arc::new(|_| None));
    let mut app = JarvisApp::headless(&ctx, dir.path().into(), sup).unwrap();
    app.poll_drafts(&ctx);
    assert!(!app.typing(), "an empty field looks like typing");
    app.idea = "Bygg".into();
    app.poll_drafts(&ctx);
    assert!(app.typing());
    app.drafts.typed = Some(Instant::now() - TYPING);
    app.poll_drafts(&ctx);
    assert!(!app.typing(), "a forgotten draft holds the update for ever");
    app.attachments.insert("home".into(), vec!["R:/notes.txt".into()]);
    app.poll_drafts(&ctx);
    assert!(app.typing());
    app.save_drafts(Some(Instant::now() + Duration::from_secs(60)));

    let sup = Supervisor::new(dir.path().join("jarvis.db"), dir.path().into(), "fixture".into(), Arc::new(|_| None));
    let mut app = JarvisApp::headless(&ctx, dir.path().into(), sup).unwrap();
    assert_eq!(app.idea, "Bygg");
    app.poll_drafts(&ctx);
    assert!(!app.typing(), "a restored draft looks like typing");
}
