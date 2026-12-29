//! One team's page: a header with the controls, a row of views, and the chosen view.

use crate::app::{ConfirmAction, Dialog, JarvisApp, TeamTab};
use crate::language::Words;
use crate::theme::{self, *};
use egui::{vec2, CornerRadius, Margin, RichText, Sense, Stroke};
use jarvis_core::model::*;

pub fn workspace(app: &mut JarvisApp, ui: &mut egui::Ui, id: &str) {
    let Some(tv) = app.snap.team(id).cloned() else { return };
    header(app, ui, &tv);
    tabs(app, ui, &tv);
    if app.layout.tab != TeamTab::Conversation {
        app.reading.pending_source = None;
        if app.reading.source.is_some() { app.reading.latest(); }
    }
    if let Some(problem) = &tv.problem {
        ui.colored_label(pal().red, crate::language::tr_text(format!("Teamet kunde inte läsas. {problem}")));
        return;
    }
    crate::lab::question(app, ui, &tv);

    let full = ui.available_rect_before_wrap();
    ui.allocate_rect(full, Sense::hover());
    let tab = app.layout.tab;
    let inset = |r: egui::Rect, x: f32, y: f32| egui::Rect::from_min_max(r.min + vec2(x, y), r.max - vec2(x, y));
    let area = match tab {
        TeamTab::Conversation | TeamTab::Map => full,
        _ => inset(full, S5, S3),
    };
    ui.scope_builder(egui::UiBuilder::new().max_rect(area).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
        ui.set_clip_rect(area.intersect(ui.clip_rect()));
        ui.set_max_width(area.width());
        match tab {
            TeamTab::Conversation => crate::chat::chat(app, ui, &tv),
            TeamTab::Tasks => crate::board::board(app, ui, &tv),
            TeamTab::Agents => members_panel(app, ui, &tv),
            TeamTab::Log => crate::logs::logs(app, ui, &tv),
            TeamTab::Map => {
                let all = ui.max_rect();
                ui.allocate_rect(all, Sense::hover());
                // The key and the zoom have a row of their own, so they never cover an agent.
                let rect = egui::Rect::from_min_max(all.min, egui::pos2(all.right(), (all.bottom() - MAP_BAR_H).max(all.top())));
                let bar = egui::Rect::from_min_max(egui::pos2(all.left() + S5, rect.bottom()), egui::pos2(all.right() - S5, all.bottom()));
                let sel = app.ui_for(id).selected.clone();
                let card = sel.as_deref().filter(|n| tv.member(n).is_some()).map(|_| crate::focus::panel_rect(rect));
                // Higher zoom spreads the nodes out; dragging the background moves the view.
                let bg = ui.interact(rect, egui::Id::unique(("graph-pan", id)), Sense::drag());
                let pointer = ui.ctx().pointer_hover_pos();
                let over_card = card.is_some_and(|c| pointer.is_some_and(|p| c.contains(p)));
                let over_graph = ui.rect_contains_pointer(rect) && !over_card;
                let mut zoom = app.ui_for(id).zoom();
                let mut pan = app.ui_for(id).graph_pan;
                if over_graph {
                    let (scroll, pinch) = ui.input_mut(|i| {
                        let y = i.smooth_scroll_delta.y;
                        if y != 0.0 {
                            i.smooth_scroll_delta.y = 0.0;
                        }
                        (y, i.zoom_delta())
                    });
                    let next = crate::graph::zoom_step(zoom, scroll, pinch);
                    if (next - zoom).abs() > 0.0001 {
                        app.ui_for(id).set_zoom(next);
                        zoom = app.ui_for(id).zoom();
                        pan = app.ui_for(id).graph_pan;
                    }
                    if bg.dragged() && zoom > 1.001 {
                        let d = bg.drag_delta();
                        pan += d;
                        app.ui_for(id).graph_pan = pan;
                    }
                }
                let words = Words::new(&app.prefs.ui_language);
                match crate::graph::draw(ui, &tv, words, rect, sel.as_deref(), zoom, pan) {
                    Some(crate::graph::GraphAction::Select(n)) => {
                        app.ui_for(id).selected = Some(n);
                    }
                    Some(crate::graph::GraphAction::OpenChat(n)) => {
                        app.ui_for(id).conversation = n;
                        app.layout.tab = TeamTab::Conversation;
                    }
                    None => {}
                }
                let sel = app.ui_for(id).selected.clone();
                map_bar(app, ui, words, &tv, bar);
                if let Some(name) = sel.as_deref().filter(|n| tv.member(n).is_some()) {
                    crate::focus::show(app, ui, &tv, rect, name);
                }
            }
        }
    });
}

/// The views of the team as a row of words under the header. Alt+1…5 switch too.
fn tabs(app: &mut JarvisApp, ui: &mut egui::Ui, tv: &crate::state::TeamView) {
    let pending = tv.perms.len();
    let open = tv.tasks.iter().filter(|t| t.status != TaskStatus::Done).count();
    egui::Panel::top(("team-tabs", tv.id()))
        .frame(egui::Frame::new().fill(pal().page).inner_margin(Margin { left: 32, right: 32, top: 0, bottom: 0 }))
        .show(ui, |ui| {
            let words = Words::new(&app.prefs.ui_language);
            tab_row(ui, words, &mut app.layout.tab, open, pending);
        });
}

fn tab_row(ui: &mut egui::Ui, words: Words, selected: &mut TeamTab, open: usize, pending: usize) {
    use egui_phosphor::regular as icon;
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::hover());

    // Measure real translated labels and counts before committing to a layout.
    let items = TeamTab::ALL.map(|tab| {
        let caption = words.text(tab.label());
        let count = match tab {
            TeamTab::Tasks if open > 0 => Some(open.to_string()),
            TeamTab::Agents if pending > 0 => Some(words.text("{count} waiting").replace("{count}", &pending.to_string())),
            _ => None,
        };
        let name = match &count {
            Some(c) => format!("{caption}, {c}"),
            None => caption.to_owned(),
        };
        let glyph = match tab {
            TeamTab::Conversation => icon::CHAT_CIRCLE,
            TeamTab::Tasks => icon::LIST_CHECKS,
            TeamTab::Agents => icon::USERS,
            TeamTab::Map => icon::GRAPH,
            TeamTab::Log => icon::TERMINAL,
        };
        let font = if *selected == tab { medium(14.0) } else { egui::FontId::proportional(14.0) };
        let title = if row.width() > 600.0 { format!("{glyph}  {caption}") } else { caption.to_owned() };
        let label = ui.painter().layout_no_wrap(title, font, egui::Color32::PLACEHOLDER);
        let badge = count.map(|c| ui.painter().layout_no_wrap(c, egui::FontId::proportional(12.0), egui::Color32::PLACEHOLDER));
        let width = label.size().x + badge.as_ref().map_or(0.0, |g| g.size().x + 6.0);
        (tab, glyph, name, label, badge, width)
    });
    let total = items.iter().map(|item| item.5).sum::<f32>() + S4 * (items.len() - 1) as f32 + 20.0;
    let compact = total > row.width();
    let cell_width = row.width() / items.len() as f32;
    // The words line up with the title and the content; the soft fill reaches outside them.
    let mut x = row.left() + if row.width() > 600.0 { 0.0 } else { 10.0 };
    for (i, (tab, glyph, name, mut label, badge, width)) in items.into_iter().enumerate() {
        let on = *selected == tab;
        let (r, hit) = if compact {
            // Equal targets keep all five tabs reachable. Counts stay in the
            // tooltip and accessible name even when only a dot fits.
            let center = egui::pos2(row.left() + (i as f32 + 0.5) * cell_width, row.center().y);
            let hit = egui::Rect::from_center_size(center, vec2(cell_width, row.height()));
            label = ui.painter().layout_no_wrap(glyph.to_string(), egui::FontId::proportional(20.0), egui::Color32::PLACEHOLDER);
            (egui::Rect::from_center_size(center, vec2(label.size().x, row.height())), hit)
        } else {
            let r = egui::Rect::from_min_size(egui::pos2(x, row.top()), vec2(width, row.height()));
            x = r.right() + S4;
            (r, r.expand2(vec2(10.0, 0.0)))
        };
        let resp = ui.interact(hit, egui::Id::unique(("team-tab", i)), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, on, &name));
        let face = hit.shrink2(vec2(0.0, 8.0));
        if resp.has_focus() {
            ui.painter().rect_stroke(face.expand(1.0), CornerRadius::same(R_SM), Stroke::new(2.0, pal().blue), egui::StrokeKind::Outside);
        }
        let h = crate::motion::hover(ui.ctx(), resp.id, resp.hovered());
        let active = crate::motion::hover(ui.ctx(), resp.id.with("active"), on);
        let fill = theme::mix(theme::mix(pal().page, pal().sunken, h), theme::chosen(), active);
        ui.painter().rect_filled(face, CornerRadius::same(R_SM), fill);
        let ink = theme::mix(pal().ink2, pal().ink, h.max(active));
        let y = row.center().y;
        ui.painter().galley(egui::pos2(r.left(), y - label.size().y / 2.0), label.clone(), ink);
        if let Some(badge) = badge {
            let color = if tab == TeamTab::Agents { pal().ochre } else { pal().ink3 };
            if compact {
                ui.painter().circle_filled(egui::pos2(r.right(), y - 9.0), 3.0, color);
            } else {
                ui.painter().galley(egui::pos2(r.left() + label.size().x + 6.0, y - badge.size().y / 2.0), badge, color);
            }
        }
        if resp.on_hover_text(format!("{name}  (Alt+{})", i + 1)).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            *selected = tab;
        }
    }
}

#[test]
fn narrow_tabs_keep_all_localized_targets_clickable() {
    use egui_kittest::{kittest::Queryable, Harness};
    let mut h = Harness::builder()
        .with_size(vec2(280.0, 88.0))
        .with_context_setup(crate::theme::install)
        .build_ui_state(
            |ui, state: &mut (TeamTab, &'static str)| tab_row(ui, Words::new(state.1), &mut state.0, 5, 1),
            (TeamTab::Conversation, "sv"),
        );
    for language in ["sv", "en", "ar", "zh-Hans", "ja", "ko"] {
        h.state_mut().1 = language;
        h.run_steps(3);
        let words = Words::new(language);
        let mut previous_right = 0.0;
        for tab in TeamTab::ALL {
            let caption = words.text(tab.label());
            let name = match tab {
                TeamTab::Tasks => format!("{caption}, 5"),
                TeamTab::Agents => format!("{caption}, {}", words.text("{count} waiting").replace("{count}", "1")),
                _ => caption.to_owned(),
            };
            let rect = h.get_by_label(name.as_str()).rect();
            assert!(rect.left() + 0.1 >= previous_right && rect.right() <= 280.1, "{language} {name} {rect:?}");
            assert!(rect.width() >= 32.0, "{language} {name} {rect:?}");
            previous_right = rect.right();
            h.get_by_label(name.as_str()).click();
            h.run_steps(3);
            assert_eq!(h.state().0, tab, "{language} {name}");
        }
    }
}

const MAP_BAR_H: f32 = 48.0;

/// The row under the map: how to use the map, and the zoom. What a card shows it also says in words.
fn map_bar(app: &mut JarvisApp, ui: &mut egui::Ui, words: Words, tv: &crate::state::TeamView, bar: egui::Rect) {
    let id = tv.id();
    ui.scope_builder(egui::UiBuilder::new().max_rect(bar).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
        ui.spacing_mut().item_spacing.x = S1;
        if ui.add(quiet("+").min_size(vec2(32.0, 32.0))).on_hover_text(words.text("Zoom in")).clicked() {
            let z = (app.ui_for(id).zoom() + 0.25).min(crate::app::TeamUi::ZOOM_MAX);
            app.ui_for(id).set_zoom(z);
        }
        let pct = format!("{:.0} %", app.ui_for(id).zoom() * 100.0);
        if ui.add(quiet(&pct).min_size(vec2(0.0, 32.0))).on_hover_text(words.text("Reset zoom")).clicked() {
            app.ui_for(id).reset_zoom();
        }
        if ui.add(quiet("−").min_size(vec2(32.0, 32.0))).on_hover_text(words.text("Zoom out")).clicked() {
            let z = (app.ui_for(id).zoom() - 0.25).max(crate::app::TeamUi::ZOOM_MIN);
            app.ui_for(id).set_zoom(z);
        }
        ui.add_space(S3);
        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = S3;
            if !tv.launched {
                ui.add(egui::Label::new(RichText::new(words.text("The team is stopped. Select Start to run it.")).size(14.0).color(pal().ink2)).truncate());
                return;
            }
            if tv.messages.is_empty() && tv.members.iter().all(|m| !tv.rt(&m.id).status.is_busy()) {
                let tip = words.text("Message the lead in {tab}.").replace("{tab}", words.text(TeamTab::Conversation.label()));
                ui.add(egui::Label::new(RichText::new(tip).size(14.0).color(pal().ink2)).truncate());
                return;
            }
            let tip = words.text("Tasks travel along the lines. Scroll to zoom. Select an agent to see its work.");
            let width = ui.painter().layout_no_wrap(tip.to_owned(), egui::FontId::proportional(12.0), pal().ink3).size().x;
            if width <= ui.available_width() {
                ui.label(RichText::new(tip).size(12.0).color(pal().ink3));
            }
        });
    });
}

/// Whether a state gets a dot beside its word. Rest is quiet, as in the header of a chat.
fn has_dot(status: RunStatus) -> bool {
    !matches!(status, RunStatus::Idle | RunStatus::Offline)
}

/// A state as a word, with a dot when something moves, waits or is wrong.
pub(crate) fn state(ui: &mut egui::Ui, status: RunStatus, text: &str) -> egui::Response {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if has_dot(status) {
            let (dot, _) = ui.allocate_exact_size(vec2(8.0, 16.0), Sense::hover());
            ui.painter().circle_filled(dot.center(), 3.5, status_color(status));
        }
        ui.add(egui::Label::new(RichText::new(text).size(14.0).color(pal().ink2)).truncate())
    }).inner
}

/// The name of a model without its path and without the advice in brackets.
pub(crate) fn plain_model(id: &str) -> String {
    let name = crate::dialogs::friendly_model(id);
    let name = name.split(" (").next().unwrap_or_default();
    name.rsplit('/').next().unwrap_or_default().to_owned()
}

fn header(app: &mut JarvisApp, ui: &mut egui::Ui, tv: &crate::state::TeamView) {
    let words = Words::new(&app.prefs.ui_language);
    let team = tv.team();
    let (status, mut headline) = tv.headline(words);
    if status == RunStatus::Offline {
        headline = words.sv(status.label()).to_owned();
    }
    egui::Panel::top(("team-header", &team.id))
        .show_separator_line(false)
        .frame(egui::Frame::new().fill(pal().page).inner_margin(Margin { left: 32, right: 32, top: 18, bottom: 6 }))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.set_min_height(34.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = S2;
                    more_menu(app, ui, tv, words);
                    if tv.launched {
                        if ui.add(secondary(&format!("\u{E46C}  {}", words.text("Stop")))).on_hover_text(words.text("Stops all agents and shuts down the team.")).clicked() {
                            app.stop(&team.id);
                        }
                    } else if ui.add(primary(&format!("\u{E3D0}  {}", words.text("Start")))).clicked() {
                        app.open_launch(&team.id);
                    }
                    if team.project_path.is_empty() && ui.add(quiet(words.text("Choose project folder"))).clicked() {
                        app.dialog = Some(Dialog::EditTeam(team.clone()));
                    }
                    // Last, so the name and the state share the room that the buttons leave.
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        let wide = |ui: &egui::Ui, text: &str, font| ui.painter().layout_no_wrap(text.to_owned(), font, pal().ink).size().x.ceil();
                        let (name_w, state_w) = (wide(ui, &tv.chat_name, semibold(16.0)), wide(ui, &headline, egui::FontId::proportional(14.0)) + if has_dot(status) { 14.0 } else { 0.0 });
                        // The same size and row as the header of a chat, so the page does not jump between them.
                        let title = egui::Label::new(theme::title(&tv.chat_name)).truncate();
                        if name_w + 12.0 + state_w <= ui.available_width() {
                            ui.add(title);
                            state(ui, status, &headline);
                        } else {
                            // Too narrow for one row: the state goes under the name, nothing is lost.
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                ui.add(title);
                                state(ui, status, &headline);
                            });
                        }
                    });
                });
            });
        });
}

/// Everything about the team that is not needed every day, with the technical facts last.
fn more_menu(app: &mut JarvisApp, ui: &mut egui::Ui, tv: &crate::state::TeamView, words: Words) {
    let team = tv.team();
    let dots = egui::Button::new(RichText::new("\u{E1FE}").size(20.0).color(pal().ink2))
        .frame_when_inactive(false)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(R_SM))
        .min_size(vec2(34.0, 34.0));
    let (button, _) = egui::containers::menu::MenuButton::from_button(dots).ui(ui, |ui| {
        ui.set_min_width(240.0);
        ui.set_max_width(320.0);
        if tv.launched && ui.button(format!("\u{E3FE}  {}", words.text("Publish a new version"))).on_hover_text(words.text("The lead builds, tests, writes release notes and publishes.")).clicked() {
            if app.send(&team.id, "lead", RELEASE) {
                app.toast(words.text("Release request sent to the lead."));
            }
            ui.close();
        }
        if ui.button(format!("\u{E036}  {}", words.text("Restart or change lead…"))).clicked() {
            crate::dialogs::open_relaunch(app, &team.id);
            ui.close();
        }
        if !team.project_path.is_empty() && ui.button(format!("\u{E256}  {}", words.text("Open project folder"))).clicked() {
            app.open_folder(&team.project_path);
            ui.close();
        }
        if ui.button(format!("\u{E3B4}  {}", words.text("Team settings"))).clicked() {
            app.dialog = Some(Dialog::EditTeam(team.clone()));
            ui.close();
        }
        ui.separator();
        if ui.button(format!("{{ }}  {}", words.text("Members as JSON"))).clicked() {
            open_members_json(app, &team.id);
            ui.close();
        }
        if ui.button(format!("\u{E6A2}  {}", words.text("Save as template"))).clicked() {
            app.dialog = Some(Dialog::SaveTemplate { team_id: team.id.clone(), name: team.name.clone(), description: team.description.clone() });
            ui.close();
        }
        if ui.button(format!("\u{E20C}  {}", words.text("Export to file"))).clicked() {
            export_team(app, &team.id);
            ui.close();
        }
        if ui.button(format!("\u{E7EA}  {}", words.text("Diagnostics"))).clicked() {
            app.dialog = Some(Dialog::Diagnostics { team_id: team.id.clone() });
            ui.close();
        }
        ui.separator();
        if ui.button(RichText::new(format!("\u{E4A6}  {}", words.text("Delete team"))).color(pal().red)).clicked() {
            // Conversation snapshots contain only a window of recent messages.
            let mut body = words.text("This deletes all team tasks, messages and log entries from Anton. Currently loaded · {tasks} tasks · {messages} messages.")
                .replace("{tasks}", &tv.tasks.len().to_string())
                .replace("{messages}", &tv.messages.len().to_string());
            if !team.project_path.is_empty() {
                body.push('\n');
                body.push_str(&words.text("The project folder {path} stays on disk.").replace("{path}", &team.project_path));
            }
            app.dialog = Some(Dialog::Confirm {
                title: words.text("Delete {team}?").replace("{team}", &team.name),
                body,
                action: ConfirmAction::DeleteTeam(team.id.clone()),
            });
            ui.close();
        }
        ui.separator();
        let permissions = match team.permission_mode {
            PermissionMode::Auto => words.text("Anton decides"),
            PermissionMode::Ask => words.text("Ask me"),
            PermissionMode::AcceptEdits => words.text("Allow edits"),
            PermissionMode::Full => words.text("Allow everything"),
        };
        let folder = if team.project_path.is_empty() { words.text("No folder selected") } else { team.project_path.as_str() };
        ui.spacing_mut().item_spacing.y = 2.0;
        let tokens = crate::language::tokens(tv.tokens());
        for (what, value) in [("Project", folder), ("Permissions", permissions), ("Tokens", tokens.as_str())] {
            // A long path is cut; the pointer shows all of it.
            ui.add(egui::Label::new(small(format!("{} · {value}", words.text(what)))).truncate());
        }
    });
    button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, words.text("More")));
    button.on_hover_text(words.text("More team options"));
}

fn initials(name: &str) -> String {
    let parts: Vec<&str> = name.split(['-', '_']).filter(|s| !s.is_empty()).collect();
    let s: String = if parts.len() >= 2 { parts.iter().take(2).filter_map(|p| p.chars().next()).collect() } else { name.chars().take(2).collect() };
    s.to_uppercase()
}

/// What an agent is for in plain words, when its name says so.
fn role(words: Words, m: &Member) -> Option<&'static str> {
    if m.is_lead {
        return Some(words.text("Lead"));
    }
    let name = m.name.to_ascii_lowercase();
    let has = |start: &str| name.split(['-', '_', ' ']).any(|part| part.starts_with(start));
    Some(words.text(if has("review") {
        "Reviewer"
    } else if has("test") || has("qa") {
        "QA tester"
    } else if has("senior") {
        "Senior developer"
    } else if has("developer") || has("engineer") {
        "Developer"
    } else if has("research") {
        "Researcher"
    } else if has("writer") {
        "Writer"
    } else if has("helper") {
        "Helper"
    } else {
        return None;
    }))
}

#[test]
fn an_agents_role_comes_from_its_name() {
    let role_of = |name: &str| role(Words::new("en"), &Member::new("t", name, false));
    assert_eq!(role_of("senior-developer"), Some("Senior developer"));
    assert_eq!(role_of("qa-engineer"), Some("QA tester"));
    assert_eq!(role_of("developer2"), Some("Developer"));
    assert_eq!(role_of("netcode"), None);
}

const AGENT_ROW_H: f32 = 60.0;
/// Where the text of a row starts, after the initials.
const AGENT_TEXT_X: f32 = 60.0;

fn members_panel(app: &mut JarvisApp, ui: &mut egui::Ui, tv: &crate::state::TeamView) {
    let words = Words::new(&app.prefs.ui_language);
    ui.horizontal(|ui| {
        if !tv.members.is_empty() {
            let busy = tv.members.iter().filter(|m| tv.launched && tv.rt(&m.id).status.is_busy()).count();
            ui.label(RichText::new(words.text("{total} agents · {working} working").replace("{total}", &tv.members.len().to_string()).replace("{working}", &busy.to_string())).size(14.0).color(pal().ink2));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add(secondary(&format!("+ {}", words.text("Add agent")))).clicked() {
                crate::dialogs::open_new_member(app, tv.id());
            }
        });
    });
    ui.add_space(S2);
    if tv.members.is_empty() {
        ui.label(RichText::new(words.text("The agents that work in the project are shown here, with what each one is doing. Add the first one.")).size(14.0).color(pal().ink2));
        return;
    }
    let selected = app.ui_for(tv.id()).selected.clone();
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = S1;
        for (idx, m) in tv.members.iter().enumerate() {
            let is_sel = selected.as_deref() == Some(m.name.as_str());
            if agent_row(app, ui, tv, words, m, idx, is_sel) {
                app.ui_for(tv.id()).selected = if is_sel { None } else { Some(m.name.clone()) };
            }
            if is_sel {
                agent_details(app, ui, tv, words, m);
            }
        }
    });
}

/// One agent: name and role, then the state and what it does now. True when it was pressed.
fn agent_row(app: &mut JarvisApp, ui: &mut egui::Ui, tv: &crate::state::TeamView, words: Words, m: &Member, idx: usize, is_sel: bool) -> bool {
    let rt = tv.rt(&m.id);
    let status = tv.status_of(m);
    let resume = match status {
        RunStatus::Error => Some(format!("\u{E036} {}", words.text("Try again"))),
        RunStatus::Paused => Some(format!("\u{E3D0} {}", words.text("Continue"))),
        _ => None,
    };
    // Room for the actions, measured in the language they are shown in.
    let button_w = |text: &str| ui.painter().layout_no_wrap(text.to_owned(), medium(14.0), pal().ink).size().x + 28.0 + S2;
    let actions = button_w(words.text("Edit"))
        + resume.as_deref().map_or(0.0, button_w)
        + if status.is_busy() { button_w(words.text("Cancel")) } else { 0.0 };

    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), AGENT_ROW_H), Sense::hover());
    let left = egui::Rect::from_min_max(row.min, egui::pos2((row.right() - actions).max(row.left() + 160.0), row.bottom()));
    let resp = ui.interact(left, egui::Id::unique(("agent-row", &m.id)), Sense::click());
    theme::accessible(ui, &resp, egui::Role::Button, &format!("{}, {}", m.name, words.sv(status.label())), left, theme::R_MD);
    let over = ui.rect_contains_pointer(row);
    let h = crate::motion::hover(ui.ctx(), resp.id, over);
    let t = crate::motion::appear(ui.ctx(), egui::Id::unique(("member-row", &m.id)), idx);
    let mut p = ui.painter().clone();
    p.multiply_opacity(t);
    if is_sel {
        p.rect_filled(row, CornerRadius::same(theme::R_MD), theme::chosen());
    } else if h > 0.0 {
        p.rect_filled(row, CornerRadius::same(theme::R_MD), theme::alpha(pal().sunken, 0.7 * h));
    }
    let avatar = egui::Rect::from_center_size(row.left_center() + vec2(30.0, 0.0), vec2(36.0, 36.0));
    p.rect_filled(avatar, CornerRadius::same(R_SM), pal().sunken);
    p.text(avatar.center(), egui::Align2::CENTER_CENTER, initials(&m.name), semibold(12.0), pal().ink2);

    let body = egui::FontId::proportional(14.0);
    let x = row.left() + AGENT_TEXT_X;
    let room = (left.right() - x - S2).max(40.0);
    let role = role(words, m).map(|text| p.layout_no_wrap(text.to_owned(), body.clone(), pal().ink2));
    // The name comes first. The role shows when there is room for both.
    let role = role.filter(|text| text.size().x + 80.0 < room);
    let name = crate::home::trim_to(&p, &m.name, room - role.as_ref().map_or(0.0, |text| text.size().x + S2), semibold(16.0));
    let mut cut = name.ends_with('…');
    let name = p.text(egui::pos2(x, row.top() + 19.0), egui::Align2::LEFT_CENTER, name, semibold(16.0), pal().ink);
    if let Some(role) = role {
        p.galley(egui::pos2(name.right() + S2, name.center().y - role.size().y / 2.0), role, pal().ink2);
    }

    let y = row.top() + 41.0;
    let mut at = x;
    if has_dot(status) {
        p.circle_filled(egui::pos2(x + 4.0, y), 3.5, status_color(status));
        at += 14.0;
    }
    // The word takes the colour only when it needs a look.
    let ink = if matches!(status, RunStatus::Error | RunStatus::NeedsApproval) { status_color(status) } else { pal().ink2 };
    let word = p.text(egui::pos2(at, y), egui::Align2::LEFT_CENTER, words.sv(status.label()), body.clone(), ink);
    let now = match status {
        RunStatus::Error => crate::language::tr_text(jarvis_core::supervisor::humanize_error(rt.last_error.as_deref().unwrap_or_default())),
        // The activity of one that asks is still the one from before the question.
        RunStatus::Idle | RunStatus::Offline | RunStatus::NeedsApproval => String::new(),
        _ => crate::language::tr_activity(&rt.activity),
    };
    let left_over = x + room - word.right() - S1;
    if !now.is_empty() && now != words.sv(status.label()) && left_over > 60.0 {
        let line = crate::home::trim_to(&p, &format!("· {now}"), left_over, body.clone());
        cut |= line.ends_with('…');
        p.text(egui::pos2(word.right() + S1, y), egui::Align2::LEFT_CENTER, line, body, pal().ink2);
    }

    let mut side = ui.new_child(egui::UiBuilder::new()
        .max_rect(egui::Rect::from_min_max(egui::pos2(left.right(), row.top()), row.max - vec2(S2, 0.0)))
        .layout(egui::Layout::right_to_left(egui::Align::Center)));
    side.spacing_mut().item_spacing.x = S2;
    // What has to be pressed is always there; the rest comes with the pointer or the keyboard.
    if let Some(text) = resume {
        if side.add(secondary(&text)).clicked() {
            app.resume_member(&m.id);
        }
    }
    theme::reveal(&mut side, egui::Id::unique(("agent-actions", &m.id)), over || is_sel, |ui| {
        if ui.add(quiet(words.text("Edit"))).on_hover_text(format!("{} {}", words.text("Edit"), m.name)).clicked() {
            crate::dialogs::open_edit_member(app, m);
        }
        if status.is_busy() && ui.add(quiet(words.text("Cancel"))).on_hover_text(words.text("Stops only this agent’s turn")).clicked() {
            app.interrupt_member(tv.id(), &m.id);
        }
    });

    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let resp = if cut { resp.on_hover_text(if now.is_empty() { m.name.clone() } else { format!("{}\n{now}", m.name) }) } else { resp };
    resp.clicked()
}

/// What is only of interest for the chosen agent: where to read more, and the technical facts.
fn agent_details(app: &mut JarvisApp, ui: &mut egui::Ui, tv: &crate::state::TeamView, words: Words, m: &Member) {
    let rt = tv.rt(&m.id);
    egui::Frame::new().inner_margin(Margin { left: AGENT_TEXT_X as i8, right: 8, top: 4, bottom: 12 }).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = S1;
        let queued = tv.inbox.get(&m.id).copied().unwrap_or(0);
        if queued > 0 {
            ui.label(RichText::new(words.text("{count} queued").replace("{count}", &queued.to_string())).size(14.0).color(pal().ink2));
        }
        ui.horizontal_wrapped(|ui| {
            if ui.add(secondary(words.text("Show messages"))).clicked() {
                app.ui_for(tv.id()).conversation = m.name.clone();
                app.ui_for(tv.id()).show_other_chats = true;
                app.layout.tab = TeamTab::Conversation;
            }
            if ui.add(secondary(words.text("Logs"))).clicked() {
                app.ui_for(tv.id()).log_member = Some(m.name.clone());
                app.layout.tab = TeamTab::Log;
            }
        });
        let mut facts = format!("{} · {}", m.provider.label(), plain_model(tv.model_of(m)));
        if m.effort != Effort::Default {
            facts.push_str(&format!(" · {}", words.sv(m.effort.label())));
        }
        if let Some(account) = app.snap.account(&m.account_id) {
            facts.push_str(&format!(" · {}", account.name));
        }
        ui.label(small(facts)).on_hover_text(tv.model_hover(m));
        ui.label(small(words.text("{turns} turns · {tokens} tokens").replace("{turns}", &rt.turns.to_string())
            .replace("{tokens}", &crate::language::tokens(rt.input_tokens + rt.output_tokens))));
    });
}

pub fn open_members_json(app: &mut JarvisApp, team_id: &str) {
    let Some(tv) = app.snap.team(team_id) else { return };
    let list: Vec<_> = tv
        .members
        .iter()
        .filter(|m| !m.is_lead)
        .map(|m| jarvis_core::portable::PortableMember::from_member(m, app.snap.account(&m.account_id).map(|a| a.name.clone())))
        .collect();
    app.dialog = Some(Dialog::MembersJson { team_id: team_id.to_string(), text: jarvis_core::portable::members_to_json(&list), error: None });
}

fn export_team(app: &mut JarvisApp, team_id: &str) {
    let words = Words::new(&app.prefs.ui_language);
    let Some(tv) = app.snap.team(team_id).cloned() else { return };
    let acc = |m: &Member| app.snap.account(&m.account_id).map(|a| a.name.clone());
    let file = jarvis_core::portable::PortableTeam {
        jarvis_team: 1,
        name: tv.team().name.clone(),
        description: tv.team().description.clone(),
        lead: tv.lead().map(|l| jarvis_core::portable::PortableMember::from_member(l, acc(l))),
        members: tv.members.iter().filter(|m| !m.is_lead).map(|m| jarvis_core::portable::PortableMember::from_member(m, acc(m))).collect(),
    };
    if let Some(path) = rfd::FileDialog::new().set_file_name(format!("{}.jarvis-team.json", tv.team().name)).add_filter("JSON", &["json"]).save_file() {
        let r = std::fs::write(&path, serde_json::to_string_pretty(&file).unwrap_or_default());
        if app.act(r.map_err(anyhow::Error::from)).is_some() {
            app.toast(words.text("Saved to {path}").replace("{path}", &path.display().to_string()));
        }
    }
}

/// What the lead gets when the owner presses "Släpp version".
const RELEASE: &str = "Make a release now, without asking me anything:\n1. Make sure everything is committed and the full test suite passes; fix what fails.\n2. Bump the version where the project keeps it (Cargo.toml, package.json, ...), following its convention.\n3. Write patch notes for the owner in Swedish: what he and the users will notice, 2-6 short bullets (docs/patch-notes/latest.md if the project has that folder, otherwise CHANGELOG.md).\n4. Build the release artifacts the way this project builds them (its README or scripts tell how), commit, tag vX.Y.Z and push.\n5. Publish it where this project publishes (GitHub release with `gh release create`, a store upload, a server deploy) if the project already does that.\n6. Tell me in 2-4 Swedish lines what was released and where. If something blocks a step, fix it if you can, otherwise tell me exactly what is missing.";
