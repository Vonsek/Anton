//! The compact map keeps the writing field and every approval reachable while it updates.
use super::{current, inspect, Chat, Dialog, JarvisApp, Route, TeamTab, View, Words};
use crate::theme::{self, pal, S1, S2};
use egui::{vec2, Align, Layout, RichText, Sense, Ui};
use egui_phosphor::regular as icon;
use jarvis_core::assistant;

/// Keep at least the minimum supported conversation width after the sidebars.
fn fits(room: f32, height: f32) -> bool { room >= 724.0 + 350.0 && height >= 480.0 }

fn pin_id() -> egui::Id { egui::Id::unique("memory-map-can-pin") }

pub(super) fn can_pin(ui: &Ui) -> bool {
    ui.data(|d| d.get_temp::<bool>(pin_id()).unwrap_or(false))
}

fn canvas_height(available: f32) -> f32 {
    (available * 0.49).min(available - 210.0 - S2).clamp(120.0, 500.0)
}

fn active_chat(app: &JarvisApp) -> Option<Chat> {
    let team = match &app.route {
        Route::Home => assistant::ID,
        Route::Team(id) => id.as_str(),
        _ => return None,
    };
    let view = app.snap.team(team)?;
    if view.problem.is_some() { return None; }
    let conversation = if assistant::is_direct(team) {
        None
    } else {
        if app.layout.tab != TeamTab::Conversation { return None; }
        let name = app.team_ui.get(team).map(|state| state.conversation.as_str()).filter(|name| !name.is_empty());
        Some(name.or_else(|| view.lead().map(|member| member.name.as_str()))?.to_owned())
    };
    Some(Chat { team: team.into(), conversation })
}

pub(crate) fn dock(app: &mut JarvisApp, ui: &mut Ui) {
    // The modal opens later in the frame and needs the space left by the sidebar and approvals.
    let room = ui.available_width();
    let has_room = fits(room, ui.available_height());
    ui.data_mut(|d| d.insert_temp(pin_id(), has_room));
    let Some(mut view) = app.memory_panel.take() else { return };
    let Some(chat) = active_chat(app) else { return };
    if view.chat != chat { view = View::new(chat); }
    if !has_room {
        // A resize should not interrupt typing or cover a request from an agent.
        app.memory_panel = Some(view);
        return;
    }
    let words = Words::new(&app.prefs.ui_language);
    let mut close = false;
    let mut expand = false;
    let mut message = None;
    let width = (room * 0.36).clamp(350.0, 530.0).min(room - 724.0);
    egui::Panel::right("chat-memory-panel").resizable(false).exact_size(width)
        .frame(egui::Frame::new().fill(pal().raised).inner_margin(egui::Margin::same(16)))
        .show(ui, |ui| {
            let scene = view.poll(app, ui.ctx());
            ui.spacing_mut().item_spacing.y = S2;
            ui.horizontal(|ui| {
                ui.label(RichText::new(words.text("Memory map")).font(theme::semibold(16.0)).color(pal().ink));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = S1;
                    close = crate::conv::icon_button(ui, icon::X, words.text("Close")).clicked();
                    expand = crate::conv::icon_button(ui, icon::ARROWS_OUT, words.text("Expand map")).clicked();
                    if crate::conv::icon_button(ui, icon::CORNERS_OUT, words.text("Reset zoom")).clicked() {
                        view.canvas.reset();
                    }
                });
            });
            let scene = match scene {
                Ok(Some(scene)) if !scene.graph.nodes.is_empty() => scene,
                other => {
                    let text = match other {
                        Ok(None) => words.text("Loading…"),
                        Err(()) => words.text("The map is unavailable. Anton will try again."),
                        _ => words.text("Recent messages and saved memories from this chat will appear here."),
                    };
                    ui.label(RichText::new(text).color(pal().ink2));
                    return;
                }
            };
            let graph = &scene.graph;
            let shown = view.browse.shown(graph);
            ui.horizontal(|ui| {
                if view.browse.live() {
                    let (r, _) = ui.allocate_exact_size(vec2(8.0, 14.0), Sense::hover());
                    ui.painter().circle_filled(r.center(), 3.5, pal().green);
                    ui.label(RichText::new(words.text("Live")).color(pal().green));
                } else if ui.add(theme::quiet(words.text("Show latest"))).clicked() {
                    view.browse.seek(graph, graph.nodes.len());
                }
                if shown.new_memories > 0 {
                    super::new_memories(ui, words, &mut view, graph, &shown);
                } else if shown.selected.is_some() && (!view.browse.query.is_empty() || view.browse.memories_only) {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if crate::conv::icon_button(ui, icon::X, words.text("Show all")).clicked() {
                            view.browse.query.clear();
                            view.browse.memories_only = false;
                        } else {
                            let label = if view.browse.query.is_empty() { words.text("Only memories") } else { &view.browse.query };
                            ui.add(egui::Label::new(RichText::new(label).color(pal().ink2)).truncate()).on_hover_text(label);
                        }
                    });
                }
            });
            let height = canvas_height(ui.available_height());
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
            if let Some(i) = view.canvas.show(ui, rect, &scene, &shown, words) { view.browse.select(graph, i); }
            message = inspect(ui, words, &mut view, graph, &shown);
        });
    if close { return; }
    if expand && app.dialog.is_none() {
        app.dialog = Some(Dialog::MemoryMap(view));
        return;
    }
    if let Some(id) = message.filter(|_| current(app, &view.chat)) { view.open_message(app, &id); }
    app.memory_panel = Some(view);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn room_for_the_chat_input_and_for_the_map_details() {
        assert!(!fits(1073.0, 720.0));
        assert!(!fits(1300.0, 370.0));
        assert!(fits(1074.0, 480.0));
        for space in [350.0, 440.0, 700.0, 1180.0] {
            assert!(canvas_height(space) >= 120.0);
            assert!(space - canvas_height(space) - S2 >= 210.0);
        }
    }
}
