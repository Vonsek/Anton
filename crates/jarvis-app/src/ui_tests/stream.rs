//! An answer grows in the chat and turns into the message in place, and only its own text is laid out.
use super::live::start_turn;
use super::*;
use jarvis_core::providers::AgentEvent;
use jarvis_core::stream::{Partial, State, Writer, STEP};
use jarvis_core::{assistant, threads};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

fn begin(env: &Env, chat: &str, from: &str) -> (Writer, Arc<AtomicBool>) {
    let cancelled = Arc::new(AtomicBool::new(false));
    (env.sup.drafts().begin(chat, from, Some(USER), &cancelled), cancelled)
}

fn write(writer: &Writer, text: &str) {
    writer.event(&AgentEvent::Partial(Partial::Piece(text.into())));
}

/// Lets the next update of the text fall due.
fn due(h: &mut Harness<'static, JarvisApp>) {
    std::thread::sleep(STEP);
    settle(h);
}

/// The supervisor's last step: the message is saved under the id the text already has.
fn post(s: &Store, writer: &Writer, chat: &str, from: &str, text: &str) {
    let id = writer.posted(text);
    rusqlite::Connection::open(s.path()).unwrap().execute(
        "INSERT INTO messages(id,team_id,sender,recipient,text,created_at) VALUES(?1,?2,?3,'user',?4,?5)",
        rusqlite::params![id, chat, from, text, now_ms()]).unwrap();
    writer.answered(s);
}

/// The painted text that starts like this: its layout and place.
fn painted(h: &Harness<'static, JarvisApp>, start: &str) -> Vec<(Arc<egui::Galley>, f32)> {
    h.output().shapes.iter().filter_map(|s| match &s.shape {
        egui::Shape::Text(t) if t.galley.text().starts_with(start) => Some((t.galley.clone(), t.pos.y)),
        _ => None,
    }).collect()
}

#[test]
fn stream_answer_grows_in_every_kind_of_chat_and_becomes_the_message_in_place() {
    let env = seed();
    let main = seed_jarvis(&env);
    let mut s = store(&env);
    let thread = threads::create(&mut s, &env.dir, "Nätkod", None).unwrap().id;
    s.post_display_message(&thread, USER, assistant::NAME, "Hur går det?").unwrap();
    let project = s.teams().unwrap().into_iter().find(|t| t.id != env.team_id).unwrap().id;
    env.sup.launch(&project, LaunchOptions::default()).unwrap();
    s.post_display_message(&project, USER, "lead", "Hur går det?").unwrap();
    let mut h = harness(&env);
    for (chat, route, from, name) in [
        (main, Route::Home, assistant::NAME, "Anton"),
        (thread.clone(), Route::Team(thread), assistant::NAME, "Anton"),
        (project.clone(), Route::Team(project), "lead", "Teamledare"),
    ] {
        let id = s.member_by_name(&chat, from).unwrap().unwrap().id;
        if from == "lead" {
            s.add_log(&chat, from, LogKind::System, "Ny tur, meddelanden från user").unwrap();
            s.update_runtime(&id, |r| r.status = RunStatus::Working).unwrap();
        } else {
            start_turn(&s, &chat, 1_000);
        }
        h.state_mut().refresh();
        h.state_mut().go(route);
        settle(&mut h);
        assert!(h.query_by_label(&format!("{name} tänker…")).is_some(), "{name}: nothing is written yet");
        let replies = h.query_all_by_label("Svara").count();
        let (writer, _) = begin(&env, &chat, from);
        write(&writer, "Växande svar");
        due(&mut h);
        assert_eq!(painted(&h, "Växande svar").len(), 1);
        assert!(h.query_by_label(&format!("{name} skriver…")).is_some() && h.query_by_label(&format!("{name} tänker…")).is_none());
        assert_eq!(h.query_all_by_label("Svara").count(), replies, "an unfinished answer cannot be replied to");
        let text = format!("Växande svar{}", " med fler ord".repeat(40));
        write(&writer, &text["Växande svar".len()..]);
        due(&mut h);
        h.run_steps(40);
        let (_, top) = painted(&h, "Växande svar").pop().unwrap();
        assert_eq!(painted(&h, "Växande svar")[0].0.text(), text);

        let place = |h: &Harness<'static, JarvisApp>, when: &str| {
            let all = painted(h, "Växande svar");
            assert_eq!(all.len(), 1, "{name}, {when}: the answer is shown {} times", all.len());
            assert!((all[0].1 - top).abs() <= 1., "{name}, {when}: the answer moved from {top} to {}", all[0].1);
        };
        post(&s, &writer, &chat, from, &text);
        // The window has not read the message yet.
        h.step();
        place(&h, "saved");
        s.update_runtime(&id, |r| r.status = RunStatus::Idle).unwrap();
        h.state_mut().refresh();
        for _ in 0..40 {
            h.step();
            place(&h, "read");
        }
        drop(writer);
        h.step();
        place(&h, "turn over");
        assert_eq!(h.query_all_by_label("Svara").count(), replies + 1);
    }
    save(&mut h, "66-svaret-klart");
}

#[test]
fn stream_line_follows_the_tools_and_the_phone_sees_what_it_always_has() {
    let env = seed();
    let chat = seed_jarvis(&env);
    let s = store(&env);
    let mut h = harness(&env);
    start_turn(&s, &chat, 1_000);
    let (writer, _) = begin(&env, &chat, assistant::NAME);
    write(&writer, "Jag tittar i filen.");
    writer.event(&AgentEvent::Tool { name: "Read".into(), detail: "main.rs".into() });
    s.add_log(&chat, assistant::NAME, LogKind::Tool, "Read: R:\\work\\main.rs").unwrap();
    h.state_mut().refresh();
    due(&mut h);
    assert!(h.query_by_label("Anton läser main.rs").is_some());
    assert_eq!(painted(&h, "Jag tittar i filen.").len(), 1, "the text went away when the tool started");
    write(&writer, " Den är hel.");
    due(&mut h);
    assert!(h.query_by_label("Anton skriver…").is_some() && h.query_by_label("Anton läser main.rs").is_none());
    save(&mut h, "67-svaret-skrivs");
    let view = h.state().snap.team(&chat).unwrap();
    assert_eq!(view.live_json(crate::language::Words::new("sv"), now_ms(), false)["kind"], "read");
    assert!(view.messages.iter().all(|m| !m.text.starts_with("Jag tittar")));
}

#[test]
fn stream_lays_out_only_the_growing_text_a_few_times_a_second() {
    let env = seed();
    let chat = seed_jarvis(&env);
    let s = store(&env);
    start_turn(&s, &chat, 1_000);
    let mut h = harness(&env);
    let (writer, _) = begin(&env, &chat, assistant::NAME);
    write(&writer, "Växande");
    due(&mut h);
    h.run_steps(60);
    let other = painted(&h, "Det är shader-kompileringen").pop().expect("no earlier answer in view").0;
    let mut layouts = vec![painted(&h, "Växande").pop().unwrap().0];
    let (start, mut frames) = (Instant::now(), 0);
    while start.elapsed() < Duration::from_secs(1) {
        write(&writer, ".");
        h.step();
        std::thread::sleep(Duration::from_millis(4));
        frames += 1;
        let now = painted(&h, "Växande").pop().unwrap().0;
        if !Arc::ptr_eq(layouts.last().unwrap(), &now) { layouts.push(now); }
        let same = painted(&h, "Det är shader-kompileringen").pop().unwrap().0;
        assert!(Arc::ptr_eq(&other, &same), "a finished answer was laid out again");
    }
    println!("{frames} frames, {} layouts", layouts.len() - 1);
    // A slow computer can fall behind, never ahead.
    assert!((2..=7).contains(&layouts.len()), "{} layouts of the growing text in a second", layouts.len());
}

#[test]
fn stream_never_moves_someone_who_reads_further_up() {
    let env = seed();
    let chat = seed_jarvis(&env);
    let s = store(&env);
    for i in 0..60 { s.post_display_message(&chat, assistant::NAME, USER, &format!("Rapport {i}")).unwrap(); }
    start_turn(&s, &chat, 1_000);
    let mut h = harness(&env);
    settle(&mut h);
    h.get_by_label("Rapport 45").scroll_to_me();
    h.run_steps(40);
    let before = h.get_by_label("Rapport 45").rect().top();
    let (writer, _) = begin(&env, &chat, assistant::NAME);
    for _ in 0..4 {
        write(&writer, "En rad till\n");
        std::thread::sleep(STEP);
        for _ in 0..20 {
            h.step();
            let moved = (h.get_by_label("Rapport 45").rect().top() - before).abs();
            assert!(moved <= 1., "the growing answer moved the reader by {moved}");
        }
    }
}

#[test]
fn stream_stopped_answer_is_marked_at_once_and_stays_in_its_place() {
    let env = seed();
    let chat = seed_jarvis(&env);
    let s = store(&env);
    start_turn(&s, &chat, 1_000);
    let mut h = harness(&env);
    let (writer, cancelled) = begin(&env, &chat, assistant::NAME);
    write(&writer, "Halva svaret");
    due(&mut h);
    let note = "Stoppat. Svaret är inte färdigt.";
    assert!(h.query_by_label(note).is_none());
    cancelled.store(true, Ordering::SeqCst);
    h.step();
    assert!(h.query_by_label(note).is_some() && h.query_by_label("Anton skriver…").is_none());
    let [copies, replies] = ["Kopiera", "Svara"].map(|label| h.query_all_by_label(label).count());
    assert!(copies > replies, "half an answer can be copied, not replied to");
    writer.cut(&s, State::Stopped);
    drop(writer);
    std::thread::sleep(Duration::from_millis(5));
    s.post_display_message(&chat, USER, assistant::NAME, "Börja om, tack").unwrap();
    s.post_display_message(&chat, assistant::NAME, USER, "Nytt helt svar").unwrap();
    h.state_mut().refresh();
    h.run_steps(60);
    save(&mut h, "68-svaret-stoppat");
    // A new window only has what was saved.
    let other = Supervisor::new(env.dir.join("jarvis.db"), env.dir.clone(), env.dir.join("jarvis-mcp.exe"), fake_resolver());
    for (sup, what) in [(env.sup.clone(), "before"), (other, "after")] {
        h.state_mut().sup = sup;
        h.run_steps(10);
        let [half, marked, next] = ["Halva svaret", note, "Börja om, tack"].map(|text| {
            let all = painted(&h, text);
            assert_eq!(all.len(), 1, "{what} a restart, {text} is shown {} times", all.len());
            all[0].1
        });
        assert!(half < marked && marked < next, "{what} a restart: {half}, {marked}, {next}");
    }

    let (writer, _) = begin(&env, &chat, assistant::NAME);
    h.state_mut().sup = env.sup.clone();
    write(&writer, "Ett kraschat svar");
    writer.cut(&s, State::Interrupted);
    due(&mut h);
    assert!(h.query_by_label("Avbrutet. Svaret är inte färdigt.").is_some());
}
