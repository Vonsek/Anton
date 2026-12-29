//! What happens with something the owner marked on the screen.
use super::*;

/// A small error window, drawn here. A test never looks at the real screen.
fn marked() -> image::RgbImage {
    image::RgbImage::from_fn(560, 240, |x, y| image::Rgb(match (x, y) {
        (_, 0..36) => [44, 62, 100],
        (30..70, 80..120) => [205, 60, 60],
        (100..480, 86..96) | (100..420, 108..118) | (100..450, 130..140) => [90, 90, 100],
        (420..530, 185..220) => [70, 120, 210],
        _ => [246, 246, 248],
    }))
}

fn mark(h: &mut Harness<'static, JarvisApp>) {
    let ctx = h.ctx.clone();
    crate::point::open(h.state_mut(), &ctx, marked());
    settle(h);
}

fn pictures(env: &Env) -> usize {
    fn count(dir: &std::path::Path) -> usize {
        std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| {
            if e.path().is_dir() { count(&e.path()) } else { usize::from(e.file_name().to_string_lossy().ends_with("selection.png")) }
        }).sum()
    }
    count(&env.dir)
}

#[test]
fn a_marked_picture_is_shown_first_and_asked_about_in_a_new_thread() {
    let env = seed();
    seed_jarvis(&env);
    let mut h = harness(&env);
    settle(&mut h);
    h.state_mut().idea = "Halvskrivet".into();
    mark(&mut h);
    h.state_mut().theme = crate::theme::ThemeChoice::Light;
    save(&mut h, "98-peka-ljus");
    assert!(h.query_by_label("I en ny tråd").is_none(), "a field with something in it was offered");
    assert_eq!(pictures(&env), 0, "the picture was saved before the owner asked");
    h.key_press(egui::Key::Enter);
    settle(&mut h);
    assert!(h.state().dialog.is_some(), "an empty question was sent");
    h.input_mut().events.push(egui::Event::Text("Varför kommer den här rutan?".into()));
    settle(&mut h);
    h.key_press(egui::Key::Enter);
    settle_until(&mut h, "the question", |_| pictures(&env) == 1);
    let Route::Team(chat) = h.state().route.clone() else { panic!("no new thread") };
    let sent = store(&env).messages(&chat, 10).unwrap();
    assert!(sent.iter().any(|m| m.from == USER && m.text.contains("Varför kommer den här rutan?") && m.text.contains("selection.png")), "{sent:?}");
    assert_eq!(h.state().idea, "Halvskrivet");
}

#[test]
fn a_common_question_takes_one_click_in_the_open_conversation() {
    let env = seed();
    seed_jarvis(&env);
    let mut h = harness(&env);
    settle(&mut h);
    mark(&mut h);
    h.state_mut().theme = crate::theme::ThemeChoice::Dark;
    save(&mut h, "99-peka-mork");
    h.query_all_by_label_contains("I ").find(|n| egui_kittest::kittest::NodeT::accesskit_node(n).label().is_some_and(|l| l.starts_with("I ") && !l.contains("ny tråd"))).unwrap().click();
    settle(&mut h);
    h.get_by_label("Vad är fel här?").click();
    settle_until(&mut h, "the question", |_| pictures(&env) == 1);
    assert_eq!(h.state().route, Route::Home);
    settle_until(&mut h, "an empty field", |h| h.state().idea.is_empty());
}

#[test]
fn closing_the_question_leaves_no_picture() {
    let env = seed();
    seed_jarvis(&env);
    let mut h = harness(&env);
    settle(&mut h);
    mark(&mut h);
    h.get_by_label("Avbryt").click();
    settle(&mut h);
    assert!(h.state().dialog.is_none());
    assert!(!crate::conv::has_crop(&h.ctx, "home"));
    assert_eq!(pictures(&env), 0);
}
