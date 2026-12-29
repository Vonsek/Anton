//! "Repris": a finished job plays as a film.
use super::live::{finish_turn, start_turn};
use super::*;
use jarvis_core::{assistant, threads};

#[test]
fn replay_of_a_finished_job_plays_pauses_and_ends() {
    let env = seed();
    seed_jarvis(&env);
    let mut s = store(&env);
    let id = threads::create(&mut s, &env.dir, "Kaféets hemsida", None).unwrap().id;
    s.post_display_message(&id, USER, assistant::NAME, "Bygg en hemsida åt kaféet med meny, öppettider och en karta. Den ska kännas varm och gå att läsa på mobilen.").unwrap();
    let mut h = harness(&env);
    h.state_mut().refresh();
    h.state_mut().go(Route::Team(id.clone()));
    settle(&mut h);
    assert!(h.query_by_label("Se repris").is_none(), "nothing has been done yet");
    start_turn(&s, &id, 400_000);
    for (kind, text) in [(LogKind::Tool, "Grep: öppettider"), (LogKind::ToolResult, "ok"), (LogKind::Tool, "Edit: site/index.html"), (LogKind::ToolResult, "ok"),
        (LogKind::Tool, "Edit: site/stil.css"), (LogKind::ToolResult, "ok"), (LogKind::Tool, "Edit: site/karta.js"), (LogKind::ToolResult, "ok"),
        (LogKind::Tool, "Bash: npm test"), (LogKind::Error, "1 failed"), (LogKind::Tool, "Edit: site/karta.js"), (LogKind::ToolResult, "ok"), (LogKind::Tool, "Bash: npm test"), (LogKind::ToolResult, "ok")] {
        s.add_log(&id, assistant::NAME, kind, text).unwrap();
    }
    finish_turn(&s, &id, "**Sidan är klar.**\n\n- Menyn ligger först\n- Öppettiderna syns överst på mobilen\n- Kartan öppnas i ett eget fönster");
    h.state_mut().refresh();
    settle(&mut h);
    h.get_by_label("Se repris").click();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while h.query_by_label("Bild 1 av 8").is_none() {
        assert!(std::time::Instant::now() < until, "the film never came");
        std::thread::sleep(std::time::Duration::from_millis(20));
        settle(&mut h);
    }
    for (shot, name) in [(0, "115-repris-onskan"), (2, "116-repris-andrar"), (3, "117-repris-fel"), (6, "118-repris-svaret"), (7, "119-repris-slut")] {
        crate::replay::pause_at(h.state_mut(), shot);
        if shot == 7 { h.state_mut().theme = crate::theme::ThemeChoice::Dark; }
        save(&mut h, name);
    }
    // At the end it can be seen again, and then paused.
    h.get_by_label_contains("Spela").click();
    h.run_steps(60);
    h.get_by_label_contains("Spela igen").click();
    settle(&mut h);
    h.get_by_label_contains("Pausa").click();
    settle(&mut h);
    assert!(h.query_by_label_contains("Pausa").is_none());
    h.key_press(egui::Key::Escape);
    settle(&mut h);
    assert!(h.state().dialog.is_none());
}
