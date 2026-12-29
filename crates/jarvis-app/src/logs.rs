//! Live logs per agent with filters.

use crate::app::{ConfirmAction, Dialog, JarvisApp};
use crate::language::Words;
use crate::theme::{self, *};
use egui::{Color32, RichText};
use jarvis_core::model::*;

/// Colour only for what needs a look: an error, or a question to the owner.
fn ink(l: &LogEntry) -> Color32 {
    match l.kind {
        LogKind::Error => pal().red,
        LogKind::System if l.text.starts_with("Väntar på ditt OK") => pal().ochre,
        LogKind::Text => pal().ink,
        LogKind::Thinking => pal().ink3,
        _ => pal().ink2,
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
pub(crate) fn log_error(words: Words, raw: &str) -> String {
    let message = jarvis_core::supervisor::humanize_error(raw);
    let known = match message.as_str() {
        "Modellen är överbelastad just nu. Försök igen om en stund." => {
            words.text("The model is overloaded. Try again shortly.")
        }
        "Kvoten tog slut." => words.text("The quota ran out."),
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
        "Kvoten tog slut mitt i arbetet. Anton fortsätter av sig själv när den är tillbaka och kontrollerar först vad som redan är gjort." => {
            words.text("The quota ran out during the work. Anton continues by itself when it is back and first checks what is already done.")
        }
        "Arbetet avbröts. Delar kan redan vara utförda. Vid nytt försök kontrollerar Anton läget först." => {
            return format!("{} {}", words.text("Work was interrupted."), words.text("Some steps may already be complete. Anton checks progress before retrying."));
        }
        other => {
            return match other.strip_prefix("Kvoten tog slut. Anton fortsätter av sig själv ").and_then(|t| t.strip_suffix('.')) {
                Some(time) => words.text("The quota ran out. Anton continues by itself {time}.").replace("{time}", time),
                None => crate::language::tr_text(message),
            };
        }
    };
    known.to_owned()
}

/// Long output is cut, as it is on hover.
fn cut(text: &str) -> String {
    if text.chars().count() > 600 { format!("{}…", text.chars().take(600).collect::<String>()) } else { text.to_owned() }
}

fn shown(words: Words, l: &LogEntry) -> String {
    match l.kind {
        LogKind::Error => log_error(words, &l.text),
        LogKind::Tool => tool_log_text(words, &l.text),
        LogKind::System => cut(&words.message(&l.text)),
        _ => cut(&l.text),
    }
}

/// The height each row had when it was last drawn, by log id, and what it depends on.
#[derive(Clone, Default)]
struct Heights {
    shape: Option<(f32, f32, Words)>,
    rows: std::collections::HashMap<i64, f32>,
}

#[cfg(test)]
thread_local! {
    static LAID_OUT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub fn logs(app: &mut JarvisApp, ui: &mut egui::Ui, tv: &crate::state::TeamView) {
    let id = tv.id().to_string();
    let words = Words::new(&app.prefs.ui_language);
    ui.horizontal(|ui| {
        let cur = app.ui_for(&id).log_member.clone();
        let label = cur.as_deref().unwrap_or(words.text("All agents"));
        ui.menu_button(format!("{label} \u{E136}"), |ui| {
            if ui.selectable_label(cur.is_none(), words.text("All agents")).clicked() {
                app.ui_for(&id).log_member = None;
                ui.close();
            }
            for m in &tv.members {
                if ui.selectable_label(cur.as_deref() == Some(&m.name), m.name.as_str()).clicked() {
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
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if !tv.logs.is_empty() && ui.add(quiet(words.text("Clear log"))).clicked() {
                app.dialog = Some(Dialog::Confirm {
                    title: words.text("Clear the team log?").into(),
                    body: words.text("This deletes the log entries for this team. Chat and tasks stay in place.").into(),
                    action: ConfirmAction::ClearLogs(id.clone()),
                });
            }
        });
    });
    ui.add_space(S2);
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
    let latest = egui::Id::unique(("log-latest", &id));
    let jump = ui.data_mut(|d| d.remove_temp::<bool>(latest)).unwrap_or(false);
    let list = egui::ScrollArea::vertical().id_salt(("logs", &id)).auto_shrink([false, false]).stick_to_bottom(true).show(ui, |ui| {
        if rows.is_empty() {
            ui.label(RichText::new(if tv.logs.is_empty() {
                words.text("Log entries appear when agents start working.")
            } else {
                words.text("No entries match the current filters.")
            }).size(14.0).color(pal().ink2));
        }
        ui.spacing_mut().item_spacing.y = S2;
        let n = rows.len();
        // A row outside the view only takes up the space it had when it was last drawn.
        let heights_id = ui.scope_id().with("heights");
        let mut heights = ui.data_mut(|d| d.remove_temp::<Heights>(heights_id)).unwrap_or_default();
        let shape = Some((ui.available_width(), ui.ctx().pixels_per_point(), words));
        if heights.shape != shape || heights.rows.len() > 2 * tv.logs.len() + 100 {
            heights = Heights { shape, ..Default::default() };
        }
        let view = ui.clip_rect().expand2(egui::vec2(0.0, crate::conv::NEAR)).y_range();
        for (i, l) in rows.into_iter().enumerate() {
            let id = egui::Id::unique(("log", l.id));
            let top = ui.cursor().top();
            let away = heights.rows.get(&l.id).copied().filter(|height| top + height < view.min || top > view.max);
            if let Some(height) = away {
                // It has entered already, and does not do that again when it comes into view.
                crate::motion::appear(ui.ctx(), id, n - 1 - i);
                let (_, space) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::hover());
                // Screen readers reach the whole log.
                space.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, shown(words, l)));
                continue;
            }
            #[cfg(test)]
            LAID_OUT.set(LAID_OUT.get() + 1);
            crate::motion::enter(ui, id, n - 1 - i, 6.0, |ui| ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = S3;
                // One grid of time, sender and text, so the eye can run down each of them.
                let small = |text: String, tone: Color32| RichText::new(text).monospace().size(12.0).line_height(Some(18.0)).color(tone);
                ui.label(small(theme::clock(l.created_at), pal().ink3));
                let who = if l.member == "jarvis" { "Anton" } else { l.member.as_str() };
                let name = ui.label(small(format!("{:<12}", jarvis_core::supervisor::one_line(who, 11)), pal().ink2));
                if who.chars().count() > 11 {
                    name.on_hover_text(who);
                }
                // Keep original provider output available on hover.
                let (raw, text) = (cut(&l.text), shown(words, l));
                let resp = ui.add(egui::Label::new(RichText::new(&text).monospace().size(14.0).line_height(Some(18.0)).color(ink(l))).wrap().selectable(!crate::rtl::has_rtl(&text)));
                if text != raw && l.kind != LogKind::System {
                    if l.kind == LogKind::Error {
                        resp.on_hover_text(format!("{}\n{raw}", words.text("Original error")));
                    } else {
                        resp.on_hover_text(format!("{}\n{raw}", words.text("Tool output")));
                    }
                }
            }));
            heights.rows.insert(l.id, ui.cursor().top() - top - ui.spacing().item_spacing.y);
        }
        ui.data_mut(|d| d.insert_temp(heights_id, heights));
        if jump {
            ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
        }
    });
    // Scrolled up among older entries: one press leads back to the newest.
    let area = list.inner_rect;
    if list.content_size.y - area.height() - list.state.clamped_offset().y > 60.0 {
        let text = format!("\u{E03E}  {}", words.text("Show the latest"));
        let width = ui.painter().layout_no_wrap(text.clone(), medium(14.0), pal().ink).size().x + 28.0;
        let place = egui::Rect::from_center_size(egui::pos2(area.center().x, area.bottom() - 28.0), egui::vec2(width, 34.0));
        if ui.put(place, secondary(&text)).clicked() {
            ui.data_mut(|d| d.insert_temp(latest, true));
            ui.ctx().request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{kittest::Queryable, Harness};
    use std::sync::Arc;

    fn long_log(dir: &std::path::Path, width: f32) -> Harness<'static, (JarvisApp, crate::state::TeamView)> {
        let sup = jarvis_core::supervisor::Supervisor::new(dir.join("jarvis.db"), dir.into(), "fixture".into(), Arc::new(|_| None));
        let app = JarvisApp::headless(&egui::Context::default(), dir.into(), sup).unwrap();
        let entries = (0..600).map(|n| LogEntry {
            id: n + 1, team_id: "team".into(), member: "lead".into(), kind: LogKind::Text, created_at: now_ms(),
            text: format!("Entry {n}{}", " and more to read".repeat(n as usize % 5 * 4)),
        }).collect::<Vec<_>>();
        let team = Team {
            id: "team".into(), name: "Log".into(), description: String::new(), created_at: now_ms(),
            project_path: dir.display().to_string(), permission_mode: PermissionMode::Ask, isolate_plugins: true,
        };
        let view = crate::state::TeamView { team: Some(team), logs: Arc::new(entries), ..Default::default() };
        let mut h = Harness::builder()
            .with_size(egui::vec2(width, 480.0))
            .with_context_setup(crate::theme::install)
            .build_ui_state(|ui, (app, view)| logs(app, ui, view), (app, view));
        h.run_steps(40);
        h
    }

    fn length(h: &Harness<'static, (JarvisApp, crate::state::TeamView)>) -> f32 {
        let top = |label: &str| h.get_by_label(label).rect().top();
        top("Entry 595") - top("Entry 0")
    }

    #[test]
    fn a_long_log_only_lays_out_the_rows_in_view() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = long_log(dir.path(), 900.0);
        LAID_OUT.set(0);
        h.step();
        let drawn = LAID_OUT.get();
        assert!(drawn > 0 && drawn < 100, "laid out {drawn} of 600 rows");
        assert!(h.query_by_label("Entry 0").is_some(), "a screen reader lost the first row");
        let last = h.get_by_label_contains("Entry 599").rect();
        assert!(last.top() > 0.0 && last.bottom() <= 481.0, "the log no longer follows the latest row");
    }

    #[test]
    fn log_rows_keep_their_place_when_they_are_drawn_again() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = long_log(dir.path(), 900.0);
        let before = length(&h);
        h.get_by_label("Entry 300").scroll_to_me();
        h.run_steps(40);
        let row = h.get_by_label("Entry 300").rect();
        assert!(row.top() > 0.0 && row.bottom() < 480.0, "scrolled to the wrong place");
        assert!((length(&h) - before).abs() <= 2.0, "the log changed its length");

        // In a narrow window the rows take more lines.
        h.set_size(egui::vec2(500.0, 480.0));
        h.run_steps(40);
        let other = tempfile::tempdir().unwrap();
        let fresh = length(&long_log(other.path(), 500.0));
        assert!(fresh > before + 100.0);
        assert!((length(&h) - fresh).abs() <= 2.0, "rows kept the height they had in the wide window");
    }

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
        let waiting = log_error(en, "usage limit reached | resumes 1798000000000");
        assert!(waiting.starts_with("The quota ran out. Anton continues by itself ") && waiting.contains(':'), "{waiting}");
    }
}
