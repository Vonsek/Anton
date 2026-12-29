//! What the owner's corrections have taught Anton, with the same controls as other memory: change,
//! remove, or start over. Changes run in the background, so a busy database never stops the window.
use crate::{app::JarvisApp, language::Words, theme::*};
use jarvis_core::brain::taught::{self, Kind, Lesson, MAX_CHARS};
use jarvis_core::store::Store;

fn kind(words: Words, kind: Kind) -> &'static str {
    words.text(match kind {
        Kind::Rule => "Always applies",
        Kind::Correction => "Correction",
        Kind::Worked => "Worked",
        Kind::Failed => "Did not work",
    })
}

fn change(app: &JarvisApp, ui: &egui::Ui, apply: impl FnOnce(&Store) -> anyhow::Result<()> + Send + 'static) {
    let (sup, error, ctx) = (app.sup.clone(), app.services.observations_error.clone(), ui.ctx().clone());
    app.sup.spawn_worker(move || {
        *error.lock().unwrap() = sup.change_lessons(apply).err().map(|e| e.to_string());
        ctx.request_repaint();
    });
}

fn place<'a>(app: &'a JarvisApp, lesson: &'a Lesson) -> &'a str {
    lesson.folder().or_else(|| app.snap.chats().find(|t| t.id() == lesson.scope).map(|t| t.chat_name.as_str())).unwrap_or(jarvis_core::assistant::NAME)
}

/// Returns whether there was anything to show.
pub(super) fn show(app: &JarvisApp, ui: &mut egui::Ui, lessons: &[Lesson], suggested: &[Lesson], dropped: &[Lesson]) -> bool {
    let words = Words::new(&app.prefs.ui_language);
    let edit_id = ui.scope_id().with(("taught-edit", app.store.path()));
    let (ask_id, none_id) = (edit_id.with("reset"), edit_id.with("none"));
    /// The rest come up when these are decided.
    const SHOWN: usize = 30;
    let mut edit: Option<(String, String)> = ui.data_mut(|d| d.get_temp(edit_id));
    if !lessons.is_empty() { ui.add_space(S2); ui.label(title(words.text("What you have taught Anton"))); }
    for lesson in lessons {
        super::hairline(ui);
        ui.push_id(&lesson.id, |ui| {
            ui.label(small(format!("{} · {} · {}", kind(words, lesson.kind), place(app, lesson), super::memory_day(lesson.updated_at))));
            if let Some((_, draft)) = edit.as_mut().filter(|(id, _)| *id == lesson.id) {
                ui.add(egui::TextEdit::multiline(draft).char_limit(MAX_CHARS).desired_rows(2).desired_width(f32::INFINITY));
                let (save, cancel) = ui.horizontal(|ui| (ui.add(secondary(words.text("Save changes"))).clicked(), ui.add(quiet(words.text("Cancel"))).clicked())).inner;
                if save && !draft.trim().is_empty() {
                    let (shown, text) = (lesson.clone(), draft.clone());
                    change(app, ui, move |s| taught::correct(s, &shown, &text));
                }
                if save && !draft.trim().is_empty() || cancel { edit = None; }
                return;
            }
            ui.add(egui::Label::new(&lesson.text).wrap());
            ui.label(small(words.text("Used {used} times. No complaint after {held}, the problem came back after {returned}.")
                .replace("{used}", &lesson.used.to_string()).replace("{held}", &lesson.held.to_string()).replace("{returned}", &lesson.returned.to_string())));
            if let Some(source) = &lesson.source {
                ui.label(small(format!("{}: \"{}\"", words.text("Source"), jarvis_core::supervisor::one_line(source, 120))));
            }
            ui.horizontal(|ui| {
                if ui.add(quiet(words.text("Edit"))).clicked() { edit = Some((lesson.id.clone(), lesson.text.clone())); }
                if ui.add(quiet(words.text("Forget"))).clicked() {
                    let shown = lesson.clone();
                    change(app, ui, move |s| taught::forget(s, &shown));
                }
            });
        });
    }
    if !suggested.is_empty() {
        ui.add_space(S2);
        ui.label(title(words.text("Suggestions from earlier messages")));
        super::note(ui, words.text("Anton only follows the ones you save."));
        ui.label(small(words.text("Suggestions in total: {count}").replace("{count}", &suggested.len().to_string())));
        let asking = ui.data_mut(|d| d.get_temp(none_id).unwrap_or(false));
        if asking {
            let (yes, no) = ui.horizontal(|ui| (ui.add(secondary(&words.text("Yes, no to all {count}").replace("{count}", &suggested.len().to_string()))).clicked(), ui.add(quiet(words.text("Cancel"))).clicked())).inner;
            if yes {
                let shown = suggested.to_vec();
                change(app, ui, move |s| taught::decline_all(s, &shown));
            }
            if yes || no { ui.data_mut(|d| d.insert_temp(none_id, false)); }
        } else if ui.add(secondary(words.text("No to all"))).clicked() {
            ui.data_mut(|d| d.insert_temp(none_id, true));
        }
    }
    for lesson in suggested.iter().take(SHOWN) {
        super::hairline(ui);
        ui.push_id(&lesson.id, |ui| {
            ui.label(small(format!("{} · {}", place(app, lesson), super::memory_day(lesson.created_at))));
            ui.add(egui::Label::new(&lesson.text).wrap());
            if let Some(source) = lesson.source.as_deref().filter(|source| *source != lesson.text) {
                ui.label(small(format!("{}: \"{}\"", words.text("Source"), jarvis_core::supervisor::one_line(source, 200))));
            }
            ui.horizontal(|ui| {
                let (save, no) = (ui.add(secondary(words.text("Save"))).clicked(), ui.add(quiet(words.text("No"))).clicked());
                if save || no {
                    let shown = lesson.clone();
                    change(app, ui, move |s| if save { taught::accept(s, &shown) } else { taught::decline(s, &shown) });
                }
            });
        });
    }
    if !dropped.is_empty() { ui.add_space(S2); ui.label(title(words.text("No longer used"))); }
    for lesson in dropped {
        ui.push_id(&lesson.id, |ui| ui.horizontal_wrapped(|ui| {
            ui.label(small(&lesson.text));
            if ui.add(quiet(words.text("Use again"))).clicked() {
                let shown = lesson.clone();
                change(app, ui, move |s| taught::restore(s, &shown));
            }
        }));
    }
    ui.data_mut(|d| match edit {
        Some(edit) => { d.insert_temp(edit_id, edit); }
        None => { d.remove_temp::<(String, String)>(edit_id); }
    });
    ui.add_space(S2);
    let asking = ui.data_mut(|d| d.get_temp(ask_id).unwrap_or(false));
    if asking {
        ui.label(words.text("All lessons are removed, also those from reviews. Notes, messages and tasks are kept."));
        let (yes, no) = ui.horizontal(|ui| (ui.add(danger(words.text("Reset now"))).clicked(), ui.add(quiet(words.text("Cancel"))).clicked())).inner;
        if yes { change(app, ui, taught::reset); }
        if yes || no { ui.data_mut(|d| d.insert_temp(ask_id, false)); }
    } else if ui.add(quiet(words.text("Reset everything Anton has learned"))).clicked() {
        ui.data_mut(|d| d.insert_temp(ask_id, true));
    }
    !lessons.is_empty() || !suggested.is_empty() || !dropped.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Route, SettingsTab};
    use egui_kittest::{kittest::Queryable, Harness};
    use jarvis_core::{assistant, model::USER, supervisor::Supervisor};
    use std::{sync::Arc, time::{Duration, Instant}};

    fn until(h: &mut Harness<'static, JarvisApp>, what: &str, done: impl Fn(&Harness<'static, JarvisApp>) -> bool) {
        let end = Instant::now() + Duration::from_secs(8);
        while !done(h) {
            assert!(Instant::now() < end, "{what}");
            h.step();
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn the_owner_sees_removes_and_resets_what_anton_learned() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("jarvis.db");
        {
            let mut s = Store::open(&db).unwrap();
            assistant::ensure(&mut s, tmp.path()).unwrap();
            for text in ["Never use red buttons", "Always write dates in full", "Never send mail on Sundays"] {
                s.post_display_message(assistant::ID, USER, assistant::NAME, text).unwrap();
            }
        }
        // The supervisor reads earlier messages once when it starts.
        let sup = Supervisor::new(db, tmp.path().into(), "fixture".into(), Arc::new(|_| None));
        sup.update_observations().unwrap();
        let mut app = JarvisApp::headless(&egui::Context::default(), tmp.path().into(), sup).unwrap();
        app.prefs.ui_language = "en".into();
        app.route = Route::Settings(SettingsTab::Memory);
        let mut h = Harness::builder().with_size(egui::vec2(830., 850.)).with_context_setup(crate::theme::install)
            .build_ui_state(|ui, app: &mut JarvisApp| {
                let report = app.sup.observations();
                show(app, ui, &report.taught, &report.suggested, &report.dropped);
            }, app);
        h.run_steps(3);
        // Newest first. Nothing counts until the owner has saved it.
        assert!(taught::all(&h.state().store).unwrap().is_empty());
        assert!(h.query_by_label("Suggestions in total: 3").is_some());
        h.get_all_by_label("No").next().unwrap().click();
        until(&mut h, "the suggestion is gone", |h| h.query_by_label("Never send mail on Sundays").is_none());
        for left in [1, 0] {
            h.get_all_by_label("Save").last().unwrap().click();
            until(&mut h, "the suggestion is saved", |h| h.query_all_by_label("Save").count() == left);
        }
        assert_eq!(taught::all(&h.state().store).unwrap().len(), 2);
        assert!(h.query_by_label("Never use red buttons").is_some());
        // Lessons are listed newest first.
        h.get_all_by_label("Forget").next().unwrap().click();
        until(&mut h, "one lesson is removed", |h| h.query_by_label("Always write dates in full").is_none());
        assert!(h.query_by_label("Never use red buttons").is_some());
        h.get_by_label("Reset everything Anton has learned").click();
        h.run_steps(3);
        assert!(h.query_by_label("Never use red buttons").is_some(), "one click must not erase anything");
        h.get_by_label("Reset now").click();
        until(&mut h, "all lessons are removed", |h| h.query_by_label("Never use red buttons").is_none());
        assert!(taught::all(&h.state().store).unwrap().is_empty());
        assert_eq!(h.state().store.messages(assistant::ID, 5).unwrap().len(), 3);
    }

    #[test]
    fn no_to_all_suggestions_needs_a_second_click() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("jarvis.db");
        {
            let mut s = Store::open(&db).unwrap();
            assistant::ensure(&mut s, tmp.path()).unwrap();
            for text in ["Never use red buttons", "Always write dates in full"] {
                s.post_display_message(assistant::ID, USER, assistant::NAME, text).unwrap();
            }
        }
        let sup = Supervisor::new(db, tmp.path().into(), "fixture".into(), Arc::new(|_| None));
        sup.update_observations().unwrap();
        let mut app = JarvisApp::headless(&egui::Context::default(), tmp.path().into(), sup).unwrap();
        app.prefs.ui_language = "en".into();
        let mut h = Harness::builder().with_size(egui::vec2(830., 850.)).with_context_setup(crate::theme::install)
            .build_ui_state(|ui, app: &mut JarvisApp| {
                let report = app.sup.observations();
                show(app, ui, &report.taught, &report.suggested, &report.dropped);
            }, app);
        h.run_steps(3);
        h.get_by_label("No to all").click();
        h.run_steps(3);
        assert_eq!(taught::suggestions(&h.state().store).unwrap().len(), 2, "one click must not decide");
        h.get_by_label("Cancel").click();
        h.run_steps(3);
        h.get_by_label("No to all").click();
        h.run_steps(3);
        h.get_by_label("Yes, no to all 2").click();
        until(&mut h, "the suggestions are gone", |h| h.query_by_label("Never use red buttons").is_none());
        assert!(taught::suggestions(&h.state().store).unwrap().is_empty() && taught::all(&h.state().store).unwrap().is_empty());
    }
}
