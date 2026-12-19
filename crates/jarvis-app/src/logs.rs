//! Live logs per agent with filters.

use crate::app::{ConfirmAction, Dialog, JarvisApp};
use crate::language::Words;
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

/// Localize known tool names and preserve user-provided details.
fn tool_log_text(words: Words, raw: &str) -> String {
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
        "send_message" => words.text("Sent a message"),
        "create_task" => words.text("Created task"),
        "update_task" => words.text("Updated task"),
        "comment_task" => words.text("Commented on task"),
        _ => return raw.to_string(),
    };
    if detail.is_empty() {
        verb.to_string()
    } else if name == "send_message" {
        // Older entries may already include the Swedish preposition.
        let recipient = detail.split_once(' ')
            .filter(|(prefix, _)| prefix.eq_ignore_ascii_case("till"))
            .map_or(detail, |(_, recipient)| recipient);
        words.text("Sent a message to {recipient}").replace("{recipient}", recipient)
    } else {
        format!("{verb}: {detail}")
    }
}

/// Keep error classification in the supervisor. Unrecognized provider text
/// passes through, and the original detail is still available on hover.
fn log_error(words: Words, raw: &str) -> String {
    let message = jarvis_core::supervisor::humanize_error(raw);
    let known = match message.as_str() {
        "Modellen är överbelastad just nu. Försök igen om en stund." => {
            words.text("The model is overloaded. Try again shortly.")
        }
        "Kontot har nått sin gräns. Anton byter konto om du har fler." => {
            words.text("The account has reached its limit. Anton switches to another account if one is available.")
        }
        "Inte inloggad. Logga in under Inställningar, Konton." => {
            return words.text("Sign in under {settings} → {accounts}.")
                .replace("{settings}", words.text("Settings"))
                .replace("{accounts}", words.text("Accounts"));
        }
        "Hittar inte programmet. Installera det under Inställningar, Tjänster." => {
            return words.text("App not found. See {settings} → {providers} for installation instructions.")
                .replace("{settings}", words.text("Settings"))
                .replace("{providers}", words.text("Providers"));
        }
        "Tog för lång tid och avbröts." => words.text("The request timed out."),
        "Ingen kontakt med tjänsten. Kolla nätverket." => words.text("Could not reach the service. Check your connection."),
        "Kvoten tog slut. Delar kan redan vara utförda. Vid nytt försök kontrollerar Anton läget först."
        | "Arbetet avbröts. Delar kan redan vara utförda. Vid nytt försök kontrollerar Anton läget först." => {
            let cause = if message.starts_with("Kvoten tog slut.") {
                words.text("The quota ran out.")
            } else {
                words.text("Work was interrupted.")
            };
            return format!("{cause} {}", words.text("Some steps may already be complete. Anton checks progress before retrying."));
        }
        _ => return message,
    };
    known.to_owned()
}

pub fn logs(app: &mut JarvisApp, ui: &mut egui::Ui, tv: &crate::state::TeamView) {
    let id = tv.id().to_string();
    let words = Words::new(&app.prefs.ui_language);
    ui.horizontal_wrapped(|ui| {
        let cur = app.ui_for(&id).log_member.clone();
        let (label, color) = match &cur {
            Some(n) => (n.clone(), name_color(n)),
            None => (words.text("All agents").to_string(), pal().ink),
        };
        ui.menu_button(RichText::new(format!("{label} \u{E136}")).size(14.0).color(color), |ui| {
            if ui.selectable_label(cur.is_none(), words.text("All agents")).clicked() {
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
        let u = app.ui_for(&id);
        let filters = [u.log_tools, u.log_text, u.log_errors, u.log_thinking];
        let on = filters.iter().filter(|b| **b).count();
        let show = words.text("Show ({count} of {total})")
            .replace("{count}", &on.to_string())
            .replace("{total}", &filters.len().to_string());
        ui.menu_button(format!("{show} \u{E136}"), |ui| {
            let u = app.ui_for(&id);
            ui.checkbox(&mut u.log_tools, words.text("Tools"));
            ui.checkbox(&mut u.log_text, words.text("Text"));
            ui.checkbox(&mut u.log_errors, words.text("Errors"));
            ui.checkbox(&mut u.log_thinking, words.text("Thinking"));
        });
        if ui.add(ghost(&format!("\u{E7EA} {}", words.text("Diagnostics")))).clicked() {
            app.dialog = Some(Dialog::Diagnostics { team_id: id.clone() });
        }
        if ui.add(ghost(words.text("Clear log"))).clicked() {
            app.dialog = Some(Dialog::Confirm {
                title: words.text("Clear the team log?").into(),
                body: words.text("This deletes the log entries for this team. Chat and tasks stay in place.").into(),
                action: ConfirmAction::ClearLogs(id.clone()),
            });
        }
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
            ui.label(small(if tv.logs.is_empty() {
                words.text("Log entries appear when agents start working.")
            } else {
                words.text("No entries match the current filters.")
            }));
        }
        ui.spacing_mut().item_spacing.y = 12.;
        let n = rows.len();
        for (i, l) in rows.into_iter().enumerate() {
            crate::motion::enter(ui, egui::Id::unique(("log", l.id)), n - 1 - i, 6.0, |ui| ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.label(RichText::new(theme::clock(l.created_at)).monospace().size(12.0).color(pal().ink3));
                ui.label(RichText::new(format!("{:<10}", jarvis_core::supervisor::one_line(&l.member, 10))).monospace().size(12.0).color(name_color(&l.member)));
                ui.label(RichText::new(kind_icon(l.kind)).color(kind_color(l.kind)));
                // Keep original provider output available on hover.
                let raw = if l.text.chars().count() > 600 { format!("{}…", l.text.chars().take(600).collect::<String>()) } else { l.text.clone() };
                let text = match l.kind {
                    LogKind::Error => log_error(words, &l.text),
                    LogKind::Tool => tool_log_text(words, &l.text),
                    _ => raw.clone(),
                };
                let resp = ui.add(egui::Label::new(RichText::new(&text).monospace().size(14.0).color(kind_color(l.kind))).wrap().selectable(true));
                if text != raw {
                    if l.kind == LogKind::Error {
                        resp.on_hover_text(format!("{}\n{raw}", words.text("Original error")));
                    } else {
                        resp.on_hover_text(format!("{}\n{raw}", words.text("Tool output")));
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
        let words = Words::new("sv");
        assert_eq!(tool_log_text(words, "send_message → engine"), "Skickade meddelande till engine");
        assert_eq!(tool_log_text(words, "send_message: lead"), "Skickade meddelande till lead");
        assert_eq!(tool_log_text(words, "mcp__jarvis__send_message: lead"), "Skickade meddelande till lead");
        assert_eq!(tool_log_text(words, "jarvis.send_message → engine"), "Skickade meddelande till engine");
        assert_eq!(tool_log_text(words, "send_message: till hela teamet"), "Skickade meddelande till hela teamet");
        assert_eq!(tool_log_text(words, "create_task: Fixa bugg"), "Skapade uppgift: Fixa bugg");
        assert_eq!(tool_log_text(words, "update_task → #4"), "Uppdaterade uppgift: #4");
        assert_eq!(tool_log_text(words, "comment_task: Bra jobbat"), "Kommenterade uppgift: Bra jobbat");
        assert_eq!(tool_log_text(words, "send_message"), "Skickade meddelande");
        // Other tools are left as they are.
        assert_eq!(tool_log_text(words, "Skickade meddelande till engine"), "Skickade meddelande till engine");
        assert_eq!(tool_log_text(words, "Bash: cargo test"), "Bash: cargo test");
    }

    #[test]
    fn tool_details_and_provider_errors_follow_the_language() {
        let en = Words::new("en");
        let ja = Words::new("ja");
        assert_eq!(tool_log_text(en, "send_message: till engine"), "Sent a message to engine");
        assert_eq!(tool_log_text(ja, "send_message → QA"), "QA にメッセージを送信しました");
        assert_eq!(tool_log_text(en, "update_task: Fix {task}"), "Updated task: Fix {task}");
        assert_eq!(tool_log_text(ja, "External: {raw}"), "External: {raw}");
        assert_eq!(log_error(en, "connection timed out"), "The request timed out.");
        assert_eq!(log_error(en, "unauthorized"), "Sign in under Settings → Accounts.");
        assert_eq!(log_error(en, "custom error"), "custom error");
    }
}
