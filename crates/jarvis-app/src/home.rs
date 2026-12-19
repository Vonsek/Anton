//! Home: the conversation with Anton.
//!
//! The page is one question: what should Anton do? The transcript with Anton fills the
//! middle and the composer sits at the bottom, like any chat. The right margin, "I dag", keeps
//! what needs the owner (approvals, stopped agents, replies, reviews), what is running now with
//! a way to stop it, and what was finished today. Narrow windows move "Behöver dig" above the
//! conversation instead.

use crate::app::{JarvisApp, Route, SettingsTab};
use crate::motion;
use crate::theme::{self, *};
use egui::{vec2, Color32, CornerRadius, Id, Margin, RichText, Sense, Stroke};
use jarvis_core::model::*;

/// Width of the "I dag" margin, and the window width from which it is shown.
const MARGIN_W: f32 = 340.0;
const MARGIN_FROM: f32 = 1100.0;

pub fn home(app: &mut JarvisApp, ui: &mut egui::Ui) {
    let area = ui.max_rect();
    ui.allocate_rect(area, Sense::hover());
    let jarvis = app.snap.assistant.as_ref().map(|t| t.id().to_owned());
    let can_toggle = area.width() >= MARGIN_FROM && !app.snap.teams.is_empty();
    let focus_id = Id::unique("focus-mode");
    let focused = can_toggle && ui.data(|d| d.get_temp::<bool>(focus_id).unwrap_or(false));
    let wide = can_toggle && !focused;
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
    ui.scope_builder(egui::UiBuilder::new().max_rect(main).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
        header(app, ui, jarvis.as_deref(), can_toggle.then_some((focus_id, focused)));
        conversation(app, ui, jarvis.as_deref(), !can_toggle);
    });
}

/// The header only reflects the assistant’s own runtime.
fn header(app: &mut JarvisApp, ui: &mut egui::Ui, jarvis: Option<&str>, overview: Option<(Id, bool)>) {
    let tv = jarvis.and_then(|id| app.snap.team(id)).cloned();
    let working = tv.as_ref().map(|t| t.working()).unwrap_or(0);
    egui::Frame::new().inner_margin(Margin { left: 28, right: 28, top: 18, bottom: 12 }).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            ui.horizontal(|ui| {
                ui.label(RichText::new("Anton").font(semibold(16.0)).color(pal().ink));
                let (c, line) = match &tv {
                    Some(t) if working > 0 => (status_color(t.headline().0), t.headline().1),
                    Some(t) if t.count(RunStatus::Error) > 0 => (status_color(RunStatus::Error), "Kunde inte svara".into()),
                    _ => (status_color(RunStatus::Idle), "Huvudchatt".to_string()),
                };
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let (r, _) = ui.allocate_exact_size(vec2(8.0, 16.0), Sense::hover());
                    ui.painter().circle_filled(r.center(), 3.5, c);
                    ui.label(RichText::new(line).size(14.0).color(pal().ink2));
                });
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = S2;
                let paused = app.snap.automation_paused;
                let label = if paused { "Återuppta automatik" } else { "Pausa automatik" };
                if ui.add(ghost(label)).on_hover_text("Styr Antons delegering, bemanning och automatiska återhämtning. Pågående arbete fortsätter.").clicked() {
                    let result = jarvis_core::monitor::set_anton_paused(&app.store, !paused);
                    if result.is_ok() { app.snap.automation_paused = !paused; }
                    app.act(result);
                }
                if let Some((id, focused)) = overview {
                    let label = if focused { "Visa översikt" } else { "Dölj översikt" };
                    if ui.add(ghost(label)).clicked() {
                        ui.data_mut(|d| d.insert_temp(id, !focused));
                    }
                }
                if let Some(t) = &tv {
                    if let Some(anton) = t.members.first() {
                        if ui.add_enabled(working == 0, ghost("Detaljer")).on_hover_text("Antons modell, konto och instruktioner").clicked() {
                            crate::dialogs::open_edit_member(app, anton);
                        }
                    }
                    if t.working() > 0 && ui.add(secondary("\u{E46C}  Stoppa")).on_hover_text("Avbryter det Anton gör just nu. Inget raderas.").clicked() {
                        app.stop_work(t.id());
                    }
                }
            });
        });
    });
}

fn conversation(app: &mut JarvisApp, ui: &mut egui::Ui, jarvis: Option<&str>, narrow: bool) {
    let tv = jarvis.and_then(|id| app.snap.team(id)).cloned();
    crate::conv::column(ui, |ui| {
        if app.release.ready {
            update_card(app, ui);
            ui.add_space(S3);
        }
        // Narrow window: what needs the owner comes first, above the talk.
        // At tight heights (e.g. 300% scaling), show one complete card with an explicit
        // toggle instead of slicing the second card in half.
        if narrow && app.snap.chats().next().is_some() {
            let expand_id = egui::Id::unique("home-needs-expand");
            let tight = ui.available_height() < 360.0;
            let expanded = ui.data(|d| d.get_temp::<bool>(expand_id).unwrap_or(false));
            // Keep room for the first card in full without slicing the top of a second card in half.
            let cap = (ui.available_height() * 0.32).clamp(112.0, 176.0);
            if tight && !expanded {
                let n = needs_you_limited(app, ui, true, Some(1));
                if n > 1 {
                    if ui.add(ghost(&format!("\u{E136}  Visa alla {n} som väntar"))).clicked() {
                        ui.data_mut(|d| d.insert_temp(expand_id, true));
                    }
                }
                if n > 0 {
                    ui.add_space(S3);
                }
            } else {
                let out = egui::ScrollArea::vertical().id_salt("home-needs").max_height(cap).auto_shrink([false, true]).show(ui, |ui| needs_you(app, ui, true));
                let n = out.inner;
                // When the list is cut off, fade the bottom edge smoothly into the paper and say so in words.
                let hidden_below = out.content_size.y - out.state.clamped_offset().y - out.inner_rect.height();
                if n > 0 && hidden_below > 4.0 {
                    let r = out.inner_rect;
                    let fade = egui::Rect::from_min_max(egui::pos2(r.left(), (r.bottom() - 36.0).max(r.top())), r.max);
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
                        ui.label(RichText::new(format!("\u{E03E}  Rulla för att se alla {n}")).size(12.0).color(pal().ink2));
                        if tight && ui.add(ghost("Visa färre")).clicked() {
                            ui.data_mut(|d| d.insert_temp(expand_id, false));
                        }
                    });
                } else if tight && expanded && n > 1 {
                    if ui.add(ghost("Visa färre")).clicked() {
                        ui.data_mut(|d| d.insert_temp(expand_id, false));
                    }
                }
                if n > 0 {
                    ui.add_space(S3);
                }
            }
        }
        let words = crate::language::Words::new(&app.prefs.ui_language);
        let history = crate::conv::history_page(app, ui, jarvis_core::assistant::ID);
        let list_h = (ui.available_height() - crate::conv::reserved(ui, "home")).max(80.0);
        let msgs: Vec<&Message> = if let Some(page) = &history {
            page.iter().collect()
        } else {
            tv.as_ref().map(|t| t.messages.iter().filter(|m| t.owner_message(m)).collect()).unwrap_or_default()
        };
        let start = msgs.is_empty() && list_h > 220.0 && !app.snap.teams.is_empty()
            && !tv.as_ref().is_some_and(|t| t.lead_busy());
        if start {
            ui.add_space(((list_h - 154.0) * 0.42).max(0.0));
        }
        let mut reply_visible = false;
        let scroll = egui::ScrollArea::vertical()
            .max_height(list_h)
            .auto_shrink([false, start])
            .stick_to_bottom(!msgs.is_empty());
        crate::conv::transcript_scroll(
            ui, ("home-talk", app.reading.generation), scroll, |ui| {
                if msgs.is_empty() {
                    empty(app, ui);
                } else {
                    reply_visible = crate::conv::transcript(ui, &msgs, "Anton", "home", words);
                }
                if history.is_none() && tv.as_ref().is_some_and(|t| t.lead_busy()) {
                    ui.add_space(S2);
                    ui.horizontal(|ui| crate::fx::thinking(ui, pal().ink2, words.text("Thinking…")));
                }
                ui.add_space(S3);
            },
        );
        if history.is_none() && reply_visible && app.dialog.is_none() && app.welcome.is_none() && crate::services::foreground(ui.ctx()) {
            if let Some(id) = jarvis { app.mark_read(id); }
        }
        crate::conv::reserve(ui, "home", |ui| {
            ui.add_space(S2);
            let mut draft = std::mem::take(&mut app.idea);
            let voice = app.prefs.voice_input;
            if let Some(sent) = crate::conv::composer(app, ui, "home", &mut draft, words.text("Write to Anton…"), None, voice, None) {
                if app.submit_composer(ui.ctx(), "home", &draft, sent, None) {
                    crate::conv::clear(app, ui, "home", &mut draft);
                }
            }
            app.idea = draft;
            ui.add_space(S3);
        });
    });
}

/// Before the first message: what Anton is, and (with no teams yet) the ways to start.
fn empty(app: &mut JarvisApp, ui: &mut egui::Ui) {
    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = S2;
        let (r, _) = ui.allocate_exact_size(vec2(160.0, 124.0), Sense::hover());
        let reveal = if motion::reduced() { 1.0 } else { motion::appear_with(ui.ctx(), Id::unique("hello"), 0.0, 0.48) };
        crate::horizon::paint(ui.painter(), r.center(), 136.0 + 16.0*reveal);
        ui.label(RichText::new("Vad ska vi göra?").font(reading_font(40.0)).color(pal().ink));
        ui.label(RichText::new("Beskriv en idé eller ge Anton en uppgift.").size(16.0).color(pal().ink2));
    });
    if app.snap.teams.is_empty() {
        ui.add_space(S5);
        onboarding(app, ui);
    }
}

fn update_card(app: &mut JarvisApp, ui: &mut egui::Ui) {
    egui::Frame::new()
        .fill(theme::wash(pal().green))
        .corner_radius(CornerRadius::same(R_LG))
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new("En ny version av Anton är klar").font(semibold(16.0)).color(pal().ink));
                    ui.label(RichText::new("Starta om så byter Anton till den.").size(14.0).color(pal().ink2));
                    if let Some((lines, _)) = &app.release.notes {
                        for l in lines {
                            ui.label(RichText::new(format!("•  {l}")).size(14.0).color(pal().ink));
                        }
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(primary("Starta om och uppdatera")).clicked() {
                        let ctx = ui.ctx().clone();
                        app.restart_into_update(&ctx);
                    }
                });
            });
        });
}

fn onboarding(app: &mut JarvisApp, ui: &mut egui::Ui) {
    ui.label(theme::title("Eller börja med ett eget team"));
    ui.add_space(S2);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(S3, S3);
        let choices: [(&str, &str, &str); 3] = [
            ("\u{E390}", "Egna profiler", "Dina egna team-profiler och roller"),
            ("\u{E0A0}", "Från Agent Teams AI", "Flytta över dina team och nycklar"),
            ("\u{E6A2}", "Från mall", "Utvecklingsteam, solo, research"),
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
    let w = ((ui.available_width() - 2.0 * S3) / 3.0).clamp(200.0, 240.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 104.0), Sense::click());
    theme::accessible(ui, &resp, egui::Role::Button, title, rect, R_LG);
    let h = motion::hover(ui.ctx(), resp.id, resp.hovered());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(R_LG), theme::mix(pal().raised, pal().sunken, h));
    p.rect_stroke(rect, CornerRadius::same(R_LG), Stroke::new(1.0, pal().rule), egui::StrokeKind::Inside);
    p.text(rect.left_top() + vec2(16.0, 16.0), egui::Align2::LEFT_TOP, icon, egui::FontId::proportional(20.0), pal().accent_ink);
    p.text(rect.left_top() + vec2(16.0, 50.0), egui::Align2::LEFT_TOP, title, medium(14.0), pal().ink);
    p.text(rect.left_top() + vec2(16.0, 72.0), egui::Align2::LEFT_TOP, crate::home::trim_to(p, sub, w - 32.0, egui::FontId::proportional(12.0)), egui::FontId::proportional(12.0), pal().ink2);
    resp.on_hover_text(sub).on_hover_cursor(egui::CursorIcon::PointingHand)
}

// ---------------------------------------------------------------- I dag

fn today(app: &mut JarvisApp, ui: &mut egui::Ui) {
    ui.add_space(S2);
    ui.label(RichText::new("I dag").font(reading_font(28.0)).color(pal().ink));
    ui.add_space(S3);
    needs_you(app, ui, false);
    ui.add_space(S4);
    ui.separator();
    ui.add_space(S2);
    running(app, ui);
    ui.add_space(S4);
    ui.separator();
    ui.add_space(S2);
    done_today(app, ui);
    ui.add_space(S4);
}

fn section(ui: &mut egui::Ui, name: &str, count: Option<usize>) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(name).font(semibold(14.0)).color(pal().ink));
        if let Some(n) = count.filter(|n| *n > 0) {
            ui.label(RichText::new(n.to_string()).size(14.0).color(pal().ink3));
        }
    });
    ui.add_space(S1);
}

/// "Behöver dig": every approval, stop and reply, one obvious action each.
/// `only_if_any` hides the whole block when nothing waits (the narrow layout).
/// Returns how many rows wait in total.
fn needs_you(app: &mut JarvisApp, ui: &mut egui::Ui, only_if_any: bool) -> usize {
    needs_you_limited(app, ui, only_if_any, None)
}

fn needs_you_limited(app: &mut JarvisApp, ui: &mut egui::Ui, only_if_any: bool, limit: Option<usize>) -> usize {
    let mut items = collect(app);
    items.retain(|t| !app.resolved.iter().any(|r| r.key == t.key));
    let resolved: Vec<(String, Color32, f32)> = app.resolved.iter().map(|r| (r.text.clone(), r.color, r.at.elapsed().as_secs_f32())).collect();
    if only_if_any && items.is_empty() && resolved.is_empty() {
        return 0;
    }
    section(ui, "Behöver dig", Some(items.len()));
    for (text, c, age) in &resolved {
        ghost_row(ui, text, *c, *age);
    }
    if items.is_empty() {
        if resolved.is_empty() {
            ui.label(RichText::new("Inget väntar på dig. Frågor, fel och godkännanden hamnar här.").size(14.0).color(pal().ink2));
        }
        return 0;
    }
    // Keyboard: J/K or the arrows pick a row, Ctrl+Enter does its main action and
    // Ctrl+Backsteg the other one. Only while no text field has focus.
    let shown = limit.unwrap_or(items.len()).min(items.len());
    let last = shown.saturating_sub(1);
    let mut focus = app.todo_focus.min(last);
    let (mk, sk) = if app.dialog.is_none() && ui.ctx().memory(|m| m.focused().is_none()) {
        ui.input_mut(|i| {
            if i.consume_key(egui::Modifiers::NONE, egui::Key::J) || i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                focus = (focus + 1).min(last);
            }
            if i.consume_key(egui::Modifiers::NONE, egui::Key::K) || i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                focus = focus.saturating_sub(1);
            }
            crate::shell::decision_keys(i)
        })
    } else {
        (false, false)
    };
    app.todo_focus = focus;
    for (i, item) in items.iter().take(shown).enumerate() {
        let keys = if i == focus { (mk, sk) } else { (false, false) };
        motion::enter(ui, Id::unique(("todo", &item.key)), i, 6.0, |ui| {
            ui.push_id(&item.key, |ui| todo_row(app, ui, item, i == focus, keys));
        });
        ui.add_space(S1);
    }
    if limit.is_none() && items.len() > 1 {
        ui.add_space(S1);
        ui.label(RichText::new("J/K väljer rad · Ctrl+Enter gör det markerade · Ctrl+Backsteg det andra").size(12.0).color(pal().ink3));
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

/// Teams that work right now, each with a way to stop.
fn running(app: &mut JarvisApp, ui: &mut egui::Ui) {
    let rows: Vec<(String, String, String)> = app
        .snap
        .teams
        .iter()
        .filter(|t| t.working() > 0)
        .map(|t| {
            let name = t.chat_name.clone();
            (t.id().to_string(), name, t.headline().1)
        })
        .collect();
    section(ui, "Pågår", Some(rows.len()));
    if rows.is_empty() {
        ui.label(RichText::new("Inget arbete pågår.").size(14.0).color(pal().ink2));
        return;
    }
    for (id, name, line) in rows {
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(8.0, 18.0), Sense::hover());
            ui.painter().circle_filled(r.center(), 3.5, status_color(RunStatus::Working));
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.set_max_width((ui.available_width() - 80.0).max(80.0));
                let open = ui.add(egui::Label::new(RichText::new(&name).font(medium(14.0)).color(pal().ink)).sense(Sense::click()));
                if open.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Öppna").clicked() {
                    app.go(running_route(&id));
                }
                ui.add(egui::Label::new(RichText::new(&line).size(12.0).color(pal().ink2)).truncate());
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(secondary("Stoppa")).on_hover_text(format!("Avbryter det {name} gör just nu")).clicked() {
                    app.stop_work(&id);
                }
            });
        });
        ui.add_space(S1);
    }
}

/// Tasks that were finished today, newest first.
fn done_today(app: &mut JarvisApp, ui: &mut egui::Ui) {
    let tasks = app.snap.teams.iter().enumerate().flat_map(|(team, view)| {
        view.tasks.iter().enumerate().map(move |(row, task)| ((team, row), task.status, task.updated_at))
    });
    let completed = crate::goal::daily::for_day(chrono::Local::now().date_naive(), tasks);
    section(ui, "Klart i dag", Some(completed.count));
    if completed.latest.is_empty() {
        ui.label(RichText::new("Inget klart än i dag.").size(14.0).color(pal().ink2));
        return;
    }
    let many = app.snap.teams.len() > 1;
    let mut chosen = None;
    for (team, row) in completed.latest {
        let view = &app.snap.teams[team];
        let task = &view.tasks[row];
        ui.horizontal(|ui| {
            ui.label(RichText::new("\u{E182}").size(14.0).color(pal().green));
            let text = format!("#{} {}", task.number, task.title);
            let r = ui.add(egui::Label::new(RichText::new(text).size(14.0).color(pal().ink)).truncate().sense(Sense::click()));
            let r = if many { r.on_hover_text(&view.team().name) } else { r };
            if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                chosen = Some((view.id().to_owned(), task.clone()));
            }
        });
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
    Fix { member_id: String, paused: bool },
    Reply { from: String },
}

#[derive(Clone)]
struct Todo {
    key: String,
    kind: Kind,
    team_id: String,
    title: String,
    detail: String,
    mono: Option<String>,
    at: i64,
}

impl Todo {
    fn rank(&self) -> u8 {
        match &self.kind {
            Kind::Approve { .. } => 0,
            Kind::Fix { paused: false, .. } => 1,
            Kind::Reply { .. } => 2,
            Kind::Fix { paused: true, .. } => 3,
        }
    }

    fn look(&self) -> (&'static str, Color32) {
        match &self.kind {
            Kind::Approve { .. } => ("\u{E4E0}", pal().ochre),
            Kind::Fix { paused: false, .. } => ("\u{E4F6}", pal().red),
            Kind::Fix { paused: true, .. } => ("‖", pal().blue),
            Kind::Reply { .. } => ("\u{E024}", pal().accent_ink),
        }
    }
}

/// How many things need the owner: the same number "Att göra" shows.
pub(crate) fn todo_count(app: &JarvisApp) -> usize {
    collect(app).len()
}

fn collect(app: &JarvisApp) -> Vec<Todo> {
    let mut out = vec![];
    let many = app.snap.teams.len() > 1;
    let place = |team: &str| if many { format!("{team} · ") } else { String::new() };
    for tv in app.snap.chats() {
        let team = tv.chat_name.clone();
        for p in &tv.perms {
            out.push(Todo {
                key: p.id.clone(),
                kind: Kind::Approve { perm_id: p.id.clone() },
                team_id: tv.id().to_string(),
                title: format!("{} vill använda {}", p.member, crate::shell::friendly(&p.tool)),
                detail: format!("{}{}", place(&team), theme::ago(p.created_at)),
                mono: Some(crate::shell::summarize(&p.input)).filter(|s| !s.is_empty()),
                at: p.created_at,
            });
        }
        if tv.launched {
            for m in &tv.members {
                let rt = tv.rt(&m.id);
                let paused = match rt.status {
                    RunStatus::Error => false,
                    RunStatus::Paused => true,
                    _ => continue,
                };
                let why = if paused { rt.activity.clone() } else { jarvis_core::supervisor::humanize_error(rt.last_error.as_deref().unwrap_or_default()) };
                out.push(Todo {
                    key: format!("fix:{}", m.id),
                    kind: Kind::Fix { member_id: m.id.clone(), paused },
                    team_id: tv.id().to_string(),
                    title: if paused { format!("{} är pausad", m.name) } else { format!("{} stannade", m.name) },
                    detail: format!("{}{}", place(&team), jarvis_core::supervisor::one_line(&why, 140)),
                    mono: None,
                    at: rt.updated_at,
                });
            }
        }
        // One row per agent that wrote to you, newest message as the preview.
        let unread = app.unread_for_user(tv.id());
        let mut senders: Vec<String> = unread.iter().map(|m| m.from.clone()).collect();
        senders.sort();
        senders.dedup();
        for from in senders {
            let msgs: Vec<&Message> = unread.iter().copied().filter(|m| m.from == from).collect();
            let Some(last) = msgs.iter().max_by_key(|m| m.created_at) else { continue };
            let count = if msgs.len() > 1 { format!(" ({} meddelanden)", msgs.len()) } else { String::new() };
            out.push(Todo {
                key: format!("reply:{}:{from}:{}", tv.id(), last.id),
                kind: Kind::Reply { from: from.clone() },
                team_id: tv.id().to_string(),
                title: format!("{from} skrev till dig{count}"),
                detail: format!("{}{}", place(&team), jarvis_core::supervisor::one_line(&last.text, 160)),
                mono: None,
                at: last.created_at,
            });
        }
    }
    out.sort_by(|a, b| a.rank().cmp(&b.rank()).then(b.at.cmp(&a.at)));
    out
}

/// `lead` is the row to do first: only it gets a filled button, so there is always
/// exactly one obvious next action on the screen.
fn todo_row(app: &mut JarvisApp, ui: &mut egui::Ui, item: &Todo, lead: bool, (mk, sk): (bool, bool)) {
    let main = |t: &str| if lead { primary(t) } else { secondary(t) };
    let (glyph, color) = item.look();
    let frame = egui::Frame::new()
        .fill(if lead { pal().raised } else { pal().page })
        .stroke(Stroke::new(1.0, if lead { pal().rule } else { pal().page }))
        .corner_radius(CornerRadius::same(R_MD))
        .inner_margin(Margin { left: 10, right: 10, top: 10, bottom: 10 });
    let mut open = false;
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            ui.label(RichText::new(glyph).size(16.0).color(color));
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                // The title opens the place it is about; the buttons below answer it.
                let title = ui.add(egui::Label::new(RichText::new(&item.title).font(medium(14.0)).color(pal().ink)).wrap().sense(Sense::click()));
                if title.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Öppna").clicked() {
                    open = true;
                }
                if let Some(m) = &item.mono {
                    ui.add(egui::Label::new(RichText::new(m).monospace().size(12.0).color(pal().ink)).truncate());
                }
                ui.add(egui::Label::new(RichText::new(&item.detail).size(12.0).color(pal().ink2)).truncate());
                ui.add_space(S1);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = S2;
                    let team = item.team_id.clone();
                    // One order everywhere (home, the banner, the phone): the other choice on
                    // the left, the main action on the right.
                    match &item.kind {
                        Kind::Approve { perm_id } => {
                            let no = ui.add(secondary("Neka")).clicked() || sk;
                            let yes = ui.add(main("Tillåt")).clicked() || mk;
                            if yes {
                                app.decide(perm_id, true);
                            } else if no {
                                app.decide(perm_id, false);
                            }
                        }
                        Kind::Fix { member_id, paused } => {
                            let other = ui.add(secondary("Öppna")).clicked() || sk;
                            let go = ui.add(main(if *paused { "Fortsätt" } else { "Försök igen" })).clicked() || mk;
                            if go {
                                app.resume_member(member_id);
                            } else if other {
                                app.go(if team == jarvis_core::assistant::ID { Route::Home } else { Route::Team(team) });
                            }
                        }
                        Kind::Reply { from } => {
                            let read = ui.add(secondary("Läst")).clicked() || sk;
                            let reply = ui.add(main("Svara")).clicked() || mk;
                            if reply {
                                if team == jarvis_core::assistant::ID {
                                    crate::conv::focus(ui.ctx(), "home");
                                } else {
                                    app.ui_for(&team).conversation = from.clone();
                                    app.layout.tab = crate::app::TeamTab::Conversation;
                                    app.go(Route::Team(team));
                                }
                            } else if read {
                                app.mark_read_with_undo(&team);
                            }
                        }
                    }
                });
            });
        });
    });
    if open {
        app.go(running_route(&item.team_id));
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
    /// (button label, reply text sent back to Anton)
    pub actions: Vec<(String, String)>,
}

pub(crate) fn push_items(app: &JarvisApp) -> Vec<PushItem> {
    collect(app)
        .into_iter()
        .map(|t| {
            let actions = match &t.kind {
                Kind::Approve { perm_id } => vec![("Tillåt".to_string(), format!("allow:{perm_id}")), ("Neka".to_string(), format!("deny:{perm_id}"))],
                Kind::Fix { member_id, paused } => vec![(
                    "Försök igen".to_string(),
                    jarvis_core::connect::PhoneRetry::button(member_id, *paused, t.at),
                )],
                _ => vec![],
            };
            let key = match &t.kind {
                Kind::Fix { paused, .. } => format!("{}:{paused}:{}", t.key, t.at),
                _ => t.key.clone(),
            };
            PushItem { key, title: t.title, detail: t.detail, actions }
        })
        .collect()
}
