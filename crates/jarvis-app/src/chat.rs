//! A team's conversation: the owner talks with the lead, with a quiet "Vad teamet gör nu"
//! list above it. The group and per-agent chats stay tucked behind a toggle, read-only.

use crate::app::JarvisApp;
use crate::theme::{self, *};
use egui::{vec2, CornerRadius, RichText, Sense, Stroke};
use jarvis_core::model::*;

pub fn chat(app: &mut JarvisApp, ui: &mut egui::Ui, tv: &crate::state::TeamView) {
    let id = tv.id().to_string();
    let lead = tv.lead().map(|m| m.name.clone()).unwrap_or_else(|| "lead".into());
    let lead = lead.as_str();
    let mut conv = app.ui_for(&id).conversation.clone();
    if conv.is_empty() {
        conv = lead.to_string();
        app.ui_for(&id).conversation = conv.clone();
    }
    let is_lead = conv == lead;
    let show_others = app.ui_for(&id).show_other_chats || !is_lead;
    let key = format!("team-{id}");

    crate::conv::column(ui, |ui| {
        ui.add_space(S3);
        // What every agent is doing right now, in plain words, above the conversation.
        // When the window is low the strip folds into one line, so the talk keeps its room.
        let fold_id = egui::Id::unique(("strip-open", &id));
        if ui.available_height() < 560.0 && tv.members.len() > 1 {
            let open = ui.data(|d| d.get_temp::<bool>(fold_id).unwrap_or(false));
            let first_err = tv.launched.then(|| tv.members.iter().find(|m| tv.rt(&m.id).status == RunStatus::Error)).flatten();
            ui.horizontal(|ui| {
                ui.label(RichText::new(strip_summary(tv)).size(14.0).color(pal().ink2));
                if let Some(m) = first_err {
                    if !open && ui.add(secondary("\u{E036} Försök igen").min_size(vec2(0.0, 28.0))).on_hover_text(format!("Starta om {}", m.name)).clicked() {
                        let r = app.sup.resume(&m.id);
                        app.act(r);
                    }
                }
                if ui.add(ghost(if open { "Dölj" } else { "Visa alla" })).clicked() {
                    ui.data_mut(|d| d.insert_temp(fold_id, !open));
                }
            });
            if open {
                ui.add_space(S1);
                activity_strip(app, ui, tv);
            }
        } else {
            activity_strip(app, ui, tv);
        }
        ui.add_space(S2);

        // Lead by default; the group and direct chats are there for the curious, behind a toggle.
        ui.horizontal(|ui| {
            let heading = if is_lead {
                "Samtal med leaden".to_string()
            } else if conv == EVERYONE {
                "Gruppchatten (bara läsning)".to_string()
            } else {
                format!("{conv}s meddelanden (bara läsning)")
            };
            ui.label(RichText::new(heading).font(medium(14.0)).color(pal().ink2));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !is_lead {
                    if ui.add(secondary("Tillbaka till Lead")).clicked() {
                        let st = app.ui_for(&id);
                        st.conversation = lead.to_string();
                        st.show_other_chats = false;
                        conv = lead.to_string();
                    }
                } else {
                    let label = if show_others { "Dölj andra chattar" } else { "Visa andra chattar" };
                    if ui.add(ghost(label)).clicked() {
                        let st = app.ui_for(&id);
                        st.show_other_chats = !st.show_other_chats;
                    }
                }
            });
        });
        if show_others {
            ui.add_space(S1);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                let mut tabs = vec![(lead.to_string(), "Lead".to_string()), (EVERYONE.to_string(), "# Grupp".to_string())];
                tabs.extend(tv.members.iter().filter(|m| m.name != lead).map(|m| (m.name.clone(), format!("@{}", m.name))));
                for (k, label) in tabs {
                    let unread = tv.messages.iter().rev().take(30).filter(|m| show_in_chat(m, &k, lead) && m.from != USER && now_ms() - m.created_at < 20_000).count();
                    let text = if unread > 0 && k != conv { format!("{label} ({unread})") } else { label };
                    if chip(ui, conv == k, &text).clicked() {
                        app.reading.latest();
                        app.ui_for(&id).conversation = k.clone();
                        conv = k;
                    }
                }
            });
        }
        ui.add_space(S1);
        let p = ui.painter();
        let y = ui.cursor().top();
        p.hline(ui.max_rect().x_range(), y, Stroke::new(1.0, pal().rule));

        let words = crate::language::Words::new(&app.prefs.ui_language);
        let history = crate::conv::history_page(app, ui, &id);
        let list_h = (ui.available_height() - crate::conv::reserved(ui, &key)).max(80.0);
        let msgs: Vec<&Message> = history.as_ref().unwrap_or(&tv.messages).iter().filter(|m| show_in_chat(m, &conv, lead)).collect();
        let mut reply_visible = false;
        egui::ScrollArea::vertical()
            .wheel_scroll_multiplier(egui::vec2(1.,2.15))
            .id_salt(("chat", &id, &conv, app.reading.generation))
            .max_height(list_h)
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                if msgs.is_empty() {
                    ui.add_space(S5);
                    let (empty_title, hint) = if conv == lead {
                        ("Skriv ditt första meddelande", "Leaden tar emot det, delar upp arbetet och svarar här. Agenternas interna prat syns inte här.")
                    } else if conv == EVERYONE {
                        ("Gruppchatten är tom", "Här syns agenternas meddelanden till varandra. Du skriver alltid till leaden.")
                    } else {
                        ("Inga meddelanden än", "Här syns agentens direktmeddelanden. Du skriver alltid till leaden.")
                    };
                    ui.label(theme::title(empty_title));
                    ui.add_space(S1);
                    ui.label(RichText::new(hint).size(14.0).color(pal().ink2));
                }
                reply_visible = crate::conv::transcript(ui, &msgs, "Lead", &key, words);
                if let Some(label) = thinking_label(tv, &conv).filter(|_| history.is_none()) {
                    ui.add_space(S2);
                    ui.horizontal(|ui| crate::fx::thinking(ui, pal().ink2, &label));
                }
                ui.add_space(S3);
            });

        if history.is_none() && reply_visible && app.dialog.is_none() && app.welcome.is_none() && crate::services::foreground(ui.ctx()) {
            if conv == lead { app.mark_read(&id); }
        }
        // The owner always writes to the lead.
        crate::conv::reserve(ui, &key, |ui| {
            ui.add_space(S2);
            if !tv.launched {
                ui.label(RichText::new("Teamet är avstängt. Det du skriver väntar tills du startar det.").size(14.0).color(pal().ochre));
                ui.add_space(S1);
            }
            let voice = app.prefs.voice_input;
            let mut draft = std::mem::take(&mut app.ui_for(&id).draft);
            if let Some(sent) = crate::conv::composer(app, ui, &key, &mut draft, words.text("Write a message"), Some(words.text("Lead")), voice, Some(id.as_str())) {
                if app.submit_composer(ui.ctx(), &key, &draft, sent, Some((&id, lead))) {
                    app.reading.latest();
                    crate::conv::clear(app, ui, &key, &mut draft);
                    app.ui_for(&id).conversation = lead.to_string();
                }
            }
            app.ui_for(&id).draft = draft;
            ui.add_space(S3);
        });
    });
}

/// A small selectable word, for the tucked-away chats.
fn chip(ui: &mut egui::Ui, on: bool, text: &str) -> egui::Response {
    let font = egui::FontId::proportional(14.0);
    let g = ui.painter().layout_no_wrap(text.to_string(), font, pal().ink);
    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 20.0, 30.0), Sense::click());
    theme::accessible(ui, &resp, egui::Role::Tab, text, r, R_SM);
    let h = crate::motion::hover(ui.ctx(), resp.id, resp.hovered());
    let p = ui.painter();
    let fill = if on { pal().sunken } else { theme::alpha(pal().sunken, 0.7 * h) };
    p.rect_filled(r, CornerRadius::same(R_SM), fill);
    let ink = if on { pal().ink } else { pal().ink2 };
    p.galley(r.center() - g.size() / 2.0, g, ink);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, on, text));
    resp
}

/// Who to show as thinking under this conversation: the agent of a direct chat while it
/// runs a turn, or the lead in the group chat. `None` when nobody is working on a reply.
fn thinker(tv: &crate::state::TeamView, conv: &str) -> Option<String> {
    let m = if conv == EVERYONE { tv.lead()? } else { tv.members.iter().find(|m| m.name == conv)? };
    tv.rt(&m.id).status.is_busy().then(|| if m.is_lead { "Lead".to_string() } else { m.name.clone() })
}

/// Thinking-dots label under this conversation. A running quick answer shows "Lead svarar…".
fn thinking_label(tv: &crate::state::TeamView, conv: &str) -> Option<String> {
    let lead = tv.lead().map(|m| m.name.as_str()).unwrap_or("lead");
    if tv.quick_answering && (conv == lead || conv == EVERYONE) {
        return Some("Lead svarar…".into());
    }
    thinker(tv, conv).map(|who| format!("{who} tänker…"))
}

const MAX_STRIP_ROWS: usize = 5;

/// The folded strip: how many agents are in each state, in words, worst news first.
pub fn strip_summary(tv: &crate::state::TeamView) -> String {
    let mut n = [0usize; 4];
    for m in &tv.members {
        let st = if tv.launched { tv.rt(&m.id).status } else { RunStatus::Offline };
        match st {
            RunStatus::Error => n[0] += 1,
            RunStatus::NeedsApproval => n[1] += 1,
            RunStatus::Starting | RunStatus::Working => n[2] += 1,
            _ => n[3] += 1,
        }
    }
    let parts: Vec<String> = [(n[0], "med fel"), (n[1], "väntar på ditt OK"), (n[2], "jobbar"), (n[3], if tv.launched { "redo" } else { "avstängda" })]
        .iter()
        .filter(|(k, _)| *k > 0)
        .map(|(k, w)| format!("{k} {w}"))
        .collect();
    format!("Vad teamet gör nu: {}", parts.join(" · "))
}

/// Compact "Vad teamet gör nu" strip: up to 5 rows with status dot, name, plain Swedish
/// activity, and inline recovery when an agent stopped, plus "+N till" for larger teams.
fn activity_strip(app: &mut JarvisApp, ui: &mut egui::Ui, tv: &crate::state::TeamView) {
    ui.label(RichText::new("Vad teamet gör nu").font(medium(12.0)).color(pal().ink2));
    ui.add_space(S1);
    ui.spacing_mut().item_spacing.y = 2.0;
    for m in tv.members.iter().take(MAX_STRIP_ROWS) {
        let rt = tv.rt(&m.id);
        let status = if tv.launched { rt.status } else { RunStatus::Offline };
        let text = agent_now_text(m, status, &rt, &tv.tasks);
        let hover = match active_task_title(&tv.tasks, &m.name) {
            Some(t) if t != text => format!("{}: {}\nUppgift: {}", m.name, text, t),
            _ => format!("{}: {}", m.name, text),
        };
        let needs_btn = tv.launched && matches!(status, RunStatus::Error | RunStatus::Paused);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let row_h = if needs_btn { 28.0 } else { 18.0 };
            let (dot, _) = ui.allocate_exact_size(vec2(8.0, row_h), Sense::hover());
            ui.painter().circle_filled(dot.center(), 3.5, status_color(status));
            // Names line up in one column so the eye can run down the activities.
            let (nr, _) = ui.allocate_exact_size(vec2(112.0, row_h), Sense::hover());
            let name = crate::home::trim_to(ui.painter(), &m.name, 108.0, medium(14.0));
            ui.painter().text(nr.left_center(), egui::Align2::LEFT_CENTER, name, medium(14.0), pal().ink);
            let act_color = match status {
                RunStatus::Error => pal().red,
                RunStatus::NeedsApproval => pal().ochre,
                RunStatus::Idle | RunStatus::Offline => pal().ink3,
                _ => pal().ink2,
            };
            if needs_btn {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let lbl = if status == RunStatus::Error { "\u{E036} Försök igen" } else { "\u{E3D0} Fortsätt" };
                    if ui.add(secondary(lbl).min_size(vec2(0.0, 28.0))).clicked() {
                        let r = app.sup.resume(&m.id);
                        app.act(r);
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(&text).size(14.0).color(act_color)).truncate()).on_hover_text(&hover);
                    });
                });
            } else {
                ui.add(egui::Label::new(RichText::new(&text).size(14.0).color(act_color)).truncate()).on_hover_text(&hover);
            }
        });
    }
    if tv.members.len() > MAX_STRIP_ROWS {
        let extra = tv.members.len() - MAX_STRIP_ROWS;
        let rest: Vec<String> = tv
            .members
            .iter()
            .skip(MAX_STRIP_ROWS)
            .map(|m| {
                let rt = tv.rt(&m.id);
                let status = if tv.launched { rt.status } else { RunStatus::Offline };
                format!("{}: {}", m.name, agent_now_text(m, status, &rt, &tv.tasks))
            })
            .collect();
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            ui.label(RichText::new(format!("+{extra} till")).size(12.0).color(pal().ink3)).on_hover_text(rest.join("\n"));
        });
    }
}

/// Filters messages for the chosen conversation.
/// In the lead chat, show only messages between the owner and the lead (including the `"lead"`
/// alias used by the phone app), plus any message to `user`. Agent-to-agent traffic is hidden.
pub fn show_in_chat(m: &Message, conv: &str, lead: &str) -> bool {
    if conv == lead {
        (m.from == USER && (m.to == lead || m.to == "lead")) || m.to == USER
    } else if conv == EVERYONE {
        m.conversation() == EVERYONE
    } else {
        m.conversation() == conv
    }
}

fn active_task_title<'a>(tasks: &'a [Task], member_name: &str) -> Option<&'a str> {
    tasks
        .iter()
        .find(|t| t.status == TaskStatus::InProgress && t.assignee.as_deref() == Some(member_name) && !t.title.trim().is_empty())
        .map(|t| t.title.trim())
}

fn is_generic_activity(s: &str) -> bool {
    matches!(s, "" | "Jobbar" | "Jobbar…" | "Startar" | "Startar…" | "Redo")
}

/// Plain Swedish one-line status for one agent in the "Vad teamet gör nu" strip.
pub fn agent_now_text(member: &Member, status: RunStatus, rt: &MemberRuntime, tasks: &[Task]) -> String {
    let act = rt.activity.trim();
    match status {
        RunStatus::Offline => "Avstängd".into(),
        RunStatus::Idle => "Väntar".into(),
        RunStatus::Paused => "Pausad".into(),
        RunStatus::NeedsApproval => {
            if !act.is_empty() {
                act.to_string()
            } else {
                "Väntar på ditt OK".into()
            }
        }
        RunStatus::Error => {
            if let Some(err) = rt.last_error.as_deref().filter(|e| !e.trim().is_empty()) {
                jarvis_core::supervisor::humanize_error(err)
            } else if !act.is_empty() {
                act.to_string()
            } else {
                "Fel".into()
            }
        }
        RunStatus::Working | RunStatus::Starting => {
            if !is_generic_activity(act) {
                act.to_string()
            } else if let Some(title) = active_task_title(tasks, &member.name) {
                title.to_string()
            } else if !act.is_empty() {
                act.to_string()
            } else if status == RunStatus::Starting {
                "Startar…".into()
            } else {
                "Jobbar…".into()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::TeamView;

    #[test]
    fn the_chat_shows_who_is_thinking() {
        let team = Team { id: "t".into(), name: "t".into(), description: String::new(), project_path: "K:/x".into(), permission_mode: Default::default(), isolate_plugins: true, created_at: 0 };
        let lead = Member::new(&team.id, "lead", true);
        let dev = Member::new(&team.id, "developer", false);
        let busy = MemberRuntime { status: RunStatus::Working, ..Default::default() };
        let mut tv = TeamView { members: vec![lead.clone(), dev.clone()], team: Some(team), ..Default::default() };
        assert_eq!(thinker(&tv, EVERYONE), None, "nobody works, nobody thinks");
        tv.runtime.insert(lead.id.clone(), busy.clone());
        assert_eq!(thinker(&tv, EVERYONE).as_deref(), Some("Lead"));
        assert_eq!(thinker(&tv, "lead").as_deref(), Some("Lead"));
        assert_eq!(thinker(&tv, "developer"), None, "a quiet agent's chat stays calm");
        tv.runtime.insert(dev.id.clone(), busy);
        assert_eq!(thinker(&tv, "developer").as_deref(), Some("developer"));
        assert_eq!(thinking_label(&tv, "lead").as_deref(), Some("Lead tänker…"));
        tv.quick_answering = true;
        assert_eq!(thinking_label(&tv, "lead").as_deref(), Some("Lead svarar…"));
        assert_eq!(thinking_label(&tv, "developer").as_deref(), Some("developer tänker…"));
    }

    fn msg(from: &str, to: &str) -> Message {
        Message { id: "m".into(), team_id: "t".into(), from: from.into(), to: to.into(), text: "hej".into(), created_at: 0 }
    }

    #[test]
    fn lead_chat_hides_agent_to_agent_traffic() {
        assert!(show_in_chat(&msg(USER, "lead"), "lead", "lead"));
        assert!(show_in_chat(&msg("lead", USER), "lead", "lead"));
        assert!(show_in_chat(&msg("engine", USER), "lead", "lead"), "any message addressed to user appears");
        assert!(!show_in_chat(&msg("lead", "engine"), "lead", "lead"));
        assert!(!show_in_chat(&msg("engine", "lead"), "lead", "lead"));
        assert!(!show_in_chat(&msg("engine", "reviewer"), "lead", "lead"));
        assert!(!show_in_chat(&msg("lead", EVERYONE), "lead", "lead"));

        // Phone app sends to:"lead" literally; still shown when the team's lead has a custom name.
        assert!(show_in_chat(&msg(USER, "lead"), "boss", "boss"));
        assert!(show_in_chat(&msg(USER, "boss"), "boss", "boss"));
        assert!(!show_in_chat(&msg("boss", "engine"), "boss", "boss"));

        // Agent-to-agent messages remain visible in the tucked-away group view.
        assert!(show_in_chat(&msg("lead", "engine"), EVERYONE, "lead"));
        assert!(show_in_chat(&msg("engine", "reviewer"), EVERYONE, "lead"));
    }

    #[test]
    fn agent_now_text_uses_activity_task_or_vantar() {
        let eng = Member::new("t", "engine", false);
        let task = Task {
            id: "tk".into(),
            team_id: "t".into(),
            number: 1,
            title: "Frame pacing at 144 Hz".into(),
            description: String::new(),
            status: TaskStatus::InProgress,
            assignee: Some("engine".into()),
            created_by: "lead".into(),
            created_at: 0,
            updated_at: 0,
            checkout_by: None,
            checkout_at: None,
        };
        let mut rt = MemberRuntime { member_id: eng.id.clone(), status: RunStatus::Working, activity: "Redigerar frame.rs".into(), ..Default::default() };
        assert_eq!(agent_now_text(&eng, RunStatus::Working, &rt, &[task.clone()]), "Redigerar frame.rs");

        // Empty or generic activity falls back to the in_progress task title.
        rt.activity.clear();
        assert_eq!(agent_now_text(&eng, RunStatus::Working, &rt, &[task.clone()]), "Frame pacing at 144 Hz");
        rt.activity = "Jobbar…".into();
        assert_eq!(agent_now_text(&eng, RunStatus::Working, &rt, &[task.clone()]), "Frame pacing at 144 Hz");

        // Idle always reads "Väntar", even if runtime still has an old activity label.
        rt.activity = "Redo".into();
        assert_eq!(agent_now_text(&eng, RunStatus::Idle, &rt, &[task.clone()]), "Väntar");
        assert_eq!(agent_now_text(&eng, RunStatus::Offline, &rt, &[task.clone()]), "Avstängd");
        rt.activity.clear();
        assert_eq!(agent_now_text(&eng, RunStatus::NeedsApproval, &rt, &[task]), "Väntar på ditt OK");
    }
}
