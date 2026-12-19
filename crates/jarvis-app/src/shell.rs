//! Window frame: the sidebar with every conversation, the approval strip, and the routed page.

use crate::app::{JarvisApp, Route, SettingsTab, TeamTab};
use crate::theme::{self, *};
use egui::{CornerRadius, Margin, RichText, Sense, Stroke};
use jarvis_core::model::RunStatus;

const SEARCH_ID: &str = "sidebar-search";

pub fn shell(app: &mut JarvisApp, ui: &mut egui::Ui) {
    let activity = crate::horizon::update(app, ui.ctx());
    if app.welcome.is_some() {
        crate::welcome::welcome(app, ui, activity);
        return;
    }
    shortcuts(app, ui);
    egui::Panel::left("sidebar")
        .resizable(false)
        .exact_size(SIDEBAR_W)
        .frame(egui::Frame::new().fill(pal().cover).inner_margin(Margin { left: 12, right: 12, top: 20, bottom: 14 }))
        .show(ui, |ui| sidebar(app, ui, activity));
    // On the home page approvals live in "Behöver dig"; elsewhere they sit on top of the page.
    if app.route != Route::Home {
        approvals_banner(app, ui);
    }
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(pal().page).inner_margin(Margin::same(0)))
        .show(ui, |ui| {
            // A short fade when the page changes; nothing moves.
            let t = if crate::motion::reduced() { 1.0 } else { ease(app.route_changed.elapsed().as_secs_f32() / crate::motion::BASE) };
            crate::motion::zoomed(ui, 0.3 + 0.7 * t, 1.0, egui::Vec2::ZERO, |ui| match app.route.clone() {
                Route::Home => crate::home::home(app, ui),
                Route::Team(id) => {
                    if app.snap.team(&id).is_some() {
                        crate::team::workspace(app, ui, &id);
                    } else {
                        app.go(Route::Home);
                    }
                }
                Route::Settings(tab) => crate::settings::settings(app, ui, tab),
            });
        });
}

pub fn ease(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// The same wordmark opens the landing page from anywhere in the app.
pub fn brand(p: &egui::Painter, origin: egui::Pos2) {
    let v = |x,y| origin + egui::vec2(x,y);
    for shape in [
        vec![v(0.,11.),v(11.,-11.),v(15.,-11.),v(18.,-5.),v(9.,11.)],
        vec![v(12.,11.),v(20.,-2.),v(27.,11.),v(20.,11.),v(18.,7.),v(16.,11.)],
    ] {
        p.add(egui::Shape::convex_polygon(shape,pal().ink,Stroke::NONE));
    }
    p.text(v(37.,0.),egui::Align2::LEFT_CENTER,"Anton",semibold(24.0),pal().ink);
}

/// The owner always returns to the same personal conversation.
fn sidebar(app: &mut JarvisApp, ui: &mut egui::Ui, activity: &str) {
    let words = crate::language::Words::new(&app.prefs.ui_language);
    let c = pal();
    let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 46.0), Sense::click());
    theme::accessible(ui, &resp, egui::Role::Link, words.text("Anton, home"), r, R_SM);
    brand(ui.painter(), r.left_center()+egui::vec2(10.0,0.0));
    ui.painter().text(r.right_center()-egui::vec2(6.0,0.0),egui::Align2::RIGHT_CENTER,activity,medium(12.0),c.accent_ink);
    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        let since = app.snap.last_closed;
        app.welcome = Some(crate::welcome::WelcomeState::new(since));
    }
    ui.add_space(S3);



    // Search conversations and past messages (Ctrl+K).
    let search_id = egui::Id::unique(SEARCH_ID);
    // Escape clears egui focus before this frame's widgets run.
    let (search_focused, was_search_focused) = ui.ctx().memory(|m| (m.has_focus(search_id), m.had_focus_last_frame(search_id)));
    if app.dialog.is_none() && (search_focused || was_search_focused) && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        app.search.clear();
        ui.ctx().memory_mut(|m| m.surrender_focus(search_id));
    }
    let edge = if search_focused {
        theme::mix(c.cover_hover, c.cover_ink, 0.45)
    } else {
        theme::alpha(c.cover_ink, 0.16)
    };
    egui::Frame::new()
        .fill(c.cover)
        .stroke(Stroke::new(1.0, edge))
        .corner_radius(CornerRadius::same(R_MD))
        .inner_margin(Margin::symmetric(12, 3))
        .show(ui, |ui| {
            ui.visuals_mut().weak_text_color = Some(c.cover_dim);
            ui.visuals_mut().selection.bg_fill = theme::alpha(c.cover_ink, 0.25);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.label(RichText::new(egui_phosphor::regular::MAGNIFYING_GLASS).size(14.0).color(c.cover_dim));
                let tail_w = if app.search.is_empty() { 42.0 } else { 22.0 };
                let edit = egui::TextEdit::singleline(&mut app.search)
                    .id(search_id)
                    .frame(egui::Frame::NONE)
                    .align(egui::Align2::LEFT_CENTER)
                    .desired_width((ui.available_width() - tail_w).max(60.0))
                    .font(egui::FontId::proportional(14.0))
                    .text_color(c.cover_ink)
                    .hint_text(RichText::new(format!("{}…", words.text("Search conversations"))).size(14.0).color(c.cover_dim));
                let resp = ui.add(edit);
                crate::text_menu::attach(resp, &mut app.search);
                if app.search.is_empty() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new("Ctrl+K").size(12.0).color(c.cover_dim));
                    });
                } else {
                    let clear = ui.add(egui::Button::new(RichText::new("\u{E4F6}").size(12.0).color(c.cover_dim)).frame(false));
                    theme::accessible(ui, &clear, egui::Role::Button, words.text("Clear search"), clear.rect, R_SM);
                    if clear.on_hover_text(format!("{} (Esc)", words.text("Clear search"))).clicked() {
                        app.search.clear();
                    }
                }
            });
        });

    ui.add_space(S3);
    ui.label(RichText::new(words.text("Conversations")).font(medium(12.0)).color(c.cover_dim));
    ui.add_space(S1);

    let mut rows: Vec<(Option<String>, String, RunStatus, String, usize)> = Vec::new();
    let me = app.snap.assistant.as_ref();
    let (js, jh) = me.map(|t| t.headline()).unwrap_or((RunStatus::Idle, "Huvudchatt".into()));
    rows.push((None, "Anton".into(), js, jh, me.map(|t| t.perms.len()).unwrap_or(0)));
    for t in &app.snap.teams {
        let (s, h) = t.headline();
        rows.push((Some(t.id().to_string()), t.chat_name.clone(), if t.launched { s } else { RunStatus::Offline }, if t.launched { h } else { "Avstängt".into() }, t.perms.len()));
    }
    let q = app.search.trim().to_lowercase();
    let mut hits = Vec::new();
    if !q.is_empty() {
        rows.retain(|(_, name, _, line, _)| name.to_lowercase().contains(&q) || line.to_lowercase().contains(&q));
        for t in app.snap.chats() {
            let is_j = t.id() == jarvis_core::assistant::ID;
            let label = t.chat_name.clone();
            let target = if is_j { None } else { Some(t.id().to_string()) };
            let lead_label = if is_j { "Anton" } else { "Lead" };
            for m in t.messages.iter() {
                if !t.owner_message(m) {
                    continue;
                }
                if m.text.to_lowercase().contains(&q) {
                    let who = if m.from == jarvis_core::model::USER { words.text("You").to_owned() } else { crate::conv::speaker(m, lead_label) };
                    let snippet = jarvis_core::supervisor::one_line(&m.text, 72);
                    hits.push((m.created_at, target.clone(), label.clone(), who, snippet, m.id.clone()));
                }
            }
        }
        hits.sort_by_key(|h| std::cmp::Reverse(h.0));
        hits.truncate(12);
    }
    let bottom_room = 96.0;
    egui::ScrollArea::vertical().auto_shrink([false, true]).max_height((ui.available_height() - bottom_room).max(60.0)).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        for (id, name, status, line, perms) in &rows {
            let selected = match id {
                None => app.route == Route::Home,
                Some(id) => app.route == Route::Team(id.clone()),
            };
            if row(ui, selected, name, line, Some(*status), *perms).clicked() {
                app.search.clear();
                match id {
                    None => app.go(Route::Home),
                    Some(id) => {
                        app.layout.tab = TeamTab::Conversation;
                        app.go(Route::Team(id.clone()));
                    }
                }
            }
        }
        if q.is_empty() {
            ui.add_space(S1);
            if quiet_row(ui, false, "\u{E3D4}", words.text("New team")).clicked() {
                crate::dialogs::open_new_team(app);
            }
        } else {
            let no_hits = hits.is_empty();
            if !no_hits {
                ui.add_space(S2);
                ui.label(RichText::new(format!("{} ({})", words.text("Messages"), hits.len())).font(medium(12.0)).color(c.cover_dim));
                ui.add_space(S1);
                for (at, target, label, who, snippet, message_id) in hits {
                    if search_hit_row(ui, &label, &who, at, &snippet).clicked() {
                        app.search.clear();
                        if let Some(id) = &target {
                            app.layout.tab = TeamTab::Conversation;
                            app.ui_for(id).conversation.clear();
                            app.go(Route::Team(id.clone()));
                        } else {
                            app.go(Route::Home);
                        }
                        let id = target.as_deref().unwrap_or(jarvis_core::assistant::ID);
                        if let Some(view) = app.snap.team(id) {
                            app.reading.open(view, &message_id);
                        }
                    }
                }
            }
            if rows.is_empty() && no_hits {
                ui.add_space(S1);
                ui.label(RichText::new(words.text("No matches")).size(12.0).color(c.cover_dim));
            }
        }
    });
    ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        let in_settings = matches!(app.route, Route::Settings(_));
        if quiet_row(ui, in_settings, "\u{E270}", words.text("Settings")).clicked() {
            app.go(Route::Settings(SettingsTab::General));
        }
        if quiet_row(ui, false, "\u{E2D8}", words.text("Keyboard shortcuts")).on_hover_text("F1").clicked() {
            app.dialog = Some(crate::app::Dialog::Shortcuts);
        }
    });
}

/// Focus the permanent conversation without resetting its draft or history.
pub(crate) fn focus_anton(app: &mut JarvisApp, ctx: &egui::Context) {
    app.search.clear();
    app.go(Route::Home);
    crate::conv::focus(ctx, "home");
}

fn tab_shape(ui: &egui::Ui, r: egui::Rect, active: f32, hover: f32) {
    let c = pal();
    let idle = theme::mix(c.cover, c.cover_hover, hover);
    let fill = theme::mix(idle, c.raised, active);
    ui.painter().rect_filled(r, CornerRadius::same(R_MD), fill);
}

fn row(ui: &mut egui::Ui, selected: bool, name: &str, line: &str, status: Option<RunStatus>, badge: usize) -> egui::Response {
    let c = pal();
    let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 50.0), Sense::click());
    let label = if badge > 0 { format!("{name}, {badge} väntar på dig") } else { name.to_string() };
    theme::accessible(ui, &resp, egui::Role::Button, &label, r, R_MD);
    let h = crate::motion::hover(ui.ctx(), resp.id, resp.hovered());
    let active = crate::motion::hover(ui.ctx(), resp.id.with("selected"), selected);
    tab_shape(ui, r, crate::motion::ease_out(active), h);
    let (ink, dim) = if selected { (c.ink, c.ink2) } else { (c.cover_ink, c.cover_dim) };
    let p = ui.painter();
    let center = egui::pos2(r.left() + 26.0, r.center().y);
    let tint = if name == "Anton" { c.accent_ink } else { theme::name_color(name) };
    if name == "Anton" {
        crate::horizon::paint(p, center, 54.0);
    } else {
        p.rect_filled(egui::Rect::from_center_size(center,egui::vec2(34.,34.)), R_SM, theme::mix(c.page,tint,0.16));
        let initials = name.chars().take(2).collect::<String>().to_uppercase();
        p.text(center, egui::Align2::CENTER_CENTER, initials, semibold(12.0), tint);
    }
    if let Some(s) = status {
        let dot = center + egui::vec2(12.0, 11.0);
        p.circle_filled(dot, 5.5, if selected { c.raised } else { c.cover });
        p.circle_filled(dot, 4.0, status_color(s));
    }
    let x = r.left() + 53.0;
    let right = r.right() - if badge > 0 { 34.0 } else { 10.0 };
    let shown = crate::home::trim_to(p, name, right - x, medium(14.0));
    p.text(egui::pos2(x, r.top() + 10.0), egui::Align2::LEFT_TOP, shown, medium(14.0), ink);
    let shown = crate::home::trim_to(p, line, right - x, egui::FontId::proportional(12.0));
    p.text(egui::pos2(x, r.top() + 38.0), egui::Align2::LEFT_CENTER, shown, egui::FontId::proportional(12.0), dim);
    if badge > 0 {
        let at = egui::pos2(r.right() - 18.0, r.center().y);
        let (fill, digits) = theme::waiting_badge();
        p.circle_filled(at, 10.0, fill);
        p.text(at, egui::Align2::CENTER_CENTER, badge.to_string(), semibold(12.0), digits);
    }
    let tip = if badge > 0 { format!("{name}\n{line}\n{badge} väntar på ditt OK") } else { format!("{name}\n{line}") };
    resp.on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn search_hit_row(ui: &mut egui::Ui, team: &str, who: &str, at: i64, snippet: &str) -> egui::Response {
    let c = pal();
    let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 50.0), Sense::click());
    let a11y = format!("{team}, {who}: {snippet}");
    theme::accessible(ui, &resp, egui::Role::Button, &a11y, r, R_MD);
    let h = crate::motion::hover(ui.ctx(), resp.id, resp.hovered());
    tab_shape(ui, r, 0.0, h);
    let p = ui.painter();
    let x = r.left() + 12.0;
    let right = r.right() - 10.0;
    let when = theme::ago(at);
    let time_g = p.layout_no_wrap(when, egui::FontId::proportional(12.0), c.cover_dim);
    let time_w = time_g.size().x;
    p.galley(egui::pos2(right - time_w, r.top() + 8.0), time_g, c.cover_dim);
    let head = crate::home::trim_to(p, &format!("{team} · {who}"), (right - x - time_w - 8.0).max(40.0), medium(12.0));
    p.text(egui::pos2(x, r.top() + 8.0), egui::Align2::LEFT_TOP, head, medium(12.0), c.cover_ink);
    let shown = crate::home::trim_to(p, snippet, right - x, egui::FontId::proportional(12.0));
    p.text(egui::pos2(x, r.top() + 30.0), egui::Align2::LEFT_TOP, shown, egui::FontId::proportional(12.0), c.cover_dim);
    resp.on_hover_text(format!("{team} · {who}\n{snippet}")).on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn quiet_row(ui: &mut egui::Ui, selected: bool, glyph: &str, text: &str) -> egui::Response {
    let c = pal();
    let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 36.0), Sense::click());
    theme::accessible(ui, &resp, egui::Role::Button, text, r, R_MD);
    let h = crate::motion::hover(ui.ctx(), resp.id, resp.hovered());
    let active = crate::motion::hover(ui.ctx(), resp.id.with("selected"), selected);
    tab_shape(ui, r, crate::motion::ease_out(active), h);
    let ink = if selected { c.ink } else { theme::mix(c.cover_dim, c.cover_ink, h) };
    let p = ui.painter();
    p.text(egui::pos2(r.left() + 14.0, r.center().y), egui::Align2::LEFT_CENTER, glyph, egui::FontId::proportional(16.0), ink);
    p.text(egui::pos2(r.left() + 38.0, r.center().y), egui::Align2::LEFT_CENTER, text, egui::FontId::proportional(14.0), ink);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// App-wide keys. Ctrl+N new task, Ctrl+K search, Ctrl+H home, Ctrl+1..9 a team, Alt+1..5 a team view, F1 the key list.
fn shortcuts(app: &mut JarvisApp, ui: &mut egui::Ui) {
    if app.dialog.is_some() {
        return;
    }
    let nums = [egui::Key::Num1, egui::Key::Num2, egui::Key::Num3, egui::Key::Num4, egui::Key::Num5, egui::Key::Num6, egui::Key::Num7, egui::Key::Num8, egui::Key::Num9];
    let ids: Vec<String> = app.snap.teams.iter().map(|t| t.id().to_string()).collect();
    let (home, help, new, search, team, view) = ui.input_mut(|i| {
        let team = nums.iter().position(|k| i.consume_key(egui::Modifiers::COMMAND, *k));
        let view = nums[..5].iter().position(|k| i.consume_key(egui::Modifiers::ALT, *k));
        (
            i.consume_key(egui::Modifiers::COMMAND, egui::Key::H),
            i.consume_key(egui::Modifiers::NONE, egui::Key::F1),
            i.consume_key(egui::Modifiers::COMMAND, egui::Key::N),
            i.consume_key(egui::Modifiers::COMMAND, egui::Key::K),
            team,
            view,
        )
    });
    if home {
        app.go(Route::Home);
    }
    if new {
        focus_anton(app, ui.ctx());
    }
    if search {
        ui.ctx().memory_mut(|m| m.request_focus(egui::Id::unique(SEARCH_ID)));
    }
    if help {
        app.dialog = Some(crate::app::Dialog::Shortcuts);
    }
    if let Some(id) = team.and_then(|n| ids.get(n).cloned()) {
        app.go(Route::Team(id));
    }
    if let (Some(v), Route::Team(_)) = (view, &app.route) {
        app.layout.tab = crate::app::TeamTab::ALL[v];
    }
}

/// A held key must never answer a second request when the first row disappears.
pub(crate) fn decision_keys(input: &mut egui::InputState) -> (bool, bool) {
    let mut decision = None;
    input.events.retain(|event| {
        let egui::Event::Key { key, modifiers, pressed: true, repeat, .. } = event else { return true };
        if !modifiers.matches_exact(egui::Modifiers::COMMAND) || !matches!(key, egui::Key::Enter | egui::Key::Backspace) {
            return true;
        }
        if !*repeat && decision.is_none() {
            decision = Some(*key);
        }
        false
    });
    (decision == Some(egui::Key::Enter), decision == Some(egui::Key::Backspace))
}

fn approvals_banner(app: &mut JarvisApp, ui: &mut egui::Ui) {
    let pending: Vec<(String, jarvis_core::model::PermissionRequest)> = app
        .snap
        .chats()
        .flat_map(|t| t.perms.iter().map(move |p| (t.chat_name.clone(), p.clone())))
        .collect();
    if pending.is_empty() {
        return;
    }
    // A dialog or focused editor owns the keyboard, even when the banner is visible.
    if app.dialog.is_none() && ui.ctx().memory(|m| m.focused().is_none()) {
        let (yes, no) = ui.input_mut(decision_keys);
        if yes || no {
            app.decide(&pending[0].1.id, yes);
            return;
        }
    }
    egui::Panel::top("approvals")
        .frame(
            egui::Frame::new()
                .fill(theme::wash(pal().ochre))
                .stroke(Stroke::new(1.0, theme::mix(pal().rule, pal().ochre, 0.3)))
                .inner_margin(Margin::symmetric(32, 10)),
        )
        .show(ui, |ui| {
            for (team, p) in pending.iter().take(4) {
                // Buttons first from the right, so the words to the left get what is left and
                // shorten instead of running under the buttons in a narrow window.
                // Center in one row, not the top panel's previous height. A refresh
                // between press and release must also change the request's widget IDs.
                let area = ui.available_rect_before_wrap();
                let row = egui::Rect::from_min_size(area.min, egui::vec2(area.width(), ui.spacing().interact_size.y));
                let layout = egui::Layout::right_to_left(egui::Align::Center);
                ui.scope_builder(egui::UiBuilder::new().id_salt(&p.id).max_rect(row).layout(layout), |ui| {
                    // Same order and look as on the home screen: Neka to the left, Tillåt rightmost.
                    let first = p.id == pending[0].1.id;
                    if ui.add(primary("Tillåt")).on_hover_text("Ctrl+Enter tillåter den översta").clicked() {
                        app.decide(&p.id, true);
                    }
                    if ui.add(secondary("Neka")).on_hover_text("Ctrl+Backsteg nekar den översta").clicked() {
                        app.decide(&p.id, false);
                    }
                    // Keycaps on the first request when there is room: visible, not only in a tooltip.
                    let hint = "Ctrl+Enter tillåter · Ctrl+Backsteg nekar";
                    if first && ui.available_width() > 900.0 {
                        ui.label(RichText::new(hint).size(12.0).color(pal().ink2));
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.label(RichText::new("\u{E4E0}").size(16.0).color(pal().ochre));
                        ui.label(RichText::new(format!("{team} · {}", p.member)).font(medium(14.0)).color(pal().ink));
                        ui.label(RichText::new(format!("vill använda {}:", friendly(&p.tool))).size(14.0).color(pal().ink));
                        let cmd = summarize(&p.input);
                        ui.add(egui::Label::new(RichText::new(&cmd).monospace().size(12.0).color(pal().ink2)).truncate()).on_hover_text(cmd);
                    });
                });
            }
            // Names such as "lead" are shared across teams. The owner approves
            // only the requests belonging to the displayed member of this team.
            let (team, first) = &pending[0];
            let same: Vec<&str> = pending.iter()
                .filter(|(_, p)| p.team_id == first.team_id && p.member == first.member)
                .map(|(_, p)| p.id.as_str())
                .collect();
            if pending.len() > 4 || same.len() > 1 {
                ui.horizontal(|ui| {
                    if pending.len() > 4 {
                        ui.label(small(format!("+ {} till. Öppna teamet för att se alla.", pending.len() - 4)));
                    }
                    if same.len() > 1 {
                        let layout = egui::Layout::right_to_left(egui::Align::Center);
                        ui.scope_builder(egui::UiBuilder::new().id_salt(&same).layout(layout), |ui| {
                            let label = format!("Tillåt alla från {} · {team} ({})", first.member, same.len());
                            if ui.add(secondary(&label)).clicked() {
                                for &id in &same {
                                    app.decide(id, true);
                                }
                            }
                        });
                    }
                });
            }
        });
}

pub fn friendly(tool: &str) -> String {
    match tool {
        "Bash" | "PowerShell" => "terminalen".into(),
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => "filredigering".into(),
        "WebFetch" | "WebSearch" => "webben".into(),
        other => other.trim_start_matches("mcp__").replace("__", " › "),
    }
}

pub fn summarize(input: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(input).unwrap_or(serde_json::Value::Null);
    let s = jarvis_core::providers::summarize_tool_input("", &v);
    jarvis_core::supervisor::one_line(&s, 110)
}
