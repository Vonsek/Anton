//! Work that a project never answered. Anton asks under his message whether to ask again or end it.
use crate::app::JarvisApp;
use crate::theme::*;
use jarvis_core::delegation::follow;
use std::collections::HashMap;
use std::sync::Arc;

/// The request behind each message that still waits for the owner's choice.
pub type Open = Arc<HashMap<String, String>>;

pub fn load<'a>(store: &jarvis_core::store::Store, messages: impl Iterator<Item = &'a jarvis_core::model::Message>) -> anyhow::Result<Open> {
    let mut open = HashMap::new();
    for m in messages {
        if let Some(request) = follow::asked_about(store, &m.id)? {
            open.insert(m.id.clone(), request);
        }
    }
    Ok(open.into())
}

fn shown() -> egui::Id { egui::Id::unique("unanswered-shown") }
fn chosen() -> egui::Id { egui::Id::unique("unanswered-chosen") }

fn told(app: &mut JarvisApp, result: anyhow::Result<()>, done: &str) {
    if app.act(result).is_some() {
        app.toast_info(done);
    }
    app.refresh();
}

/// Carry out the click from the last frame and tell the messages what still waits.
pub fn frame(app: &mut JarvisApp, ctx: &egui::Context) {
    if let Some((request, again)) = ctx.data_mut(|d| d.remove_temp::<(String, bool)>(chosen())) {
        if again {
            app.work(&format!("ask:{request}"), move |sup| sup.ask_again(&request), |app, result| told(app, result, "Frågar igen"));
        } else {
            let result = follow::end(&app.store, &request);
            told(app, result, "Uppdraget är avslutat");
        }
    }
    ctx.data_mut(|d| d.insert_temp(shown(), app.snap.unanswered.clone()));
}

pub fn show(ui: &mut egui::Ui, message: &str) {
    let open = ui.data(|d| d.get_temp::<Open>(shown())).unwrap_or_default();
    let Some(request) = open.get(message) else { return };
    ui.add_space(S2);
    ui.horizontal(|ui| {
        for (label, again) in [("Fråga igen", true), ("Avsluta uppdraget", false)] {
            let button = if again { primary(label) } else { secondary(label) };
            if ui.add(button).clicked() {
                ui.data_mut(|d| d.insert_temp(chosen(), (request.clone(), again)));
                ui.request_repaint();
            }
        }
    });
}
