//! Exercise the map through the same controls as the owner. Every database is temporary.
use super::*;
use egui_kittest::kittest::NodeT;
use jarvis_core::{assistant::{self, ID, NAME}, memory::{self, private}};

type Window = Harness<'static, JarvisApp>;
const NOTE: &str = "Privat anteckning";
const MESSAGE: &str = "Meddelande";

fn direct(env: &Env) -> Store {
    let mut s = store(env);
    assistant::ensure(&mut s, &env.dir).unwrap();
    s
}

fn remember(s: &Store, chat: &str, request: &str, note: &str) {
    let m = s.post_display_message(chat, USER, NAME, &format!("{request} Kom ihåg: {note}")).unwrap();
    let anton = s.member_by_name(chat, NAME).unwrap().unwrap();
    private::add_from_anton(s, &anton, note, &m.id, None).unwrap();
}

fn visible(h: &Window, text: &str) -> bool {
    h.query_all_by_label_contains(text).next().is_some()
}

fn row<'a>(h: &'a Window, kind: &str, text: &str) -> Option<egui_kittest::Node<'a>> {
    h.get_all_by_role(egui::Role::Button).find(|node| {
        node.accesskit_node().label().is_some_and(|label| label.starts_with(kind) && label.contains(text))
    })
}

fn assert_speaker(h: &Window, text: &str, speaker: &str) {
    let button = row(h, MESSAGE, text).unwrap_or_else(|| panic!("missing message row: {text}"));
    let label = button.accesskit_node().label().unwrap();
    assert!(label.split(|c: char| !c.is_alphabetic()).any(|word| word == speaker),
        "expected the message by {speaker}, got {label}");
}

fn open(h: &mut Window, kind: &str, text: &str) {
    settle(h);
    h.get_by_label("Minneskarta").click();
    settle_until(h, text, |h| row(h, kind, text).is_some() && visible(h, "Bara minnen"));
    settle(h);
    assert!(visible(h, "Minneskarta"));
}

fn search(h: &mut Window, query: &str) {
    h.get_by_label("Sök i kartan").focus();
    settle(h);
    assert!(h.get_by_label("Sök i kartan").is_focused());
    h.get_by_label("Sök i kartan").type_text(query);
    settle(h);
}

#[test]
fn an_open_empty_map_picks_up_the_first_exchange_without_reopening() {
    let env = seed();
    let s = direct(&env);
    let mut h = harness(&env);
    settle(&mut h);
    h.get_by_label("Minneskarta").click();
    let empty = "Här visas senaste meddelanden och sparade minnen";
    settle_until(&mut h, "the empty map after its first read", |h| visible(h, empty));
    let request = "När går nästa färja till Grinda?";
    s.post_display_message(ID, USER, NAME, request).unwrap();
    settle_until(&mut h, "first message in the map", |h| {
        visible(h, "Bara minnen") && !visible(h, empty) && row(h, MESSAGE, request).is_some()
    });
    assert_speaker(&h, request, "Du");
    let reply = "Färjan avgår från Strömkajen på lördag.";
    s.post_display_message(ID, NAME, USER, reply).unwrap();
    settle_until(&mut h, "the reply alongside the first message", |h| {
        row(h, MESSAGE, request).is_some() && row(h, MESSAGE, reply).is_some()
    });
    assert_speaker(&h, request, "Du");
    assert_speaker(&h, reply, "Anton");
    assert!(visible(&h, "Öppna meddelande"));
}

#[test]
fn clicking_the_painted_caption_selects_the_note_outside_the_point() {
    let env = seed();
    let s = direct(&env);
    let ferry = "Morgonfärjan till Sandhamn avgår från kajen nedanför tullhuset på lördag.";
    let cabin = "Stugnyckeln finns i den lilla lådan under trappan till det röda huset.";
    remember(&s, ID, "När går båten?", ferry);
    remember(&s, ID, "Hur kommer vi in?", cabin);
    let mut h = harness(&env);
    open(&mut h, NOTE, "Stugnyckeln finns");
    h.get_by_label("Bara minnen").click();
    settle(&mut h);
    let (selected, target) = if h.query_by_label(ferry).is_some() { (ferry, cabin) } else { (cabin, ferry) };
    assert!(h.query_by_label(selected).is_some() && h.query_by_label(target).is_none());
    // The unselected caption ends at 24 characters. The list and the detail use other lengths.
    let caption = format!("{}…", target.chars().take(24).collect::<String>());
    fn collect(shape: &egui::Shape, clip: egui::Rect, caption: &str,
               labels: &mut Vec<(egui::Rect, egui::Pos2)>, circles: &mut Vec<(egui::Rect, egui::Pos2)>) {
        match shape {
            egui::Shape::Vec(shapes) => {
                for child in shapes { collect(child, clip, caption, labels, circles); }
            }
            egui::Shape::Text(t) if t.galley.text() == caption => {
                let rect = t.galley.rect.translate(t.pos.to_vec2());
                if clip.contains(rect.center()) { labels.push((clip, rect.center())); }
            }
            egui::Shape::Circle(c) => circles.push((clip, c.center)),
            _ => {}
        }
    }
    let (mut labels, mut circles) = (Vec::new(), Vec::new());
    for paint in &h.output().shapes {
        collect(&paint.shape, paint.clip_rect, &caption, &mut labels, &mut circles);
    }
    assert_eq!(labels.len(), 1, "expected one painted caption for {caption}");
    let (canvas, pos) = labels[0];
    let points: Vec<_> = circles.iter().filter(|(clip, _)| *clip == canvas).collect();
    assert!(!points.is_empty() && points.iter().all(|(_, center)| center.distance(pos) > 16.0));
    h.event(egui::Event::PointerMoved(pos));
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default(),
        });
    }
    settle(&mut h);
    assert!(h.query_by_label(target).is_some() && h.query_by_label(selected).is_none());
}

#[test]
fn tab_brings_the_last_stop_into_view_and_enter_selects_it() {
    let env = seed();
    let s = direct(&env);
    let stops = [
        "Malmö", "Lund", "Landskrona", "Helsingborg", "Ängelholm", "Båstad", "Laholm", "Halmstad",
        "Falkenberg", "Varberg", "Kungsbacka", "Göteborg", "Kungälv", "Stenungsund", "Ljungskile",
        "Uddevalla", "Munkedal", "Dingle", "Hällevadsholm", "Tanum", "Överby", "Skee", "Strömstad",
    ];
    let notes = stops.map(|place| format!("Stopp i {place}. Lägg in en paus för att fylla vattenflaskorna innan vi cyklar vidare."));
    for note in &notes {
        remember(&s, ID, "Lägg till ett stopp i cykelrutten.", note);
    }
    let mut h = harness(&env);
    open(&mut h, NOTE, "Stopp i Malmö.");
    h.get_by_label("Bara minnen").click();
    settle(&mut h);
    // Use the rendered order. Several writes can share a timestamp.
    let stops_in_order: Vec<_> = h.get_all_by_role(egui::Role::Button).filter_map(|button| {
        let label = button.accesskit_node().label()?;
        if !label.starts_with(NOTE) { return None; }
        stops.iter().position(|place| label.contains(&format!("Stopp i {place}.")))
    }).collect();
    assert_eq!(stops_in_order.len(), stops.len());
    let previous = stops_in_order[stops.len() - 2];
    let target = stops_in_order[stops.len() - 1];
    let before = format!("Stopp i {}.", stops[previous]);
    let last = format!("Stopp i {}.", stops[target]);
    assert!(!h.ctx.content_rect().contains(row(&h, NOTE, &last).unwrap().rect().center()));
    row(&h, NOTE, &before).unwrap().focus();
    settle_until(&mut h, "focus before the last stop", |h| row(h, NOTE, &before).unwrap().is_focused());
    h.key_press(egui::Key::Tab);
    settle_until(&mut h, "the last stop in the window", |h| {
        let button = row(h, NOTE, &last).unwrap();
        button.is_focused() && h.ctx.content_rect().contains_rect(button.rect())
    });
    assert!(h.query_by_label(&notes[target]).is_none());
    h.key_press(egui::Key::Enter);
    settle_until(&mut h, "the full selected note", |h| h.query_by_label(&notes[target]).is_some());
}

#[test]
fn note_changes_without_chat_edits() {
    let env = seed();
    let s = direct(&env);
    remember(&s, ID, "Ta tåget till kusten.", "Tåg är förstahandsvalet");
    let text = "Cykeluthyrning vid stationen";
    let source = s.post_display_message(ID, USER, NAME, &format!("Vi kan hyra cyklar. Kom ihåg: {text}")).unwrap();
    let member = s.member_by_name(ID, NAME).unwrap().unwrap();
    let revision = s.chat_revision(ID).unwrap();
    let mut h = harness(&env);
    open(&mut h, NOTE, "Tåg är förstahandsvalet");
    assert!(row(&h, MESSAGE, "Vi kan hyra cyklar").is_some());
    assert!(row(&h, NOTE, text).is_none());
    let note = private::add_from_anton(&s, &member, text, &source.id, None).unwrap();
    settle_until(&mut h, "the new note", |h| row(h, NOTE, text).is_some());
    assert_eq!(s.chat_revision(ID).unwrap(), revision);
    private::forget(&s, &note).unwrap();
    settle_until(&mut h, "only the remaining note", |h| {
        row(h, NOTE, text).is_none() && row(h, MESSAGE, "Vi kan hyra cyklar").is_none()
            && row(h, NOTE, "Tåg är förstahandsvalet").is_some()
    });
    assert_eq!(s.chat_revision(ID).unwrap(), revision);
}

#[test]
fn german_map_controls_are_reachable_with_the_legend_at_minimum_size() {
    let env = seed();
    let s = direct(&env);
    let mut prefs = jarvis_core::prefs::Prefs::load(&s);
    prefs.ui_language = "de".into();
    prefs.save(&s).unwrap();
    let words = crate::language::Words::new("de");
    let note = "Treffpunkt für die Fähre ist die kleine Uhr am nördlichen Ende des Kais.";
    let request = format!("Für unsere Reise. Bitte merken: {note}");
    let source = s.post_display_message(ID, USER, NAME, &request).unwrap();
    let anton = s.member_by_name(ID, NAME).unwrap().unwrap();
    private::add_from_anton(&s, &anton, note, &source.id, None).unwrap();
    let mut h = harness(&env);
    h.set_size(egui::vec2(980.0, 620.0));
    settle(&mut h);
    let click = |h: &mut Window, key: &'static str| {
        let label = words.text(key);
        let control = h.get_by_label(label);
        assert!(h.ctx.content_rect().contains(control.rect().center()), "{label} outside the window");
        control.click();
        settle(h);
    };
    let links = words.text("Show links based on shared words");
    let explain = |h: &mut Window| {
        click(h, "Memory map");
        settle_until(h, "German map with a saved note", |h| h.query_by_label(note).is_some());
        settle(h);
        click(h, "Connections");
        assert!(h.query_by_label(links).is_some());
    };
    explain(&mut h);
    let checked = |h: &Window| h.get_by_label(links).accesskit_node().toggled().unwrap();
    let before = checked(&h);
    click(&mut h, "Show links based on shared words");
    assert_ne!(checked(&h), before);

    // With just the source and its note, zoom moves the selected caption away from the midpoint.
    let caption = format!("{}…", note.chars().take(34).collect::<String>());
    let position = |h: &Window| h.output().shapes.iter().find_map(|paint| match &paint.shape {
        egui::Shape::Text(t) if t.galley.text() == caption => Some(t.pos),
        _ => None,
    }).expect("selected caption not painted");
    let normal = position(&h);
    click(&mut h, "Zoom out");
    let small = position(&h);
    assert_ne!(normal, small);
    click(&mut h, "Zoom in");
    assert_ne!(position(&h), small);
    click(&mut h, "Close");
    assert!(!visible(&h, links) && h.state().dialog.is_none());

    explain(&mut h);
    click(&mut h, "Open message");
    settle_until(&mut h, "the source in the conversation", |h| {
        visible(h, words.text("Latest message")) && visible(h, "Für unsere Reise.")
    });
    assert!(h.state().dialog.is_none());
}

#[test]
fn filtering_to_no_matches_keeps_the_timeline_below_the_map() {
    let env = seed();
    let s = direct(&env);
    s.post_display_message(ID, USER, NAME, "Vi ses på kajen.").unwrap();
    let mut h = harness(&env);
    open(&mut h, MESSAGE, "Vi ses på kajen.");
    let timeline = |h: &Window| h.get_by_label("Utforska tidigare poster").rect().center().y;
    let y = timeline(&h);
    search(&mut h, "tomtresultat");
    assert!(visible(&h, "Inga träffar"));
    assert_eq!(timeline(&h), y, "the inspector must not reallocate the reserved canvas");
}

#[test]
fn the_first_frame_of_an_older_result_opens_the_displayed_message() {
    let env = seed();
    let s = direct(&env);
    let route = "Isbrytaren finns vid norra kajen.";
    let line = format!("{} {route}", "Vi följer den markerade farleden. ".repeat(48));
    let source = s.post_display_message(ID, NAME, USER, &line).unwrap();
    for i in 0..76 { s.post_display_message(ID, USER, NAME, &format!("Nyare fråga nummer {i}")).unwrap(); }
    let mut h = harness(&env);
    open(&mut h, MESSAGE, "Nyare fråga nummer");
    h.get_by_label("Sök i kartan").focus();
    settle(&mut h);
    h.get_by_label("Sök i kartan").type_text("isbrytaren");
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    // A block of settle steps can skip the frame in which the first match appears.
    while row(&h, MESSAGE, "Isbrytaren finns").is_none() {
        assert!(std::time::Instant::now() < until, "history result never appeared");
        h.step();
    }
    let button = "Öppna meddelande";
    let initial = h.get_by_label(button).rect();
    h.get_by_label(button).click();
    h.step();
    assert!(h.state().dialog.is_none(), "first click at {initial:?} missed. Button is now {:?}",
        h.query_by_label(button).map(|node| node.rect()));
    settle_until(&mut h, "the exact older result on the first click", |h| {
        assert!(!h.state().toasts.iter().any(|t| t.text == "Källmeddelandet är inte tillgängligt"), "source unavailable");
        visible(h, "Senaste meddelandet") && h.state().reading.page(ID).is_some_and(|p| p.last() == Some(&source))
    });
}

#[test]
fn history_search_opens_a_passage_that_was_never_a_saved_note() {
    let env = seed();
    let mut s = direct(&env);
    let thread = jarvis_core::threads::create(&mut s, &env.dir, "Vintertur", None).unwrap();
    let hidden = "Isbrytaren hör till en annan resa.";
    s.post_display_message(&thread.id, NAME, USER, hidden).unwrap();
    let route = "Isbrytaren finns vid norra kajen.";
    let line = format!("{} {route}", "Vi följer den markerade farleden. ".repeat(48));
    let source = s.post_display_message(ID, NAME, USER, &line).unwrap();
    for i in 0..76 { s.post_display_message(ID, USER, NAME, &format!("Nyare fråga nummer {i}")).unwrap(); }
    let mut h = harness(&env);
    h.state_mut().idea = "Glöm inte kameran".into();
    open(&mut h, MESSAGE, "Nyare fråga nummer");
    assert!(!visible(&h, route));
    search(&mut h, "isbrytaren");
    settle_until(&mut h, "older unsaved reply and no other thread", |h| {
        assert!(row(h, MESSAGE, hidden).is_none());
        row(h, MESSAGE, "Isbrytaren finns").is_some()
    });
    assert_speaker(&h, "Isbrytaren finns", "Anton");
    h.get_by_label("Öppna meddelande").click();
    settle_until(&mut h, "exact original reply", |h| {
        visible(h, "Senaste meddelandet") && h.state().reading.page(ID).is_some_and(|p| p.last() == Some(&source))
    });
    assert_eq!(h.state().idea, "Glöm inte kameran");
}

#[test]
fn search_finds_an_older_memory_and_opens_its_exact_message() {
    let env = seed();
    let mut s = direct(&env);
    let thread = jarvis_core::threads::create(&mut s, &env.dir, "Höstresan", None).unwrap();
    let note = "Ölandsbron i gryningen fotograferar vi från Kalmar innan vi fortsätter mot Borgholm.";
    let request = format!("Spara vårens fotoplan. Kom ihåg: {note}");
    let source = s.post_display_message(ID, USER, NAME, &request).unwrap();
    let anton = s.member_by_name(ID, NAME).unwrap().unwrap();
    private::add_from_anton(&s, &anton, note, &source.id, None).unwrap();

    // Nine stops with eight separate instructions each exceed both recent windows.
    for stop in ["Ystad", "Simrishamn", "Åhus", "Sölvesborg", "Karlshamn", "Ronneby", "Karlskrona", "Kalmar", "Borgholm"] {
        for task in [
            "boka boende nära centrum", "hitta en cykelverkstad", "kolla museets öppettider",
            "välj en lugn badplats", "markera närmaste matbutik", "planera en kvällspromenad",
            "leta efter ett vegetariskt lunchställe", "kontrollera sista bussen",
        ] {
            remember(&s, ID, "Uppdatera resplanen.", &format!("Inför besöket i {stop}, {task}."));
        }
    }
    let other = "Ölandsbron i kvällsljus ser vi från Färjestaden.";
    remember(&s, &thread.id, "Spara höstens fotoplan.", other);
    let mut h = harness(&env);
    let draft = "Vilket objektiv ska jag packa?";
    h.state_mut().idea = draft.into();
    open(&mut h, NOTE, "Inför besöket i");
    let check_scope = |h: &Window| {
        assert!(row(h, NOTE, other).is_none());
        assert!(row(h, MESSAGE, "Spara höstens fotoplan").is_none());
    };
    check_scope(&h);
    assert!(row(&h, NOTE, "Ölandsbron").is_none());
    assert!(row(&h, MESSAGE, "Spara vårens fotoplan").is_none());
    search(&mut h, "Ölandsbron");
    settle_until(&mut h, "older note beyond the recent memory window", |h| {
        check_scope(h);
        row(h, NOTE, "Ölandsbron i gryningen").is_some()
    });
    row(&h, NOTE, "Ölandsbron i gryningen").unwrap().click();
    settle(&mut h);
    check_scope(&h);
    assert!(h.query_by_label(note).is_some());
    h.get_by_role_and_label(egui::Role::Button, "Öppna meddelande").click();
    settle_until(&mut h, "the original message in the main chat", |h| {
        visible(h, "Senaste meddelandet") && visible(h, &request)
    });
    assert_eq!(h.state().route, Route::Home);
    assert_eq!(h.state().reading.page(ID).unwrap().last(), Some(&source));
    assert_eq!(h.state().idea, draft);
}

#[test]
fn search_and_open_the_source() {
    let env = seed();
    let s = direct(&env);
    let request = "Vi vill äta på Hamnkrogen när båten lagt till.";
    let note = "Hamnkrogen har bord på kajen efter den sista båten och serverar rökt makrill.";
    remember(&s, ID, request, note);
    remember(&s, ID, "Ta med extra kläder.", "Regnkläder i sidofacket");
    let mut h = harness(&env);
    open(&mut h, NOTE, "Regnkläder i sidofacket");
    assert!(row(&h, MESSAGE, request).is_some());
    h.get_by_label("Bara minnen").click();
    settle(&mut h);
    assert!(row(&h, MESSAGE, request).is_none());
    row(&h, NOTE, "Hamnkrogen har bord").unwrap().click();
    settle(&mut h);
    assert!(h.query_by_label(note).is_some());
    search(&mut h, "hamnkrogen");
    settle_until(&mut h, "filtered notes", |h| {
        row(h, NOTE, "Hamnkrogen").is_some() && row(h, NOTE, "Regnkläder").is_none()
    });
    assert!(h.query_by_label(note).is_some());
    h.get_by_label("Öppna meddelande").click();
    settle_until(&mut h, "source in history", |h| visible(h, "Senaste meddelandet") && visible(h, request));
    assert!(!visible(&h, "Bara minnen"));
    assert!(!visible(&h, "Ta med extra kläder"));
    h.get_by_label("Senaste meddelandet").click();
    settle_until(&mut h, "live conversation", |h| visible(h, "Ta med extra kläder"));
}

#[test]
fn each_conversation_opens_its_own_map() {
    let env = seed();
    let mut s = direct(&env);
    let thread = jarvis_core::threads::create(&mut s, &env.dir, "Skärgårdshelgen", None).unwrap();
    let notes = ["Välj helst fönsterplats", "Kvällsbåten går från Vaxholm", "Redovisa bildtider", "Gruppmöte på torsdag", "Kontrollera skuggorna"];
    let requests = ["Jag sitter gärna vid fönstret.", "Vi ses på båten i kväll.", "Hur jämn är bilden?",
        "Vi ses på torsdag.", "Gå igenom kvällsljuset."];
    remember(&s, ID, requests[0], notes[0]);
    remember(&s, &thread.id, requests[1], notes[1]);
    for (to, request, note) in [
        ("lead", requests[2], notes[2]),
        (EVERYONE, requests[3], notes[3]),
        ("engine", requests[4], notes[4]),
    ] {
        let m = s.post_display_message(&env.team_id, USER, to, request).unwrap();
        let source = memory::Source {
            who: "lead".into(), kind: "agent".into(), team_id: Some(env.team_id.clone()), message_id: Some(m.id),
        };
        assert!(memory::remember_from(&s, note, source).unwrap());
    }
    let mut h = harness(&env);
    for (i, label) in ["", "Skärgårdshelgen", "demoatlas, 1 väntar på dig", "# Grupp", "@engine"].into_iter().enumerate() {
        if i == 3 {
            h.get_by_label("Visa andra chattar").click();
            settle(&mut h);
        }
        if !label.is_empty() {
            h.get_by_label_contains(label).click();
        }
        let category = |index| if index < 2 { NOTE } else { "Delat minne" };
        open(&mut h, category(i), notes[i]);
        assert_speaker(&h, requests[i], "Du");
        for (j, &other) in notes.iter().enumerate() {
            assert_eq!(row(&h, category(j), other).is_some(), i == j, "map for {label} showing {other}");
            assert_eq!(row(&h, MESSAGE, requests[j]).is_some(), i == j, "message leaked into map for {label}");
        }
        h.get_by_label("Stäng").click();
        settle(&mut h);
        assert!(!visible(&h, "Bara minnen"));
    }
}

fn pin(h: &mut Window) {
    h.get_by_label("Visa bredvid chatten").click();
    settle_until(h, "map beside the composer", |h| h.state().dialog.is_none() && visible(h, "Förstora kartan"));
    settle(h);
}

#[test]
fn pin_is_only_offered_when_there_is_room_below_approvals() {
    let env = seed();
    // The second request has details that occupy a block below its buttons.
    store(&env).create_permission(&env.team_id, "engine", "Read", r#"{"file_path":"notes.txt","limit":10}"#).unwrap();
    let mut h = harness(&env);
    h.state_mut().go(Route::Team(env.team_id.clone()));
    settle(&mut h);
    h.get_by_label("Visa alla 2 som väntar").click();
    settle(&mut h);
    assert_eq!(h.query_all_by_label("Tillåt").count(), 2);
    h.get_by_label("Minneskarta").click();
    settle(&mut h);
    pin(&mut h);

    // Keep the width and both approvals. Verify the actual dock no longer fits.
    h.set_size(egui::vec2(1500.0, 620.0));
    settle(&mut h);
    assert!(h.state().memory_panel.is_some() && !visible(&h, "Förstora kartan"));
    h.get_by_label("Minneskarta").click();
    settle(&mut h);
    assert!(matches!(&h.state().dialog, Some(Dialog::MemoryMap(..))));
    assert!(h.query_by_label("Visa bredvid chatten").is_none(), "pin would leave the map hidden behind the approvals");

    h.set_size(egui::vec2(1500.0, 920.0));
    settle(&mut h);
    pin(&mut h);
}

#[test]
fn a_new_docked_note_waits_for_the_reader_before_replacing_the_selection() {
    let env = seed();
    let s = direct(&env);
    let older = "Uthyraren lämnar ut kajakerna vid den blå sjöboden längst ut på norra piren.";
    let newer = "Flytvästarna till barnen ligger i det översta facket i förrådet närmast bryggan.";
    remember(&s, ID, "Planera hämtningen.", older);
    let request = format!("Kom ihåg inför paddlingen: {newer}");
    let source = s.post_display_message(ID, USER, NAME, &request).unwrap();
    let anton = s.member_by_name(ID, NAME).unwrap().unwrap();
    let mut h = harness(&env);
    let draft = "Vilken tid ska vi vara tillbaka?";
    h.state_mut().idea = draft.into();
    open(&mut h, NOTE, "Uthyraren lämnar ut");
    row(&h, NOTE, "Uthyraren lämnar ut").unwrap().click();
    settle(&mut h);
    pin(&mut h);
    assert!(h.query_by_label(older).is_some());
    assert!(!visible(&h, "Nytt i kartan"));
    // The source is already in the chat. The note is the only new entry.
    private::add_from_anton(&s, &anton, newer, &source.id, None).unwrap();
    let notice = "Nytt i kartan · 1";
    settle_until(&mut h, "one new entry in the dock", |h| {
        row(h, NOTE, "Flytvästarna till barnen").is_some()
            && h.query_by_role_and_label(egui::Role::Button, notice).is_some()
    });
    assert!(h.query_by_label(older).is_some() && h.query_by_label(newer).is_none());
    assert_eq!(h.state().idea, draft);
    h.get_by_role_and_label(egui::Role::Button, notice).click();
    settle_until(&mut h, "the new note selected and the notice cleared", |h| {
        h.query_by_label(newer).is_some() && !visible(h, "Nytt i kartan")
    });
    assert!(h.query_by_label(older).is_none() && row(&h, NOTE, "Uthyraren lämnar ut").is_some());
    assert!(visible(&h, "Förstora kartan"));
    assert_eq!(h.state().idea, draft);
}

#[test]
fn pinned_map_keeps_the_draft_and_selection_and_follows_the_chat() {
    let env = seed();
    let mut s = direct(&env);
    let thread = jarvis_core::threads::create(&mut s, &env.dir, "Vinterhelgen", None).unwrap();
    remember(&s, &thread.id, "Vi åker norrut i vinter.", "Skidturen börjar i Kiruna");
    remember(&s, ID, "Ta tåget hem.", "Hemresa på söndag");
    let selected = "Kustresan börjar på det lilla kaféet bredvid fiskhallen vid den gamla lotsstationen.";
    remember(&s, ID, "Föreslå ett fik.", selected);
    let note = "Kustresan inkluderar ett bad";
    let source = s.post_display_message(ID, USER, NAME, &format!("Ta också med badkläder. Kom ihåg: {note}")).unwrap();
    let anton = s.member_by_name(ID, NAME).unwrap().unwrap();
    let mut h = harness(&env);
    let draft = "Titta också på vädret";
    h.state_mut().idea = draft.into();
    open(&mut h, NOTE, "Hemresa på söndag");
    search(&mut h, "kustresan");
    settle_until(&mut h, "filtered itinerary", |h| {
        row(h, NOTE, "Kustresan börjar").is_some() && row(h, NOTE, "Hemresa på söndag").is_none()
    });
    row(&h, NOTE, "Kustresan börjar").unwrap().click();
    settle(&mut h);
    pin(&mut h);
    private::add_from_anton(&s, &anton, note, &source.id, None).unwrap();
    settle_until(&mut h, "a new note alongside the chat", |h| row(h, NOTE, note).is_some());
    assert_eq!(h.state().idea, draft);
    h.get_by_label("Förstora kartan").click();
    settle_until(&mut h, "the previous selection", |h| {
        matches!(&h.state().dialog, Some(Dialog::MemoryMap(..))) && h.query_by_label(selected).is_some()
    });
    assert!(row(&h, NOTE, note).is_some());
    assert!(row(&h, NOTE, "Hemresa på söndag").is_none());
    pin(&mut h);
    h.get_by_label_contains("Vinterhelgen").click();
    settle_until(&mut h, "the new thread's map", |h| row(h, NOTE, "Skidturen börjar i Kiruna").is_some());
    assert!(visible(&h, "Förstora kartan"));
    assert!(row(&h, NOTE, note).is_none() && row(&h, NOTE, "Kustresan börjar").is_none());
}

#[test]
#[ignore = "JARVIS_SHOTS=<folder> --ignored --exact ui_tests::memory_map::pictures"]
fn pictures() {
    use crate::theme::ThemeChoice::{Dark, Light};
    // save() tolerates a skipped renderer. Only publish files from this run.
    let output = shots_dir();
    let fresh = tempfile::tempdir_in(&output).unwrap();
    let capture = |h: &mut Window, name: &str| {
        let relative = PathBuf::from(fresh.path().file_name().unwrap()).join(name);
        save(h, relative.to_str().unwrap());
        let rendered = output.join(relative.with_extension("png"));
        assert!(rendered.is_file(), "renderer produced no fresh {name}.png");
        let destination = output.join(format!("{name}.png"));
        let size = std::fs::copy(rendered, &destination).unwrap();
        assert!(size > 0 && destination.metadata().unwrap().len() == size);
    };
    let env = seed();
    let s = direct(&env);
    for (request, note, reply) in [
        ("Vi tar tåget till Göteborg på fredag.", "Fredagståget till Göteborg", "Jag jämför tåget med de tidiga avgångarna på fredag."),
        ("Välj helst en tyst vagn på tåget.", "Tyst vagn med fönsterplats", "Jag letar efter en fönsterplats i en tyst vagn."),
        ("Vi vill bo nära hamnen i Göteborg.", "Hotell nära hamnen", "Jag håller mig till hotellen längs kajen vid hamnen."),
        ("Ta med en promenad längs kajen.", "Kvällspromenad vid kajen", "Promenaden får avsluta kvällen vid hamnen."),
        ("På lördag vill vi se skärgården.", "Lördag i skärgården", "Båten från Saltholmen går ut i skärgården."),
        ("Hur tar vi båten till Styrsö?", "Båt från Saltholmen till Styrsö", "Jag lägger in en tur till Styrsö på lördag."),
        ("Lägg in en lunch på Styrsö.", "Fisk till lunch vid bryggan", "Vi tar lunch på verandan vid bryggan."),
        ("Glöm inte kameran till båtturen.", "Kamera och extra batteri", "Jag lägger till kameran på packlistan."),
        ("Packa för regn på öarna.", "Regnjacka och vattentät väska", "En regnjacka står nu på packlistan för öarna."),
        ("Ta med en karta över vandringsleden.", "Vandringsleden vid havet", "Jag tar med en karta där både leden och bryggan syns."),
    ] {
        remember(&s, ID, request, note);
        s.post_display_message(ID, NAME, USER, reply).unwrap();
    }
    let extra = "Sista båten från Styrsö går klockan 19.30";
    let source = s.post_display_message(ID, USER, NAME, &format!("Kom ihåg hemresan. {extra}.")).unwrap();
    let anton = s.member_by_name(ID, NAME).unwrap().unwrap();
    let mut h = harness(&env);
    open(&mut h, NOTE, "Vandringsleden vid havet");
    settle_until(&mut h, "selected note", |h| visible(h, "Öppna meddelande"));
    for (theme, name) in [(Dark, "111-minneskarta-mork"), (Light, "112-minneskarta-ljus"), (Light, "113-minneskarta-liten")] {
        h.state_mut().theme = theme;
        if name.ends_with("liten") { h.set_size(egui::vec2(980.0, 620.0)); }
        settle(&mut h);
        capture(&mut h, name);
    }
    h.set_size(egui::vec2(1500.0, 920.0));
    settle(&mut h);
    h.get_by_role_and_label(egui::Role::Button, "Kopplingar").click();
    let legend = "Visa kopplingar via gemensamma ord";
    settle_until(&mut h, "the map legend", |h| visible(h, legend));
    capture(&mut h, "115-minneskarta-kopplingar");
    h.get_by_role_and_label(egui::Role::Button, "Kopplingar").click();
    settle_until(&mut h, "the wide map without the legend", |h| !visible(h, legend));
    pin(&mut h);
    capture(&mut h, "114-minneskarta-bredvid");
    let draft = "Hinner vi ta en fika vid bryggan före hemresan?";
    h.state_mut().idea = draft.into();
    settle(&mut h);
    assert!(!visible(&h, "Nytt i kartan"));
    private::add_from_anton(&s, &anton, extra, &source.id, None).unwrap();
    let notice = "Nytt i kartan · 1";
    settle_until(&mut h, "new note in the dock", |h| {
        row(h, NOTE, extra).is_some() && h.query_by_role_and_label(egui::Role::Button, notice).is_some()
    });
    capture(&mut h, "116-minneskarta-nytt");
    assert!(visible(&h, "Förstora kartan"));
    assert!(h.query_by_role_and_label(egui::Role::Button, notice).is_some());
    assert_eq!(h.state().idea, draft);
}
