//! A good job becomes a button, and the button does it again.
use super::*;
use jarvis_core::recipes::{self, Recipe};
use jarvis_core::{assistant, threads};

fn recipe(env: &Env, name: &str, text: &str, icon: i64) -> String {
    recipes::save(&store(env), &Recipe { name: name.into(), text: text.into(), icon, ..Default::default() }).unwrap()
}

#[test]
fn a_thread_becomes_a_recipe_and_runs_again_in_a_new_thread() {
    let env = seed();
    seed_jarvis(&env);
    let mut s = store(&env);
    let project = s.team(&env.team_id).unwrap().project_path;
    let chat = threads::create(&mut s, &env.dir, "Nyheter i spelet", Some(&project)).unwrap().id;
    s.post_display_message(&chat, USER, assistant::NAME, "Skriv nyheter för version 2 från alla ändringar sedan förra.").unwrap();
    s.post_display_message(&chat, assistant::NAME, USER, "Klart, de ligger i NYHETER.md.").unwrap();
    s.post_display_message(&chat, USER, assistant::NAME, "Kortare, och börja med det spelarna märker.").unwrap();
    s.post_display_message(&chat, assistant::NAME, USER, "Nu är de sex rader.").unwrap();
    let mut h = harness(&env);
    h.state_mut().go(Route::Team(chat.clone()));
    settle(&mut h);
    h.get_by_label("Mer").click();
    settle(&mut h);
    h.get_by_label("Gör till recept").click();
    settle(&mut h);
    h.state_mut().theme = crate::theme::ThemeChoice::Light;
    save(&mut h, "100-recept-spara");
    let Some(Dialog::Recipe(e)) = &mut h.state_mut().dialog else { panic!("no recipe") };
    assert_eq!(e.recipe.name, "Nyheter i spelet");
    assert!(e.recipe.text.contains("- Kortare, och börja med det spelarna märker."));
    e.recipe.text = e.recipe.text.replace("version 2", "version {version}");
    settle(&mut h);
    h.get_by_label("Spara").click();
    settle(&mut h);
    h.get_by_label("Kör receptet: Nyheter i spelet").click();
    settle(&mut h);
    h.input_mut().events.push(egui::Event::Text("3.1".into()));
    settle(&mut h);
    save(&mut h, "101-recept-fraga");
    h.key_press(egui::Key::Enter);
    settle(&mut h);
    let Route::Team(new) = h.state().route.clone() else { panic!("no thread") };
    assert_ne!(new, chat);
    let sent = s.messages(&new, 10).unwrap();
    assert_eq!((sent.len(), sent[0].from.as_str()), (1, USER), "it must be the owner's own message");
    assert!(sent[0].text.contains("version 3.1"), "{}", sent[0].text);
    assert!(h.state_mut().ui_for(&new).draft.is_empty());
    let saved = &recipes::list(&s).unwrap()[0];
    assert_eq!((saved.runs, saved.values["version"].as_str()), (1, "3.1"));
}

#[test]
fn a_new_thread_offers_the_recipes_as_cards() {
    let env = seed();
    seed_jarvis(&env);
    for (n, (name, icon)) in [("Städa i mappen Hämtningar", 2), ("Veckans nyheter", 3), ("Leta efter fel som ingen har sett", 4), ("Rita en bild till inlägget", 7), ("Gör en ny version", 5), ("Läs igenom avtalet", 9)].into_iter().enumerate() {
        recipe(&env, name, &format!("Gör jobb nummer {n}."), icon);
    }
    let mut h = harness(&env);
    settle(&mut h);
    h.get_by_label("Ny tråd").click();
    settle(&mut h);
    h.state_mut().theme = crate::theme::ThemeChoice::Light;
    save(&mut h, "102-recept-kort-ljus");
    h.state_mut().theme = crate::theme::ThemeChoice::Dark;
    save(&mut h, "103-recept-kort-mork");
    // Once as a card and once in the list.
    assert_eq!(h.query_all_by_label("Kör receptet: Gör en ny version").count(), 2);
    h.query_all_by_label("Kör receptet: Gör en ny version").last().unwrap().click();
    settle(&mut h);
    let Route::Team(new) = h.state().route.clone() else { panic!("no thread") };
    assert_eq!(store(&env).messages(&new, 10).unwrap()[0].text, "Gör jobb nummer 4.");
}
