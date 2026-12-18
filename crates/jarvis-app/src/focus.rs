//! The zoomed-in view of one agent: what it is doing now, its task, latest tool calls,
//! recent messages, status and model. Shown as a card over the right side of the graph.

use crate::app::{JarvisApp, TeamTab};
use crate::state::TeamView;
use crate::theme::{self, *};
use egui::{vec2, CornerRadius, Layout, Rect, RichText, Sense, Stroke};
use jarvis_core::model::*;

/// Where the agent card sits inside the graph area.
pub fn panel_rect(graph: Rect) -> Rect {
    let w = (graph.width() * 0.42).clamp(300.0, 430.0);
    let margin = 14.0;
    Rect::from_min_max(
        egui::pos2(graph.right() - w - margin, graph.top() + margin),
        egui::pos2(graph.right() - margin, graph.bottom() - margin),
    )
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(7.0);
    ui.label(RichText::new(title).font(semibold(12.0)).color(pal().ink3));
}

/// Draws the agent card over the graph for `name`. Does nothing if the member is gone.
pub fn show(app: &mut JarvisApp, ui: &mut egui::Ui, tv: &TeamView, graph: Rect, name: &str) {
    let Some(m) = tv.member(name) else { return };
    let rect = panel_rect(graph);
    if rect.width() < 80.0 || rect.height() < 80.0 {
        return;
    }
    let rt = tv.rt(&m.id);
    let status = if tv.launched { rt.status } else { RunStatus::Offline };
    let c = status_color(status);
    let account = app.snap.account(&m.account_id).map(|a| a.name.clone());
    let mut model_line = format!("{} · {}", m.provider.label(), tv.model_of(m));
    if m.effort != Effort::Default {
        model_line.push_str(&format!(" · {}", m.effort.label()));
    }
    if let Some(a) = account {
        model_line.push_str(&format!(" · {a}"));
    }
    let now_text = if status == RunStatus::Error {
        jarvis_core::supervisor::humanize_error(rt.last_error.as_deref().unwrap_or(""))
    } else if !rt.activity.trim().is_empty() {
        rt.activity.clone()
    } else {
        status.label().to_string()
    };

    // The card covers the graph under it, so a click on its empty space never reaches a node.
    let shield = ui.interact(rect, egui::Id::unique(("agent-card", tv.id(), name)), Sense::click_and_drag());
    shield.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Group, true, format!("{name}, vad agenten gör")));
    // The card surface, drawn under the widgets so it never eats a click meant for the graph.
    let p = ui.painter_at(rect);
    p.rect_filled(rect, CornerRadius::same(theme::R_LG), pal().raised);
    p.rect_stroke(rect, CornerRadius::same(theme::R_LG), Stroke::new(1.0, pal().rule), egui::StrokeKind::Inside);

    let inner = rect.shrink(16.0);
    let mut close = false;
    let mut open_chat = false;
    let mut show_logs = false;
    ui.scope_builder(egui::UiBuilder::new().max_rect(inner).layout(Layout::top_down(egui::Align::Min)), |ui| {
        ui.set_clip_rect(inner.intersect(ui.clip_rect()));
        ui.set_width(inner.width());
        ui.spacing_mut().item_spacing.y = 2.0;

        ui.horizontal(|ui| {
            let shown = crate::home::trim_to(ui.painter(), name, ui.available_width() - 70.0, semibold(20.0));
            ui.label(RichText::new(shown).font(semibold(20.0)).color(pal().ink));
            if m.is_lead {
                ui.label(RichText::new("Lead").font(semibold(12.0)).color(pal().accent_ink));
            }
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                let r = ui.add(ghost("\u{E4F6}")).on_hover_text("Stäng");
                r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Stäng agentkortet"));
                if r.clicked() {
                    close = true;
                }
            });
        });

        ui.horizontal(|ui| {
            let (dot, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
            ui.painter().circle_filled(dot.center(), 4.0, c);
            ui.label(RichText::new(status.label()).size(14.0).color(theme::mix(c, pal().ink, 0.35)));
        });
        ui.label(theme::small(&model_line));
        ui.label(theme::small(format!("{} turer · {} tokens", rt.turns, theme::tokens(rt.input_tokens + rt.output_tokens))));

        ui.horizontal(|ui| {
            if ui.add(secondary("Öppna chatt")).clicked() {
                open_chat = true;
            }
            if ui.add(secondary("Visa loggar")).clicked() {
                show_logs = true;
            }
        });

        let avail = ui.available_height().max(60.0);
        egui::ScrollArea::vertical().max_height(avail).auto_shrink([false, false]).show(ui, |ui| {
            ui.set_width(ui.available_width());

            section(ui, "Just nu");
            ui.add(egui::Label::new(RichText::new(&now_text).size(14.0).color(if status == RunStatus::Error { pal().red } else { pal().ink })).wrap());

            section(ui, "Uppgift");
            let mut tasks: Vec<&Task> = tv
                .tasks
                .iter()
                .filter(|t| t.assignee.as_deref() == Some(name) && t.status != TaskStatus::Done)
                .collect();
            tasks.sort_by_key(|t| match t.status {
                TaskStatus::InProgress => 0,
                TaskStatus::Review => 1,
                _ => 2,
            });
            if let Some(t) = tasks.first() {
                ui.add(egui::Label::new(RichText::new(format!("#{} {}", t.number, t.title)).size(14.0).color(pal().ink)).wrap());
                ui.label(theme::small(t.status.label()));
                if tasks.len() > 1 {
                    ui.label(theme::small(format!("+{} fler uppgifter", tasks.len() - 1)));
                }
            } else {
                ui.label(theme::small("Ingen aktiv uppgift just nu."));
            }

            section(ui, "Senaste verktygsanrop");
            let calls: Vec<&LogEntry> = tv.logs.iter().filter(|l| l.member == name && l.kind == LogKind::Tool).rev().take(4).collect();
            if calls.is_empty() {
                ui.label(theme::small("Inga verktygsanrop än."));
            }
            for l in calls {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.label(theme::small(theme::ago(l.created_at)));
                    ui.label(RichText::new(jarvis_core::supervisor::one_line(&l.text, 90)).monospace().size(12.0).color(pal().ink));
                });
            }

            section(ui, "Senaste meddelanden");
            let msgs: Vec<&Message> = tv.messages.iter().filter(|x| x.from == name || x.to == name || x.to == EVERYONE).rev().take(4).collect();
            if msgs.is_empty() {
                ui.label(theme::small("Inga meddelanden än."));
            }
            for msg in msgs {
                let dir = if msg.from == name {
                    format!("→ {}", if msg.to == EVERYONE { "alla".to_string() } else { msg.to.clone() })
                } else if msg.to == name {
                    format!("{} →", msg.from)
                } else {
                    format!("{} → alla", msg.from)
                };
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.label(theme::small(theme::ago(msg.created_at)));
                    ui.label(RichText::new(dir).size(12.0).color(pal().ink2));
                });
                ui.add(egui::Label::new(theme::small(jarvis_core::supervisor::one_line(&msg.text, 160))).wrap());
                ui.add_space(3.0);
            }
        });
    });

    if close {
        app.ui_for(tv.id()).selected = None;
    }
    if open_chat {
        app.ui_for(tv.id()).conversation = name.to_string();
        app.layout.tab = TeamTab::Conversation;
    }
    if show_logs {
        app.ui_for(tv.id()).log_member = Some(name.to_string());
        app.layout.tab = TeamTab::Log;
    }
}
