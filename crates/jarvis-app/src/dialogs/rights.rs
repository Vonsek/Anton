//! What a project may do outside its own folder. Saved right away, like the GitHub settings.

use super::{field, help};
use crate::app::JarvisApp;
use crate::language::tr;
use jarvis_core::gate::Rights;

/// The same words as in the owner's own list of services.
const TOOLS: [(&str, &str); 5] = [
    ("ssh_run", "Köra kommandon på godkända SSH-värdar"), ("discord_post", "Publicera i Discord"),
    ("send_email", "Skicka e-post till godkända mottagare"), ("screenshot", "Ta skärmdumpar av datorn"),
    ("calendar", "Läsa kalendern och visa dagens möten"),
];

pub(super) fn rows(app: &mut JarvisApp, ui: &mut egui::Ui, team: &str) {
    let before = Rights::load(&app.store, team);
    let mut now = before.clone();
    field(ui, "Publicering");
    ui.checkbox(&mut now.push_after_review, tr("Pusha utan att fråga efter godkänd granskning"));
    help(ui, tr("Gäller bara den testade och godkända versionen. Anton frågar dig först om allt annat som publiceras med vanliga program, till exempel släpp, paket och ändringar på GitHub."));
    help(ui, tr("Det är ingen fullständig spärr. En agent som får köra kommandon kan nå nätet på andra sätt, till exempel med curl eller ett eget skript."));
    field(ui, "Utanför projektet");
    for (tool, label) in TOOLS {
        let mut on = now.tools.contains(tool);
        if ui.checkbox(&mut on, tr(label)).changed() {
            if on { now.tools.insert(tool.to_owned()); } else { now.tools.remove(tool); }
        }
    }
    help(ui, tr("Antons huvudchatt och trådar har redan detta. Slå bara på det som det här projektets agenter ska få göra själva."));
    if now != before {
        let saved = now.save(&app.store, team);
        app.act(saved);
    }
}
