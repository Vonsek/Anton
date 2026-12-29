//! The owner reads what a thread changed, and merges, discards or brings it back.
use super::*;
use jarvis_core::{assistant, threads};
use std::path::Path;

struct Code {
    env: Env,
    id: String,
    repo: PathBuf,
    /// The thread's own checkout.
    dir: PathBuf,
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git").args(args).current_dir(dir).output().unwrap();
    assert!(out.status.success(), "{args:?} {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim_end().to_owned()
}

fn put(dir: &Path, path: &str, text: impl AsRef<[u8]>) {
    let path = dir.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A thread with a branch of its own in a project whose path has spaces and Swedish letters.
fn code() -> Code {
    let env = seed();
    seed_jarvis(&env);
    let repo = env.dir.join("Spelmotor åäö");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    for (key, value) in [("user.name", "Ägaren"), ("user.email", "owner@example.invalid"), ("core.autocrlf", "false"), ("commit.gpgsign", "false")] {
        git(&repo, &["config", key, value]);
    }
    let frame = "use crate::clock::Clock;\n\npub struct Frame {\n    clock: Clock,\n    late: u32,\n}\n\nimpl Frame {\n    pub fn present(&mut self) {\n        self.clock.wait_for_vsync();\n        self.swap();\n        self.clock.wait_for_vsync();\n    }\n}\n";
    put(&repo, "src/render/frame.rs", frame);
    put(&repo, "src/net/gammal ping.rs", "pub fn ping() {}\n");
    put(&repo, "docs/Läs mig.md", "# Spelmotor\n\nSå bygger du spelet.\n");
    put(&repo, "assets/logo.png", [137u8, 80, 78, 71, 0, 1, 2]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    let mut s = store(&env);
    let id = threads::create(&mut s, &env.dir, "Jämnare bilder", repo.to_str()).unwrap().id;
    s.post_display_message(&id, assistant::NAME, USER, "Den dubbla väntan är borta. Bilderna kommer nu jämnt i 144 Hz.").unwrap();
    env.sup.launch(&id, LaunchOptions::default()).unwrap();
    let dir = env.dir.join("worktrees").join(&id).join(assistant::NAME);
    assert!(dir.is_dir(), "the thread has no checkout");
    Code { env, id, repo, dir }
}

impl Code {
    fn work(&self) {
        let frame = std::fs::read_to_string(self.dir.join("src/render/frame.rs")).unwrap();
        put(&self.dir, "src/render/frame.rs", frame.replace("        self.swap();\n        self.clock.wait_for_vsync();\n",
            "        self.swap();\n        // Den andra väntan kostade en hel bild. Mät i stället hur sen den här bilden blev, så att nästa kan börja tidigare när spelet hamnar efter.\n        self.late = self.clock.late_by();\n"));
        git(&self.dir, &["commit", "-qam", "Ta bort dubbel väntan"]);
        put(&self.dir, "src/render/mätning.rs", "/// Hur jämnt bilderna kommer.\npub fn jämnhet(tider: &[u32]) -> u32 {\n    tider.iter().max().unwrap_or(&0) - tider.iter().min().unwrap_or(&0)\n}\n");
        std::fs::rename(self.dir.join("docs/Läs mig.md"), self.dir.join("docs/Kom igång.md")).unwrap();
        std::fs::remove_file(self.dir.join("src/net/gammal ping.rs")).unwrap();
        put(&self.dir, "assets/logo.png", [137u8, 80, 78, 71, 0, 9, 9, 9]);
    }

    /// The app with the thread open and its changes read.
    fn app(&self, line: &str) -> Harness<'static, JarvisApp> {
        let mut h = harness(&self.env);
        h.state_mut().go(Route::Team(self.id.clone()));
        wait(&mut h, line);
        h
    }

    fn status(&self, status: RunStatus) {
        let s = store(&self.env);
        let me = s.member_by_name(&self.id, assistant::NAME).unwrap().unwrap();
        s.update_runtime(&me.id, |rt| rt.status = status).unwrap();
    }
}

fn wait(h: &mut Harness<'static, JarvisApp>, label: &str) {
    // A merge starts many Git processes, and they are several times slower while other projects are building.
    let begun = std::time::Instant::now();
    let mut until = begun + std::time::Duration::from_secs(60);
    let mut said = Vec::new();
    while h.query_all_by_label_contains(label).next().is_none() {
        if h.state().services.changes.works() { until = begun + std::time::Duration::from_secs(300); }
        for t in &h.state().toasts {
            if !said.contains(&t.text) { said.push(t.text.clone()); }
        }
        if std::time::Instant::now() >= until {
            let shown: Vec<_> = h.query_all_by_label_contains("").filter_map(|n| egui_kittest::kittest::NodeT::accesskit_node(&n).label()).collect();
            panic!("timed out waiting for {label}. Notices so far: {said:?}. {:?}. The window is open: {}. It shows: {shown:?}", h.state().services.changes.told(), h.state().dialog.is_some());
        }
        // Every frame of the animated disk is kept until the next picture is drawn. Without a pause they
        // become so many that the picture is skipped.
        std::thread::sleep(std::time::Duration::from_millis(200));
        // A notice goes away after a few seconds, which eight frames can take on a busy computer.
        for _ in 0..8 {
            h.step();
            if h.query_all_by_label_contains(label).next().is_some() { break; }
        }
    }
    // A click on something that still moves misses it.
    settle(h);
}

fn click(h: &mut Harness<'static, JarvisApp>, label: &str) {
    h.get_by_label(label).click();
    settle(h);
}

#[test]
fn the_owner_reads_a_threads_changes_and_merges_them() {
    let c = code();
    c.work();
    let mut h = c.app("5 ändrade filer");
    h.state_mut().theme = crate::theme::ThemeChoice::Light;
    save(&mut h, "80-trad-med-andringar");
    h.get_by_label_contains("5 ändrade filer").click();
    settle(&mut h);
    // The first file is open. Choose another and read it.
    click(&mut h, "src/render/frame.rs, +2 −1");
    wait(&mut h, "self.late = self.clock.late_by();");
    assert!(h.query_by_label("Ny fil: src/render/mätning.rs, +4 −0").is_some());
    assert!(h.query_by_label("Borttagen: src/net/gammal ping.rs, +0 −1").is_some());
    assert!(h.query_by_label("Tar med arbete som inte är sparat i git än.").is_some());
    save(&mut h, "81-andringar-ljus");
    h.state_mut().theme = crate::theme::ThemeChoice::Dark;
    save(&mut h, "82-andringar-mork");
    click(&mut h, "assets/logo.png, +0 −0");
    wait(&mut h, "Filen är inte text");
    click(&mut h, "Bytt namn: docs/Kom igång.md, +0 −0");
    wait(&mut h, "Inga rader har ändrats.");
    h.set_size(egui::vec2(700.0, 620.0));
    save(&mut h, "83-andringar-smalt-fonster");
    h.set_size(egui::vec2(1500.0, 920.0));
    settle(&mut h);

    // The owner has an unsaved edit in the way. Nothing happens, and the window says why.
    put(&c.repo, "src/render/frame.rs", "min egen\n");
    click(&mut h, "Slå ihop med main");
    wait(&mut h, "Projektmappen har osparade ändringar i src/render/frame.rs.");
    save(&mut h, "84-sammanslagning-nekad");
    assert_eq!(std::fs::read_to_string(c.repo.join("src/render/frame.rs")).unwrap(), "min egen\n");
    git(&c.repo, &["checkout", "-q", "--", "."]);
    wait(&mut h, "Slå ihop med main");
    click(&mut h, "Slå ihop med main");
    wait(&mut h, "Sammanslaget med main");
    assert!(h.state().dialog.is_none());
    assert!(c.repo.join("src/render/mätning.rs").is_file() && !c.repo.join("src/net/gammal ping.rs").exists());
    assert_eq!(git(&c.repo, &["status", "--porcelain"]), "");
    wait(&mut h, "Inga ändringar än");
}

#[test]
fn discarding_asks_first_and_can_be_undone_now_or_later() {
    let c = code();
    c.work();
    let mut h = c.app("5 ändrade filer");
    let new = c.dir.join("src/render/mätning.rs");
    for later in [false, true] {
        wait(&mut h, "5 ändrade filer");
        h.get_by_label_contains("5 ändrade filer").click();
        h.run_steps(3);
        // The buttons do not move when the first file has loaded.
        let before = h.get_by_label("Stäng").rect();
        wait(&mut h, "Filen är inte text");
        // The window rises 14 points into place.
        let moved = (h.get_by_label("Stäng").rect().top() - before.top()).abs();
        assert!(before.top() > 700.0 && moved < 20.0, "the buttons moved {moved} from {before:?}");
        click(&mut h, "Ta bort ändringarna");
        assert!(h.query_by_label_contains("Ta bort allt som tråden har ändrat?").is_some());
        if !later { save(&mut h, "85-ta-bort-fragar-forst"); }
        click(&mut h, "Avbryt");
        assert!(new.is_file(), "it was discarded without a yes");
        click(&mut h, "Ta bort ändringarna");
        click(&mut h, "Ta bort ändringarna");
        wait(&mut h, "Ändringarna är borttagna");
        wait(&mut h, "De borttagna ändringarna är sparade");
        assert!(!new.exists() && h.state().dialog.is_none());
        if later {
            // The notice is gone. The line under the header still offers it.
            h.state_mut().toasts.clear();
            settle(&mut h);
        } else {
            save(&mut h, "86-borttaget-med-angra");
            // Drawing the picture can take as long as the notice stays.
            h.state_mut().toasts.iter_mut().for_each(|t| t.born = std::time::Instant::now() - std::time::Duration::from_secs(1));
            settle(&mut h);
            assert_eq!(h.query_all_by_label("Ångra").count(), 2);
        }
        h.query_all_by_label("Ångra").last().unwrap().click();
        wait(&mut h, "Ångrat");
        wait(&mut h, "5 ändrade filer");
        assert!(new.is_file(), "undo did not bring the file back");
    }
}

#[test]
fn a_working_thread_can_be_read_but_not_changed() {
    let c = code();
    c.work();
    c.status(RunStatus::Working);
    let mut h = c.app("5 ändrade filer");
    h.get_by_label_contains("5 ändrade filer").click();
    settle(&mut h);
    click(&mut h, "src/render/frame.rs, +2 −1");
    wait(&mut h, "self.late = self.clock.late_by();");
    assert!(h.query_by_label("Tråden arbetar. Vänta tills den är klar eller stoppa den först.").is_some());
    for button in ["Slå ihop med main", "Ta bort ändringarna"] {
        assert!(egui_kittest::kittest::NodeT::accesskit_node(&h.get_by_label(button)).is_disabled(), "{button}");
    }
}

/// The bar is the only place that can tell, because there is no change to open.
#[test]
fn work_in_a_project_of_its_own_only_is_told_of() {
    let c = code();
    git(&c.dir, &["init", "-q", "ritmotor"]);
    put(&c.dir, "ritmotor/ny.txt", "ny\n");
    let h = c.app("Ingår inte");
    assert!(h.query_by_label_contains("ritmotor").is_some());
    assert!(h.query_by_label_contains("Inga ändringar än").is_none());
}

#[test]
fn a_thread_without_its_own_branch_says_so() {
    let c = code();
    let plain = c.env.dir.join("Vanlig mapp");
    std::fs::create_dir(&plain).unwrap();
    let mut s = store(&c.env);
    let id = threads::create(&mut s, &c.env.dir, "Utan git", plain.to_str()).unwrap().id;
    let chat = threads::create(&mut s, &c.env.dir, "Bara prat", None).unwrap().id;
    let mut h = harness(&c.env);
    h.state_mut().go(Route::Team(id));
    settle(&mut h);
    assert!(h.query_by_label_contains("Arbetar direkt i projektmappen").is_some());
    assert!(h.query_by_label_contains("Slå ihop med").is_none() && h.query_by_label("Ta bort ändringarna").is_none());
    save(&mut h, "87-trad-utan-egen-gren");
    // A conversation without a project has no code to mention.
    h.state_mut().go(Route::Team(chat));
    settle(&mut h);
    assert!(h.query_by_label_contains("Arbetar direkt i projektmappen").is_none());
}

#[test]
fn a_long_diff_only_lays_out_what_is_visible() {
    let c = code();
    put(&c.dir, "lång.txt", (0..40_000).map(|i| format!("rad {i}\n")).collect::<String>());
    for i in 0..3_000 {
        put(&c.dir, &format!("många/fil {i}.txt"), "x\n");
    }
    let mut h = c.app("3001 ändrade filer");
    h.get_by_label_contains("3001 ändrade filer").click();
    settle(&mut h);
    click(&mut h, "Ny fil: lång.txt, +40000 −0");
    wait(&mut h, "rad 3");
    let shown = |h: &Harness<'static, JarvisApp>| (h.query_all_by_label_contains("rad ").count(), h.query_all_by_label_contains("många/fil").count());
    let (rows, files) = shown(&h);
    assert!((10..80).contains(&rows) && files < 40, "{rows} lines and {files} files are laid out");
}

#[test]
fn every_refusal_is_translated() {
    // The start of a sentence that the source writes as a name.
    const WAITS: &str = "Tråden kan inte arbeta förrän";
    let source = concat!(include_str!("../../../jarvis-core/src/threads/changes.rs"), include_str!("../../../jarvis-core/src/threads/changes/swap.rs"),
        include_str!("../../../jarvis-core/src/threads/changes/letters.rs")).replace("{WAITS}", WAITS)
        // A quote inside a text does not end it.
        .replace("\\\"", "\u{1}");
    let words = crate::language::Words::new("de");
    crate::language::set_current(words);
    let mut checked = 0;
    for text in source.split('"').skip(1).step_by(2).filter(|t| t.contains(['å', 'ä', 'ö']) || t.starts_with("Tråden") || t.starts_with("Projekt") || t.contains("Ingenting")).filter(|t| *t != WAITS) {
        checked += 1;
        let text = &text.replace('\u{1}', "\"");
        assert_ne!(crate::language::tr_text(text), *text, "no translation");
    }
    crate::language::set_current(crate::language::Words::new("sv"));
    assert!(checked >= 20, "only {checked} texts were found");
}

/// The files changed while the owner was reading. The merge shows the new state instead of taking it.
#[test]
fn a_merge_takes_only_what_the_owner_saw_and_asks_about_large_files() {
    let c = code();
    c.work();
    let mut h = c.app("5 ändrade filer");
    h.get_by_label_contains("5 ändrade filer").click();
    wait(&mut h, "Filen är inte text");
    git(&c.dir, &["init", "-q", "verktyg"]);
    std::fs::File::create(c.dir.join("trailer.mp4")).unwrap().set_len(60 << 20).unwrap();
    click(&mut h, "Slå ihop med main");
    wait(&mut h, "Något har ändrats sedan du tittade.");
    assert!(!c.repo.join("src/render/mätning.rs").exists());
    wait(&mut h, "6 ändrade filer");
    wait(&mut h, "Ingår inte, eftersom det är en länk eller ett eget projekt: verktyg");
    click(&mut h, "Ny fil: trailer.mp4, +0 −0");
    wait(&mut h, "Filen är för stor för att visas här.");
    click(&mut h, "Slå ihop med main");
    assert!(h.query_by_label_contains("Något har ändrats sedan du tittade.").is_none(), "an answered problem is still shown");
    assert!(h.query_by_label_contains("trailer.mp4 är mycket stor och blir kvar i projektets historik för alltid.").is_some());
    h.state_mut().theme = crate::theme::ThemeChoice::Light;
    save(&mut h, "88-stor-fil-fragar-forst");
    h.state_mut().theme = crate::theme::ThemeChoice::Dark;
    save(&mut h, "89-stor-fil-fragar-forst-mork");
    click(&mut h, "Avbryt");
    assert!(!c.repo.join("trailer.mp4").exists(), "it was merged without a yes");
    click(&mut h, "Slå ihop med main");
    click(&mut h, "Slå ihop ändå");
    wait(&mut h, "Sammanslaget med main");
    assert!(c.repo.join("trailer.mp4").is_file());
}

/// Anton reads the files again now and then, also while the owner reads the list.
#[test]
fn a_version_that_came_while_the_window_was_open_needs_another_look() {
    let c = code();
    c.work();
    let mut h = c.app("5 ändrade filer");
    h.get_by_label_contains("5 ändrade filer").click();
    settle(&mut h);
    let off = |h: &Harness<'static, JarvisApp>| egui_kittest::kittest::NodeT::accesskit_node(&h.get_by_label("Slå ihop med main")).is_disabled();
    // One look is not a yes to every later version.
    for (name, line) in [("senare.txt", "6 ändrade filer"), ("ännu senare.txt", "7 ändrade filer")] {
        put(&c.dir, name, "ny\n");
        c.status(RunStatus::Working);
        settle_until(&mut h, "the thread to work", off);
        c.status(RunStatus::Idle);
        wait(&mut h, line);
        settle_until(&mut h, "the thread to be idle", |h| !off(h));
        click(&mut h, "Slå ihop med main");
        assert!(h.query_by_label_contains("Något har ändrats sedan du tittade.").is_some(), "the owner is not told about {name}");
        assert!(h.query_by_label("Slå ihop med main").is_some() && !c.repo.join(name).exists(), "{name} is merged, and the owner had not been told about it");
    }
    click(&mut h, "Slå ihop med main");
    wait(&mut h, "Sammanslaget med main");
    assert!(c.repo.join("ännu senare.txt").is_file());
}

#[test]
fn closing_anton_waits_for_a_merge() {
    let c = code();
    c.work();
    let mut h = c.app("5 ändrade filer");
    let looked = threads::changes::load(&store(&c.env), &c.id).unwrap().unwrap().looked();
    crate::changes::start(h.state_mut(), &c.id, crate::changes::Job::Merge(looked, false));
    crate::changes::finish(h.state_mut());
    assert_eq!(git(&c.repo, &["log", "-1", "--format=%s"]), "Jämnare bilder");
    assert_eq!(git(&c.repo, &["status", "--porcelain"]), "");
    assert_eq!(git(&c.dir, &["status", "--porcelain"]), "");
}

#[test]
fn a_note_about_an_interrupted_change_stays_until_it_is_read() {
    let c = code();
    let s = store(&c.env);
    let text = "app/räkna.txt ändrades medan det pågick och rördes inte. Allt annat är som förut. De tidigare versionerna finns i R:\\Undan";
    s.set_meta(&format!("changes_note:{}", c.id), text).unwrap();
    let mut h = c.app("ändrades medan det pågick");
    save(&mut h, "90-avbruten-andring");
    click(&mut h, "Stäng");
    assert!(h.query_by_label_contains("ändrades medan det pågick").is_none());
    assert_eq!(threads::changes::note(&s, &c.id), None);
    // Why a thread has to wait shows at once, and goes away by itself.
    s.set_meta(&format!("changes_waits:{}", c.id), "Tråden kan inte arbeta förrän det här är löst. Sedan fortsätter den av sig själv: disk D: saknas").unwrap();
    wait(&mut h, "Tråden kan inte arbeta förrän det här är löst.");
    assert!(h.query_by_label("Stäng").is_none(), "it would only come back");
    save(&mut h, "91-vantar-pa-lagning");
    click(&mut h, "Lämna allt som det är");
    settle_until(&mut h, "the thread to go on", |h| h.query_by_label("Lämna allt som det är").is_none());
    s.set_meta(&format!("changes_waits:{}", c.id), "Tråden kan inte arbeta förrän det här är löst. Sedan fortsätter den av sig själv: disk D: saknas").unwrap();
    wait(&mut h, "Tråden kan inte arbeta förrän det här är löst.");
    s.set_meta(&format!("changes_waits:{}", c.id), "").unwrap();
    settle_until(&mut h, "the reason to go away", |h| h.query_by_label_contains("Tråden kan inte arbeta").is_none());
}

/// The thread is archived, so its own note and button are not on any page.
#[test]
fn the_main_chat_has_the_note_of_an_archived_thread() {
    let c = code();
    let s = store(&c.env);
    c.env.sup.stop(&c.id).unwrap();
    threads::set_archived(&s, &c.id, true).unwrap();
    s.set_meta(&format!("changes_waits:{}", c.id), "Tråden kan inte arbeta förrän det här är löst. Sedan fortsätter den av sig själv: disk D: saknas").unwrap();
    s.set_meta(&format!("changes_note:{}", c.id), "Den avbrutna ändringen är lämnad som den var, så filerna kan vara en blandning av gammalt och nytt. Det som var flyttat undan finns i R:\\Undan").unwrap();
    let mut h = harness(&c.env);
    wait(&mut h, "Den arkiverade tråden \"Jämnare bilder\":\nTråden kan inte arbeta förrän");
    assert!(h.query_by_label_contains("Inga ändringar än").is_none(), "the main chat has no checkout");
    save(&mut h, "92-arkiverad-trad-vantar");
    click(&mut h, "Lämna allt som det är");
    wait(&mut h, "Den arkiverade tråden \"Jämnare bilder\":\nDen avbrutna ändringen är lämnad");
    click(&mut h, "Stäng");
    assert!(h.query_by_label_contains("Den arkiverade tråden").is_none());
    assert_eq!(threads::changes::note(&s, &c.id), None);
}
