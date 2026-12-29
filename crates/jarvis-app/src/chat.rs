//! A team's conversation: the owner talks with the lead, with a quiet "Vad teamet gör nu"
//! list above it. The group and per-agent chats stay tucked behind a toggle, read-only.

use crate::app::JarvisApp;
use crate::scene::{self, Scene};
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
    let words = crate::language::Words::new(&app.prefs.ui_language);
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
            let first_err = tv.members.iter().find(|m| tv.rt(&m.id).status == RunStatus::Error);
            ui.horizontal(|ui| ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                crate::prefs_ui::in_order(ui, fold_id.with("actions"), |ui| {
                    if let Some(m) = first_err {
                        if !open && ui.add(secondary(&format!("\u{E036} {}", words.text("Try again"))).min_size(vec2(0.0, 28.0))).on_hover_text(words.text("Restart {name}").replace("{name}", &m.name)).clicked() {
                            app.resume_member(&m.id);
                        }
                    }
                    if ui.add(ghost(words.text(if open { "Hide" } else { "Show all" }))).clicked() {
                        ui.data_mut(|d| d.insert_temp(fold_id, !open));
                    }
                });
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let all = strip_summary(tv, words);
                    let wide = ui.painter().layout_no_wrap(all.clone(), egui::FontId::proportional(14.0), pal().ink2).size().x;
                    // The states matter more than the words before them.
                    let shown = all.split_once(": ").filter(|_| wide > ui.available_width()).map_or(all.as_str(), |(_, states)| states);
                    ui.add(egui::Label::new(RichText::new(shown).size(14.0).color(pal().ink2)).truncate()).on_hover_text(&all);
                });
            }));
            if open {
                ui.add_space(S1);
                ui.scope(|ui| activity_strip(app, ui, tv));
            }
        } else {
            ui.scope(|ui| activity_strip(app, ui, tv));
        }
        ui.add_space(S2);

        // Lead by default; the group and direct chats are there for the curious, behind a toggle.
        ui.horizontal(|ui| {
            let heading = if is_lead {
                words.text("Conversation with the lead").to_string()
            } else if conv == EVERYONE {
                words.text("Group chat (read only)").to_string()
            } else {
                words.text("Messages for {name} (read only)").replace("{name}", &conv)
            };
            ui.label(RichText::new(heading).font(medium(14.0)).color(pal().ink2));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                crate::memory_map::button(app, ui, &id, Some(&conv));
                if !is_lead {
                    if ui.add(secondary(words.text("Back to Lead"))).clicked() {
                        app.reading.latest();
                        let st = app.ui_for(&id);
                        st.conversation = lead.to_string();
                        st.show_other_chats = false;
                        conv = lead.to_string();
                    }
                } else {
                    let label = words.text(if show_others { "Hide other chats" } else { "Show other chats" });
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

        let history = crate::conv::history_page(app, ui, &id);
        let list_h = (ui.available_height() - crate::conv::reserved(ui, &key)).max(80.0);
        let loaded = history.as_ref().unwrap_or(&tv.messages);
        // Only the talk with the owner can be read back further than what is loaded.
        let older = if conv == lead { app.reading.older(tv, loaded) } else { Default::default() };
        crate::conv::offer_older(ui.ctx(), conv == lead && app.reading.more());
        let mut msgs: Vec<&Message> = older.iter().chain(loaded.iter().filter(|m| show_in_chat(m, &conv, lead))).collect();
        let answers = crate::stream::Answers::of(&app.sup, tv);
        if history.is_none() { answers.join(ui, &mut msgs, |m| show_in_chat(m, &conv, lead)); }
        let mut reply_visible = false;
        let scroll = egui::ScrollArea::vertical()
            .max_height(list_h)
            .auto_shrink([false, false])
            .stick_to_bottom(true);
        crate::conv::transcript_scroll(
            ui, ("chat", &id, &conv, app.reading.generation), scroll, |ui| {
                if msgs.is_empty() {
                    ui.add_space(S5);
                    let hint = if conv == lead {
                        words.text("Write what you want done. The lead splits up the work and replies here.")
                    } else if conv == EVERYONE {
                        words.sv("Här syns agenternas meddelanden till varandra. Du skriver alltid till leaden.")
                    } else {
                        words.sv("Här syns agentens direktmeddelanden. Du skriver alltid till leaden.")
                    };
                    ui.vertical_centered(|ui| ui.label(RichText::new(hint).size(14.0).color(pal().ink2)));
                }
                reply_visible = crate::conv::transcript(ui, &msgs, "Lead", &key, words, &Default::default());
                let live = history.is_none() && conv == lead && !tv.quick_answering;
                if let Some(under) = crate::live::Under::of(tv, None, now_ms()).filter(|_| live) {
                    under.writing(|who| answers.writing(who)).show(ui, words, words.text("Lead"), &key);
                } else if let Some(label) = thinking_label(tv, &conv, words).filter(|_| history.is_none()) {
                    let from = if conv == EVERYONE { lead } else { conv.as_str() };
                    let label = thinker(tv, &conv).filter(|_| conv != lead && !tv.quick_answering && answers.writing(from).is_some())
                        .map_or(label, |who| words.text("{name} is writing…").replace("{name}", &who));
                    ui.add_space(S2);
                    let silence = tv.members.iter().find(|m| m.name == from && !tv.quick_answering && answers.writing(from).is_none())
                        .and_then(|m| tv.silence(m, now_ms(), words));
                    let still = silence.is_some();
                    let label = silence.map_or(label.clone(), |note| format!("{label} · {note}"));
                    ui.horizontal(|ui| crate::fx::thinking(ui, pal().ink2, &label, still));
                }
                ui.add_space(S3);
            },
        );

        if crate::conv::take_older(ui.ctx()) { app.reading.ask(); }
        if history.is_none() && reply_visible && app.dialog.is_none() && app.welcome.is_none() && crate::services::foreground(ui.ctx()) {
            if conv == lead { app.mark_read(&id); }
        }
        // The owner always writes to the lead.
        crate::conv::reserve(ui, &key, |ui| {
            ui.add_space(S2);
            if !tv.launched {
                ui.label(RichText::new(words.sv("Teamet är avstängt. Det du skriver väntar tills du startar det.")).size(14.0).color(pal().ink2));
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
    let font = if on { medium(14.0) } else { egui::FontId::proportional(14.0) };
    let g = ui.painter().layout_no_wrap(text.to_string(), font, pal().ink);
    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 20.0, 30.0), Sense::click());
    theme::accessible(ui, &resp, egui::Role::Tab, text, r, R_SM);
    let h = crate::motion::hover(ui.ctx(), resp.id, resp.hovered());
    let p = ui.painter();
    let fill = if on { theme::chosen() } else { theme::alpha(pal().sunken, 0.7 * h) };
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
fn thinking_label(tv: &crate::state::TeamView, conv: &str, words: crate::language::Words) -> Option<String> {
    let lead = tv.lead().map(|m| m.name.as_str()).unwrap_or("lead");
    if tv.quick_answering && (conv == lead || conv == EVERYONE) {
        return Some(words.text("Lead is replying…").into());
    }
    thinker(tv, conv).map(|who| words.text("{name} is thinking…").replace("{name}", &who))
}

const MAX_STRIP_ROWS: usize = 5;

/// The folded strip: how many agents are in each state, in words, worst news first.
pub fn strip_summary(tv: &crate::state::TeamView, words: crate::language::Words) -> String {
    let mut n = [0usize; 4];
    for m in &tv.members {
        match tv.status_of(m) {
            RunStatus::Error => n[0] += 1,
            RunStatus::NeedsApproval => n[1] += 1,
            RunStatus::Starting | RunStatus::Working => n[2] += 1,
            _ => n[3] += 1,
        }
    }
    let rest = if tv.launched { RunStatus::Idle } else { RunStatus::Offline };
    let parts: Vec<String> = [(n[0], RunStatus::Error), (n[1], RunStatus::NeedsApproval), (n[2], RunStatus::Working), (n[3], rest)]
        .iter()
        .filter(|(k, _)| *k > 0)
        .map(|(k, status)| format!("{}: {k}", words.sv(status.label())))
        .collect();
    format!("{}: {}", words.text("What the team is doing now"), parts.join(" · "))
}

/// Compact "Vad teamet gör nu" strip: up to 5 rows with status dot, name, plain Swedish
/// activity, and inline recovery when an agent stopped, plus "+N till" for larger teams.
fn activity_strip(app: &mut JarvisApp, ui: &mut egui::Ui, tv: &crate::state::TeamView) {
    let words = crate::language::Words::new(&app.prefs.ui_language);
    ui.label(RichText::new(words.text("What the team is doing now")).font(medium(12.0)).color(pal().ink2));
    ui.add_space(S1);
    let shown = tv.members.len().min(MAX_STRIP_ROWS);
    // Side by side in at most two rows. A narrower window has a row for each.
    let cols = (((ui.available_width() + S2) / (156.0 + S2)) as usize).clamp(1, shown.max(1));
    let cards = shown.div_ceil(cols) <= 2;
    let now = now_ms();
    if cards { chips(app, ui, tv, words, cols, now); }
    ui.spacing_mut().item_spacing.y = 2.0;
    ui.spacing_mut().interact_size.y = 24.0;
    for m in tv.members.iter().take(if cards { 0 } else { MAX_STRIP_ROWS }) {
        let (status, look, text) = agent_line(tv, m, words, now);
        let hover = match active_task_title(&tv.tasks, &m.name) {
            Some(t) if t != text => format!("{}: {}\n{}: {}", m.name, text, words.text("Task"), t),
            _ => format!("{}: {}", m.name, text),
        };
        let needs_btn = matches!(status, RunStatus::Error | RunStatus::Paused);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let row_h = if needs_btn { 28.0 } else { 22.0 };
            let (place, _) = ui.allocate_exact_size(vec2(28.0, row_h), Sense::hover());
            // Someone at rest has nothing to look at.
            if look.scene != Scene::Rest { scene::mini(ui.painter(), place.center(), 0.23, look, &m.name); }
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
                    let lbl = if status == RunStatus::Error { format!("\u{E036} {}", words.text("Try again")) } else { format!("\u{E3D0} {}", words.text("Continue")) };
                    if ui.add(secondary(&lbl).min_size(vec2(0.0, 28.0))).clicked() {
                        app.resume_member(&m.id);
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
                format!("{}: {}", m.name, agent_line(tv, m, words, now).2)
            })
            .collect();
        ui.horizontal(|ui| {
            ui.add_space(if cards { 0.0 } else { 36.0 });
            ui.label(RichText::new(words.text("{count} more").replace("{count}", &extra.to_string())).size(12.0).color(pal().ink3)).on_hover_text(rest.join("\n"));
        });
    }
}

/// The agents side by side, each with a small picture of what it does. A click opens the map.
fn chips(app: &mut JarvisApp, ui: &mut egui::Ui, tv: &crate::state::TeamView, words: crate::language::Words, cols: usize, now: i64) {
    let states: Vec<_> = tv.members.iter().take(MAX_STRIP_ROWS).map(|m| {
        let (status, look, text) = agent_line(tv, m, words, now);
        (m, status, text, look)
    }).collect();
    let width = (ui.available_width() - (cols - 1) as f32 * S2) / cols as f32;
    ui.spacing_mut().item_spacing = vec2(S2, S2);
    for row in states.chunks(cols) {
        ui.horizontal(|ui| {
            for (m, status, text, look) in row {
                let (status, scene) = (*status, look.scene);
                let hover = match active_task_title(&tv.tasks, &m.name) {
                    Some(t) if t != text => format!("{}: {}\n{}: {}", m.name, text, words.text("Task"), t),
                    _ => format!("{}: {}", m.name, text),
                };
                let (chip, resp) = ui.allocate_exact_size(vec2(width, 48.0), Sense::click());
                theme::accessible(ui, &resp, egui::Role::Button, &hover, chip, R_MD);
                let over = crate::motion::hover(ui.ctx(), resp.id, resp.hovered());
                let p = ui.painter().with_clip_rect(chip.intersect(ui.clip_rect()));
                p.rect_filled(chip, egui::CornerRadius::same(R_MD), theme::mix(pal().raised, pal().sunken, 0.6 * over));
                let at = chip.left_center() + vec2(30.0, 0.0);
                if scene != Scene::Rest { scene::glow(&p, at, 60.0, scene.tint(), if look.quiet { 0.5 } else { 1.0 } * if theme::is_dark() { 0.15 } else { 0.09 }); }
                scene::mini(&p, at, 0.38, *look, &m.name);
                let stopped = matches!(status, RunStatus::Error | RunStatus::Paused);
                let room = chip.width() - 66.0 - if stopped { 32.0 } else { 0.0 };
                let mut beside = ui.new_child(egui::UiBuilder::new()
                    .max_rect(egui::Rect::from_min_size(chip.min + vec2(58.0, 5.0), vec2(room, 40.0)))
                    .layout(egui::Layout::top_down(egui::Align::Min)));
                beside.spacing_mut().item_spacing.y = 1.0;
                let name = crate::home::trim_to(&p, &m.name, room, medium(14.0));
                let (line, _) = beside.allocate_exact_size(vec2(room, 18.0), Sense::hover());
                p.text(line.left_center(), egui::Align2::LEFT_CENTER, name, medium(14.0), pal().ink);
                let color = match status {
                    RunStatus::Error => pal().red,
                    RunStatus::NeedsApproval => pal().ochre,
                    RunStatus::Idle | RunStatus::Offline => pal().ink3,
                    _ => pal().ink2,
                };
                // The hover text of the whole chip has all of it.
                beside.add(egui::Label::new(RichText::new(text).size(12.0).color(color)).truncate().show_tooltip_when_elided(false).selectable(false));
                if stopped {
                    let (glyph, word) = if status == RunStatus::Error { ("\u{E036}", words.text("Try again")) } else { ("\u{E3D0}", words.text("Continue")) };
                    let place = egui::Rect::from_center_size(chip.right_center() - vec2(20.0, 0.0), vec2(28.0, 28.0));
                    let mut end = ui.new_child(egui::UiBuilder::new().max_rect(place).layout(egui::Layout::left_to_right(egui::Align::Center)));
                    let button = end.add_sized(place.size(), egui::Button::new(RichText::new(glyph).size(16.0).color(pal().ink))
                        .fill(pal().raised).stroke(Stroke::new(1.0, pal().border)).corner_radius(egui::CornerRadius::same(R_SM)));
                    theme::accessible(ui, &button, egui::Role::Button, &format!("{glyph} {word}"), place, R_SM);
                    if button.on_hover_text(format!("{word}\n{hover}")).clicked() { app.resume_member(&m.id); }
                }
                if resp.on_hover_text(&hover).clicked() {
                    app.ui_for(tv.id()).selected = Some(m.name.clone());
                    app.layout.tab = crate::app::TeamTab::Map;
                }
            }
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

/// The state, the picture and the line of one agent, in the owner's language.
fn agent_line(tv: &crate::state::TeamView, m: &Member, words: crate::language::Words, now: i64) -> (RunStatus, scene::Look, String) {
    let (status, look) = tv.look(m, now);
    let text = crate::language::tr_activity(&agent_now_text(m, status, &tv.rt(&m.id), &tv.tasks));
    (status, look, crate::live::listed(tv.silence(m, now, words), text))
}

/// Plain Swedish one-line status for one agent in the "Vad teamet gör nu" strip.
pub fn agent_now_text(member: &Member, status: RunStatus, rt: &MemberRuntime, tasks: &[Task]) -> String {
    let act = rt.activity.trim();
    match status {
        RunStatus::Offline => "Avstängd".into(),
        RunStatus::Idle if jarvis_core::supervisor::accounts::is_waiting(act) => act.to_string(),
        RunStatus::Idle => "Väntar".into(),
        // Why it stopped.
        RunStatus::Paused if !is_generic_activity(act) => act.to_string(),
        RunStatus::Paused => "Pausad".into(),
        // The activity is still the one from before the question.
        RunStatus::NeedsApproval => "Väntar på ditt OK".into(),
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
        let team = Team { id: "t".into(), name: "t".into(), description: String::new(), project_path: "R:/x".into(), permission_mode: Default::default(), isolate_plugins: true, created_at: 0 };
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
        assert_eq!(thinking_label(&tv, "lead", crate::language::Words::new("sv")).as_deref(), Some("Lead tänker…"));
        tv.quick_answering = true;
        assert_eq!(thinking_label(&tv, "lead", crate::language::Words::new("sv")).as_deref(), Some("Lead svarar…"));
        assert_eq!(thinking_label(&tv, "developer", crate::language::Words::new("sv")).as_deref(), Some("developer tänker…"));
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
        // A message that waits for quota says when it continues.
        rt.activity = format!("{}: 24/12 14:30", jarvis_core::supervisor::accounts::WAITING);
        let waiting = agent_now_text(&eng, RunStatus::Idle, &rt, &[task.clone()]);
        assert_eq!(waiting, "Väntar på ny kvot, fortsätter av sig själv: 24/12 14:30");
        crate::language::set_current(crate::language::Words::new("en"));
        assert_eq!(crate::language::tr_activity(&waiting), "Waiting for new quota, continues by itself: 24/12 14:30");
        crate::language::set_current(crate::language::Words::new("sv"));
        rt.activity = "Stoppad av dig".into();
        assert_eq!(agent_now_text(&eng, RunStatus::Paused, &rt, &[task.clone()]), "Stoppad av dig");
        rt.activity = "Ändrar: frame.rs".into();
        assert_eq!(agent_now_text(&eng, RunStatus::NeedsApproval, &rt, &[task]), "Väntar på ditt OK");
    }
}
