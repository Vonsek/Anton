//! Written text is not lost when a dialog closes by mistake, or when an agent changed the
//! same text meanwhile.
use crate::app::{Dialog, JarvisApp};
use crate::language::tr;
use crate::theme::*;
use jarvis_core::{edits::Newer, model::Team};
use std::hash::{Hash, Hasher};

pub(crate) struct Start {
    dialog: String,
    mark: u64,
    team: Option<Team>,
    /// Someone else's version of the text the owner is editing.
    newer: Option<String>,
}

#[derive(Clone, Copy, Default)]
struct State {
    changed: bool,
    asking: bool,
}

fn state_id() -> egui::Id {
    egui::Id::unique("dialog-unsaved")
}

fn state(ctx: &egui::Context) -> State {
    ctx.data(|d| d.get_temp(state_id())).unwrap_or_default()
}

/// The question about written text stands where the buttons are, so both never need room.
pub(super) fn asking(ctx: &egui::Context) -> bool {
    state(ctx).asking
}

/// Which dialog this is, and a mark of what the owner can write in it.
fn describe(app: &JarvisApp, dialog: &Dialog) -> (String, u64) {
    let mut hash = std::hash::DefaultHasher::new();
    let mut mark = |text: &str| text.hash(&mut hash);
    let key = match dialog {
        Dialog::NewTeam(st) => {
            // Picking a template is one click. Only written text and the second step count.
            if !app.snap.templates.iter().any(|t| t.name == st.name) && st.found.iter().all(|f| f.name != st.name) {
                mark(&st.name);
            }
            mark(&st.description);
            mark(&st.json_text);
            if st.step > 0 {
                mark(&st.lead_prompt);
                mark(&format!("{:?}", st.members));
            }
            "new-team".into()
        }
        Dialog::Launch { team_id, brief, .. } => {
            mark(brief);
            format!("launch:{team_id}")
        }
        Dialog::EditMember(d) => {
            mark(&format!("{:?}", d.member));
            format!("member:{}", d.member.id)
        }
        Dialog::MembersJson { team_id, text, .. } => {
            mark(text);
            format!("json:{team_id}")
        }
        Dialog::EditTeam(t) => {
            mark(&format!("{t:?}"));
            format!("team:{}", t.id)
        }
        Dialog::StartTwo(start) => {
            mark(&start.written());
            "two".into()
        }
        Dialog::RenameThread { id, name } => {
            mark(name);
            format!("rename:{id}")
        }
        Dialog::Task(d) => {
            mark(&format!("{:?}", d.task));
            mark(&d.comment);
            format!("task:{}", d.task.id)
        }
        Dialog::AddAccount { name, .. } => {
            mark(name);
            "account".into()
        }
        Dialog::AddKey { name, value, .. } => {
            mark(name);
            mark(value);
            "key".into()
        }
        Dialog::SaveTemplate { team_id, name, description } => {
            mark(name);
            mark(description);
            format!("template:{team_id}")
        }
        Dialog::Point(view) => {
            mark(view.text());
            "point".into()
        }
        Dialog::Recipe(e) => {
            mark(&format!("{:?}", e.recipe));
            format!("recipe:{}", e.recipe.id)
        }
        Dialog::RunRecipe(a) => {
            mark(&a.written());
            "run-recipe".into()
        }
        Dialog::MemoryMap(_) | Dialog::Relaunch(_) | Dialog::Changes(_) | Dialog::Time(_) | Dialog::Two(_) | Dialog::Confirm { .. } | Dialog::Diagnostics { .. } | Dialog::Shortcuts | Dialog::Crop(_) | Dialog::Find(_) | Dialog::Replay(_) => "other".into(),
    };
    (key, hash.finish())
}

/// Called before a dialog is drawn.
pub(super) fn watch(app: &mut JarvisApp, ctx: &egui::Context, dialog: &Dialog) {
    let (key, mark) = describe(app, dialog);
    if app.dialog_start.as_ref().is_none_or(|start| start.dialog != key) {
        let team = if let Dialog::EditTeam(team) = dialog { Some(team.clone()) } else { None };
        app.dialog_start = Some(Start { dialog: key, mark, team, newer: None });
        ctx.data_mut(|d| d.insert_temp(state_id(), State::default()));
    }
    let changed = app.dialog_start.as_ref().is_some_and(|start| start.mark != mark);
    let asking = changed && state(ctx).asking;
    ctx.data_mut(|d| d.insert_temp(state_id(), State { changed, asking }));
}

/// `wants`: Esc or a click outside. Closes at once unless something is written.
pub(crate) fn leave(ctx: &egui::Context, wants: bool) -> bool {
    let now = state(ctx);
    if wants && now.changed {
        ctx.data_mut(|d| d.insert_temp(state_id(), State { asking: true, ..now }));
        ctx.request_repaint();
        return false;
    }
    wants
}

/// The question at the bottom of the dialog. True when the owner throws the text away.
pub(crate) fn row(ui: &mut egui::Ui) -> bool {
    let now = state(ui.ctx());
    if !now.asking {
        return false;
    }
    let mut discard = false;
    ui.add_space(S2);
    ui.separator();
    ui.colored_label(pal().ochre, tr("Det du har ändrat är inte sparat."));
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(true), |ui| {
            discard = ui.add(danger(tr("Stäng utan att spara"))).clicked();
            ui.add_space(S2);
            if ui.add(secondary(tr("Fortsätt skriva"))).clicked() {
                ui.ctx().data_mut(|d| d.insert_temp(state_id(), State { asking: false, ..now }));
            }
        });
    });
    discard
}

pub(super) fn take_newer(app: &mut JarvisApp) -> Option<String> {
    app.dialog_start.as_mut().and_then(|start| start.newer.take())
}

pub(super) fn keep_newer(app: &mut JarvisApp, newer: Option<String>) {
    if let Some(start) = &mut app.dialog_start {
        start.newer = newer;
    }
}

pub(super) fn opened_team(app: &JarvisApp) -> Option<Team> {
    app.dialog_start.as_ref().and_then(|start| start.team.clone())
}

pub(super) fn set_opened_team(app: &mut JarvisApp, team: Team) {
    if let Some(start) = &mut app.dialog_start {
        start.team = Some(team);
    }
}

/// Shows the other version under the field, with a way to take it instead.
pub(crate) fn newer_text(ui: &mut egui::Ui, newer: &mut Option<String>, mine: &mut String) {
    let Some(other) = newer.as_ref() else { return };
    ui.colored_label(pal().ochre, tr("Någon annan ändrade texten medan du skrev. Din text är kvar här."));
    super::help(ui, tr("Spara igen för att behålla din text. Den andra versionen:"));
    egui::ScrollArea::vertical().id_salt("newer-text").max_height(120.0).show(ui, |ui| {
        ui.add(egui::Label::new(if other.trim().is_empty() { tr("(tom)") } else { other }).selectable(!crate::rtl::has_rtl(other)).wrap());
    });
    if ui.add(secondary(tr("Använd den andra versionen"))).clicked() {
        mine.clone_from(other);
        *newer = None;
    }
}

/// True when the text was changed elsewhere. The form then starts from the other text,
/// so a second save keeps the owner's version on purpose.
pub(crate) fn conflict(error: &anyhow::Error, newer: &mut Option<String>, opened: &mut String) -> bool {
    let Some(conflict) = error.downcast_ref::<Newer>() else { return false };
    opened.clone_from(&conflict.text);
    *newer = Some(conflict.text.clone());
    true
}

/// Shows a failed save.
pub(super) fn saved(app: &mut JarvisApp, result: anyhow::Result<()>, newer: &mut Option<String>, opened: &mut String) -> bool {
    match result {
        Ok(()) => {
            app.dirty = true;
            true
        }
        Err(error) => {
            conflict(&error, newer, opened);
            app.toast_err(crate::app::explain(&error));
            false
        }
    }
}
