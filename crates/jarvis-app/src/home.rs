//! Home: the conversation with Anton.
//!
//! The page is one question: what should Anton do? The transcript with Anton fills the
//! middle and the composer sits at the bottom, like any chat. The right margin, "I dag", keeps
//! what needs the owner (approvals, stopped agents, replies, reviews), what is running now with
//! a way to stop it, and what was finished today. Without the margin, in a narrow window or
//! when the owner hid it, "Behöver dig" sits above the conversation instead.

use crate::app::{JarvisApp, Route, SettingsTab};
use crate::language::Words;
use crate::motion;
use crate::theme::{self, *};
use egui::{vec2, Color32, CornerRadius, Id, Margin, RichText, Sense, Stroke};
use jarvis_core::model::*;

/// Width of the "I dag" margin, and the window width from which it is shown.
const MARGIN_W: f32 = 340.0;
const MARGIN_FROM: f32 = 1100.0;
/// The soft lower edge of a list that goes on. It ends in a card's margin, below its buttons.
const FADE: f32 = 14.0;
/// How many rows the overview shows before "Show all".
const CARDS: usize = 3;
const REPLIES: usize = 5;
const DONE: usize = 3;
/// From this width a request above the chat has its buttons beside the text.
const ONE_ROW: f32 = 520.0;

pub fn home(app: &mut JarvisApp, ui: &mut egui::Ui) {
    chat(app, ui, jarvis_core::assistant::ID);
}

/// The main chat or one of the owner's threads.
pub fn chat(app: &mut JarvisApp, ui: &mut egui::Ui, id: &str) {
    let area = ui.max_rect();
    ui.allocate_rect(area, Sense::hover());
    let jarvis = app.snap.team(id).map(|t| t.id().to_owned());
    // The page that Anton builds takes the place of the overview while it is shown.
    let preview = crate::preview::split(app, id, area);
    let area = preview.map_or(area, |(chat, _)| chat);
    let can_toggle = preview.is_none() && area.width() >= MARGIN_FROM && !app.snap.teams.is_empty();
    let wide = can_toggle && !app.layout.hide_overview;
    let side_w = if wide { MARGIN_W } else { 0.0 };
    let main = egui::Rect::from_min_max(area.min, egui::pos2(area.right() - side_w, area.bottom()));
    if wide {
        let side = egui::Rect::from_min_max(egui::pos2(main.right(), area.top()), area.max).shrink2(vec2(12.0, 16.0));
        let t = motion::appear(ui.ctx(), Id::unique("today-enter"), 0);
        ui.scope_builder(egui::UiBuilder::new().max_rect(side).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
            let dx = if motion::reduced() { 0.0 } else { 14.0 * (1.0 - t) };
            motion::shifted(ui, t, vec2(dx, 0.0), |ui| {
                ui.painter().rect_filled(side, CornerRadius::same(20), pal().cover);
                egui::Frame::new().inner_margin(Margin::symmetric(16, 8)).show(ui, |ui| {
                    egui::ScrollArea::vertical().id_salt("today").auto_shrink([false, false]).show(ui, |ui| today(app, ui));
                });
            });
        });
    }
    if let Some((chat, page)) = preview {
        crate::preview::show(app, ui, page);
        // Too narrow for both.
        if chat.width() < 1.0 { return; }
    }
    ui.scope_builder(egui::UiBuilder::new().max_rect(main).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
        header(app, ui, jarvis.as_deref(), can_toggle);
        crate::changes::line(app, ui, id);
        crate::two::line(app, ui, id);
        conversation(app, ui, id, !wide);
    });
}

/// The header only reflects the assistant’s own runtime.
fn header(app: &mut JarvisApp, ui: &mut egui::Ui, jarvis: Option<&str>, can_toggle: bool) {
    let words = Words::new(&app.prefs.ui_language);
    struct Head { id: String, name: String, project: Option<(String, String)>, working: bool, status: (RunStatus, String), member: bool }
    let tv = jarvis.and_then(|id| app.snap.team(id)).map(|t| {
        let thread = jarvis_core::threads::is_thread(t.id());
        let working = t.working() > 0;
        Head {
            id: t.id().to_owned(),
            name: if thread { title(words, &t.chat_name) } else { crate::language::tr("Anton").to_owned() },
            project: project(t, |id| app.snap.team_name(id)).filter(|_| thread).map(|name| (name, t.team().project_path.clone())),
            working,
            status: if !t.perms.is_empty() { (RunStatus::NeedsApproval, words.text("Waiting for your OK").into()) }
                else if working { (t.headline(words).0, t.now_line(words)) }
                else if t.open_asks().next().is_some() { (RunStatus::NeedsApproval, words.text("Waiting for your answer").into()) }
                else if t.count(RunStatus::Error) > 0 { (RunStatus::Error, words.text("Could not answer").into()) }
                else if thread && t.headline(words).0 == RunStatus::Idle && t.held().is_none() { (RunStatus::Idle, words.text("Ready").into()) }
                else { t.headline(words) },
            member: !t.members.is_empty(),
        }
    });
    egui::Frame::new().inner_margin(Margin { left: 28, right: 28, top: 18, bottom: 12 }).show(ui, |ui| {
        ui.horizontal(|ui| {
            // As tall as the Stop button, so the conversation stays put when it comes and goes.
            ui.set_min_height(34.0);
            ui.spacing_mut().item_spacing.x = 12.0;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = S1;
                let member = tv.as_ref().filter(|t| t.member).map(|t| (t.id.as_str(), t.working));
                more_menu(app, ui, words, member);
                if let Some((id, _)) = member {
                    crate::memory_map::button(app, ui, id, None);
                }
                if let Some(id) = jarvis { crate::preview::button(app, ui, id); }
                if let Some(id) = jarvis { crate::replay::button(app, ui, id); }
                if can_toggle && overview_button(ui, words, app.layout.hide_overview) {
                    app.layout.hide_overview = !app.layout.hide_overview;
                }
                if let Some(t) = &tv {
                    if t.working && ui.add(secondary(&format!("\u{E46C}  {}", words.text("Stop")))).on_hover_text(words.text("Stops what Anton is doing now. Nothing is deleted.")).clicked() {
                        app.stop_work(&t.id);
                    }
                }
                // Last, so the texts share the room that the buttons leave.
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    let name = tv.as_ref().map_or(crate::language::tr("Anton"), |t| t.name.as_str());
                    let project = tv.as_ref().and_then(|t| t.project.as_ref()).map(|(name, path)| (format!("\u{E24A}  {name}"), path));
                    let (status, line) = tv.as_ref().map_or((RunStatus::Idle, words.text("Main chat")), |t| (t.status.0, t.status.1.as_str()));
                    let wide = |text: &str, font| ui.painter().layout_no_wrap(text.to_owned(), font, pal().ink).size().x.ceil();
                    let body = egui::FontId::proportional(14.0);
                    let (n, l) = (wide(name, semibold(16.0)), wide(line, body.clone()));
                    let p = project.as_ref().map(|(text, _)| wide(text, body));
                    // Rest is quiet: a dot only when something moves, waits or is wrong.
                    let dot = !matches!(status, RunStatus::Idle | RunStatus::Offline);
                    // The dot and the two gaps around it, and one more gap with a project.
                    let gaps = if dot { 26.0 } else { 12.0 };
                    let all = ui.available_width() - gaps;
                    let (widths, hidden) = match p {
                        Some(p) => match share(all - 12.0, &[n, l, p]) {
                            Some(w) => (Some((w[0], Some(w[2]), w[1])), None),
                            None => (share(all, &[n, l]).map(|w| (w[0], None, w[1])), project.as_ref().map(|(_, path)| path.as_str())),
                        },
                        None => (share(all, &[n, l]).map(|w| (w[0], None, w[1])), None),
                    };
                    let part = |ui: &mut egui::Ui, width: f32, text: RichText| {
                        ui.scope(|ui| {
                            ui.set_max_width(width);
                            ui.add(egui::Label::new(text).truncate())
                        }).inner
                    };
                    let mut title = part(ui, widths.map_or(all + gaps, |w| w.0), RichText::new(name).font(semibold(16.0)).color(pal().ink));
                    // What has no room at all is told by the name.
                    if let Some(path) = hidden { title = title.on_hover_text(path); }
                    let Some((_, p, l)) = widths else {
                        title.on_hover_text(line);
                        return;
                    };
                    if let (Some(width), Some((text, path))) = (p, &project) {
                        part(ui, width, RichText::new(text).size(14.0).color(pal().ink2)).on_hover_text(*path);
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if dot {
                            let (r, _) = ui.allocate_exact_size(vec2(8.0, 16.0), Sense::hover());
                            ui.painter().circle_filled(r.center(), 3.5, status_color(status));
                        }
                        part(ui, l, RichText::new(line).size(14.0).color(pal().ink2));
                    });
                });
            });
        });
        // A pause that is easy to forget stays in view, with the way back beside it.
        if app.snap.automation_paused {
            ui.add_space(S1);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(secondary(words.text("Resume automation"))).on_hover_text(words.text(AUTOMATION)).clicked() {
                        pause_automation(app, false);
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(format!("‖  {}", words.text("Automation is paused"))).size(14.0).color(pal().ink2)).truncate());
                    });
                });
            });
        }
    });
}

const AUTOMATION: &str = "Controls Anton’s delegation, staffing and automatic recovery. Work in progress continues.";

fn pause_automation(app: &mut JarvisApp, paused: bool) {
    app.save_click(move |s| jarvis_core::monitor::set_anton_paused(s, paused), move |app| app.snap.automation_paused = paused);
}

/// What is not needed every day. `member` is the agent of this chat and whether it works.
fn more_menu(app: &mut JarvisApp, ui: &mut egui::Ui, words: Words, member: Option<(&str, bool)>) {
    if member.is_none() && app.snap.automation_paused { return; }
    let dots = egui::Button::new(RichText::new("\u{E1FE}").size(20.0).color(pal().ink2))
        .frame_when_inactive(false)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(R_SM))
        .min_size(vec2(34.0, 34.0));
    let (button, _) = egui::containers::menu::MenuButton::from_button(dots).ui(ui, |ui| {
        ui.set_min_width(200.0);
        if let Some((id, working)) = member {
            if ui.add_enabled(!working, egui::Button::new(words.text("Details"))).on_hover_text(words.text("Anton’s model, account and instructions")).clicked() {
                if let Some(anton) = app.snap.team(id).and_then(|v| v.members.first()).cloned() {
                    crate::dialogs::open_edit_member(app, &anton);
                }
                ui.close();
            }
            // A finished job in a thread can be kept as a button.
            let done = jarvis_core::threads::is_thread(id) && !working && app.snap.team(id).is_some_and(|v| v.messages.iter().any(|m| m.from != USER));
            if done && ui.button(crate::language::tr("Gör till recept")).clicked() {
                crate::recipes::from_chat(app, id);
                ui.close();
            }
        }
        if !app.snap.automation_paused
            && ui.button(words.text("Pause automation")).on_hover_text(words.text(AUTOMATION)).clicked()
        {
            pause_automation(app, true);
            ui.close();
        }
    });
    theme::accessible(ui, &button, egui::Role::Button, words.text("More"), button.rect, R_SM);
    button.on_hover_text(words.text("More"));
}

/// A window with a panel at its right side: filled while the overview shows.
fn overview_button(ui: &mut egui::Ui, words: Words, hidden: bool) -> bool {
    let button = crate::conv::icon_button(ui, "", words.text(if hidden { "Show overview" } else { "Hide overview" }));
    let ink = theme::mix(pal().ink2, pal().ink, motion::hover(ui.ctx(), button.id, button.hovered()));
    let window = egui::Rect::from_center_size(button.rect.center(), vec2(17.0, 14.0));
    let side = egui::Rect::from_min_max(egui::pos2(window.right() - 6.0, window.top()), window.max);
    let p = ui.painter();
    if !hidden { p.rect_filled(side, CornerRadius { nw: 0, ne: 3, sw: 0, se: 3 }, theme::alpha(ink, 0.3)); }
    p.vline(side.left(), side.y_range(), Stroke::new(1.5, ink));
    p.rect_stroke(window, CornerRadius::same(3), Stroke::new(1.5, ink), egui::StrokeKind::Inside);
    button.clicked()
}

/// How wide each text can be in the same row, the first one first. The others give way, but
/// keep enough to be read. None when there is no room for all.
fn share<const N: usize>(room: f32, texts: &[f32; N]) -> Option<[f32; N]> {
    const LEAST: f32 = 96.0;
    let (mut left, mut widths) = (room, [0.0; N]);
    for (i, text) in texts.iter().enumerate() {
        let others: f32 = texts[i + 1..].iter().map(|t| t.min(LEAST)).sum();
        widths[i] = text.min(left - others);
        if widths[i] < text.min(40.0) { return None; }
        left -= widths[i];
    }
    Some(widths)
}

/// The folder name of the project a thread works in, if it has one. A folder that Anton made for
/// a team is named after the team's id, so it goes by the name that `team` gives for that id.
pub(crate) fn project(t: &crate::state::TeamView, team: impl Fn(&str) -> Option<String>) -> Option<String> {
    let path = t.project_path()?;
    let folder = std::path::Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or(path);
    Some(team(folder).unwrap_or_else(|| folder.to_owned()))
}

/// A thread without a first message has a translated placeholder name.
pub(crate) fn title(words: Words, name: &str) -> String {
    if name == jarvis_core::threads::UNTITLED { words.text("New thread").into() } else { name.into() }
}

/// `alone` means that the overview is not shown beside it.
fn conversation(app: &mut JarvisApp, ui: &mut egui::Ui, id: &str, alone: bool) {
    let main = id == jarvis_core::assistant::ID;
    let key = if main { "home" } else { id };
    crate::conv::column(ui, |ui| {
        let words = Words::new(&app.prefs.ui_language);
        // No overview: what needs the owner comes first, above the talk.
        // At tight heights (e.g. 300% scaling), show one complete card with an explicit
        // toggle instead of slicing the second card in half.
        let mut waits = false;
        if alone && app.snap.chats().next().is_some() {
            let expand_id = egui::Id::unique("home-needs-expand");
            let tight = ui.available_height() < 360.0;
            let expanded = ui.data(|d| d.get_temp::<bool>(expand_id).unwrap_or(false));
            // The list shows the selected card in full, however long its request is, and not the
            // half of another one. Its height comes from the last frame.
            let room = ui.data(|d| d.get_temp::<f32>(Id::unique("todo-room"))).unwrap_or(176.0);
            let cap = room.min(ui.available_height() - crate::conv::reserved(ui, key) - 40.0).max(room.min(112.0));
            if tight && !expanded {
                let n = needs_you_limited(app, ui, true, Some(1));
                if n > 1 {
                    if ui.add(ghost(&format!("\u{E136}  {}", words.text("Show all")))).clicked() {
                        ui.data_mut(|d| d.insert_temp(expand_id, true));
                    }
                }
                if n > 0 {
                    ui.add_space(S3);
                }
                waits = n > 0;
            } else {
                let out = egui::ScrollArea::vertical().id_salt("home-needs").max_height(cap).auto_shrink([false, true]).show(ui, |ui| needs_you(app, ui, true));
                let n = out.inner;
                waits = n > 0;
                // When the list is cut off, fade the bottom edge smoothly into the paper and say so in words.
                let hidden_below = out.content_size.y - out.state.clamped_offset().y - out.inner_rect.height();
                if n > 0 && hidden_below > 4.0 {
                    let r = out.inner_rect;
                    let fade = egui::Rect::from_min_max(egui::pos2(r.left(), (r.bottom() - FADE).max(r.top())), r.max);
                    let mut mesh = egui::Mesh::default();
                    let base = pal().page;
                    mesh.colored_vertex(fade.left_top(), egui::Color32::TRANSPARENT);
                    mesh.colored_vertex(fade.right_top(), egui::Color32::TRANSPARENT);
                    mesh.colored_vertex(fade.right_bottom(), base);
                    mesh.colored_vertex(fade.left_bottom(), base);
                    mesh.add_triangle(0, 1, 2);
                    mesh.add_triangle(0, 2, 3);
                    ui.painter().add(mesh);
                    ui.horizontal(|ui| {
                        let scroll = words.text("Scroll to see the rest");
                        ui.label(RichText::new(format!("\u{E03E}  {scroll}")).size(12.0).color(pal().ink2));
                        if tight && ui.add(ghost(words.text("Show fewer"))).clicked() {
                            ui.data_mut(|d| d.insert_temp(expand_id, false));
                        }
                    });
                } else if tight && expanded && n > 1 {
                    if ui.add(ghost(words.text("Show fewer"))).clicked() {
                        ui.data_mut(|d| d.insert_temp(expand_id, false));
                    }
                }
                if n > 0 {
                    ui.add_space(S3);
                }
            }
        }
        // An update can wait. It leaves out its notes while something else does, and stays away
        // when there is not even room for its title above the writing field.
        let field = crate::conv::reserved(ui, key);
        if app.release.ready && (!waits || ui.available_height() - field >= 100.0) {
            // Below the notes: the edge of the card, the gaps and a piece of the talk.
            update_card(app, ui, (!waits).then_some(field + if main { 164.0 } else { 124.0 }));
            ui.add_space(if waits { S2 } else { S3 });
        }
        // Suggestions can wait too, until the line has room above the talk and the writing field.
        if main && ui.available_height() - field >= if waits { 48.0 } else { 128.0 } { crate::selfwork::badge(app, ui); }
        let history = crate::conv::history_page(app, ui, id);
        // In a low window the card and the writing field come before the talk.
        let mut list_h = (ui.available_height() - crate::conv::reserved(ui, key)).max(if waits { 0.0 } else { 80.0 });
        // The list is shared with the snapshot, not copied.
        let live = app.snap.team(id).map(|t| t.messages.clone()).unwrap_or_default();
        let older = app.snap.team(id).map(|t| app.reading.older(t, history.as_ref().unwrap_or(&live))).unwrap_or_default();
        let answers = app.snap.team(id).filter(|_| history.is_none()).map(|t| crate::stream::Answers::of(&app.sup, t));
        let mut msgs: Vec<&Message> = older.iter().collect();
        if let Some(page) = &history {
            msgs.extend(page.iter());
        } else if let Some(t) = app.snap.team(id) {
            msgs.extend(live.iter().filter(|m| t.owner_message(m)));
        }
        if let (Some(t), Some(answers)) = (app.snap.team(id), &answers) { answers.join(ui, &mut msgs, |m| t.owner_message(m)); }
        let under = app.snap.team(id).zip(answers.as_ref())
            .and_then(|(t, answers)| Some(crate::live::Under::of(t, msgs.last().copied(), now_ms())?.writing(|who| answers.writing(who))));
        let mut cards = crate::cards::of(&app.snap, id, words);
        cards.sending = cards.asks.keys().filter(|message| app.sending(&crate::app::answer_key(message))).cloned().collect();
        let start = msgs.is_empty() && list_h > 220.0 && !app.snap.teams.is_empty()
            && !app.snap.team(id).is_some_and(|t| t.lead_busy());
        if start {
            // Not more than the greeting leaves, or the writing field ends below the window.
            let above = ((list_h - 154.0) * 0.42).min(list_h - 246.0).max(0.0);
            ui.add_space(above);
            list_h -= above;
        }
        let mut reply_visible = false;
        crate::conv::offer_older(ui.ctx(), app.reading.more());
        let scroll = egui::ScrollArea::vertical()
            .max_height(list_h)
            .min_scrolled_height(0.0)
            .auto_shrink([false, start])
            .stick_to_bottom(!msgs.is_empty());
        let following = crate::conv::transcript_scroll(
            ui, ("home-talk", key, app.reading.generation), scroll, |ui| {
                if msgs.is_empty() {
                    empty(app, ui, list_h);
                } else {
                    reply_visible = crate::conv::transcript(ui, &msgs, "Anton", key, words, &cards);
                }
                if let Some(under) = &under {
                    under.show(ui, words, "Anton", key);
                }
                ui.add_space(S3);
            },
        );
        if crate::conv::take_older(ui.ctx()) { app.reading.ask(); }
        ui.data_mut(|d| d.insert_temp(Id::unique("home-following"), (app.reading.generation, following)));
        if let Some((message, n)) = crate::cards::take_pick(ui.ctx()) {
            app.answer_question(ui.ctx(), id, &message, n);
        }
        if let Some(note) = crate::cards::take_undo(ui.ctx()) { app.undo_note(&note); }
        if history.is_none() && reply_visible && app.dialog.is_none() && app.welcome.is_none() && crate::services::foreground(ui.ctx()) {
            app.mark_read(id);
        }
        crate::conv::reserve(ui, key, |ui| {
            ui.add_space(S2);
            let mut draft = std::mem::take(if main { &mut app.idea } else { &mut app.ui_for(id).draft });
            let voice = app.prefs.voice_input;
            if let Some(sent) = crate::conv::composer(app, ui, key, &mut draft, words.text("Write to Anton…"), None, voice, (!main).then_some(id)) {
                if app.submit_composer(ui.ctx(), key, &draft, sent, (!main).then_some((id, jarvis_core::assistant::NAME))) {
                    crate::conv::clear(app, ui, key, &mut draft);
                }
            }
            crate::price::line(app, ui, id, &draft);
            if main { app.idea = draft } else { app.ui_for(id).draft = draft }
        });
    });
}

/// Before the first message: what Anton is, and (with no teams yet) the ways to start.
/// `room` is the height of the whole conversation.
fn empty(app: &mut JarvisApp, ui: &mut egui::Ui, room: f32) {
    let words = Words::new(&app.prefs.ui_language);
    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = S2;
        let (r, _) = ui.allocate_exact_size(vec2(160.0, 124.0), Sense::hover());
        let reveal = if motion::reduced() { 1.0 } else { motion::appear_with(ui.ctx(), Id::unique("hello"), 0.0, 0.48) };
        crate::horizon::paint(ui.painter(), r.center(), 136.0 + 16.0*reveal);
        ui.label(RichText::new(words.text("What should we do?")).font(reading_font(40.0)).color(pal().ink));
        ui.label(RichText::new(words.text("Describe an idea or give Anton a task.")).size(16.0).color(pal().ink2));
    });
    if app.snap.teams.is_empty() {
        ui.add_space(S5);
        onboarding(app, ui);
    } else {
        // The greeting above takes this much.
        crate::recipes::cards(app, ui, room - 236.0);
    }
}

/// `notes` is the height to leave free below them, or None to leave them out.
fn update_card(app: &mut JarvisApp, ui: &mut egui::Ui, notes: Option<f32>) {
    let words = Words::new(&app.prefs.ui_language);
    let label = words.text("Restart and update");
    // An answer that is waited for has the filled button, also when it stands in the overview.
    let waits = collect(app).iter().any(|t| !matches!(t.kind, Kind::Reply { .. }));
    let button = if waits { secondary(label) } else { primary(label) };
    let texts = |ui: &mut egui::Ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(RichText::new(words.text("A new version of Anton is ready")).font(semibold(16.0)).color(pal().ink));
        ui.label(RichText::new(words.text("Restart to switch to it.")).size(14.0).color(pal().ink2));
    };
    let lines = if notes.is_some() { crate::selfwork::contents(app, words) } else { vec![] };
    let clicked = card_frame().inner_margin(Margin::symmetric(16, if notes.is_some() { 12 } else { 8 })).show(ui, |ui| {
        ui.set_width(ui.available_width());
        // The button first, so the texts wrap beside it and never lie under it.
        let clicked = ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                let clicked = ui.add(button).clicked();
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), texts);
                clicked
            }).inner
        }).inner;
        if let Some(below) = notes.filter(|_| !lines.is_empty()) {
            let room = (ui.available_height() - below).max(64.0);
            egui::ScrollArea::vertical().id_salt("update-notes").max_height(room).auto_shrink([false, true]).show(ui, |ui| {
                for line in &lines {
                    ui.label(RichText::new(format!("•  {line}")).size(14.0).color(pal().ink2));
                }
            });
        }
        clicked
    }).inner;
    if clicked {
        let ctx = ui.ctx().clone();
        app.restart_into_update(&ctx);
    }
}

fn onboarding(app: &mut JarvisApp, ui: &mut egui::Ui) {
    let words = Words::new(&app.prefs.ui_language);
    ui.label(theme::title(words.text("Or start with your own team")));
    ui.add_space(S2);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(S3, S3);
        let choices: [(&str, &str, &str); 3] = [
            ("\u{E390}", words.text("Custom profiles"), words.text("Your own team profiles and roles")),
            ("\u{E0A0}", words.text("From Agent Teams AI"), words.text("Move your teams and keys")),
            ("\u{E6A2}", words.text("From a template"), words.text("Development team, solo, research")),
        ];
        for (i, (icon, title, sub)) in choices.into_iter().enumerate() {
            if big_choice(ui, icon, title, sub).clicked() {
                match i {
                    0 => crate::dialogs::open_new_team_with(app, crate::dialogs::Source::Kit),
                    1 => app.go(Route::Settings(SettingsTab::Migrate)),
                    _ => crate::dialogs::open_new_team_with(app, crate::dialogs::Source::Template),
                }
            }
        }
    });
}

fn big_choice(ui: &mut egui::Ui, icon: &str, title: &str, sub: &str) -> egui::Response {
    let w = ((ui.available_width() - 2.0 * S3) / 3.0).floor().clamp(200.0, 240.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 104.0), Sense::click());
    theme::accessible(ui, &resp, egui::Role::Button, title, rect, R_LG);
    let h = motion::hover(ui.ctx(), resp.id, resp.hovered());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(R_LG), theme::mix(pal().raised, pal().sunken, h));
    p.rect_stroke(rect, CornerRadius::same(R_LG), Stroke::new(1.0, pal().rule), egui::StrokeKind::Inside);
    p.text(rect.left_top() + vec2(16.0, 16.0), egui::Align2::LEFT_TOP, icon, egui::FontId::proportional(20.0), pal().ink2);
    p.text(rect.left_top() + vec2(16.0, 50.0), egui::Align2::LEFT_TOP, title, medium(14.0), pal().ink);
    p.text(rect.left_top() + vec2(16.0, 72.0), egui::Align2::LEFT_TOP, crate::home::trim_to(p, sub, w - 32.0, egui::FontId::proportional(12.0)), egui::FontId::proportional(12.0), pal().ink2);
    resp.on_hover_text(sub).on_hover_cursor(egui::CursorIcon::PointingHand)
}

// ---------------------------------------------------------------- I dag

fn today(app: &mut JarvisApp, ui: &mut egui::Ui) {
    let words = Words::new(&app.prefs.ui_language);
    ui.add_space(S2);
    ui.label(RichText::new(words.text("Today")).font(semibold(20.0)).color(pal().ink));
    ui.add_space(S3);
    needs_you(app, ui, false);
    running(app, ui);
    done_today(app, ui);
    ui.add_space(S4);
}

fn section(ui: &mut egui::Ui, name: &str, count: usize) {
    ui.horizontal(|ui| section_name(ui, name, count, pal().ink));
    ui.add_space(S1);
}

fn section_name(ui: &mut egui::Ui, name: &str, count: usize, color: Color32) {
    ui.label(RichText::new(name).font(semibold(14.0)).color(color));
    if count > 0 {
        ui.label(RichText::new(count.to_string()).size(14.0).color(pal().ink3));
    }
}

/// One quiet line in the overview. A click opens it. The actions lie at its end and show when the
/// pointer or the keyboard is there. `texts` gets the room they leave and whether they show.
fn quiet_row<R>(
    ui: &mut egui::Ui, id: Id, height: f32, name: &str, marked: bool,
    texts: impl FnOnce(&mut egui::Ui, bool), actions: impl FnOnce(&mut egui::Ui) -> R,
) -> (bool, R) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let row = ui.interact(rect, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    theme::accessible(ui, &row, egui::Role::Button, name, rect, R_SM);
    let over = ui.rect_contains_pointer(rect);
    let fill = if marked { 1.0 } else { motion::hover(ui.ctx(), id, over) };
    ui.painter().rect_filled(rect, CornerRadius::same(R_SM), theme::alpha(theme::chosen(), fill));

    let (end, width) = (id.with("actions"), id.with("width"));
    let held = ui.data(|d| d.get_temp::<bool>(end.with("held"))).unwrap_or(false);
    let shown = over || held || ui.input(|i| i.has_touch_screen());
    let inner = rect.shrink2(vec2(S2, 0.0));
    // The width of the actions comes from the last frame.
    let taken = if shown { ui.data(|d| d.get_temp::<f32>(width)).unwrap_or(0.0) + S2 } else { 0.0 };
    let left = egui::Rect::from_min_max(inner.min, egui::pos2(inner.right() - taken, inner.bottom()));
    let mut start = ui.new_child(egui::UiBuilder::new().max_rect(left).layout(egui::Layout::left_to_right(egui::Align::Center)));
    texts(&mut start, shown);
    let mut side = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::right_to_left(egui::Align::Center)));
    side.spacing_mut().item_spacing.x = S1;
    let (out, w) = theme::reveal(&mut side, end, over, |ui| {
        let out = actions(ui);
        (out, ui.min_rect().width())
    });
    ui.data_mut(|d| d.insert_temp(width, w));
    (row.clicked(), out)
}

/// One line of quiet text in `rect`, cut with "…" and whole under the pointer.
fn line_of(ui: &mut egui::Ui, mut rect: egui::Rect, text: &str) {
    rect.max.x = rect.max.x.max(rect.left() + S4);
    let mut line = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)));
    line.add(egui::Label::new(RichText::new(text).size(14.0).color(pal().ink2)).truncate().selectable(false));
}

/// "Behöver dig": every approval, stop and reply, one obvious action each.
/// `only_if_any` hides the whole block when nothing waits (the narrow layout).
/// Replies that are only unread come last, as quiet lines.
/// Returns how many rows wait in total.
fn needs_you(app: &mut JarvisApp, ui: &mut egui::Ui, only_if_any: bool) -> usize {
    needs_you_limited(app, ui, only_if_any, None)
}

pub(crate) fn needs_you_limited(app: &mut JarvisApp, ui: &mut egui::Ui, only_if_any: bool, limit: Option<usize>) -> usize {
    let mut items = collect(app);
    let here = match &app.route { Route::Team(id) => id.clone(), _ => jarvis_core::assistant::ID.to_owned() };
    // On narrow layouts this list sits above the conversation. A preview of
    // the reply already arriving in view would move the entire transcript
    // down and then back up on its read receipt. Keep it when reading history.
    if only_if_any && app.dialog.is_none() && app.welcome.is_none()
        && crate::services::foreground(ui.ctx())
        && app.reading.page(&here).is_none()
        && ui.data(|d| d.get_temp::<(u64, bool)>(Id::unique("home-following"))) != Some((app.reading.generation, false))
    {
        // The latest message is on its way into view. A question above a long answer is not, so its row stays.
        let seen = ui.data(|d| d.get_temp::<Vec<String>>(crate::cards::in_view())).unwrap_or_default();
        let near = |id: &str| seen.iter().any(|s| s == id)
            || app.snap.team(&here).is_some_and(|t| t.messages.iter().rev().find(|m| t.owner_message(m)).is_some_and(|m| m.id == id));
        items.retain(|t| t.team_id != here || match &t.kind {
            Kind::Reply { .. } => false,
            Kind::Ask { message } => !near(message),
            _ => true,
        });
    }
    items.retain(|t| !app.resolved.iter().any(|r| r.key == t.key));
    // What has to be answered comes before what only wants to be read.
    let (cards, replies): (Vec<Todo>, Vec<Todo>) = items.into_iter().partition(|t| !matches!(t.kind, Kind::Reply { .. }));
    let split = cards.len();
    let items: Vec<Todo> = cards.into_iter().chain(replies).collect();
    let last = limit.unwrap_or(items.len()).min(items.len()).saturating_sub(1);
    // The mark follows its row, so a question that turns up never takes it over.
    let mut focus = items.iter().take(last + 1).position(|t| t.key == app.todo_focus.0).unwrap_or(app.todo_focus.1.min(last));
    // The overview begins with the first rows. The list above the chat has its own limits. The
    // row with the mark is never folded away.
    let whole = only_if_any || limit.is_some();
    let first = |i: usize| if i < split { i < CARDS } else { i - split < REPLIES };
    let long = !whole && (0..items.len()).any(|i| !first(i));
    let open_id = Id::unique("todo-open");
    let mut open = whole || !first(focus) || ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
    let rows = |open: bool| (0..items.len()).filter(|i| *i <= last && (open || first(*i))).collect::<Vec<usize>>();
    let mut shown = rows(open);
    let ready = crate::shell::settled(ui, "todo", shown.iter().map(|i| items[*i].key.as_str()));
    let settled: Vec<usize> = shown.iter().zip(ready).filter(|(_, ready)| *ready).map(|(i, _)| *i).collect();
    let resolved: Vec<(String, Color32, f32)> = app.resolved.iter().map(|r| (r.text.clone(), r.color, r.at.elapsed().as_secs_f32())).collect();
    if only_if_any && items.is_empty() && resolved.is_empty() {
        return 0;
    }
    let words = Words::new(&app.prefs.ui_language);
    let top = ui.cursor().top();
    let (spot, picked) = (Id::unique("todo-spot"), Id::unique("todo-picked"));
    if split > 0 || !only_if_any || items.is_empty() {
        ui.horizontal(|ui| {
            section_name(ui, words.text("Needs your attention"), split, if split > 0 { pal().ochre } else { pal().ink });
            if limit.is_none() && !items.is_empty() {
                // The keys are told where they work: at the row under the pointer or with the mark.
                let near = ui.data(|d| d.get_temp::<egui::Rect>(spot)).is_some_and(|r| ui.rect_contains_pointer(r)
                    || theme::focus_rect(ui.ctx()).is_some_and(|f| r.contains(f.center())));
                let marked = ui.data(|d| d.get_temp::<String>(picked)).is_some_and(|key| key == items[focus].key);
                let hint = words.text("J/K selects a row · Ctrl+Enter performs the selected action · Ctrl+Backspace performs the other");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    theme::reveal(ui, Id::unique("todo-hint"), near || marked, |ui| {
                        let keys = ui.add(egui::Label::new(RichText::new("J/K · Ctrl+Enter").size(12.0).color(pal().ink3)).truncate());
                        keys.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, hint));
                        keys.on_hover_text(hint);
                    });
                });
            }
        });
        ui.add_space(S1);
    }
    for (text, c, age) in &resolved {
        ghost_row(ui, text, *c, *age);
    }
    if items.is_empty() {
        if resolved.is_empty() {
            let empty = format!("{} {}", words.text("Nothing needs your attention."), words.text("Questions, errors and approvals appear here."));
            ui.label(RichText::new(empty).size(14.0).color(pal().ink2));
        }
        return 0;
    }
    if split == 0 && !only_if_any && resolved.is_empty() {
        ui.label(RichText::new(words.text("Nothing needs your attention.")).size(14.0).color(pal().ink2));
    }
    let mut row = egui::Rangef::NOTHING;
    let mut moved = false;
    // Keyboard: J/K or the arrows pick a row, Ctrl+Enter does its main action and
    // Ctrl+Backsteg the other one. Only while no text field has focus.
    let (mk, sk) = if app.dialog.is_none() && ui.ctx().memory(|m| m.focused().is_none()) {
        ui.input_mut(|i| {
            if i.consume_key(egui::Modifiers::NONE, egui::Key::J) || i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                focus = (focus + 1).min(last);
                moved = true;
            }
            if i.consume_key(egui::Modifiers::NONE, egui::Key::K) || i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                focus = focus.saturating_sub(1);
                moved = true;
            }
            crate::shell::decision_keys(i)
        })
    } else {
        (false, false)
    };
    app.todo_focus = (items[focus].key.clone(), focus);
    if moved {
        ui.data_mut(|d| d.insert_temp(picked, items[focus].key.clone()));
        if !open && !first(focus) {
            open = true;
            shown = rows(true);
        }
    }
    let marked = ui.data(|d| d.get_temp::<String>(picked)).is_some_and(|key| key == items[focus].key);
    // The filled button is always the one the keys press.
    let lead = (focus < split).then_some(focus);
    let wide = only_if_any && ui.available_width() >= ONE_ROW;
    // The whole request stands before its buttons, so it is seen before it is answered.
    let one_row = |item: &Todo| wide && item.full.is_none() && !matches!(item.kind, Kind::Fix { interrupted: true, .. });
    // One switch for the whole list, below the cards when some of them are folded.
    let switch = if split > CARDS { shown.iter().filter(|i| **i < split).count() } else { shown.len() };
    let mut turned = false;
    for (n, &i) in shown.iter().enumerate() {
        let item = &items[i];
        let ready = settled.contains(&i);
        let keys = if i == focus { (mk, sk) } else { (false, false) };
        if i == split {
            if split > 0 || !only_if_any { ui.add_space(S3); }
            section(ui, words.text("Unread"), items.len() - split);
        }
        let start = ui.cursor().top();
        motion::enter(ui, Id::unique(("todo", &item.key)), n, 6.0, |ui| {
            ui.push_id(&item.key, |ui| match &item.kind {
                Kind::Reply { from, .. } => reply_row(app, ui, item, from, i == focus && (marked || split > 0), ready, keys),
                _ => todo_row(app, ui, item, Some(i) == lead, ready, keys, only_if_any, one_row(item)),
            });
        });
        if i == focus {
            row = egui::Rangef::new(start, ui.min_rect().bottom());
            let here = egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), row);
            ui.data_mut(|d| d.insert_temp(spot, here));
        }
        ui.add_space(S1);
        if long && n + 1 == switch {
            let label = if open { words.text("Show fewer").to_owned() } else {
                // The same number as in the heading above it.
                let count = if split > CARDS { split } else { items.len() - split };
                words.text("Show all {count} pending items").replace("{count}", &count.to_string())
            };
            turned = ui.add(quiet(&label)).clicked();
        }
    }
    if turned && open {
        // The mark goes back to the first row, or its row would open the list again.
        app.todo_focus = Default::default();
    }
    if !whole { ui.data_mut(|d| d.insert_temp(open_id, long && open != turned)); }
    if limit.is_none() {
        // The heading belongs to the first row, and the end of the list to the last one.
        let from = if focus == 0 { top } else { row.min - ui.spacing().item_spacing.y };
        let to = if focus == last { ui.min_rect().bottom() } else { row.max + S1 };
        let room = Id::unique("todo-room");
        if ui.data(|d| d.get_temp::<f32>(room)).is_none_or(|old| (old - (to - from)).abs() > 0.5) {
            ui.data_mut(|d| d.insert_temp(room, to - from));
            ui.ctx().request_repaint();
        }
        // Bring the row that a key selects or answers into view. The scrolling and the new height
        // take some frames. The short list above the chat also follows when the row is another
        // one. The overview does not, because a new message must not move what the owner reads.
        let seen = Id::unique("todo-seen");
        let now = ui.input(|i| i.time);
        let since = match ui.data(|d| d.get_temp::<(String, f64)>(seen)) {
            _ if moved || mk || sk => now,
            Some((key, since)) if key == items[focus].key || !only_if_any => since,
            None if !only_if_any => f64::NEG_INFINITY,
            _ => now,
        };
        ui.data_mut(|d| d.insert_temp(seen, (items[focus].key.clone(), since)));
        if now - since < 0.5 {
            // egui adds the space above by itself.
            let rect = egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), from + ui.spacing().item_spacing.y..=to);
            // The buttons come first when the list is too low for all. They are at the bottom,
            // or at the top when they are beside the text.
            let align = if !one_row(&items[focus]) && to - from > ui.clip_rect().height() + 1.0 { egui::Align::BOTTOM } else { egui::Align::TOP };
            ui.scroll_to_rect(rect, only_if_any.then_some(align));
        }
    }
    items.len()
}

fn running_route(id: &str) -> Route {
    if id == jarvis_core::assistant::ID { Route::Home } else { Route::Team(id.to_owned()) }
}

#[test]
fn rename_keeps_anton_team_separate_from_home() {
    assert_eq!(running_route("other"), Route::Team("other".into()));
    assert_eq!(running_route(jarvis_core::assistant::ID), Route::Home);
}

/// Who works right now, what they do and for how long. Whoever waits for the owner is not here.
fn running(app: &mut JarvisApp, ui: &mut egui::Ui) {
    let words = Words::new(&app.prefs.ui_language);
    let now = now_ms();
    let rows: Vec<(String, String, String, Option<i64>, crate::scene::Look)> = app
        .snap
        .threads
        .iter()
        .chain(&app.snap.teams)
        .filter_map(|t| {
            let (line, since, scene) = t.going_on(words, now)?;
            Some((t.id().to_string(), title(words, &t.chat_name), line, since, scene))
        })
        .collect();
    if rows.is_empty() { return; }
    ui.add_space(S4);
    section(ui, words.text("In progress"), rows.len());
    for (id, name, line, since, scene) in rows {
        let (open, stop) = quiet_row(ui, Id::unique(("running-row", &id)), 52.0, &name, false, |ui, actions| {
            let r = ui.max_rect();
            let p = ui.painter();
            crate::scene::mini(p, egui::pos2(r.left() + 24.0, r.center().y), 0.4, scene, &id);
            let left = r.left() + 56.0;
            let (above, below) = (r.center().y - 10.0, r.center().y + 10.0);
            let mut right = r.right();
            if let Some(since) = since.filter(|_| !actions) {
                let time = p.text(egui::pos2(right, above), egui::Align2::RIGHT_CENTER, crate::live::span(now - since), egui::FontId::proportional(12.0), pal().ink3);
                right = time.left() - S2;
            }
            p.text(egui::pos2(left, above), egui::Align2::LEFT_CENTER, trim_to(p, &name, right - left, medium(14.0)), medium(14.0), pal().ink);
            line_of(ui, egui::Rect::from_min_max(egui::pos2(left, below - 10.0), egui::pos2(r.right(), below + 10.0)), &line);
        }, |ui| ui.add(quiet(words.text("Stop"))).on_hover_text(words.text("Stops what {name} is doing now").replace("{name}", &name)).clicked());
        if stop {
            app.stop_work(&id);
        } else if open {
            app.go(running_route(&id));
        }
    }
}

/// Tasks that were finished today, newest first.
fn done_today(app: &mut JarvisApp, ui: &mut egui::Ui) {
    let words = Words::new(&app.prefs.ui_language);
    let tasks = app.snap.teams.iter().enumerate().flat_map(|(team, view)| {
        view.tasks.iter().enumerate().map(move |(row, task)| ((team, row), task.status, task.updated_at))
    });
    let completed = crate::goal::daily::for_day(chrono::Local::now().date_naive(), tasks);
    if completed.latest.is_empty() { return; }
    ui.add_space(S4);
    section(ui, words.text("Done today"), completed.count);
    let many = app.snap.teams.len() > 1;
    let open_id = Id::unique("done-open");
    let open = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
    let rows = completed.latest.len();
    let mut chosen = None;
    for (team, row) in completed.latest.into_iter().take(if open { rows } else { DONE }) {
        let view = &app.snap.teams[team];
        let task = &view.tasks[row];
        ui.horizontal(|ui| {
            ui.label(RichText::new("\u{E182}").size(14.0).color(pal().green));
            let text = format!("#{} {}", task.number, task.title);
            let r = ui.add(egui::Label::new(RichText::new(text).size(14.0).color(pal().ink2)).truncate().sense(Sense::click()));
            let r = if many { r.on_hover_text(&view.team().name) } else { r };
            if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                chosen = Some((view.id().to_owned(), task.clone()));
            }
        });
    }
    if rows > DONE {
        let label = if open { words.text("Show fewer").to_owned() } else {
            words.text("Show more ({count})").replace("{count}", &(rows - DONE).to_string())
        };
        if ui.add(quiet(&label)).clicked() { ui.data_mut(|d| d.insert_temp(open_id, !open)); }
    }
    if let Some((id, task)) = chosen {
        app.go(Route::Team(id));
        crate::dialogs::open_task(app, &task);
    }
}

// ---------------------------------------------------------------- Behöver dig

#[derive(Clone)]
enum Kind {
    Approve { perm_id: String },
    Fix { member_id: String, paused: bool, interrupted: bool, dismissible: Option<String> },
    Ask { message: String },
    /// `whole`: all of a reminder or a notice, for the phone.
    Reply { from: String, whole: Option<String> },
    Wait(jarvis_core::supervisor::Waiting),
    /// May Anton run the project's tests?
    Tests,
}

#[derive(Clone)]
struct Todo {
    key: String,
    kind: Kind,
    team_id: String,
    title: String,
    detail: String,
    mono: Option<String>,
    full: Option<String>,
    at: i64,
}

impl Todo {
    fn rank(&self) -> u8 {
        match &self.kind {
            Kind::Approve { .. } => 0,
            Kind::Fix { paused: false, .. } => 1,
            Kind::Ask { .. } => 2,
            Kind::Reply { .. } => 3,
            Kind::Fix { paused: true, .. } | Kind::Wait(_) => 4,
            Kind::Tests => 5,
        }
    }

    fn look(&self) -> (&'static str, Color32) {
        match &self.kind {
            Kind::Approve { .. } => ("\u{E4E0}", pal().ochre),
            Kind::Fix { paused: false, .. } => ("\u{E4F6}", pal().red),
            Kind::Fix { paused: true, .. } | Kind::Wait(_) => ("‖", pal().ink3),
            Kind::Ask { .. } => (egui_phosphor::regular::QUESTION, pal().ochre),
            Kind::Tests => ("\u{E3E8}", pal().ochre),
            Kind::Reply { .. } => ("\u{E024}", pal().ink3),
        }
    }
}

/// How many things need the owner: the same number "Att göra" shows.
pub(crate) fn todo_count(app: &JarvisApp) -> usize {
    collect(app).len()
}

/// Match only the supervisor's fixed reasons. A monitor prefix belongs to
/// Anton only when the rest matches the recorded failure for this member.
fn pause_detail(words: Words, rt: &MemberRuntime) -> String {
    use jarvis_core::supervisor::{one_line, WAKE_LIMIT};
    match rt.activity.as_str() {
        "Stoppad av dig" => words.text("Stopped by you").to_owned(),
        "Stoppad av ledaren" => words.text("Stopped by the team lead").to_owned(),
        "Pensionerad" => words.text("Retired").to_owned(),
        reason if reason == format!("Pausad: väcktes {WAKE_LIMIT} gånger på 10 min. Tryck Fortsätt om det är meningen.") => {
            words.text("Paused after {count} wake-ups in 10 minutes. Choose Continue if this was intentional.")
                .replace("{count}", &WAKE_LIMIT.to_string())
        }
        activity => {
            if let Some(reason) = activity.strip_prefix("Pausad av Anton: ") {
                if rt.last_error.as_deref().is_some_and(|error| reason == one_line(error, 120)) {
                    return format!("{}: {}", words.text("Paused by Anton"), crate::logs::log_error(words, reason));
                }
            }
            activity.to_owned()
        }
    }
}

fn collect(app: &JarvisApp) -> Vec<Todo> {
    let mut out = vec![];
    let words = Words::new(&app.prefs.ui_language);
    let swedish = app.prefs.ui_language == "sv";
    let many = app.snap.teams.len() + app.snap.threads.len() > 1;
    let place = |team: &str| if many { format!("{team} · ") } else { String::new() };
    for tv in app.snap.chats() {
        let team = title(words, &tv.chat_name);
        for p in &tv.perms {
            let tool = crate::shell::friendly_in(words, &p.tool);
            // Substitute only in the template. Tool and member names can contain braces.
            let title = words.text("{member} wants to use {tool}").split("{member}")
                .map(|part| part.replace("{tool}", &tool)).collect::<Vec<_>>().join(&p.member);
            let age = theme::ago_in(words, p.created_at);
            out.push(Todo {
                key: p.id.clone(),
                kind: Kind::Approve { perm_id: p.id.clone() },
                team_id: tv.id().to_string(),
                title,
                detail: format!("{}{age}", place(&team)),
                mono: Some(crate::shell::summarize(&p.input)).filter(|s| !s.is_empty()),
                full: crate::shell::whole_request(&p.input),
                at: p.created_at,
            });
        }
        for m in tv.members.iter().filter(|m| tv.has_card(&m.id)) {
            let Some(rt) = tv.runtime.get(&m.id) else { continue };
            let raw = rt.last_error.as_deref().unwrap_or_default();
            let paused = match rt.status {
                RunStatus::Error if jarvis_core::supervisor::recover::goes_on_by_itself(raw) => continue,
                RunStatus::Error => false,
                RunStatus::Paused => true,
                _ => continue,
            };
            let why = match (paused, swedish) {
                (true, true) => rt.activity.clone(),
                (true, false) => pause_detail(words, rt),
                (false, true) => jarvis_core::supervisor::humanize_error(raw),
                (false, false) => crate::logs::log_error(words, raw),
            };
            let title = if paused { words.text("{member} is paused") } else { words.text("{member} stopped") };
            // A batch or a later message rules out dismissal, but retry still belongs in this chat.
            let interrupted = jarvis_core::supervisor::recover::is_private_interruption(tv.id(), rt);
            let dismissible = tv.interrupted_request.as_ref().filter(|request| request.to == m.name).map(|request| request.id.clone());
            out.push(Todo {
                key: format!("fix:{}", m.id),
                kind: Kind::Fix { member_id: m.id.clone(), paused, interrupted, dismissible },
                team_id: tv.id().to_string(),
                title: title.replace("{member}", &m.name),
                detail: format!("{}{}", place(&team), jarvis_core::supervisor::one_line(&why, 140)),
                mono: None,
                full: None,
                at: rt.updated_at,
            });
        }
        for (message, ask) in tv.open_asks() {
            let at = tv.messages.iter().find(|m| m.id == *message).map_or(0, |m| m.created_at);
            out.push(Todo {
                key: format!("ask:{message}"),
                kind: Kind::Ask { message: message.clone() },
                team_id: tv.id().to_string(),
                title: jarvis_core::threads::links::plain(&ask.question).into_owned(),
                detail: format!("{}{}", place(&team), ask.options.iter().map(|o| o.label.as_str()).collect::<Vec<_>>().join(" / ")),
                mono: None,
                full: None,
                at,
            });
        }
        if let Some(why) = tv.waiting() {
            out.push(Todo {
                key: format!("wait:{}:{why:?}", tv.id()),
                kind: Kind::Wait(why),
                team_id: tv.id().to_string(),
                title: words.sv(why.text()).to_owned(),
                detail: format!("{}{}", place(&team), words.sv(why.goes_on())),
                mono: None,
                full: None,
                at: tv.runtime.values().map(|rt| rt.updated_at).max().unwrap_or_default(),
            });
        }
        if tv.test_question.is_some() {
            out.push(Todo {
                key: format!("tests:{}", tv.id()),
                kind: Kind::Tests,
                team_id: tv.id().to_string(),
                title: crate::language::tr("Får Anton köra tester i {name}?").replace("{name}", &team),
                detail: crate::language::tr("Då bekräftas granskarens godkännande av riktiga testkörningar.").to_owned(),
                mono: None,
                full: None,
                at: 0,
            });
        }
        // One row per agent that wrote to you, newest message as the preview. Each reminder and notice has its own, so none hides another.
        let (notices, unread): (Vec<&Message>, Vec<&Message>) = app.unread_for_user(tv.id()).into_iter()
            .filter(|m| !tv.asks.contains_key(&m.id)).partition(|m| jarvis_core::reminders::is_notice(m));
        let mut senders: Vec<String> = unread.iter().map(|m| m.from.clone()).collect();
        senders.sort();
        senders.dedup();
        let by_sender = senders.iter().map(|from| unread.iter().copied().filter(|m| m.from == *from).collect::<Vec<&Message>>());
        for msgs in notices.into_iter().map(|m| vec![m]).chain(by_sender) {
            let Some(last) = msgs.iter().max_by_key(|m| m.created_at) else { continue };
            let from = last.from.clone();
            let mut title = words.text("{sender} wrote to you").replace("{sender}", &from);
            if msgs.len() > 1 {
                let count = words.text("{count} messages").replace("{count}", &msgs.len().to_string());
                title.push_str(&format!(" ({count})"));
            }
            out.push(Todo {
                key: format!("reply:{}:{from}:{}", tv.id(), last.id),
                kind: Kind::Reply { from: from.clone(), whole: jarvis_core::reminders::is_notice(last)
                    .then(|| format!("{}{}", place(&team), jarvis_core::threads::links::plain(&last.text))) },
                team_id: tv.id().to_string(),
                title,
                detail: format!("{}{}", place(&team), jarvis_core::threads::links::preview(&last.text, 160)),
                mono: None,
                full: None,
                at: last.created_at,
            });
        }
    }
    // Questions wait in line. Everything else shows the newest first.
    let order = |t: &Todo| if matches!(t.kind, Kind::Approve { .. }) { t.at } else { -t.at };
    out.sort_by_key(|t| (t.rank(), order(t)));
    out
}

/// `lead` is the row to do first: only it gets a filled button, so there is always
/// exactly one obvious next action on the screen. Until the row is `ready` it answers nothing.
/// `above` is the list above the chat, where `one_row` has the buttons beside the text.
#[allow(clippy::too_many_arguments)]
fn todo_row(app: &mut JarvisApp, ui: &mut egui::Ui, item: &Todo, lead: bool, ready: bool, keys: (bool, bool), above: bool, one_row: bool) {
    let words = Words::new(&app.prefs.ui_language);
    let (glyph, color) = item.look();
    // The attention list is shared across chats and notifications. Only this chat shows the request.
    let warn = matches!(item.kind, Kind::Fix { interrupted: true, .. }) && app.route == running_route(&item.team_id);
    let preview = match &item.kind {
        Kind::Fix { dismissible: Some(id), .. } if warn =>
            app.snap.team(&item.team_id).and_then(|view| view.interrupted_request.as_ref())
                .filter(|request| request.id == *id)
                .map(|request| format!("”{}”", jarvis_core::supervisor::one_line(&request.text, 120))),
        _ => None,
    };
    let mut open = false;
    let mut texts = |ui: &mut egui::Ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        // The title opens the place it is about; the buttons answer it.
        let title = ui.add(egui::Label::new(RichText::new(&item.title).font(medium(14.0)).color(pal().ink)).wrap().sense(Sense::click()));
        if title.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(words.text("Open")).clicked() {
            open = true;
        }
        if let Some(m) = &item.mono {
            let command = egui::Label::new(RichText::new(m).monospace().size(12.0).color(pal().ink));
            // Whole, unless the block below shows all of the request.
            ui.add(if item.full.is_none() { command.wrap() } else { command.truncate() });
        }
        if matches!(item.kind, Kind::Approve { .. }) {
            ui.add(egui::Label::new(RichText::new(&item.detail).size(12.0).color(pal().ink2)).truncate());
        } else {
            // Why something stopped or waits, in two lines at most and whole under the pointer.
            let mut why = egui::text::LayoutJob::simple(item.detail.clone(), egui::FontId::proportional(14.0), pal().ink2, f32::INFINITY);
            why.wrap.max_rows = 2;
            ui.add(egui::Label::new(why).wrap());
        }
        if let Some(text) = &preview {
            ui.add(egui::Label::new(RichText::new(text).color(pal().ink)).wrap());
        }
        if warn {
            ui.add(egui::Label::new(RichText::new(crate::language::tr("Åtgärden kan redan vara utförd. Kontrollera resultatet innan du försöker igen.")).color(pal().ochre)).wrap());
        }
    };
    // The card stands out by its fill. On the page it also needs a thin edge.
    let frame = egui::Frame::new()
        .fill(pal().raised)
        .stroke(Stroke::new(1.0, if above { pal().rule } else { pal().raised }))
        .corner_radius(CornerRadius::same(R_MD))
        .inner_margin(Margin { left: 12, right: 12, top: 10, bottom: 10 });
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            ui.label(RichText::new(glyph).size(16.0).color(color));
            if one_row {
                // The buttons end at the edge. Their width comes from the last frame.
                let id = Id::unique(("todo-buttons", &item.key));
                let known = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(150.0);
                ui.vertical(|ui| {
                    ui.set_width((ui.available_width() - known - 10.0).max(120.0));
                    texts(ui);
                });
                let width = ui.horizontal(|ui| answers(app, ui, item, lead, ready, keys)).response.rect.width();
                if (width - known).abs() > 0.5 {
                    ui.data_mut(|d| d.insert_temp(id, width));
                    ui.ctx().request_repaint();
                }
            } else {
                ui.vertical(|ui| {
                    texts(ui);
                    if let Some(full) = &item.full {
                        ui.add_space(S1);
                        crate::shell::request_block(ui, &item.key, full);
                    }
                    ui.add_space(S1);
                    if preview.is_some() {
                        ui.horizontal_wrapped(|ui| answers(app, ui, item, lead, ready, keys));
                    } else {
                        ui.horizontal(|ui| answers(app, ui, item, lead, ready, keys));
                    }
                });
            }
        });
    });
    if open {
        app.go(running_route(&item.team_id));
    }
}

/// The buttons of a card.
fn answers(app: &mut JarvisApp, ui: &mut egui::Ui, item: &Todo, lead: bool, ready: bool, (mk, sk): (bool, bool)) {
    let (mk, sk) = (mk && ready, sk && ready);
    let words = Words::new(&app.prefs.ui_language);
    let main = |t: &str| if lead { primary(t) } else { secondary(t) };
    ui.spacing_mut().item_spacing.x = S2;
    // A key never answers what the owner cannot see.
    let buttons = egui::Rect::from_min_size(ui.cursor().min, vec2(1.0, 34.0));
    let seen = ui.clip_rect().contains_rect(buttons);
    let (mk, sk) = (mk && seen, sk && seen);
    let team = item.team_id.clone();
    // One order everywhere (home, the banner, the phone): the other choice on
    // the left, the main action on the right.
    match &item.kind {
        Kind::Approve { perm_id } => {
            let saving = app.deciding(perm_id);
            let no = ui.add_enabled(!saving && ready, secondary(words.text("Deny"))).clicked() || sk;
            let yes = ui.add_enabled(!saving && ready, main(words.text("Allow"))).clicked() || mk;
            if saving {
                ui.spinner();
            } else if yes {
                app.decide(perm_id, true);
            } else if no {
                app.decide(perm_id, false);
            }
        }
        Kind::Fix { member_id, interrupted: true, dismissible, .. } => {
            // Shared shortcuts must never replay or close an uncertain action.
            if app.route != running_route(&team) {
                if ui.add(quiet(words.text("Open"))).clicked() { app.go(running_route(&team)); }
                return;
            }
            let enabled = ready && !app.working_on(member_id);
            let close = dismissible.as_ref().filter(|_| ui.add_enabled(enabled, secondary(crate::language::tr("Avsluta utan nytt försök"))).clicked());
            let retry = ui.add_enabled(enabled, main(words.text("Try again"))).clicked();
            if let Some(request) = close {
                if app.check_stopping(&team) { return; }
                let (member, request, at) = (member_id.clone(), request.clone(), item.at);
                app.work(member_id, move |sup| sup.dismiss_interrupted(&member, at, &request), |app, result| {
                    app.act(result);
                });
            } else if retry {
                app.resume_member(member_id);
            }
        }
        Kind::Fix { member_id, paused, .. } => {
            let other = ui.add(quiet(words.text("Open"))).clicked() || sk;
            let go = ui.add_enabled(ready, main(if *paused { words.text("Continue") } else { words.text("Try again") })).clicked() || mk;
            if go {
                app.resume_member(member_id);
            } else if other {
                app.go(running_route(&team));
            }
        }
        Kind::Ask { message } => {
            let skip = ui.add_enabled(ready, quiet(words.text("Close"))).clicked() || sk;
            if skip {
                let closed = jarvis_core::asks::dismiss(&app.store, &team, message);
                if app.act(closed).is_some() { app.refresh(); }
            } else if ui.add(main(words.text("Reply"))).clicked() || mk {
                app.open_chat(&format!("#{team}/{message}"));
            }
        }
        Kind::Wait(why) => {
            use jarvis_core::supervisor::Help;
            let other = ui.add(quiet(words.text("Open"))).clicked() || sk;
            let help = why.help();
            let label = match help {
                Help::OpenBudget => words.sv("Öppna budgeten"),
                Help::TryNow => words.text("Try again"),
            };
            let go = ui.add_enabled(ready, main(label)).clicked() || mk;
            match help {
                _ if !go => if other { app.go(running_route(&team)) },
                Help::OpenBudget => app.go(Route::Settings(crate::app::SettingsTab::Budget)),
                Help::TryNow => {
                    let id = team.clone();
                    app.work(&format!("try:{team}"), move |sup| sup.try_now(&id), |app, result| { app.act(result); });
                }
            }
        }
        Kind::Tests => {
            let no = ui.add_enabled(ready, quiet(crate::language::tr("Inte nu"))).clicked() || sk;
            if ui.add(main(words.text("Open"))).clicked() || mk {
                app.go(running_route(&team));
            } else if no {
                let done = jarvis_core::review_proof::automatic::decline(&app.store, &team);
                app.act(done);
            }
        }
        // Drawn by `reply_row`.
        Kind::Reply { .. } => {}
    }
}

/// Someone wrote and nobody has read it: one line, with its answers when the pointer is there.
fn reply_row(app: &mut JarvisApp, ui: &mut egui::Ui, item: &Todo, from: &str, marked: bool, ready: bool, (mk, sk): (bool, bool)) {
    const HEIGHT: f32 = 34.0;
    let words = Words::new(&app.prefs.ui_language);
    let team = item.team_id.clone();
    // A thread has one agent, so its name says more than who wrote.
    let place = app.snap.team(&team).map(|t| title(words, &t.chat_name)).unwrap_or_default();
    let direct = jarvis_core::assistant::is_direct(&team);
    let who = if direct && team != jarvis_core::assistant::ID { place.as_str() } else { item.title.as_str() };
    let text = item.detail.strip_prefix(place.as_str()).and_then(|t| t.strip_prefix(" · ")).filter(|_| direct).unwrap_or(&item.detail);
    // A key never answers what the owner cannot see.
    let line = egui::Rect::from_min_size(ui.cursor().min, vec2(1.0, HEIGHT));
    let seen = ready && ui.clip_rect().contains_rect(line);
    let (open, (reply, read)) = quiet_row(ui, Id::unique(("reply-row", &item.key)), HEIGHT, &item.title, marked, |ui, actions| {
        let r = ui.max_rect();
        let (left, y) = (r.left() + S3, r.center().y);
        let font = egui::FontId::proportional(14.0);
        let p = ui.painter();
        p.circle_filled(egui::pos2(r.left() + 4.0, y), 3.5, pal().accent);
        let mut right = r.right();
        if !actions {
            let age = p.text(egui::pos2(right, y), egui::Align2::RIGHT_CENTER, theme::ago_in(words, item.at), egui::FontId::proportional(12.0), pal().ink3);
            right = age.left() - S2;
        }
        let who = trim_to(p, who, (right - left) * 0.7, font.clone());
        let who = p.text(egui::pos2(left, y), egui::Align2::LEFT_CENTER, who, font, pal().ink);
        line_of(ui, egui::Rect::from_min_max(egui::pos2(who.right() + S2, r.top()), egui::pos2(right, r.bottom())), text);
    }, |ui| {
        let reply = ui.add(quiet(words.text("Reply"))).clicked();
        (reply, ui.add_enabled(ready, quiet(words.text("Mark as read"))).clicked())
    });
    if reply || mk && seen {
        if direct {
            crate::conv::focus(ui.ctx(), if team == jarvis_core::assistant::ID { "home" } else { &team });
            app.go(running_route(&team));
        } else {
            app.ui_for(&team).conversation = from.to_owned();
            app.layout.tab = crate::app::TeamTab::Conversation;
            app.go(Route::Team(team));
        }
    } else if read || sk && seen {
        app.mark_read_with_undo(&team);
    } else if open {
        app.go(running_route(&team));
    }
}

fn ghost_row(ui: &mut egui::Ui, text: &str, color: Color32, age: f32) {
    // Stays 0.7 s with a check, then folds away over 320 ms (at once with reduced motion).
    let raw = ((age - 0.7) / 0.32).clamp(0.0, 1.0);
    let fold = if motion::reduced() { if age > 0.7 { 1.0 } else { 0.0 } } else { motion::ease_in_out(raw) };
    let height = (44.0 * (1.0 - fold)).round();
    if height < 1.0 {
        return;
    }
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let p = ui.painter().with_clip_rect(rect);
    let a = 1.0 - fold;
    p.text(egui::pos2(rect.left() + 10.0, rect.top() + 22.0), egui::Align2::LEFT_CENTER, if color == pal().red { "\u{E4F6}" } else { "\u{E182}" }, egui::FontId::proportional(16.0), theme::alpha(color, a));
    p.text(egui::pos2(rect.left() + 36.0, rect.top() + 22.0), egui::Align2::LEFT_CENTER, text, medium(14.0), theme::alpha(pal().ink, a));
}

/// Shortens `s` to one line that really fits `width` points in `font` (measured, not guessed),
/// ending in "…" when cut.
pub fn trim_to(p: &egui::Painter, s: &str, width: f32, font: egui::FontId) -> String {
    let line = jarvis_core::supervisor::one_line(s, 400);
    let fits = |t: &str| p.layout_no_wrap(t.to_string(), font.clone(), pal().ink).size().x <= width;
    if fits(&line) {
        return line;
    }
    let chars: Vec<char> = line.chars().collect();
    let (mut lo, mut hi) = (0usize, chars.len());
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        let cand: String = chars[..mid].iter().collect::<String>().trim_end().to_string() + "…";
        if fits(&cand) { lo = mid } else { hi = mid - 1 }
    }
    chars[..lo].iter().collect::<String>().trim_end().to_string() + "…"
}

/// What the phone and the desktop get told about: one line per "Att göra" item,
/// with the answers that can be given from the notification.
pub(crate) struct PushItem {
    pub key: String,
    pub title: String,
    pub detail: String,
    /// Everything an agent asks to do, so that nobody has to answer without having read it.
    pub request: Option<String>,
    /// (button label, reply text sent back to Anton)
    pub actions: Vec<(String, String)>,
    /// All of a reminder or a notice, for the phone. `detail` is its first line.
    pub whole: Option<String>,
    /// When a reminder came, otherwise 0.
    pub reminded: i64,
}

pub(crate) fn push_items(app: &JarvisApp) -> Vec<PushItem> {
    let words = Words::new(&app.prefs.ui_language);
    collect(app)
        .into_iter()
        // What a night job has to say waits until the morning, and then comes as something new.
        .filter(|t| !crate::night::is_quiet(app, &t.team_id))
        .map(|t| {
            let actions = match &t.kind {
                Kind::Approve { perm_id } => vec![
                    (words.text("Allow").to_owned(), format!("allow:{perm_id}")),
                    (words.text("Deny").to_owned(), format!("deny:{perm_id}")),
                ],
                Kind::Fix { member_id, paused, .. }
                    if app.snap.team(&t.team_id).and_then(|view| view.notification_retry(member_id)).is_some() =>
                {
                    vec![(words.text("Try again").to_owned(), jarvis_core::connect::PhoneRetry::button(member_id, *paused, t.at))]
                }
                _ => vec![],
            };
            let key = match &t.kind {
                Kind::Fix { paused, .. } => format!("{}:{paused}:{}", t.key, t.at),
                _ => t.key.clone(),
            };
            let request = t.full.or(t.mono).filter(|_| matches!(t.kind, Kind::Approve { .. }));
            let reminded = if key.contains(":reminder-") { t.at } else { 0 };
            let whole = if let Kind::Reply { whole, .. } = t.kind { whole } else { None };
            PushItem { key, title: t.title, detail: t.detail, request, actions, whole, reminded }
        })
        .collect()
}

#[cfg(test)]
mod notification_language {
    use super::*;
    use crate::state::TeamView;
    use egui_kittest::{kittest::Queryable, Harness};
    use jarvis_core::supervisor::Supervisor;
    use std::sync::Arc;

    fn fixture() -> (tempfile::TempDir, JarvisApp) {
        let dir = tempfile::tempdir().unwrap();
        let sup = Supervisor::new(
            dir.path().join("jarvis.db"), dir.path().into(), "fixture".into(), Arc::new(|_| None),
        );
        let mut app = JarvisApp::headless(&egui::Context::default(), dir.path().into(), sup).unwrap();
        app.prefs.ui_language = "en".into();
        let team = Team {
            id: "cards".into(), name: "Öppna".into(), description: String::new(),
            project_path: dir.path().display().to_string(), permission_mode: PermissionMode::Ask,
            isolate_plugins: false, created_at: 1,
        };
        let lead = Member::new(&team.id, "Maja", true);
        let other = Member::new(&team.id, "Sam", false);
        app.store.create_team(&team, &[lead.clone(), other.clone()]).unwrap();
        let request = app.store.create_permission(&team.id, &lead.name, "PowerShell", "{}").unwrap();
        let messages = [("1", 1, "Hej"), ("2", 2, "Tillåt {count} meddelanden")].map(|(id, at, text)| Message {
            id: id.into(), team_id: team.id.clone(), from: "Neka".into(), to: USER.into(),
            text: text.into(), created_at: at,
        });
        app.snap.assistant = None;
        app.snap.teams = vec![TeamView {
            team: Some(team.clone()), chat_name: team.name.clone(), launched: true,
            runtime: [
                (lead.id.clone(), MemberRuntime {
                    status: RunStatus::Error, last_error: Some("timeout".into()), updated_at: 3, ..Default::default()
                }),
                (other.id.clone(), MemberRuntime {
                    status: RunStatus::Paused, activity: "Väntar på mig".into(), updated_at: 4, ..Default::default()
                }),
            ].into(),
            members: vec![lead, other], messages: Arc::new(messages.into()), perms: vec![request],
            ..Default::default()
        }, TeamView {
            team: Some(Team { id: "second".into(), name: "Second".into(), ..team }),
            ..Default::default()
        }];
        (dir, app)
    }

    #[test]
    fn an_agent_that_goes_on_by_itself_asks_nothing_of_the_owner() {
        let (_dir, mut app) = fixture();
        let failed = |app: &JarvisApp| push_items(app).iter().any(|item| item.title == "Maja stopped");
        assert!(failed(&app));
        for rt in app.snap.teams[0].runtime.values_mut().filter(|rt| rt.status == RunStatus::Error) {
            rt.last_error = Some("timeout (Anton tries again by itself)".into());
        }
        assert!(!failed(&app));
    }

    #[test]
    fn an_agent_that_is_retired_or_stopped_by_the_lead_asks_nothing_of_the_owner() {
        let (_dir, mut app) = fixture();
        let sam = app.snap.teams[0].members[1].clone();
        for (state, asks) in [("active", true), ("stopped_by_owner", true), ("stopped_by_lead", false), ("retired", false)] {
            let team = &mut app.snap.teams[0];
            team.control.insert(sam.id.clone(), state.into());
            // The team page still lets the owner overrule the lead.
            assert_eq!(team.status_of(&sam) == RunStatus::Paused, state != "retired", "{state}");
            assert_eq!(push_items(&app).iter().any(|item| item.title == "Sam is paused"), asks, "{state}");
        }
    }

    #[test]
    fn push_labels_switch_without_rewriting_content_or_reply_commands() {
        let (_dir, mut app) = fixture();
        let en = push_items(&app);
        assert_eq!(en.len(), 4);
        assert_eq!(en[0].title, "Maja wants to use the terminal");
        assert_eq!(en[0].detail, "Öppna · Just now");
        assert_eq!(en[0].actions, vec![
            ("Allow".into(), format!("allow:{}", en[0].key)), ("Deny".into(), format!("deny:{}", en[0].key)),
        ]);
        assert_eq!(en[1].title, "Maja stopped");
        assert_eq!(en[1].detail, "Öppna · The request timed out.");
        assert_eq!(en[1].actions[0].0, "Try again");
        assert_eq!(en[2].title, "Neka wrote to you (2 messages)");
        assert_eq!(en[2].detail, "Öppna · Tillåt {count} meddelanden");
        assert_eq!(en[3].title, "Sam is paused");
        assert_eq!(en[3].detail, "Öppna · Väntar på mig");

        app.prefs.ui_language = "sv".into();
        let sv = push_items(&app);
        assert_eq!(sv[0].title, "Maja vill använda terminalen");
        assert_eq!(sv[0].detail, "Öppna · nyss");
        assert_eq!(sv[1].detail, "Öppna · Tog för lång tid och avbröts.");
        assert_eq!(sv[2].title, "Neka skrev till dig (2 meddelanden)");
        assert_eq!(sv[2].detail, en[2].detail);
        assert_eq!(sv[3].title, "Sam är pausad");
        for (a, b) in en.iter().zip(&sv) {
            assert_eq!(a.key, b.key);
            assert!(a.actions.iter().map(|(_, action)| action).eq(b.actions.iter().map(|(_, action)| action)));
        }
    }

    /// A page with only the list. A key press takes several frames, so they are short beside the lock.
    fn list(app: JarvisApp) -> Harness<'static, JarvisApp> {
        let mut h = Harness::builder().with_size(vec2(920., 1050.)).with_step_dt(0.05).with_context_setup(crate::theme::install)
            .build_ui_state(|ui, app: &mut JarvisApp| { needs_you(app, ui, false); }, app);
        h.run_steps(4);
        h
    }

    fn ask(app: &mut JarvisApp, command: &str, at: i64) -> String {
        let mut request = app.store.create_permission("cards", "Sam", "Bash", &serde_json::json!({"command": command}).to_string()).unwrap();
        request.created_at = at;
        app.snap.teams[0].perms.insert(0, request.clone());
        request.id
    }

    #[test]
    fn a_new_question_never_takes_the_place_of_the_one_being_read() {
        let (_dir, app) = fixture();
        let mut h = list(app);
        let first = h.state().snap.teams[0].perms[0].clone();
        assert_eq!(h.state().todo_focus.0, first.id);
        // A newer question, placed first by its team.
        let newer = ask(h.state_mut(), "echo newer", first.created_at + 1000);
        h.run_steps(1);
        assert_eq!(h.state().todo_focus, (first.id.clone(), 0));
        // An older one turns up in another team: the mark follows its row, and nothing can be answered yet.
        let older = ask(h.state_mut(), "echo older", first.created_at - 1000);
        h.run_steps(1);
        assert_eq!(h.state().todo_focus, (first.id.clone(), 1));
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
        h.run_steps(1);
        let state = |h: &Harness<JarvisApp>, id: &str| h.state().store.permission(id).unwrap().state;
        for id in [&first.id, &newer, &older] {
            assert_eq!(state(&h, id), PermissionState::Pending, "answered right after the rows moved");
        }
        h.run_steps(60);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
        h.run_steps(2);
        assert_eq!(state(&h, &first.id), PermissionState::Allowed);
        assert!([&newer, &older].iter().all(|id| state(&h, id) == PermissionState::Pending));
    }

    #[test]
    fn the_banner_answers_the_oldest_question_and_waits_after_a_move() {
        let (_dir, mut app) = fixture();
        app.go(Route::Team("cards".into()));
        let first = app.snap.teams[0].perms[0].clone();
        let newer = ask(&mut app, "echo newer", first.created_at + 1000);
        let mut h = Harness::builder().with_size(vec2(1760., 980.)).with_step_dt(0.05).with_context_setup(crate::theme::install)
            .build_ui_state(|ui, app: &mut JarvisApp| crate::shell::shell(app, ui), app);
        h.run_steps(40);
        let older = ask(h.state_mut(), "echo older", first.created_at - 1000);
        h.run_steps(1);
        let press = |h: &mut Harness<JarvisApp>| {
            h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
            h.run_steps(1);
        };
        let state = |h: &Harness<JarvisApp>, id: &str| h.state().store.permission(id).unwrap().state;
        press(&mut h);
        assert!([&first.id, &newer, &older].iter().all(|id| state(&h, id) == PermissionState::Pending));
        h.run_steps(60);
        press(&mut h);
        h.run_steps(2);
        assert_eq!(state(&h, &older), PermissionState::Allowed);
        assert!([&first.id, &newer].iter().all(|id| state(&h, id) == PermissionState::Pending));
    }

    #[test]
    fn attention_cards_show_localized_actions_and_empty_state() {
        let (_dir, app) = fixture();
        let mut h = Harness::builder()
            .with_size(vec2(920., 1050.))
            .with_context_setup(crate::theme::install)
            .build_ui_state(|ui, app: &mut JarvisApp| { needs_you(app, ui, false); }, app);
        h.run_steps(36);
        for label in ["Needs your attention", "Deny", "Allow", "Try again", "Mark as read", "Reply", "Continue"] {
            assert!(h.query_by_label(label).is_some(), "missing {label}");
        }
        assert!(h.query_by_label_contains("J/K selects a row").is_some());
        h.state_mut().snap.teams.clear();
        h.run_steps(2);
        assert!(h.query_by_label("Nothing needs your attention. Questions, errors and approvals appear here.").is_some());
    }

    #[test]
    fn approval_card_and_banner_show_the_whole_request() {
        let (_dir, mut app) = fixture();
        let command = format!("cargo test {}; rm -rf C:/important", "a".repeat(200));
        let input = serde_json::json!({"command":command}).to_string();
        let request = app.store.create_permission("cards", "Maja", "Bash", &input).unwrap();
        app.snap.teams[0].perms = vec![request];
        let mut h = Harness::builder()
            .with_size(vec2(920., 1050.))
            .with_context_setup(crate::theme::install)
            .build_ui_state(|ui, app: &mut JarvisApp| { needs_you(app, ui, false); }, app);
        h.run_steps(36);
        assert!(h.query_by_label_contains("rm -rf C:/important").is_some(), "the card hides the end of the command");
        let (_dir, mut app) = fixture();
        let request = app.store.create_permission("cards", "Maja", "Bash", &input).unwrap();
        app.snap.teams[0].perms = vec![request];
        app.go(Route::Team("cards".into()));
        let mut h = Harness::builder()
            .with_size(vec2(1760., 980.))
            .with_context_setup(crate::theme::install)
            .build_ui_state(|ui, app: &mut JarvisApp| crate::shell::shell(app, ui), app);
        h.run_steps(28);
        assert!(h.query_by_label_contains("rm -rf C:/important").is_some(), "the banner hides the end of the command");
        assert!(h.query_by_label("Allow").is_some());
    }

    #[test]
    fn allowing_all_covers_only_requests_that_are_shown() {
        let (_dir, mut app) = fixture();
        for n in 0..5 {
            let request = app.store.create_permission("cards", "Maja", "Read", &format!("{{\"path\":\"{n}\"}}")).unwrap();
            app.snap.teams[0].perms.push(request);
        }
        app.go(Route::Team("cards".into()));
        let mut h = Harness::builder()
            .with_size(vec2(1760., 980.))
            .with_context_setup(crate::theme::install)
            .build_ui_state(|ui, app: &mut JarvisApp| crate::shell::shell(app, ui), app);
        h.run_steps(28);
        assert!(h.query_by_label_contains("Allow all from Maja").is_none(), "five of the requests are not shown yet");
        h.get_by_label("Show all 6 pending items").click();
        h.run_steps(28);
        h.get_by_label_contains("Allow all from Maja").click();
        h.run_steps(6);
        let states: Vec<_> = h.state().snap.teams[0].perms.iter()
            .map(|p| h.state().store.permission(&p.id).unwrap().state).collect();
        assert_eq!(states[..4], [PermissionState::Allowed; 4]);
        assert_eq!(states[4..], [PermissionState::Pending; 2], "a request nobody saw was allowed");
    }

    #[test]
    fn decision_feedback_uses_the_same_language_as_the_request() {
        let (_dir, mut app) = fixture();
        let id = app.snap.teams[0].perms[0].id.clone();
        app.decide(&id, true);
        assert_eq!(app.store.permission(&id).unwrap().state, PermissionState::Allowed);
        assert_eq!(app.resolved[0].text, "Allowed: Maja · the terminal");
        let request = app.store.create_permission("cards", "Sam", "Edit", "{}").unwrap();
        let id = request.id.clone();
        app.snap.teams[0].perms.push(request);
        app.decide(&id, false);
        assert_eq!(app.store.permission(&id).unwrap().state, PermissionState::Denied);
        assert_eq!(app.resolved[1].text, "Denied: Sam · file editing");
    }

    #[test]
    fn known_pause_reasons_preserve_unrecognized_activity_and_swedish_text() {
        use jarvis_core::supervisor::WAKE_LIMIT;
        let (_dir, mut app) = fixture();
        let id = app.snap.teams[0].members[1].id.clone();
        let wake = format!("Pausad: väcktes {WAKE_LIMIT} gånger på 10 min. Tryck Fortsätt om det är meningen.");
        let expected = format!("Paused after {WAKE_LIMIT} wake-ups in 10 minutes. Choose Continue if this was intentional.");
        for (activity, error, translated) in [
            ("Stoppad av dig", None, "Stopped by you"),
            ("Stoppad av ledaren", None, "Stopped by the team lead"),
            ("Pensionerad", None, "Retired"),
            (wake.as_str(), None, expected.as_str()),
            ("Pausad av Anton: timeout", Some("timeout"), "Paused by Anton: The request timed out."),
            ("Pausad av Anton: timeout", Some("other"), "Pausad av Anton: timeout"),
            ("Pausad av Anton: {name}", None, "Pausad av Anton: {name}"),
            ("Stoppad av dig? Fråga mig.", None, "Stoppad av dig? Fråga mig."),
        ] {
            let rt = app.snap.teams[0].runtime.get_mut(&id).unwrap();
            rt.activity = activity.into();
            rt.last_error = error.map(str::to_owned);
            for (locale, detail) in [("en", translated), ("sv", activity)] {
                app.prefs.ui_language = locale.into();
                let items = push_items(&app);
                assert_eq!(items[3].detail, format!("Öppna · {detail}"), "{locale} {activity}");
                assert_eq!(items[2].detail, "Öppna · Tillåt {count} meddelanden");
            }
        }
    }

    #[test]
    fn team_banner_switches_language_and_only_allows_the_named_batch() {
        let (_dir, mut app) = fixture();
        for (member, tool) in [("Maja", "WebFetch"), ("Sam", "mcp__Neka__{tool}"), ("Sam", "Edit"), ("Sam", "Read")] {
            let request = app.store.create_permission("cards", member, tool, "{}").unwrap();
            app.snap.teams[0].perms.push(request);
        }
        app.go(Route::Team("cards".into()));
        let mut h = Harness::builder()
            .with_size(vec2(1760., 980.))
            .with_context_setup(crate::theme::install)
            .build_ui_state(|ui, app: &mut JarvisApp| crate::shell::shell(app, ui), app);
        h.run_steps(28);
        assert_eq!(h.query_all_by_label("Allow").count(), 1, "one request at a time until the owner wants the rest");
        h.get_by_label("Show all 5 pending items").click();
        h.run_steps(28);
        assert_eq!(h.query_all_by_label("Allow").count(), 4);
        assert_eq!(h.query_all_by_label("Deny").count(), 4);
        for label in [
            "Ctrl+Enter to allow · Ctrl+Backspace to deny",
            "wants to use the terminal:",
            "wants to use the web:",
            "wants to use Neka › {tool}:",
            "+ 1 more. Open the team to see all.",
        ] {
            assert!(h.query_by_label(label).is_some(), "missing {label}");
        }
        h.state_mut().prefs.ui_language = "sv".into();
        h.run_steps(4);
        assert_eq!(h.query_all_by_label("Tillåt").count(), 4);
        assert!(h.query_by_label("vill använda terminalen:").is_some());
        assert!(h.query_by_label("Tillåt alla från Maja · Öppna (2)").is_some());
        h.state_mut().prefs.ui_language = "en".into();
        h.run_steps(4);
        h.get_by_label("Allow all from Maja · Öppna (2)").click();
        h.run_steps(6);
        for request in &h.state().snap.teams[0].perms {
            let expected = if request.member == "Maja" { PermissionState::Allowed } else { PermissionState::Pending };
            assert_eq!(h.state().store.permission(&request.id).unwrap().state, expected, "{}", request.member);
        }
    }

    #[test]
    fn landing_cards_read_busy_teams_without_copying_every_runtime() {
        use crate::state::RUNTIME_CLONES;
        let (_dir, mut app) = fixture();
        let base = app.snap.teams[0].team().clone();
        app.snap.teams = (0..16).map(|team| {
            let id = format!("team-{team}");
            let mut view = TeamView {
                team: Some(Team { id: id.clone(), name: id.clone(), ..base.clone() }),
                chat_name: id.clone(), launched: true, ..Default::default()
            };
            for worker in 0..8 {
                let member = Member::new(&id, &format!("worker-{worker}"), worker == 0);
                let mut rt = MemberRuntime { member_id: member.id.clone(), ..Default::default() };
                match worker {
                    0 => { rt.status = RunStatus::Error; rt.last_error = Some("timeout".into()); }
                    1 => { rt.status = RunStatus::Paused; rt.activity = "Stoppad av dig".into(); }
                    _ => { rt.status = RunStatus::Working; rt.activity = "a".repeat(4096); }
                }
                view.runtime.insert(member.id.clone(), rt);
                view.members.push(member);
            }
            view
        }).collect();
        RUNTIME_CLONES.with(|count| count.set(0));
        let start = std::time::Instant::now();
        for _ in 0..120 {
            // Both the status line and the daily briefing are visible on the wide landing page.
            assert_eq!(todo_count(&app), 32);
            let cards = push_items(&app);
            assert_eq!(cards.len(), 32);
            assert!(cards[..16].iter().all(|item| item.detail.ends_with(" · The request timed out.")));
            assert!(cards[16..].iter().all(|item| item.detail.ends_with(" · Stopped by you")));
        }
        let elapsed = start.elapsed();
        let copies = RUNTIME_CLONES.with(|count| count.replace(0));
        println!("120 landing card passes for 16 teams of 8 workers: {copies} runtime copies in {elapsed:?}");
        assert_eq!(copies, 0, "building card labels copied full runtime records");
    }
}
