//! What goes to the owner's phone: every notice, the whole question, and another try when the
//! network was away.

use crate::home::PushItem;
use crate::language::Words;
use jarvis_core::connect::{phone_push, PhoneAction};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// ntfy turns a longer message into a file. The rest of the 4096 bytes is for the other text.
const MOST: usize = 3000;
/// More than this at once becomes one notice with the headings, because ntfy limits how many it takes.
const EACH: usize = 10;
/// How long to wait before each try.
const TRIES: [Duration; 4] = [Duration::ZERO, Duration::from_secs(10), Duration::from_secs(60), Duration::from_secs(300)];

pub(super) struct Note {
    title: String,
    text: String,
    actions: Vec<PhoneAction>,
}

/// As much as fits in one notice.
fn fits(mut text: String) -> String {
    if text.len() > MOST {
        text.truncate((0..=MOST).rev().find(|at| text.is_char_boundary(*at)).unwrap_or(0));
        text.push('…');
    }
    text
}

/// The notices as the phone shows them. `titles_only` keeps everything else on this computer.
pub(super) fn notes(words: Words, items: Vec<PushItem>, titles_only: bool) -> Vec<Note> {
    let each = if items.len() > EACH { EACH - 1 } else { EACH };
    let (mut notes, mut rest) = (Vec::new(), Vec::new());
    for (i, item) in items.into_iter().enumerate() {
        if i >= each {
            rest.push(item.title);
            continue;
        }
        let asks = item.request.is_some() || item.actions.iter().any(|(_, reply)| reply.starts_with("allow:"));
        let mut text = fits(item.whole.unwrap_or(item.detail));
        let mut whole = true;
        if titles_only {
            text = words.text("Open Anton to see more.").into();
            whole = false;
        } else if let Some(request) = item.request {
            text.push_str("\n\n");
            if request.len() > MOST {
                let end = (0..=MOST).rev().find(|at| request.is_char_boundary(*at)).unwrap_or(0);
                text.push_str(&request[..end]);
                text.push_str("…\n\n");
                text.push_str(words.text("Open Anton and read all of it before you answer."));
                whole = false;
            } else {
                text.push_str(&request);
            }
        }
        // Nobody can say yes to something that the notice does not show.
        let actions = item.actions.into_iter().filter(|(_, reply)| !asks || whole || !reply.starts_with("allow:"))
            .map(|(label, reply)| PhoneAction { label, reply }).collect();
        notes.push(Note { title: item.title, text, actions });
    }
    if !rest.is_empty() {
        let title = words.text("+{count} more").replace("{count}", &rest.len().to_string());
        notes.push(Note { title, text: fits(rest.join("\n")), actions: Vec::new() });
    }
    notes
}

/// Sends in the background, in order. `lost` is set when something never got through.
pub(super) fn send(topic: String, notes: Vec<Note>, lost: Arc<AtomicBool>) {
    let failed = lost.clone();
    let started = jarvis_core::background::run(move || {
        if !deliver(notes, &TRIES, |note| phone_push(&topic, &note.title, &note.text, &note.actions).is_ok()) {
            lost.store(true, Ordering::SeqCst);
        }
    });
    if started.is_err() {
        failed.store(true, Ordering::SeqCst);
    }
}

/// Whether every note got through. Only those that did not are tried again.
fn deliver(mut notes: Vec<Note>, tries: &[Duration], mut push: impl FnMut(&Note) -> bool) -> bool {
    for wait in tries {
        std::thread::sleep(*wait);
        notes.retain(|note| !push(note));
        if notes.is_empty() {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::JarvisApp;
    use jarvis_core::{assistant, connect::PhoneRetry, model::{RunStatus, USER}, supervisor::Supervisor, threads};

    fn interrupted(in_thread: bool) -> (tempfile::TempDir, JarvisApp, String) {
        let dir = tempfile::tempdir().unwrap();
        let sup = Supervisor::new(dir.path().join("jarvis.db"), dir.path().into(), "fixture".into(),
            Arc::new(|_| Some(jarvis_core::providers::CliCommand::plain("fixture"))));
        let mut app = JarvisApp::headless(&egui::Context::default(), dir.path().into(), sup).unwrap();
        let main = assistant::ensure(&mut app.store, dir.path()).unwrap().id;
        let chat = if in_thread { threads::create(&mut app.store, dir.path(), "Resan", None).unwrap().id } else { main };
        let me = app.store.member_by_name(&chat, assistant::NAME).unwrap().unwrap().id;
        let request = app.store.send_message(&chat, USER, assistant::NAME, "Boka tåget till Boden").unwrap();
        assert!(app.store.commit_turn_start(&me, &[request.id], u32::MAX, "Jobbar", None).unwrap());
        app.sup.recover().unwrap();
        app.sup.launch_automatically(&chat).unwrap();
        app.refresh();
        assert_eq!(app.snap.team(&chat).unwrap().rt(&me).status, RunStatus::Error);
        (dir, app, me)
    }

    #[test]
    fn interrupted_private_notifications_never_offer_blind_retries() {
        for in_thread in [false, true] {
            let (_dir, app, me) = interrupted(in_thread);
            for titles_only in [true, false] {
                let item = crate::home::push_items(&app).into_iter().find(|i| i.key.starts_with(&format!("fix:{me}:"))).unwrap();
                let notice = notes(Words::new("en"), vec![item], titles_only).remove(0);
                assert!(!notice.title.contains("Boden") && !notice.text.contains("Boden"));
                assert!(replies(&notice).is_empty(), "titles_only={titles_only}, thread={in_thread}");
            }
        }
    }

    #[test]
    fn interrupted_private_notifications_reject_an_old_button_even_if_the_version_matches() {
        for in_thread in [false, true] {
            let (_dir, mut app, me) = interrupted(in_thread);
            app.prefs.phone_push = true;
            app.prefs.phone_topic = "fixture".into();
            let at = app.store.runtime(&me).updated_at;
            let old = PhoneRetry::button(&me, false, at);
            crate::services::from_phone(&mut app, &[("old", chrono::Utc::now().timestamp() + 60, &old)]);
            let rt = app.store.runtime(&me);
            assert_eq!((rt.status, rt.updated_at), (RunStatus::Error, at));
            assert!(app.store.pending_inbox(&me).unwrap().is_empty());
        }
    }

    #[test]
    fn interrupted_private_notifications_stay_inactive_when_new_input_arrives() {
        let (_dir, mut app, me) = interrupted(true);
        let at = app.store.runtime(&me).updated_at;
        let old = PhoneRetry::button(&me, false, at);
        let chat = app.store.member(&me).unwrap().team_id;
        let later = app.store.send_message(&chat, USER, assistant::NAME, "Visa tidtabellen").unwrap();
        app.refresh();
        let view = app.snap.team(&chat).unwrap();
        assert_eq!(view.rt(&me).updated_at, at);
        assert!(view.interrupted_request.is_none(), "new work rules out dismissal");
        let item = crate::home::push_items(&app).into_iter().find(|i| i.key.starts_with(&format!("fix:{me}:"))).unwrap();
        app.prefs.phone_push = true;
        app.prefs.phone_topic = "fixture".into();
        crate::services::from_phone(&mut app, &[("old", chrono::Utc::now().timestamp() + 60, &old)]);
        let queued: Vec<_> = app.store.pending_inbox(&me).unwrap().into_iter().map(|m| m.id).collect();
        assert_eq!((item.actions.len(), queued), (0, vec![later.id]));
        assert_eq!(app.store.runtime(&me).status, RunStatus::Error);
    }

    fn item(n: usize, request: Option<&str>) -> PushItem {
        let answers = [("Allow", "allow"), ("Deny", "deny")].map(|(label, reply)| (label.to_owned(), format!("{reply}:{n}")));
        PushItem {
            key: n.to_string(), title: format!("Title {n}"), detail: "Project".into(), request: request.map(str::to_owned),
            actions: if request.is_some() { answers.into() } else { Vec::new() },
            whole: None, reminded: 0,
        }
    }

    fn replies(note: &Note) -> Vec<&str> {
        note.actions.iter().map(|a| a.reply.as_str()).collect()
    }

    #[test]
    fn a_question_can_only_be_allowed_from_a_notice_that_shows_all_of_it() {
        let words = Words::new("en");
        let long = "ö".repeat(MOST);
        let notes = notes(words, vec![item(1, Some("rm -rf target")), item(2, Some(&long))], false);
        assert!(notes[0].text.contains("rm -rf target"));
        assert_eq!(replies(&notes[0]), ["allow:1", "deny:1"]);
        assert!(notes[1].text.len() < 3200 && notes[1].text.contains("Open Anton"), "{}", notes[1].text.len());
        assert_eq!(replies(&notes[1]), ["deny:2"]);
    }

    #[test]
    fn a_reminder_reaches_the_phone_with_every_word_that_fits() {
        let said = |whole: &str, titles_only| notes(Words::new("en"), vec![PushItem { whole: Some(whole.into()), ..item(1, None) }], titles_only).remove(0).text;
        assert_eq!(said("Reminder: call mum about the train", false), "Reminder: call mum about the train");
        assert!((MOST - 2..MOST + 4).contains(&said(&"ö".repeat(MOST), false).len()));
        assert_eq!(said("Reminder: a secret", true), "Open Anton to see more.");
    }

    #[test]
    fn only_the_heading_leaves_the_computer_when_the_owner_wants_that() {
        let notes = notes(Words::new("en"), vec![item(1, Some("deploy --token hush"))], true);
        assert_eq!((notes[0].title.as_str(), notes[0].text.as_str()), ("Title 1", "Open Anton to see more."));
        assert_eq!(replies(&notes[0]), ["deny:1"]);
    }

    #[test]
    fn every_notice_is_sent_and_a_failed_one_is_tried_again() {
        let words = Words::new("en");
        assert_eq!(notes(words, (0..EACH).map(|n| item(n, None)).collect(), false).len(), EACH);
        let many = notes(words, (0..25).map(|n| item(n, None)).collect(), false);
        assert_eq!(many.len(), EACH);
        let last = many.last().unwrap();
        assert!(last.title == "+16 more" && last.text.contains("Title 9") && last.text.contains("Title 24"), "{} {}", last.title, last.text);
        let mut tried = Vec::new();
        let sent = deliver(notes(words, (0..5).map(|n| item(n, None)).collect(), false), &[Duration::ZERO; 3], |note| {
            tried.push(note.title.clone());
            note.title != "Title 3" || tried.len() > 6
        });
        assert!(sent);
        assert_eq!(tried, ["Title 0", "Title 1", "Title 2", "Title 3", "Title 4", "Title 3", "Title 3"]);
        assert!(!deliver(notes(words, vec![item(1, None)], false), &[Duration::ZERO; 2], |_| false));
    }
}
