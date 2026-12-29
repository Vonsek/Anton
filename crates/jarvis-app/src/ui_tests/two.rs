//! The same job to two threads, side by side, until the owner chooses one.
use super::*;
use jarvis_core::{assistant, pairs, threads};
use std::path::Path;

fn git(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("git").args(args).current_dir(dir).output().unwrap();
    assert!(out.status.success(), "{args:?} {}", String::from_utf8_lossy(&out.stderr));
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

// Stop on the first frame with the new headings. Settling can skip a stale preview.
fn select_file(h: &mut Harness<'static, JarvisApp>, path: &str) {
    h.get_by_label(&format!("{path}, A + B")).click();
    for _ in 0..8 {
        h.step();
        if h.query_all_by_label(path).count() == 2 { return; }
    }
    panic!("both columns should show {path} after selecting it");
}

fn page(color: [u8; 3], round: bool) -> Vec<u8> {
    let image = image::RgbImage::from_fn(320, 220, |x, y| {
        let inside = if round { (x as i32 - 160).pow(2) + (y as i32 - 110).pow(2) < 4900 } else { (40..280).contains(&x) && (70..150).contains(&y) };
        image::Rgb(if inside { color } else { [244, 242, 236] })
    });
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

#[test]
fn both_proposals_keep_the_empty_threads_project_when_its_name_starts_with_anton_direct() {
    let env = seed();
    seed_jarvis(&env);
    let project = env.dir.join("anton-directory");
    std::fs::create_dir(&project).unwrap();
    let mut s = store(&env);
    let thread = threads::create(&mut s, &env.dir, "Butiken", project.to_str()).unwrap();
    let mut h = harness(&env);
    h.state_mut().refresh();
    h.state_mut().go(Route::Team(thread.id.clone()));
    h.state_mut().ui_for(&thread.id).draft = "Gör en köpknapp".into();
    settle(&mut h);
    h.get_by_label("Två förslag").click();
    settle(&mut h);
    h.get_by_label("Starta båda").click();
    settle(&mut h);

    let proposals: Vec<_> = threads::list(&s).unwrap().into_iter().filter(|t| t.id != thread.id).collect();
    assert_eq!(proposals.len(), 2);
    for proposal in proposals {
        assert_eq!(proposal.project_path, thread.project_path);
    }
}

#[test]
fn proposal_project_picker_distinguishes_folders_with_the_same_name() {
    let env = seed();
    seed_jarvis(&env);
    let s = store(&env);
    for parent in ["Norr", "Söder"] {
        s.touch_project(env.dir.join(parent).join("Butiken").to_str().unwrap()).unwrap();
    }
    let mut h = harness(&env);
    h.state_mut().go(Route::Home);
    settle(&mut h);
    h.get_by_label("Två förslag").click();
    settle(&mut h);
    h.get_by_role(egui::Role::ComboBox).click();
    settle(&mut h);
    for parent in ["Norr", "Söder"] {
        assert!(h.query_by_label_contains(parent).is_some(), "missing {parent} in the project picker");
    }
}

#[test]
fn the_owner_writes_once_gets_two_proposals_and_chooses_one() {
    let env = seed();
    seed_jarvis(&env);
    let repo = env.dir.join("Butiken åäö");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    for (key, value) in [("user.name", "Ägaren"), ("user.email", "owner@example.invalid"), ("core.autocrlf", "false"), ("commit.gpgsign", "false")] {
        git(&repo, &["config", key, value]);
    }
    std::fs::write(repo.join("knapp.css"), ".knapp { color: black; }\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    store(&env).touch_project(repo.to_str().unwrap()).unwrap();
    let mut h = harness(&env);
    h.state_mut().go(Route::Home);
    h.state_mut().idea = "Gör en köpknapp som syns".into();
    settle(&mut h);
    h.get_by_label("Två förslag").click();
    settle(&mut h);
    h.state_mut().theme = crate::theme::ThemeChoice::Light;
    save(&mut h, "107-tva-forslag-start");
    h.get_by_label("Starta båda").click();
    settle(&mut h);
    let s = store(&env);
    let all = threads::list(&s).unwrap();
    let ids = ["A", "B"].map(|l| all.iter().find(|t| t.description.ends_with(&format!("· {l}"))).unwrap_or_else(|| panic!("no proposal {l}")).id.clone());
    for id in &ids {
        assert_eq!(s.messages(id, 10).unwrap()[0].text, "Gör en köpknapp som syns");
        assert_eq!(s.messages(id, 10).unwrap()[0].from, USER);
    }
    assert_eq!(pairs::of(&s, &ids[0]).unwrap().idea, "Så enkelt som möjligt");
    assert!(h.state().idea.is_empty());
    let said = ["Knappen är nu fylld och har **större text**. Inget annat på sidan är ändrat.\n\nSvagast: den ser ut som på andra sidor.",
        "Knappen är en rund bricka som följer med när man rullar.\n\nSvagast: den tar plats på små skärmar."];
    for id in &ids {
        env.sup.launch(id, LaunchOptions::default()).unwrap();
        let me = s.member_by_name(id, assistant::NAME).unwrap().unwrap();
        s.update_runtime(&me.id, |rt| rt.status = RunStatus::Working).unwrap();
    }
    h.state_mut().refresh();
    settle(&mut h);
    for (n, id) in ids.iter().enumerate() {
        let dir = env.dir.join("worktrees").join(id).join(assistant::NAME);
        std::fs::write(dir.join("knapp.css"), [".knapp { background: #ac4420; font-size: 20px; }\n", ".knapp { border-radius: 50%; position: sticky; }\n"][n]).unwrap();
        std::fs::write(dir.join("knapp.png"), page([[172, 68, 32], [40, 79, 157]][n], n == 1)).unwrap();
        s.post_display_message(id, assistant::NAME, USER, said[n]).unwrap();
        let me = s.member_by_name(id, assistant::NAME).unwrap().unwrap();
        s.update_runtime(&me.id, |rt| rt.status = RunStatus::Idle).unwrap();
    }
    h.state_mut().refresh();
    until(&mut h, "both answers and files", |h| ids.iter().all(|id| crate::changes::latest(h.state(), id).is_some_and(|c| c.files.len() == 2)));
    save(&mut h, "108-tva-forslag-svaren");
    h.get_by_label("Filerna").click();
    until(&mut h, "both pictures", |h| h.query_all_by_label("Efter").count() == 2);
    save(&mut h, "109-tva-forslag-bilder-ljus");
    select_file(&mut h, "knapp.css");
    assert_eq!(h.query_all_by_label("Efter").count(), 0, "old picture under the CSS heading");
    until(&mut h, "both texts", |h| h.query_by_label_contains("position: sticky").is_some() && h.query_by_label_contains("font-size: 20px").is_some());
    h.state_mut().theme = crate::theme::ThemeChoice::Dark;
    save(&mut h, "110-tva-forslag-kod-mork");
    select_file(&mut h, "knapp.png");
    for old in ["font-size: 20px", "position: sticky"] {
        assert!(h.query_by_label_contains(old).is_none(), "old CSS diff under the picture heading: {old}");
    }
    until(&mut h, "both pictures again", |h| h.query_all_by_label("Efter").count() == 2);
    h.get_by_label("Välj B").click();
    settle(&mut h);
    assert!(h.state().dialog.is_none());
    assert!(h.state().route == Route::Team(ids[1].clone()));
    assert!(threads::archived(&s, &ids[0]) && !threads::archived(&s, &ids[1]));
    assert!(pairs::of(&s, &ids[1]).is_none());
    assert!(h.query_by_label_contains("Jämför sida vid sida").is_none());
}
