//! "Se direkt": the page beside the chat. No browser is started here; its own test does that.
use super::*;
use egui::{Color32, ColorImage};
use jarvis_core::threads;

/// A small page, drawn here, so that the pictures look like something Anton could have built.
fn page(w: usize, h: usize) -> ColorImage {
    let mut image = ColorImage::filled([w, h], Color32::from_rgb(250, 247, 240));
    let mut fill = |x: usize, y: usize, bw: usize, bh: usize, c: Color32| {
        for row in y..(y + bh).min(h) { for col in x..(x + bw).min(w) { image[(col, row)] = c; } }
    };
    let (dark, green, soft) = (Color32::from_rgb(38, 50, 44), Color32::from_rgb(62, 122, 88), Color32::from_rgb(222, 232, 220));
    fill(0, 0, w, 64, dark);
    fill(24, 24, 120, 16, soft);
    fill(24, 110, w * 6 / 10, 34, dark);
    fill(24, 160, w * 7 / 10, 12, Color32::from_rgb(150, 156, 150));
    fill(24, 184, w * 5 / 10, 12, Color32::from_rgb(150, 156, 150));
    fill(24, 226, 150, 44, green);
    let across = if w > 600 { 3 } else { 1 };
    let each = (w - 24 * (across + 1)) / across;
    for i in 0..across * 2 { fill(24 + (i % across) * (each + 24), 320 + (i / across) * 220, each, 190, if i % 2 == 0 { soft } else { Color32::from_rgb(240, 222, 200) }); }
    image
}

fn open(env: &Env, project: &std::path::Path) -> (Harness<'static, JarvisApp>, String) {
    seed_jarvis(env);
    let id = threads::create(&mut store(env), &env.dir, "Kaféets hemsida", project.to_str()).unwrap().id;
    let mut h = harness(env);
    h.state_mut().refresh();
    h.state_mut().go(Route::Team(id.clone()));
    settle(&mut h);
    (h, id)
}

#[test]
fn the_page_is_shown_beside_the_chat_and_its_faults_go_to_anton() {
    let env = seed();
    let project = env.dir.join("Kafé åäö");
    std::fs::create_dir_all(project.join("app")).unwrap();
    std::fs::write(project.join("app/package.json"), r#"{"scripts":{"dev":"vite"}}"#).unwrap();
    std::fs::write(project.join("index.html"), "<h1>Kafé</h1>").unwrap();
    let (mut h, id) = open(&env, &project);
    h.get_by_label("Se direkt").click();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while h.query_by_label("Starta och visa").is_none() {
        assert!(std::time::Instant::now() < until, "nothing to show was found");
        std::thread::sleep(std::time::Duration::from_millis(20));
        settle(&mut h);
    }
    // The project's own code is not run before the owner has seen what runs.
    assert!(h.query_by_label("npm run dev").is_some() && h.query_by_label("Visa sidan").is_some());
    save(&mut h, "111-se-direkt-val");

    let ctx = h.ctx.clone();
    crate::preview::pretend(h.state_mut(), &ctx, &id, page(1280, 800), false, Some("TypeError: menu is undefined"));
    settle(&mut h);
    save(&mut h, "112-se-direkt-dator");
    h.get_by_label("Be Anton rätta det").click();
    settle(&mut h);
    let draft = h.state_mut().ui_for(&id).draft.clone();
    assert!(draft.contains("http://localhost:5173/") && draft.ends_with("TypeError: menu is undefined"), "{draft}");
    assert!(h.query_by_label("Be Anton rätta det").is_none());

    h.state_mut().theme = crate::theme::ThemeChoice::Dark;
    crate::preview::pretend(h.state_mut(), &ctx, &id, page(390, 844), true, None);
    save(&mut h, "113-se-direkt-mobil-mork");
    h.state_mut().theme = crate::theme::ThemeChoice::Light;
    // In a narrow window the page takes all the room, and the cross leads back.
    h.set_size(egui::vec2(980.0, 760.0));
    settle(&mut h);
    save(&mut h, "114-se-direkt-smalt");
    let crosses: Vec<_> = h.query_all_by_label("Stäng Se direkt").collect();
    crosses.last().unwrap().click();
    drop(crosses);
    settle(&mut h);
    assert!(h.state().preview.is_none());
}

#[test]
fn a_chat_without_a_project_has_nothing_to_show() {
    let env = seed();
    seed_jarvis(&env);
    let id = threads::create(&mut store(&env), &env.dir, "Bara prat", None).unwrap().id;
    let mut h = harness(&env);
    let folder = store(&env).team(&id).unwrap().project_path;
    h.state_mut().go(Route::Team(id));
    settle(&mut h);
    assert!(h.query_by_label("Se direkt").is_none());
    std::fs::write(std::path::Path::new(&folder).join("index.html"), "<h1>Hej</h1>").unwrap();
    settle(&mut h);
    assert!(h.query_by_label("Se direkt").is_some(), "a page that was made can be seen");
}
