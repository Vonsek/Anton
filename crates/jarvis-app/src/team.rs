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
            TeamTab::Agents => {
                // A readable list, not a stretched one.
                let w = area.width().min(COLUMN_W + 160.0);
                ui.set_max_width(w);
                members_panel(app, ui, &tv)
            }
            TeamTab::Log => crate::logs::logs(app, ui, &tv),
            TeamTab::Map => {
                let rect = ui.max_rect();
                ui.allocate_rect(rect, Sense::hover());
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
                match crate::graph::draw(ui, &tv, rect, sel.as_deref(), false, zoom, pan) {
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
                let card = sel.as_deref().filter(|n| tv.member(n).is_some()).map(|_| crate::focus::panel_rect(rect));
                let mut avoid = crate::graph::node_avoid_rects(&tv, rect, zoom, pan);
                if rect.height() >= 420.0 && rect.width() >= 560.0 {
                    avoid.push(legend_rect(rect));
                }
                let controls = zoom_controls_rect(rect, &avoid, card);
                legend(ui, Words::new(&app.prefs.ui_language), rect, &tv, controls, &avoid, card);
                zoom_controls(app, ui, id, controls);
                if let (Some(name), Some(_)) = (sel.as_deref(), card) {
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
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::hover());
    ui.painter().hline(row.x_range(), row.bottom() - 0.5, Stroke::new(1.0, pal().rule));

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
        let badge = count.map(|c| ui.painter().layout_no_wrap(c, egui::FontId::proportional(12.0), pal().ink3));
        let width = label.size().x + badge.as_ref().map_or(0.0, |g| g.size().x + 6.0);
        (tab, glyph, name, label, badge, width)
    });
    let total = items.iter().map(|item| item.5).sum::<f32>() + S4 * (items.len() - 1) as f32 + 20.0;
    let compact = total > row.width();
    let cell_width = row.width() / items.len() as f32;
    let mut x = row.left() + 10.0;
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
        let face = hit.shrink2(vec2(0.0, 7.0));
        if resp.has_focus() {
            ui.painter().rect_stroke(face.expand(1.0), CornerRadius::same(R_SM), Stroke::new(2.0, pal().blue), egui::StrokeKind::Outside);
        }
        let h = crate::motion::hover(ui.ctx(), resp.id, resp.hovered());
        let active = crate::motion::hover(ui.ctx(), resp.id.with("active"), on);
        let tint = theme::mix(pal().page, pal().accent_ink, 0.11);
        let fill = theme::mix(theme::mix(pal().page, pal().sunken, h), tint, active);
        ui.painter().rect_filled(face, CornerRadius::same(R_MD), fill);
        let ink = theme::mix(theme::mix(pal().ink2, pal().ink, h), pal().accent_ink, active);
        if active > 0.01 {
            let half = (r.width() * 0.5 + 3.0) * active;
            ui.painter().hline(r.center().x-half..=r.center().x+half,row.bottom()-1.,Stroke::new(2.,pal().accent));
        }
        let y = row.center().y;
        ui.painter().galley(egui::pos2(r.left(), y - label.size().y / 2.0), label.clone(), ink);
        if let Some(badge) = badge {
            let color = if tab == TeamTab::Agents { pal().red } else { pal().ink3 };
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

const ZOOM_BAR_W: f32 = 132.0;
const ZOOM_BAR_H: f32 = 30.0;

pub(crate) fn legend_rect(rect: egui::Rect) -> egui::Rect {
    egui::Rect::from_min_max(egui::pos2(rect.right() - 190.0, rect.top() + 8.0), egui::pos2(rect.right() - 10.0, rect.top() + 115.0))
}

/// Where the zoom buttons sit: the corner of the graph that covers no node, no legend and
/// no agent card. Tries bottom-left, top-right, top-left, bottom-right and picks the clearest.
pub(crate) fn zoom_controls_rect(rect: egui::Rect, avoid: &[egui::Rect], card: Option<egui::Rect>) -> egui::Rect {
    let m = 12.0;
    let candidates = [
        egui::Rect::from_min_size(egui::pos2(rect.left() + m, rect.bottom() - ZOOM_BAR_H - m), vec2(ZOOM_BAR_W, ZOOM_BAR_H)),
        egui::Rect::from_min_size(egui::pos2(rect.right() - ZOOM_BAR_W - m, rect.top() + m), vec2(ZOOM_BAR_W, ZOOM_BAR_H)),
        egui::Rect::from_min_size(egui::pos2(rect.left() + m, rect.top() + m), vec2(ZOOM_BAR_W, ZOOM_BAR_H)),
        egui::Rect::from_min_size(egui::pos2(rect.right() - ZOOM_BAR_W - m, rect.bottom() - ZOOM_BAR_H - m), vec2(ZOOM_BAR_W, ZOOM_BAR_H)),
    ];
    let score = |c: &egui::Rect| {
        let mut s = 0.0f32;
        if let Some(card) = card {
            if c.intersects(card) {
                s += 1_000_000.0;
            }
        }
        for a in avoid {
            if c.intersects(*a) {
                s += c.intersect(*a).area() + 1.0;
            }
        }
        s
    };
    let mut best = candidates[0];
    let mut best_score = score(&best);
    for c in candidates.into_iter().skip(1) {
        let s = score(&c);
        if s < best_score {
            best = c;
            best_score = s;
        }
    }
    best
}

/// Zoom buttons: −, the current zoom (press to reset), +.
fn zoom_controls(app: &mut JarvisApp, ui: &mut egui::Ui, id: &str, r: egui::Rect) {
    let words = Words::new(&app.prefs.ui_language);
    ui.scope_builder(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        if ui.add(theme::secondary("+").min_size(vec2(28.0, 28.0))).on_hover_text(words.text("Zoom in")).clicked() {
            let z = (app.ui_for(id).zoom() + 0.25).min(crate::app::TeamUi::ZOOM_MAX);
            app.ui_for(id).set_zoom(z);
        }
        let pct = format!("{:.0} %", app.ui_for(id).zoom() * 100.0);
        if ui.add(theme::secondary(&pct).min_size(vec2(0.0, 28.0))).on_hover_text(words.text("Reset zoom")).clicked() {
            app.ui_for(id).reset_zoom();
        }
        if ui.add(theme::secondary("−").min_size(vec2(28.0, 28.0))).on_hover_text(words.text("Zoom out")).clicked() {
            let z = (app.ui_for(id).zoom() - 0.25).max(crate::app::TeamUi::ZOOM_MIN);
            app.ui_for(id).set_zoom(z);
        }
    });
}

/// Where the graph hint line goes: bottom-left beside the controls when that is clear, else
/// the clearest of the bottom or top left spots. Never overlaps the controls.
pub(crate) fn legend_hint_rect(rect: egui::Rect, controls: egui::Rect, avoid: &[egui::Rect], card: Option<egui::Rect>, width: f32) -> egui::Rect {
    let h = 18.0;
    let gap = 12.0;
    let bottom_controls = controls.bottom() > rect.bottom() - 50.0;
    let mut left = rect.left() + 32.0;
    let mut right = rect.right() - 24.0;
    if bottom_controls && controls.left() < rect.center().x {
        left = controls.right() + gap;
    }
    if bottom_controls && controls.right() > rect.center().x {
        right = right.min(controls.left() - gap);
    }
    if let Some(card) = card {
        right = right.min(card.left() - 8.0);
    }
    let bw = (right - left).max(0.0).min(width);
    let bottom = egui::Rect::from_min_size(egui::pos2(left, rect.bottom() - 16.0 - h / 2.0), vec2(bw, h));
    let top_w = (rect.width() - 64.0).max(0.0).min(width);
    let top = egui::Rect::from_min_size(egui::pos2(rect.left() + 32.0, rect.top() + 20.0 - h / 2.0), vec2(top_w, h));
    let score = |r: &egui::Rect| {
        let mut s = 0.0f32;
        if r.intersects(controls) {
            s += 1_000_000.0;
        }
        if let Some(card) = card {
            if r.intersects(card) {
                s += 1_000_000.0;
            }
        }
        for a in avoid {
            if r.intersects(*a) {
                s += r.intersect(*a).area() + 1.0;
            }
        }
        s
    };
    if bw >= 70.0 && score(&bottom) <= score(&top) { bottom } else { top }
}

fn legend(ui: &mut egui::Ui, words: Words, rect: egui::Rect, tv: &crate::state::TeamView, controls: egui::Rect, avoid: &[egui::Rect], card: Option<egui::Rect>) {
    // Small graph: the nodes need every pixel, the legend is in the tooltips anyway.
    if rect.height() < 420.0 || rect.width() < 560.0 {
        return;
    }
    // A quiet key in the top right corner, where the map never puts a node.
    let p = ui.painter_at(rect);
    let font = egui::FontId::proportional(12.0);
    let keys = [
        (RunStatus::Working, words.text("Working")),
        (RunStatus::NeedsApproval, words.text("Waiting for approval")),
        (RunStatus::Idle, words.text("Ready")),
        (RunStatus::Error, words.text("Error")),
        (RunStatus::Offline, words.text("Offline")),
    ];
    let w = keys.iter().map(|(_, label)| p.layout_no_wrap(label.to_string(), font.clone(), pal().ink2).size().x).fold(0.0, f32::max) + 14.0;
    let mut y = rect.top() + 20.0;
    for (s, label) in keys {
        let pos = egui::pos2(rect.right() - 24.0 - w, y);
        p.circle_filled(pos, 4.0, status_color(s));
        p.text(pos + vec2(10.0, 0.0), egui::Align2::LEFT_CENTER, label, font.clone(), pal().ink2);
        y += 18.0;
    }
    let message;
    let tip = if !tv.launched {
        words.text("The team is stopped. Select Start to run it.")
    } else if tv.members.iter().all(|m| !tv.rt(&m.id).status.is_busy()) && tv.messages.is_empty() {
        message = words.text("Message the lead in {tab}.").replace("{tab}", words.text(TeamTab::Conversation.label()));
        message.as_str()
    } else {
        words.text("Lines show conversations. Scroll to zoom. Select an agent to see its work.")
    };
    let f = egui::FontId::proportional(12.0);
    let full_w = p.layout_no_wrap(tip.to_string(), f.clone(), pal().ink2).size().x;
    let spot = legend_hint_rect(rect, controls, avoid, card, full_w);
    if spot.width() >= 70.0 {
        let shown = crate::home::trim_to(&p, tip, spot.width(), f.clone());
        let g = p.layout_no_wrap(shown, f.clone(), pal().ink2);
        p.rect_filled(spot, CornerRadius::same(R_SM), pal().page);
        p.galley(egui::pos2(spot.left() + 2.0, spot.center().y - g.size().y / 2.0), g, pal().ink2);
    }
}

fn header(app: &mut JarvisApp, ui: &mut egui::Ui, tv: &crate::state::TeamView) {
    let words = Words::new(&app.prefs.ui_language);
    let team = tv.team().clone();
    let (status, headline) = tv.headline();
    egui::Panel::top(("team-header", &team.id))
        .frame(egui::Frame::new().fill(pal().page).inner_margin(Margin { left: 32, right: 32, top: 24, bottom: 12 }))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let permissions = match team.permission_mode {
                    PermissionMode::Auto => words.text("Anton decides"),
                    PermissionMode::Ask => words.text("Ask me"),
                    PermissionMode::AcceptEdits => words.text("Allow edits"),
                    PermissionMode::Full => words.text("Allow everything"),
                };
                let details = format!(
                    "{} · {}\n{} · {permissions}\n{} · {}",
                    words.text("Project"),
                    if team.project_path.is_empty() { words.text("No folder selected") } else { &team.project_path },
                    words.text("Permissions"),
                    words.text("Tokens"),
                    theme::tokens(tv.tokens()),
                );
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let shown = crate::home::trim_to(ui.painter(), &tv.chat_name, (ui.ctx().content_rect().width() * 0.4).max(160.0), semibold(28.0));
                    ui.label(RichText::new(shown).font(semibold(28.0)).color(pal().ink)).on_hover_text(details);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let c = status_color(status);
                        let (r, _) = ui.allocate_exact_size(vec2(8.0, 16.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 3.5, c);
                        ui.label(RichText::new(&headline).size(14.0).color(pal().ink2));
                        if team.project_path.is_empty() && ui.add(egui::Label::new(RichText::new(words.text("Choose project folder")).size(14.0).color(pal().ochre).underline()).sense(Sense::click())).clicked() {
                            app.dialog = Some(Dialog::EditTeam(team.clone()));
                        }
                    });
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = S2;
                    let more = ui.menu_button(RichText::new(format!("{} \u{E136}", words.text("More"))).size(14.0).color(pal().ink2), |ui| {
                        ui.set_min_width(240.0);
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
                        ui.separator();
                        if ui.button(format!("\u{E3B4}  {}", words.text("Team settings"))).clicked() {
                            app.dialog = Some(Dialog::EditTeam(team.clone()));
                            ui.close();
                        }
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
                    });
                    more.response.on_hover_text(words.text("More team options"));
                    if tv.launched {
                        if ui.add(secondary(&format!("\u{E46C}  {}", words.text("Stop")))).on_hover_text(words.text("Stops all agents and shuts down the team.")).clicked() {
                            app.stop(&team.id);
                        }
                    } else if ui.add(primary(&format!("\u{E3D0}  {}", words.text("Start")))).clicked() {
                        app.open_launch(&team.id);
                    }
                });
            });
        });
}

fn initials(name: &str) -> String {
    let parts: Vec<&str> = name.split(['-', '_']).filter(|s| !s.is_empty()).collect();
    let s: String = if parts.len() >= 2 { parts.iter().take(2).filter_map(|p| p.chars().next()).collect() } else { name.chars().take(2).collect() };
    s.to_uppercase()
}

fn members_panel(app: &mut JarvisApp, ui: &mut egui::Ui, tv: &crate::state::TeamView) {
    // The tab already names the list; the row counts and offers a new member on the same measure.
    ui.horizontal(|ui| {
        let busy = tv.members.iter().filter(|m| tv.launched && tv.rt(&m.id).status.is_busy()).count();
        ui.label(RichText::new(format!("{} agenter · {} jobbar", tv.members.len(), busy)).size(14.0).color(pal().ink2));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add(secondary("+ Lägg till agent")).clicked() {
                crate::dialogs::open_new_member(app, tv.id());
            }
        });
    });
    ui.add_space(S2);
    let y = ui.cursor().top();
    ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, pal().rule));
    ui.add_space(S2);
    let selected = app.ui_for(tv.id()).selected.clone();
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        for (idx, m) in tv.members.iter().enumerate() {
            let rt = tv.rt(&m.id);
            let status = if tv.launched { rt.status } else { RunStatus::Offline };
            let c = status_color(status);
            let is_sel = selected.as_deref() == Some(m.name.as_str());
            let w = ui.available_width();
            // Reserve room on the right for direct row actions so every agent has obvious controls.
            let action_w = if tv.launched && matches!(status, RunStatus::Error | RunStatus::Paused) {
                236.0
            } else if tv.launched && status.is_busy() {
                200.0
            } else {
                112.0
            };
            let left_w = (w - action_w).max(160.0);
            let row_resp = ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = S2;
                let (row, resp) = ui.allocate_exact_size(vec2(left_w, 54.0), Sense::click());
                theme::accessible(ui, &resp, egui::Role::Button, &format!("{}, {}", m.name, status.label()), row, theme::R_MD);
                let h = crate::motion::hover(ui.ctx(), resp.id, resp.hovered() || is_sel);
                let t = crate::motion::appear(ui.ctx(), egui::Id::unique(("member-row", &m.id)), idx);
                let row = row.translate(vec2((-14.0 * (1.0 - t)).round(), 0.0));
                let mut p = ui.painter().clone();
                p.multiply_opacity(t);
                let p = &p;
                p.rect_filled(row, CornerRadius::same(theme::R_MD), theme::alpha(pal().sunken, 0.9 * h));
                let av = row.left_center() + vec2(24.0, 0.0);
                p.rect_filled(egui::Rect::from_center_size(av,vec2(36.,36.)),R_SM,theme::mix(pal().page,c,0.15));
                p.text(av, egui::Align2::CENTER_CENTER, initials(&m.name), semibold(12.0), pal().ink);
                let dot = av + vec2(12.0, 12.0);
                p.circle_filled(dot, 5.5, pal().page);
                p.circle_filled(dot, 4.0, c);
                let tx = row.left() + 52.0;
                let name = if m.is_lead && m.name != "lead" { format!("{} · lead", m.name) } else { m.name.clone() };
                let q = tv.inbox.get(&m.id).copied().unwrap_or(0);
                let ng = p.layout_no_wrap(name, semibold(14.0), pal().ink);
                let nw = ng.size().x;
                p.galley(egui::pos2(tx, row.top() + 10.0), ng, pal().ink);
                if q > 0 {
                    p.text(egui::pos2(tx + nw + 8.0, row.top() + 11.0), egui::Align2::LEFT_TOP, format!("{q} i kö"), egui::FontId::proportional(12.0), pal().ink3);
                }
                let line = if status == RunStatus::Error {
                    jarvis_core::supervisor::humanize_error(rt.last_error.as_deref().unwrap_or_default())
                } else if !tv.launched {
                    format!("{} · {}", m.provider.label(), tv.model_of(m))
                } else if rt.activity.is_empty() {
                    status.label().to_string()
                } else {
                    rt.activity.clone()
                };
                let full_line = line.clone();
                let room = (row.right() - tx - 8.0).max(40.0);
                let line = crate::home::trim_to(p, &line, room, egui::FontId::proportional(12.0));
                let cut = line.ends_with('…');
                p.text(egui::pos2(tx, row.top() + 31.0), egui::Align2::LEFT_TOP, line, egui::FontId::proportional(12.0), if status == RunStatus::Error { pal().red } else { pal().ink2 });
                let resp = resp.on_hover_text(format!("{}{} · {}{}\n{} nya meddelanden", if cut { format!("{full_line}\n\n") } else { String::new() }, m.provider.label(), tv.model_hover(m), if m.effort != Effort::Default { format!(" · {}", m.effort.label()) } else { String::new() }, q));

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = S2;
                    if ui.add(secondary("Redigera").min_size(vec2(0.0, 32.0))).on_hover_text(format!("Redigera {}", m.name)).clicked() {
                        crate::dialogs::open_edit_member(app, m);
                    }
                    if tv.launched {
                        match status {
                            RunStatus::Error => {
                                if ui.add(secondary("\u{E036} Försök igen")).clicked() {
                                    app.resume_member(&m.id);
                                }
                            }
                            RunStatus::Paused => {
                                if ui.add(secondary("\u{E3D0} Fortsätt")).clicked() {
                                    app.resume_member(&m.id);
                                }
                            }
                            s if s.is_busy() => {
                                if ui.add(secondary("Avbryt").min_size(vec2(0.0, 32.0))).on_hover_text("Avbryter bara denna agents tur").clicked() {
                                    app.interrupt_member(tv.id(), &m.id);
                                }
                            }
                            _ => {}
                        }
                    }
                });
                resp
            }).inner;
            if row_resp.clicked() {
                app.ui_for(tv.id()).selected = if is_sel { None } else { Some(m.name.clone()) };
            }
            if is_sel {
                egui::Frame::new().inner_margin(Margin { left: 52, right: 8, top: 0, bottom: 8 }).show(ui, |ui| {
                    ui.label(small(format!("{} · {}{}", m.provider.label(), tv.model_of(m), app.snap.account(&m.account_id).map(|a| format!(" · {}", a.name)).unwrap_or_default())));
                    ui.label(small(format!("{} turer · {} tokens", rt.turns, theme::tokens(rt.input_tokens + rt.output_tokens))));
                    ui.horizontal_wrapped(|ui| {
                        if ui.add(secondary("Visa meddelanden")).clicked() {
                            app.ui_for(tv.id()).conversation = m.name.clone();
                            app.ui_for(tv.id()).show_other_chats = true;
                            app.layout.tab = TeamTab::Conversation;
                        }
                        if ui.add(secondary("Loggar")).clicked() {
                            app.ui_for(tv.id()).log_member = Some(m.name.clone());
                            app.layout.tab = TeamTab::Log;
                        }
                    });
                });
            }
            ui.add_space(S1);
        }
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
