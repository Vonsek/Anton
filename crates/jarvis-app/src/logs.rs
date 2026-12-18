//! Live logs per agent with filters.

use crate::app::{ConfirmAction, Dialog, JarvisApp};
use crate::theme::{self, *};
use egui::{Color32, RichText};
use jarvis_core::model::*;

pub fn kind_icon(k: LogKind) -> &'static str {
    match k {
        LogKind::Text => "\u{E168}",
        LogKind::Thinking => "…",
        LogKind::Tool => "\u{E5D4}",
        LogKind::ToolResult => "\u{E046}",
        LogKind::System => "\u{E1EC}",
        LogKind::Error => "\u{E4F8}",
        LogKind::Stderr => "!",
    }
}

pub fn kind_color(k: LogKind) -> Color32 {
    match k {
        LogKind::Text => pal().ink,
        LogKind::Thinking => pal().ink3,
        LogKind::Tool => pal().accent_ink,
        LogKind::ToolResult => pal().ink2,
        LogKind::System => pal().blue,
        LogKind::Error => pal().red,
        LogKind::Stderr => pal().ochre,
    }
}

/// Turns a raw tool log line like "send_message → engine" into plain Swedish:
/// "Skickade meddelande till engine". Other tools keep their text unchanged.
pub fn tool_log_text(raw: &str) -> String {
    let trimmed = raw.trim();
    let split = [" → ", "→", ": ", ":", " -> ", "->"]
        .iter()
        .find_map(|sep| trimmed.split_once(sep));
    let (name_part, detail) = match split {
        Some((a, b)) => (a.trim(), b.trim()),
        None => match trimmed.split_once(|c: char| c.is_whitespace()) {
            Some((a, b)) => (a.trim(), b.trim()),
            None => (trimmed, ""),
        },
    };
    let name = name_part.trim_start_matches("mcp__jarvis__").trim_start_matches("jarvis.");
    let verb = match name {
        "send_message" => "Skickade meddelande",
        "create_task" => "Skapade uppgift",
        "update_task" => "Uppdaterade uppgift",
        "comment_task" => "Kommenterade uppgift",
        _ => return raw.to_string(),
    };
    if detail.is_empty() {
        verb.to_string()
    } else if name == "send_message" {
        if detail.to_lowercase().starts_with("till ") {
            format!("{verb} {detail}")
        } else {
            format!("{verb} till {detail}")
        }
    } else {
        format!("{verb}: {detail}")
    }
}

pub fn logs(app: &mut JarvisApp, ui: &mut egui::Ui, tv: &crate::state::TeamView) {
    let id = tv.id().to_string();
    // One row: who and what on the left, the two rare actions on the right.
    // The tab already says "Logg", so there is no heading.
    ui.horizontal(|ui| {
        let cur = app.ui_for(&id).log_member.clone();
        let (label, color) = match &cur {
            Some(n) => (n.clone(), name_color(n)),
            None => ("Alla agenter".to_string(), pal().ink),
        };
        ui.menu_button(RichText::new(format!("{label} \u{E136}")).size(14.0).color(color), |ui| {
            if ui.selectable_label(cur.is_none(), "Alla agenter").clicked() {
                app.ui_for(&id).log_member = None;
                ui.close();
            }
            for m in &tv.members {
                if ui.selectable_label(cur.as_deref() == Some(&m.name), RichText::new(&m.name).color(name_color(&m.name))).clicked() {
                    app.ui_for(&id).log_member = Some(m.name.clone());
                    ui.close();
                }
            }
        });
        // What to show: one compact menu, so the row never wraps on a narrow panel.
        let u = app.ui_for(&id);
        let on = [u.log_tools, u.log_text, u.log_errors, u.log_thinking].iter().filter(|b| **b).count();
        ui.menu_button(format!("Visa ({on} av 4) \u{E136}"), |ui| {
            let u = app.ui_for(&id);
            ui.checkbox(&mut u.log_tools, "Verktyg");
            ui.checkbox(&mut u.log_text, "Text");
            ui.checkbox(&mut u.log_errors, "Fel");
            ui.checkbox(&mut u.log_thinking, "Tankar");
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add(ghost("Rensa")).clicked() {
                app.dialog = Some(Dialog::Confirm {
                    title: "Rensa loggen?".into(),
                    body: "Loggraderna för teamet tas bort. Chatt och uppgifter påverkas inte.".into(),
                    action: ConfirmAction::ClearLogs(id.clone()),
                });
            }
            if ui.add(ghost("\u{E7EA} Diagnostik")).clicked() {
                app.dialog = Some(Dialog::Diagnostics { team_id: id.clone() });
            }
        });
    });
    ui.add_space(S2);
    ui.separator();
    let u = app.ui_for(&id);
    let (fm, ft, fx, fe, fth) = (u.log_member.clone(), u.log_tools, u.log_text, u.log_errors, u.log_thinking);
    let rows: Vec<&LogEntry> = tv
        .logs
        .iter()
        .filter(|l| fm.as_ref().map(|m| &l.member == m || l.member == "jarvis").unwrap_or(true))
        .filter(|l| match l.kind {
            LogKind::Tool | LogKind::ToolResult => ft,
            LogKind::Text => fx,
            LogKind::Error | LogKind::Stderr => fe,
            LogKind::Thinking => fth,
            LogKind::System => true,
        })
        .collect();
    egui::ScrollArea::vertical().id_salt(("logs", &id)).auto_shrink([false, false]).stick_to_bottom(true).show(ui, |ui| {
        if rows.is_empty() {
            ui.label(small("Inget att visa än. Loggar dyker upp här så fort en agent jobbar."));
        }
        ui.spacing_mut().item_spacing.y = 12.;
        let n = rows.len();
        for (i, l) in rows.into_iter().enumerate() {
            crate::motion::enter(ui, egui::Id::unique(("log", l.id)), n - 1 - i, 6.0, |ui| ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.label(RichText::new(theme::clock(l.created_at)).monospace().size(12.0).color(pal().ink3));
                ui.label(RichText::new(format!("{:<10}", jarvis_core::supervisor::one_line(&l.member, 10))).monospace().size(12.0).color(name_color(&l.member)));
                ui.label(RichText::new(kind_icon(l.kind)).color(kind_color(l.kind)));
                // Errors read in plain Swedish here too; the exact text from the tool is on hover.
                let raw = if l.text.chars().count() > 600 { format!("{}…", l.text.chars().take(600).collect::<String>()) } else { l.text.clone() };
                let text = match l.kind {
                    LogKind::Error => jarvis_core::supervisor::humanize_error(&l.text),
                    LogKind::Tool => tool_log_text(&l.text),
                    _ => raw.clone(),
                };
                let resp = ui.add(egui::Label::new(RichText::new(&text).monospace().size(14.0).color(kind_color(l.kind))).wrap().selectable(true));
                if text != raw {
                    if l.kind == LogKind::Error {
                        resp.on_hover_text(format!("Exakt fel: {raw}"));
                    } else {
                        resp.on_hover_text(format!("Verktygets text: {raw}"));
                    }
                }
            }));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_log_lines_read_as_plain_swedish() {
        assert_eq!(tool_log_text("send_message → engine"), "Skickade meddelande till engine");
        assert_eq!(tool_log_text("send_message: lead"), "Skickade meddelande till lead");
        assert_eq!(tool_log_text("mcp__jarvis__send_message: lead"), "Skickade meddelande till lead");
        assert_eq!(tool_log_text("jarvis.send_message → engine"), "Skickade meddelande till engine");
        assert_eq!(tool_log_text("send_message: till hela teamet"), "Skickade meddelande till hela teamet");
        assert_eq!(tool_log_text("create_task: Fixa bugg"), "Skapade uppgift: Fixa bugg");
        assert_eq!(tool_log_text("update_task → #4"), "Uppdaterade uppgift: #4");
        assert_eq!(tool_log_text("comment_task: Bra jobbat"), "Kommenterade uppgift: Bra jobbat");
        assert_eq!(tool_log_text("send_message"), "Skickade meddelande");
        // Other tools are left as they are.
        assert_eq!(tool_log_text("Skickade meddelande till engine"), "Skickade meddelande till engine");
        assert_eq!(tool_log_text("Bash: cargo test"), "Bash: cargo test");
    }
}
