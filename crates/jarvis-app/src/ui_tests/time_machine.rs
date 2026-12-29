//! The owner drags back through a thread's history, and goes there and back again.
use super::*;
use jarvis_core::{assistant, threads};
use std::path::Path;

fn git(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("git").args(args).current_dir(dir).output().unwrap();
    assert!(out.status.success(), "{args:?} {}", String::from_utf8_lossy(&out.stderr));
}

/// A picture that grows from step to step.
fn drawing(step: u32) -> Vec<u8> {
    let image = image::RgbImage::from_fn(320, 200, |x, y| {
        let sun = (x as i32 - 240).pow(2) + (y as i32 - 60).pow(2) < 900;
        let hill = y > 150 - (f64::from(x) / 40.0).sin().abs() as u32 * 20;
        let house = step > 1 && (60..130).contains(&x) && (100..160).contains(&y);
        image::Rgb(if house { [172, 68, 32] } else if hill { [33, 96, 74] } else if sun && step > 0 { [240, 190, 70] } else { [190, 215, 240] })
    });
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn until(h: &mut Harness<'static, JarvisApp>, what: &str, ready: impl Fn(&Harness<'static, JarvisApp>) -> bool) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !ready(h) {
        assert!(std::time::Instant::now() < end, "timed out waiting for {what}. Notices: {:?}", h.state().toasts.iter().map(|t| &t.text).collect::<Vec<_>>());
        std::thread::sleep(std::time::Duration::from_millis(100));
        for _ in 0..4 { h.step(); }
    }
    settle(h);
}

#[test]
fn the_owner_drags_back_in_time_goes_there_and_undoes_it() {
    let env = seed();
    seed_jarvis(&env);
    let repo = env.dir.join("Spelet åäö");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    for (key, value) in [("user.name", "Ägaren"), ("user.email", "owner@example.invalid"), ("core.autocrlf", "false"), ("commit.gpgsign", "false")] {
        git(&repo, &["config", key, value]);
    }
    std::fs::write(repo.join("start.html"), "<h1>Spelet</h1>\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "Första versionen"]);
    let mut s = store(&env);
    let id = threads::create(&mut s, &env.dir, "Startsidan", repo.to_str()).unwrap().id;
    env.sup.launch(&id, LaunchOptions::default()).unwrap();
    let dir = env.dir.join("worktrees").join(&id).join(assistant::NAME);
    for step in 0..9u32 {
        std::fs::write(dir.join("start.html"), format!("<h1>Spelet</h1>\n{}", (0..=step * step).map(|n| format!("<p>Rad {n} i steg {step}</p>\n")).collect::<String>())).unwrap();
        if step < 3 { std::fs::write(dir.join("bild.png"), drawing(step)).unwrap(); }
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", ["Skiss av startsidan", "Lägg till solen", "Lägg till huset", "Rubriker", "Knappar", "Meny", "Större text", "Färger", "Ny meny"][step as usize]]);
    }
    let now = std::fs::read_to_string(dir.join("start.html")).unwrap() + "inte sparat\n";
    std::fs::write(dir.join("start.html"), &now).unwrap();
    let mut h = harness(&env);
    h.state_mut().go(Route::Team(id.clone()));
    until(&mut h, "the button", |h| h.query_by_label_contains("Tidsmaskin").is_some());
    h.get_by_label_contains("Tidsmaskin").click();
    until(&mut h, "the timeline", |h| h.query_by_label("Tidslinje: Nu").is_some());
    h.state_mut().theme = crate::theme::ThemeChoice::Light;
    until(&mut h, "what is not saved", |h| h.query_by_label_contains("inte sparat").is_some());
    save(&mut h, "104-tidsmaskin-nu");
    for _ in 0..7 { h.key_press(egui::Key::ArrowLeft); h.step(); }
    until(&mut h, "the picture", |h| h.query_by_label("Efter").is_some());
    assert!(h.query_by_label("Tidslinje: Lägg till huset").is_some());
    save(&mut h, "105-tidsmaskin-ljus");
    h.state_mut().theme = crate::theme::ThemeChoice::Dark;
    save(&mut h, "106-tidsmaskin-mork");
    h.get_by_label("Gå tillbaka hit").click();
    let file = dir.join("start.html");
    let there = file.clone();
    until(&mut h, "going back", move |h| h.state().dialog.is_none() && std::fs::read_to_string(&there).unwrap().contains("Rad 4 i steg 2"));
    assert_eq!(std::fs::read(dir.join("bild.png")).unwrap(), drawing(2));
    h.get_by_label("Ångra").click();
    until(&mut h, "the undo", move |_| std::fs::read_to_string(&file).is_ok_and(|t| t == now));
}
