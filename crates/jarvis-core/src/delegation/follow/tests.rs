use super::*;
use crate::assistant::ID;

const HOUR: i64 = 3_600_000;

struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    team: Team,
    lead: Member,
    request: String,
}

/// A project that has read one request from the main chat.
fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("test.db")).unwrap();
    crate::adaptive::set_default_service(&store, Provider::Codex).unwrap();
    crate::assistant::ensure(&mut store, dir.path()).unwrap();
    super::super::delegate(&mut store, "Product", "Build the export", Some(&["developer".into()])).unwrap();
    let team = store.team_by_name("Product").unwrap().unwrap();
    let lead = store.lead(&team.id).unwrap();
    let request = store.pending_inbox(&lead.id).unwrap()[0].id.clone();
    store.mark_delivered(&lead.id, std::slice::from_ref(&request)).unwrap();
    store.update_runtime(&lead.id, |r| r.status = RunStatus::Idle).unwrap();
    Fixture { _dir: dir, store, team, lead, request }
}

impl Fixture {
    fn finished(&self, read: &str, reply: &str, quiet: bool) {
        lead_finished(&self.store, &self.team.id, &[read.to_owned()], Some(reply), quiet).unwrap();
    }

    fn results(&self) -> Vec<Message> {
        self.store.messages(ID, 100).unwrap().into_iter().filter(|m| m.from == RESULT).collect()
    }

    fn notices(&self) -> Vec<Message> {
        self.store.messages(ID, 100).unwrap().into_iter().filter(|m| m.id.starts_with(NOTICE)).collect()
    }

    fn overdue(&self, now: i64) {
        overdue(&self.store, now, |_| Ok(false)).unwrap();
    }
}

#[test]
fn an_answer_without_a_report_still_reaches_anton_once() {
    let f = fixture();
    f.finished(&f.request, "The export is built and tested.", true);
    f.finished(&f.request, "Again", true);
    let results = f.results();
    assert_eq!(results.len(), 1);
    assert!(results[0].text.contains("The export is built and tested.") && results[0].text.contains("did not report"), "{}", results[0].text);
    let anton = f.store.member_by_name(ID, NAME).unwrap().unwrap();
    assert_eq!(f.store.pending_inbox(&anton.id).unwrap().len(), 1, "Anton was not woken");
    // The lead may report properly afterwards, but only once.
    super::super::report(&f.store, &f.team.id, &f.lead.name, &f.request, "All 12 checks pass.").unwrap();
    assert!(super::super::report(&f.store, &f.team.id, &f.lead.name, &f.request, "All 12 checks pass.").is_err());
    assert_eq!(f.results().len(), 2);
}

#[test]
fn a_team_that_stops_is_reminded_once_and_then_answers_with_what_it_has() {
    let f = fixture();
    f.finished(&f.request, "I gave the work to the developer.", false);
    assert!(f.results().is_empty(), "answered while the team still worked");
    team_is_quiet(&f.store, &f.team.id).unwrap();
    let reminder = f.store.pending_inbox(&f.lead.id).unwrap();
    assert_eq!(reminder.len(), 1);
    assert!(reminder[0].text.contains(&f.request) && reminder[0].text.contains("report_to_anton"));
    assert!(f.results().is_empty());
    f.store.mark_delivered(&f.lead.id, &[reminder[0].id.clone()]).unwrap();
    team_is_quiet(&f.store, &f.team.id).unwrap();
    team_is_quiet(&f.store, &f.team.id).unwrap();
    assert!(f.store.pending_inbox(&f.lead.id).unwrap().is_empty(), "reminded twice");
    let results = f.results();
    assert_eq!(results.len(), 1);
    assert!(results[0].text.contains("I gave the work to the developer."));
}

#[test]
fn an_answer_to_the_owner_is_not_an_answer_to_anton() {
    let f = fixture();
    f.finished(&f.request, "I gave the work to the developer.", false);
    let question = f.store.post_display_message(&f.team.id, USER, &f.lead.name, "What is the weather?").unwrap();
    f.finished(&question.id, "It rains.", true);
    assert!(f.results().is_empty());
    team_is_quiet(&f.store, &f.team.id).unwrap();
    team_is_quiet(&f.store, &f.team.id).unwrap();
    assert!(!f.results()[0].text.contains("It rains."));
}

#[test]
fn a_forgotten_request_is_shown_to_the_owner_who_can_ask_again_or_end_it() {
    let f = fixture();
    let start = now_ms();
    f.overdue(start + HOUR);
    assert!(f.notices().is_empty());
    overdue(&f.store, start + 4 * HOUR, |_| Ok(true)).unwrap();
    assert!(f.notices().is_empty(), "told although the team works");
    f.overdue(start + 4 * HOUR);
    f.overdue(start + 9 * HOUR);
    let first = f.notices();
    assert_eq!(first.len(), 1, "told more than once");
    assert_eq!((first[0].team_id.as_str(), first[0].to.as_str()), (ID, USER));
    assert_eq!(asked_about(&f.store, &first[0].id).unwrap().as_deref(), Some(f.request.as_str()));

    ask_again(&f.store, &f.request).unwrap();
    assert_eq!(f.store.pending_inbox(&f.lead.id).unwrap().len(), 1);
    assert_eq!(super::super::requested_starts(&f.store).unwrap().iter().filter(|id| **id == f.team.id).count(), 1);
    assert_eq!(asked_about(&f.store, &first[0].id).unwrap(), None, "the buttons stayed after a click");

    f.overdue(now_ms() + 4 * HOUR);
    let second = f.notices();
    assert_eq!(second.len(), 2);
    assert_eq!(asked_about(&f.store, &first[0].id).unwrap(), None);
    assert_eq!(asked_about(&f.store, &second[1].id).unwrap().as_deref(), Some(f.request.as_str()));
    f.store.set_meta(&format!("interrupted:{}", f.lead.id), &serde_json::json!([f.request]).to_string()).unwrap();
    end(&f.store, &f.request).unwrap();
    assert!(f.store.held_inputs(&f.lead.id).unwrap().is_empty(), "ended work can still go on");
    assert_eq!(asked_about(&f.store, &second[1].id).unwrap(), None);
    assert!(f.results()[0].text.contains("ended this request"));
    assert!(end(&f.store, &f.request).is_err());
    f.overdue(now_ms() + 90 * HOUR);
    assert_eq!(f.notices().len(), 2);
}

#[test]
fn ending_a_request_leaves_what_else_the_lead_was_given() {
    let f = fixture();
    let member = |key: &str| format!("{key}:{}", f.lead.id);
    f.store.update_runtime(&f.lead.id, |r| r.status = RunStatus::Error).unwrap();
    f.store.set_meta(&member("interrupted"), &serde_json::json!(["other", f.request]).to_string()).unwrap();
    f.store.set_meta(&member("limit_held"), &serde_json::json!([now_ms(), ["other", f.request], false]).to_string()).unwrap();
    end(&f.store, &f.request).unwrap();
    assert_eq!(f.store.held_inputs(&f.lead.id).unwrap(), ["other"], "ended work can still go on");
    assert!(crate::supervisor::limit_wait::waits(&f.store, &f.lead.id).unwrap());
    assert_eq!(f.store.runtime(&f.lead.id).status, RunStatus::Error);
}

#[test]
fn the_answer_to_one_request_is_not_given_to_another() {
    let mut f = fixture();
    f.finished(&f.request, "I gave the export to the developer.", false);
    super::super::delegate(&mut f.store, "Product", "Write the manual", None).unwrap();
    let second = f.store.pending_inbox(&f.lead.id).unwrap()[0].id.clone();
    f.store.mark_delivered(&f.lead.id, std::slice::from_ref(&second)).unwrap();
    f.finished(&second, "The manual is written.", true);
    let results = f.results();
    assert_eq!(results.len(), 1);
    assert!(results[0].text.contains(&second) && !results[0].text.contains(&f.request), "{}", results[0].text);
}

#[test]
fn a_project_the_owner_stopped_is_left_alone() {
    let f = fixture();
    super::super::set_owner_stopped(&f.store, &f.team.id, true).unwrap();
    f.overdue(now_ms() + 90 * HOUR);
    assert!(f.notices().is_empty());
}
