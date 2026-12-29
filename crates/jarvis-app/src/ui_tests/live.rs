//! What Anton is doing is visible in every chat and in the sidebar, and it stays smooth.
use super::*;
use jarvis_core::{assistant, threads};

const SECRET: &str = "sk-FIXTURE-SECRET";

fn anton(s: &Store, chat: &str) -> String {
    s.members(chat).unwrap()[0].id.clone()
}

/// A running turn that began `ago` milliseconds back, as the supervisor logs it.
pub(super) fn start_turn(s: &Store, chat: &str, ago: i64) {
    s.update_runtime(&anton(s, chat), |r| {
        r.status = RunStatus::Working;
        r.activity = "Tänker".into();
    }).unwrap();
    s.add_log(chat, assistant::NAME, LogKind::System, "Ny tur, meddelanden från user").unwrap();
    age(s, chat, ago);
}

/// Move everything recorded so far back in time.
fn age(s: &Store, chat: &str, ms: i64) {
    let db = rusqlite::Connection::open(s.path()).unwrap();
    db.execute("UPDATE logs SET created_at=created_at-?2 WHERE team_id=?1", rusqlite::params![chat, ms]).unwrap();
    // Old enough to show a clock instead of "2 min", which the live line also says.
    db.execute("UPDATE messages SET created_at=created_at-?2 WHERE team_id=?1", rusqlite::params![chat, ms + 4_000_000]).unwrap();
    db.execute("UPDATE runtime SET updated_at=updated_at-?2 WHERE member_id=?1", rusqlite::params![anton(s, chat), ms]).unwrap();
}

pub(super) fn finish_turn(s: &Store, chat: &str, answer: &str) {
    s.add_log(chat, assistant::NAME, LogKind::Text, answer).unwrap();
    s.post_display_message(chat, assistant::NAME, USER, answer).unwrap();
    s.update_runtime(&anton(s, chat), |r| {
        r.status = RunStatus::Idle;
        r.activity = "Klar, väntar på nästa meddelande".into();
    }).unwrap();
}

fn refresh(h: &mut Harness<'static, JarvisApp>) {
    h.state_mut().refresh();
    settle(h);
}

#[test]
fn live_line_says_what_anton_does_and_folds_after_the_answer() {
    let env = seed();
    let chat = seed_jarvis(&env);
    let mut s = store(&env);
    let mut h = harness(&env);
    start_turn(&s, &chat, 130_000);
    refresh(&mut h);
    assert!(h.query_by_label("Anton tänker…").is_some());
    assert!(h.query_by_label("Visa stegen").is_none(), "there are no steps to show yet");

    s.add_log(&chat, assistant::NAME, LogKind::Tool, "Read: R:\\work\\main.rs").unwrap();
    refresh(&mut h);
    assert!(h.query_by_label("Anton läser main.rs").is_some());
    assert!(h.query_by_label("2 min").is_some(), "the elapsed time is missing");
    save(&mut h, "60-anton-laser");

    // A tool that returned nothing leaves no row, and then the agent thinks without a word.
    s.update_runtime(&anton(&s, &chat), |r| r.activity = jarvis_core::supervisor::THINKING.into()).unwrap();
    refresh(&mut h);
    assert!(h.query_by_label("Anton tänker…").is_some(), "the last tool stood there while the agent was thinking");
    s.update_runtime(&anton(&s, &chat), |r| r.activity = "Läser: main.rs".into()).unwrap();
    refresh(&mut h);

    s.add_log(&chat, assistant::NAME, LogKind::ToolResult, "fn main() {}").unwrap();
    s.add_log(&chat, assistant::NAME, LogKind::Tool, &format!("Bash: cargo test --token {SECRET}")).unwrap();
    refresh(&mut h);
    assert!(h.query_by_label("Anton kör tester").is_some());
    assert!(h.query_by_label("Läser main.rs").is_none(), "the steps start folded");
    h.get_by_label("Visa stegen").click();
    h.run_steps(20);
    assert!(h.query_by_label("Läser main.rs").is_some() && h.query_by_label("Dölj stegen").is_some());
    assert!(h.query_by_label_contains(SECRET).is_none(), "a command reached the screen");
    save(&mut h, "61-stegen");

    s.create_permission(&chat, assistant::NAME, "Bash", "{}").unwrap();
    refresh(&mut h);
    assert!(h.query_by_label("Anton väntar på ditt OK").is_some());
    s.expire_permissions_for(&chat, assistant::NAME).unwrap();
    // The request leaves its place above the talk first, or the button moves away under the click.
    refresh(&mut h);

    h.get_by_label("Dölj stegen").click();
    settle(&mut h);
    assert!(h.query_by_label("Visa stegen").is_some(), "the click did not reach the button");
    finish_turn(&s, &chat, "Allt fungerar.");
    refresh(&mut h);
    // The folding follows the clock, so a busy computer may need more than a fixed number of frames.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while h.query_by_label("Läser main.rs").is_some() && std::time::Instant::now() < deadline {
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(h.query_by_label("Visa stegen").is_some() && h.query_by_label("Läser main.rs").is_none());
    assert!(h.query_by_label("Allt fungerar.").is_some());
    assert!(h.query_by_label("Arbetade 2 min, 2 steg").is_some());
    assert!(h.query_by_label("Anton kör tester").is_none());
    save(&mut h, "62-klart");

    // A new question has not been worked on yet.
    s.send_message(&chat, USER, assistant::NAME, "Tack! En sak till.").unwrap();
    refresh(&mut h);
    assert!(h.query_by_label("Arbetade 2 min, 2 steg").is_none());
}

/// The text that is painted inside `place`, not only told to screen readers.
fn painted_in(h: &Harness<'static, JarvisApp>, place: egui::Rect) -> String {
    let mut text = String::new();
    for s in &h.output().shapes {
        if let egui::Shape::Text(t) = &s.shape {
            if t.opacity_factor > 0.0 && place.contains(t.visual_bounding_rect().center()) { text.push_str(t.galley.text()); text.push('\n'); }
        }
    }
    text
}

/// The card shows the step it is on, and the lists have a picture of the same thing.
#[test]
fn live_card_counts_the_steps_and_stays_calm_when_asked() {
    let env = seed();
    let chat = seed_jarvis(&env);
    let s = store(&env);
    // Long enough for a time in minutes, or a second could pass between two pictures below.
    start_turn(&s, &chat, 130_000);
    s.add_log(&chat, assistant::NAME, LogKind::Tool, "Read: src/main.rs").unwrap();
    s.add_log(&chat, assistant::NAME, LogKind::ToolResult, "text").unwrap();
    s.add_log(&chat, assistant::NAME, LogKind::Tool, "Bash: cargo test").unwrap();
    let mut h = harness(&env);
    settle(&mut h);
    assert!(h.query_by_label("Steg 2").is_some(), "the card does not say which step it is");
    let height = |h: &Harness<'static, JarvisApp>| h.get_by_label("Anton kör tester").rect().height();
    assert!(height(&h) <= 56.0, "the closed card is {} high", height(&h));
    // The large picture is a click away. A low window keeps its room for the talk.
    h.get_by_label("Visa stegen").click();
    settle(&mut h);
    let wide = height(&h);
    h.set_size(egui::vec2(980.0, 620.0));
    settle(&mut h);
    let low = height(&h);
    assert!(wide > 150.0 && low < wide && low <= 180.0, "the open card is {wide} high, and {low} in a low window");
    h.get_by_label("Dölj stegen").click();
    settle(&mut h);
    assert!(height(&h) <= 56.0, "the card did not close");
    // Two pictures of the same moment are the same when nothing may move.
    h.state_mut().prefs.reduce_motion = true;
    settle(&mut h);
    let first = format!("{:?}", h.output().shapes.iter().map(|s| &s.shape).collect::<Vec<_>>());
    h.run_steps(30);
    let later = format!("{:?}", h.output().shapes.iter().map(|s| &s.shape).collect::<Vec<_>>());
    assert!(first == later, "something moves although less motion was asked for");
}

/// Only the latest steps are kept. The sign of the first of them stays when it loses one more.
#[test]
fn live_card_signs_stay_in_a_long_turn() {
    let env = seed();
    let chat = seed_jarvis(&env);
    let s = store(&env);
    start_turn(&s, &chat, 130_000);
    for i in 0..20 { s.add_log(&chat, assistant::NAME, LogKind::Tool, &format!("Read: {i}.rs")).unwrap(); }
    let mut h = harness(&env);
    settle(&mut h);
    let sign = crate::scene::Scene::Read.glyph();
    let signs = |h: &Harness<'static, JarvisApp>, label: &str| painted_in(h, h.get_by_label(label).rect()).matches(sign).count();
    assert_eq!(signs(&h, "Anton läser 19.rs"), 1, "steps of the same kind are one sign");
    s.add_log(&chat, assistant::NAME, LogKind::Tool, "Read: 20.rs").unwrap();
    h.state_mut().refresh();
    h.step();
    assert_eq!(signs(&h, "Anton läser 20.rs"), 1, "the sign blinked");
}

/// Somebody who looked at the steps once still gets a small card before there are any.
#[test]
fn live_card_is_small_until_there_are_steps() {
    let env = seed();
    let chat = seed_jarvis(&env);
    let mut s = store(&env);
    start_turn(&s, &chat, 130_000);
    s.add_log(&chat, assistant::NAME, LogKind::Tool, "Bash: cargo test").unwrap();
    let mut h = harness(&env);
    settle(&mut h);
    h.get_by_label("Visa stegen").click();
    settle(&mut h);
    finish_turn(&s, &chat, "Klart.");
    s.send_message(&chat, USER, assistant::NAME, "En sak till").unwrap();
    start_turn(&s, &chat, 0);
    refresh(&mut h);
    let height = h.get_by_label("Anton tänker…").rect().height();
    assert!(height <= 56.0, "the card is {height} high and nothing can close it");
}

/// A quick step does not flash by, and an answer that begins is never held back.
#[test]
fn live_picture_stays_long_enough_to_be_seen() {
    let env = seed();
    let chat = seed_jarvis(&env);
    let s = store(&env);
    start_turn(&s, &chat, 5_000);
    let mut h = harness(&env);
    settle(&mut h);
    // One frame is a quarter of a second here.
    s.add_log(&chat, assistant::NAME, LogKind::Tool, "Read: a.rs").unwrap();
    h.state_mut().refresh();
    h.step();
    s.add_log(&chat, assistant::NAME, LogKind::ToolResult, "text").unwrap();
    s.add_log(&chat, assistant::NAME, LogKind::Tool, "Edit: a.rs").unwrap();
    h.state_mut().refresh();
    h.step();
    // The words for screen readers follow the log at once. The large ones come with the picture.
    assert!(h.query_by_label("Anton ändrar a.rs").is_some());
    let shown = |h: &Harness<'static, JarvisApp>| painted_in(h, h.get_by_label("Anton ändrar a.rs").rect());
    assert!(shown(&h).contains("Läser a.rs"), "the first step was gone at once");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while !shown(&h).contains("Ändrar a.rs") {
        assert!(std::time::Instant::now() < deadline, "the next step never came");
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// The agents above a team's talk lead to the map.
#[test]
fn live_agent_opens_the_map() {
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().go(Route::Team(env.team_id.clone()));
    settle(&mut h);
    h.get_all_by_label_contains("engine: Redigerar").next().unwrap().click();
    settle(&mut h);
    assert!(h.state().layout.tab == TeamTab::Map, "the click did not open the map");
    assert_eq!(h.state_mut().ui_for(&env.team_id).selected.as_deref(), Some("engine"));
}

/// The map shows what is done, and a task that changes hands moves without upsetting the map.
#[test]
fn live_map_follows_the_tasks() {
    let env = seed();
    let mut h = harness(&env);
    h.state_mut().go(Route::Team(env.team_id.clone()));
    h.state_mut().layout.tab = TeamTab::Map;
    settle(&mut h);
    let s = store(&env);
    let tasks = s.tasks(&env.team_id).unwrap();
    let done = tasks.iter().filter(|t| t.status == TaskStatus::Done).count();
    let line = |done: usize| format!("{done} av {} klara", tasks.len());
    assert!(h.query_by_label(&line(done)).is_some(), "the map does not say how much is done");
    let mut task = tasks.iter().find(|t| t.status == TaskStatus::InProgress).unwrap().clone();
    task.status = TaskStatus::Done;
    s.update_task(&task).unwrap();
    // It travels as a tag of its own from the one who had it, and is counted when it is there.
    let tag = format!("#{}", task.number);
    let at = |h: &Harness<'static, JarvisApp>| h.output().shapes.iter().find_map(|s| match &s.shape {
        egui::Shape::Text(t) if t.galley.text() == tag => Some(t.visual_bounding_rect().center()),
        _ => None,
    });
    let start = at(&h).expect("the one who has the task has no tag for it");
    h.state_mut().refresh();
    h.step();
    let mut way: Vec<egui::Pos2> = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while h.query_by_label(&line(done + 1)).is_none() {
        assert!(std::time::Instant::now() < deadline, "the finished task never arrived");
        way.extend(at(&h).filter(|p| way.last().is_none_or(|last| last.distance(*p) > 1.0)));
        h.step();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(way.len() >= 3 && way.last().unwrap().distance(start) > 40.0, "the task did not travel: {start:?} {way:?}");
}

#[test]
fn live_line_admits_when_nothing_has_happened() {
    let env = seed();
    let chat = seed_jarvis(&env);
    let s = store(&env);
    start_turn(&s, &chat, 0);
    s.add_log(&chat, assistant::NAME, LogKind::Tool, "Bash: cargo build").unwrap();
    let mut h = harness(&env);
    settle(&mut h);
    // What the card draws now, and a second later.
    let twice = |h: &mut Harness<'static, JarvisApp>| {
        let look = |h: &Harness<'static, JarvisApp>| {
            let card = h.get_by_label("Anton bygger programmet").rect();
            let shapes: Vec<_> = h.output().shapes.iter().map(|s| &s.shape)
                .filter(|s| !matches!(s, egui::Shape::Text(_)) && card.contains_rect(s.visual_bounding_rect())).collect();
            assert!(shapes.len() > 5, "the card has no picture");
            format!("{shapes:?}")
        };
        let first = look(h);
        h.run_steps(20);
        (first, look(h))
    };
    let (first, later) = twice(&mut h);
    assert!(first != later, "the picture stands still although a step was just heard");
    // A window that has read the log does not read it again, so the aged one needs a new window.
    drop(h);
    age(&s, &chat, 200_000);
    let mut h = harness(&env);
    settle(&mut h);
    assert!(h.query_by_label("3 min · Inget nytt på 3 min").is_some());
    let (first, later) = twice(&mut h);
    assert!(first == later, "something in the card moves although nothing has been heard");
    // Nothing looks like progress: with nothing new the picture stands still.
    let look = h.state().snap.team(&chat).unwrap().scene(now_ms());
    assert!(look.unwrap().quiet, "the picture in the lists does not know");
    save(&mut h, "63-inget-nytt");
}

#[test]
fn live_activity_is_listed_under_each_working_thread_and_project() {
    let env = seed();
    seed_jarvis(&env);
    let mut s = store(&env);
    let a = threads::create(&mut s, &env.dir, "Nätkod", None).unwrap().id;
    threads::create(&mut s, &env.dir, "Resan till Rom", None).unwrap();
    start_turn(&s, &a, 5_000);
    s.add_log(&a, assistant::NAME, LogKind::Tool, &format!("WebSearch: {SECRET}")).unwrap();
    let solo = s.teams().unwrap().into_iter().find(|t| t.id != env.team_id).unwrap().id;
    let mapper = s.member_by_name(&solo, "mapper").unwrap().unwrap().id;
    s.add_log(&solo, "mapper", LogKind::System, "Ny tur, meddelanden från lead").unwrap();
    s.add_log(&solo, "mapper", LogKind::Tool, "edit: maps/city.json").unwrap();
    s.update_runtime(&mapper, |r| r.status = RunStatus::Working).unwrap();
    env.sup.launch(&solo, LaunchOptions::default()).unwrap();
    s.update_runtime(&mapper, |r| r.status = RunStatus::Working).unwrap();
    let mut h = harness(&env);
    settle(&mut h);
    assert!(h.query_by_label("Nätkod, Letar på webben").is_some());
    assert!(h.query_by_label("Resan till Rom").is_some());
    assert!(h.query_by_label("mapper ändrar city.json").is_some(), "the overview does not say what the project does");
    h.state_mut().go(Route::Team(a));
    settle(&mut h);
    assert!(h.query_by_label("Anton letar på webben").is_some());
    assert!(h.query_by_label_contains(SECRET).is_none());
    save(&mut h, "64-sidofalt");
    h.state_mut().theme = crate::theme::ThemeChoice::Dark;
    save(&mut h, "65-sidofalt-morkt");
}

#[test]
fn live_updates_never_move_a_reader_or_take_the_keyboard() {
    let env = seed();
    let chat = seed_jarvis(&env);
    let mut s = store(&env);
    for i in 0..60 {
        s.post_display_message(&chat, assistant::NAME, USER, &format!("Rapport {i}")).unwrap();
    }
    let other = threads::create(&mut s, &env.dir, "Annat", None).unwrap().id;
    let mut h = harness(&env);
    settle(&mut h);
    h.get_by_label("Rapport 45").scroll_to_me();
    h.run_steps(40);
    let before = h.get_by_label("Rapport 45").rect().top();
    let check = |h: &mut Harness<'static, JarvisApp>, what: &str| {
        h.state_mut().refresh();
        for _ in 0..30 {
            h.step();
            let moved = (h.get_by_label("Rapport 45").rect().top() - before).abs();
            assert!(moved <= 1.0, "{what} moved the reader by {moved}");
        }
    };
    start_turn(&s, &chat, 1_000);
    check(&mut h, "a new turn");
    for i in 0..3 {
        s.add_log(&chat, assistant::NAME, LogKind::Tool, &format!("Read: {i}.rs")).unwrap();
        check(&mut h, "a step");
    }
    finish_turn(&s, &chat, "Klart nu.");
    check(&mut h, "the answer");

    // Letters typed while the page still changes reach the thread that was opened.
    h.state_mut().go(Route::Team(other.clone()));
    h.step();
    let field = egui::Id::unique(("composer", other.as_str()));
    h.ctx.memory_mut(|m| m.request_focus(field));
    for letter in ["H", "e", "j"] {
        h.input_mut().events.push(egui::Event::Text(letter.into()));
        h.step();
    }
    assert_eq!(h.state_mut().ui_for(&other).draft, "Hej");
}

#[test]
fn live_measure_sixteen_working_threads() {
    let env = seed();
    let chat = seed_jarvis(&env);
    let mut s = store(&env);
    let mut chats = vec![chat];
    for i in 0..16 {
        chats.push(threads::create(&mut s, &env.dir, &format!("Tråd {i}"), None).unwrap().id);
    }
    let db = rusqlite::Connection::open(s.path()).unwrap();
    for id in &chats {
        db.execute("WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<400)
            INSERT INTO messages(id,team_id,sender,recipient,text,created_at)
            SELECT ?1||i,?1,'Anton','user','Rapport '||i||' om det som är gjort hittills i arbetet',i FROM n", [id]).unwrap();
        start_turn(&s, id, 60_000);
        for i in 0..200 { s.add_log(id, assistant::NAME, LogKind::Tool, &format!("Read: src/{i}.rs")).unwrap(); }
    }
    let load = std::time::Instant::now();
    let snap = crate::state::Snapshot::load(&s, &[], &[]).unwrap();
    println!("Snapshot of 17 working chats: {:?}", load.elapsed());
    assert_eq!(snap.threads.len(), 16);
    let mut h = harness(&env);
    h.run_steps(40);
    let mut times = Vec::new();
    for _ in 0..200 {
        let start = std::time::Instant::now();
        h.step();
        times.push(start.elapsed().as_micros());
    }
    times.sort_unstable();
    println!("Home with 16 working threads, frame us median={} p95={} p99={}", times[99], times[189], times[197]);
}

#[test]
fn live_frames_do_not_copy_whole_conversations() {
    let env = seed();
    let chat = seed_jarvis(&env);
    let mut s = store(&env);
    let thread = threads::create(&mut s, &env.dir, "Nätkod", None).unwrap().id;
    start_turn(&s, &chat, 1_000);
    start_turn(&s, &thread, 1_000);
    let mut h = harness(&env);
    for route in [Route::Home, Route::Team(thread)] {
        h.state_mut().go(route);
        settle(&mut h);
        crate::state::VIEW_CLONES.with(|count| count.set(0));
        h.run_steps(10);
        assert_eq!(crate::state::VIEW_CLONES.with(|count| count.get()), 0, "a chat view is copied for every frame");
    }
}
