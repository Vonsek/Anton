//! Window frame: the sidebar with every conversation, the approval strip, and the routed page.

use crate::app::{search::Hit, JarvisApp, Route, SettingsTab, TeamTab};
use crate::theme::{self, *};
use egui::{CornerRadius, Id, Margin, RichText, Sense, Stroke};
use jarvis_core::model::RunStatus;

const SEARCH_ID: &str = "sidebar-search";

pub fn shell(app: &mut JarvisApp, ui: &mut egui::Ui) {
    let activity = crate::language::tr(match crate::horizon::update(app, ui.ctx()) {
        "Arbetar" => "Jobbar",
        other => other,
    });
    crate::engine::banner(app, ui);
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
    if !matches!(&app.route, Route::Home) && !matches!(&app.route, Route::Team(id) if jarvis_core::assistant::is_direct(id)) {
        approvals_banner(app, ui);
    } else {
        ui.data_mut(|d| d.remove::<bool>(approvals_open()));
    }
    crate::memory_map::dock(app, ui);
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(pal().page).inner_margin(Margin::same(0)))
        .show(ui, |ui| {
            // A short fade when the page changes; nothing moves.
            let t = if crate::motion::reduced() { 1.0 } else { ease(app.route_changed.elapsed().as_secs_f32() / crate::motion::BASE) };
            crate::motion::zoomed(ui, 0.3 + 0.7 * t, 1.0, egui::Vec2::ZERO, |ui| match app.route.clone() {
                Route::Home => crate::home::home(app, ui),
                Route::Team(id) => {
                    if jarvis_core::assistant::is_direct(&id) && app.snap.team(&id).is_some() {
                        crate::home::chat(app, ui, &id);
                    } else if app.snap.team(&id).is_some() {
                        crate::team::workspace(app, ui, &id);
                    } else {
                        app.go(Route::Home);
                    }
                }
                Route::Accounts => crate::accounts::page(app, ui),
                Route::Night => crate::night::page(app, ui),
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
    // Large text or a low window: the conversations get the room.
    let tight = ui.available_height() < 420.0;
    let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), if tight { 32.0 } else { 46.0 }), Sense::click());
    theme::accessible(ui, &resp, egui::Role::Link, words.text("Anton, home"), r, R_SM);
    brand(ui.painter(), r.left_center()+egui::vec2(10.0,0.0));
    let shown = crate::home::trim_to(ui.painter(), activity, r.width() - 130.0, medium(12.0));
    ui.painter().text(r.right_center()-egui::vec2(6.0,0.0),egui::Align2::RIGHT_CENTER,shown,medium(12.0),crate::horizon::tone(activity));
    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        let since = app.snap.last_closed;
        app.welcome = Some(crate::welcome::WelcomeState::new(since));
    }
    ui.add_space(if tight { 0.0 } else { S3 });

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
                    .hint_text(RichText::new(crate::language::tr("Sök i allt")).size(14.0).color(c.cover_dim));
                let resp = ui.add(edit);
                ui.ctx().accesskit_node_builder(resp.id, |node| node.set_label(crate::language::tr("Sök i allt")));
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

    ui.add_space(if tight { S1 } else { S2 });

    let mut rows: Vec<(Option<String>, String, RunStatus, String, usize)> = Vec::new();
    let me = app.snap.assistant.as_ref();
    let (js, jh) = me.map(|t| (t.headline(words).0, t.now_line(words))).unwrap_or((RunStatus::Idle, words.text("Main chat").into()));
    rows.push((None, "Anton".into(), js, jh, me.map(|t| t.waits()).unwrap_or(0)));
    for t in &app.snap.teams {
        let (s, h) = (t.headline(words).0, t.now_line(words));
        rows.push((Some(t.id().to_string()), t.chat_name.clone(), if t.launched { s } else { RunStatus::Offline }, if t.launched { h } else { words.text("Off").into() }, t.waits()));
    }
    let q = app.search.trim().to_lowercase();
    if !q.is_empty() {
        rows.retain(|(_, name, _, line, _)| name.to_lowercase().contains(&q) || line.to_lowercase().contains(&q));
    }
    let hits = app.found.look(&app.snap, words, &q);
    let team_rows = rows.split_off(rows.iter().position(|r| r.0.is_some()).unwrap_or(rows.len()));
    let bottom_room = if tight { 48.0 } else { 172.0 };
    egui::ScrollArea::vertical().auto_shrink([false, true]).max_height((ui.available_height() - bottom_room).max(60.0)).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        if !q.is_empty() && quiet_row(ui, false, egui_phosphor::regular::MAGNIFYING_GLASS, crate::language::tr("Sök i allt")).on_hover_text("Ctrl+K").clicked() {
            crate::finder::open(app, app.search.clone().trim());
            app.search.clear();
        }
        let shown = threads(app, ui, words, &rows, &team_rows, &q, tight);
        if !q.is_empty() {
            let no_hits = hits.is_empty();
            if !no_hits {
                ui.add_space(S2);
                caption(ui, &format!("{}  {}", words.text("Messages"), hits.len()));
                ui.add_space(S1);
                for Hit { at, target, label, who, snippet, message } in hits.iter() {
                    if search_hit_row(ui, label, who, *at, snippet).clicked() {
                        app.search.clear();
                        if let Some(id) = target {
                            app.layout.tab = TeamTab::Conversation;
                            app.ui_for(id).conversation.clear();
                            app.go(Route::Team(id.clone()));
                        } else {
                            app.go(Route::Home);
                        }
                        let id = target.as_deref().unwrap_or(jarvis_core::assistant::ID);
                        if let Some(view) = app.snap.team(id) {
                            app.reading.open(view, message);
                        }
                    }
                }
            }
            if !shown && no_hits {
                ui.add_space(S1);
                egui::Frame::new().inner_margin(Margin::symmetric(14, 0)).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(words.text("No matches. Try another word.")).size(14.0).color(c.cover_dim)).wrap());
                });
            }
        }
    });
    let in_settings = matches!(app.route, Route::Settings(_));
    if tight {
        // The same three pages as below, side by side.
        let line = egui::Rect::from_min_max(egui::pos2(ui.max_rect().left(), ui.max_rect().bottom() - 36.0), ui.max_rect().max);
        ui.scope_builder(egui::UiBuilder::new().max_rect(line).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
            if icon_row(ui, in_settings, "\u{E270}", words.text("Settings")).clicked() {
                app.go(Route::Settings(SettingsTab::General));
            }
            if icon_row(ui, app.route == Route::Accounts, egui_phosphor::regular::GAUGE, words.text("Subscriptions")).clicked() {
                app.go(Route::Accounts);
            }
            let night = crate::night::label(app);
            if icon_row(ui, app.route == Route::Night, egui_phosphor::regular::MOON_STARS, &night).clicked() {
                app.go(Route::Night);
            }
            if icon_row(ui, false, "\u{E2D8}", words.text("Keyboard shortcuts")).clicked() {
                app.dialog = Some(crate::app::Dialog::Shortcuts);
            }
        });
        return;
    }
    ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        if quiet_row(ui, in_settings, "\u{E270}", words.text("Settings")).clicked() {
            app.go(Route::Settings(SettingsTab::General));
        }
        if quiet_row(ui, app.route == Route::Accounts, egui_phosphor::regular::GAUGE, words.text("Subscriptions")).clicked() {
            app.go(Route::Accounts);
        }
        let night = crate::night::label(app);
        if quiet_row(ui, app.route == Route::Night, egui_phosphor::regular::MOON_STARS, &night).clicked() {
            app.go(Route::Night);
        }
        if quiet_row(ui, false, "\u{E2D8}", words.text("Keyboard shortcuts")).on_hover_text("F1").clicked() {
            app.dialog = Some(crate::app::Dialog::Shortcuts);
        }
    });
}

/// The small heading above a list of rows. It starts where their names start.
fn caption(ui: &mut egui::Ui, text: &str) {
    ui.horizontal(|ui| {
        ui.add_space(14.0);
        ui.label(RichText::new(text).font(medium(12.0)).color(pal().cover_dim));
    });
}

/// What waits for the owner comes first, then what moves, then the rest.
pub(crate) fn urgency(status: RunStatus, waits: usize) -> u8 {
    if waits > 0 || matches!(status, RunStatus::Error | RunStatus::NeedsApproval) {
        0
    } else if status.is_busy() {
        1
    } else {
        2
    }
}

/// A row's id (none for the main chat), name, status, line and waiting approvals.
type ChatRow = (Option<String>, String, RunStatus, String, usize);

/// The main chat, then one group per project folder: the owner's threads there, and the
/// agents Anton has working in it. Returns whether anything is listed.
fn threads(app: &mut JarvisApp, ui: &mut egui::Ui, words: crate::language::Words, main: &[ChatRow], teams: &[ChatRow], q: &str, tight: bool) -> bool {
    let c = pal();
    for (_, _, status, line, waits) in main {
        let selected = app.route == Route::Home;
        let unread = !selected && !app.unread_for_user(jarvis_core::assistant::ID).is_empty();
        if anton_row(ui, words, selected, line, *status, *waits, unread).clicked() {
            app.search.clear();
            app.go(Route::Home);
        }
    }
    if !tight {
        ui.add_space(S3);
        caption(ui, words.text("Threads"));
        ui.add_space(S1);
    }
    type Item = (String, String, RunStatus, String, usize, bool);
    let top = ui.cursor().top();
    let mut rank = 0;
    type Group<'a> = (Option<(String, String)>, Vec<Item>, Vec<&'a ChatRow>);
    // Windows paths differ in case and in a last slash without being different folders.
    let same = |a: &str, b: &str| {
        let plain = |p: &str| p.trim_end_matches(['/', '\\']).replace('/', "\\").to_lowercase();
        plain(a) == plain(b)
    };
    let mut groups: Vec<Group> = vec![(None, vec![], vec![])];
    for t in &app.snap.threads {
        let name = crate::home::title(words, &t.chat_name);
        let project = crate::home::project(t, |id| app.snap.team_name(id));
        if !q.is_empty() && !name.to_lowercase().contains(q) && !project.as_ref().is_some_and(|p| p.to_lowercase().contains(q)) {
            continue;
        }
        let item = (t.id().to_owned(), name, t.headline(words).0, t.now_line(words), t.waits(), !app.unread_for_user(t.id()).is_empty());
        let key = project.map(|p| (t.team().project_path.clone(), p));
        match groups.iter_mut().find(|g| match (&g.0, &key) {
            (Some(a), Some(b)) => same(&a.0, &b.0),
            (a, b) => a.is_none() && b.is_none(),
        }) {
            Some(g) => g.1.push(item),
            None => groups.push((key, vec![item], vec![])),
        }
    }
    for team in teams {
        let Some(t) = team.0.as_deref().and_then(|id| app.snap.team(id)) else { continue };
        let path = &t.team().project_path;
        match groups.iter_mut().find(|g| g.0.as_ref().is_some_and(|p| same(&p.0, path))) {
            Some(g) => g.2.push(team),
            None => {
                let name = crate::home::project(t, |id| app.snap.team_name(id)).unwrap_or_else(|| team.1.clone());
                groups.push((Some((path.clone(), name)), vec![], vec![team]));
            }
        }
    }
    for (_, items, teams) in &mut groups {
        items.sort_by_key(|item| urgency(item.2, item.4));
        teams.sort_by_key(|team| urgency(team.2, team.4));
    }
    groups.sort_by_key(|(_, items, teams)| {
        items.iter().map(|i| urgency(i.2, i.4)).chain(teams.iter().map(|t| urgency(t.2, t.4))).min().unwrap_or(2)
    });
    let any = groups.iter().any(|g| !g.1.is_empty() || !g.2.is_empty());
    if q.is_empty() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let wide = (ui.available_width() - 38.0).max(80.0);
            ui.allocate_ui(egui::vec2(wide, 36.0), |ui| {
                if quiet_row(ui, false, "\u{E3D4}", words.text("New thread")).on_hover_text("Ctrl+T").clicked() {
                    app.new_thread(ui.ctx(), None);
                }
            });
            let label = words.text("New thread in a project folder");
            let pick = ui.add_sized([36.0, 36.0], egui::Button::new(RichText::new("\u{E256}").size(16.0).color(c.cover_dim)).frame(false));
            theme::accessible(ui, &pick, egui::Role::Button, label, pick.rect, R_SM);
            if pick.on_hover_text(label).clicked() {
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    app.new_thread(ui.ctx(), Some(&dir.to_string_lossy()));
                }
            }
        });
    }
    let mut place = |ui: &egui::Ui, id: Id| {
        let shift = crate::motion::settle(ui.ctx(), id, rank, ui.cursor().top() - top);
        rank += 1;
        shift
    };
    let mut first = true;
    for (project, items, mut teams) in groups {
        if items.is_empty() && teams.is_empty() { continue; }
        if let Some((path, name)) = &project {
            ui.add_space(S2);
            // The one team that is named like its project is the heading, so the name is not there twice.
            let mut alike = teams.iter().enumerate().filter(|(_, t)| t.1 == *name).map(|(i, _)| i);
            let own = alike.next().filter(|_| alike.next().is_none());
            if let Some(team) = own.map(|i| teams.remove(i)) {
                let shift = place(ui, team_id(team));
                let (r, sign) = team_row(app, ui, words, team, "\u{E24A}", Some(path), 28.0, shift);
                new_thread_button(app, ui, words, path, name, r, sign);
            } else {
                let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), Sense::hover());
                let shown = crate::home::trim_to(ui.painter(), name, r.width() - 62.0, medium(12.0));
                let mut head = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(egui::Layout::left_to_right(egui::Align::Center)));
                head.add_space(14.0);
                head.label(RichText::new(format!("\u{E24A}  {shown}")).font(medium(12.0)).color(c.cover_dim)).on_hover_text(path);
                new_thread_button(app, ui, words, path, name, r, 0.0);
            }
        } else if !first && q.is_empty() {
            // Threads without a project below a project must not look like a part of it.
            ui.add_space(S2);
            caption(ui, words.text("Other threads"));
        }
        first = false;
        for (id, name, status, line, perms, unread) in items {
            let selected = app.route == Route::Team(id.clone());
            let row = Id::unique(("thread-row", &id));
            let shift = place(ui, row);
            let scene = app.snap.team(&id).and_then(|t| t.scene(jarvis_core::model::now_ms()));
            let resp = Row { scene, shift, selected, line: &line, status, waits: perms, unread: unread && !selected, ..Row::new(row, &name) }.show(ui, words);
            resp.context_menu(|ui| {
                if ui.button(words.text("Rename")).clicked() {
                    app.dialog = Some(crate::app::Dialog::RenameThread { id: id.clone(), name: name.clone() });
                    ui.close();
                }
                if ui.button(crate::language::tr("Gör till recept")).clicked() {
                    crate::recipes::from_chat(app, &id);
                    ui.close();
                }
                if ui.button(words.text("Archive")).clicked() {
                    app.archive_thread(&id);
                    ui.close();
                }
                if jarvis_core::claude_import::brought_in(&app.store, &id) && ui.button(words.text("Remove from Anton")).clicked() {
                    app.ask_remove_imported(&id, &name);
                    ui.close();
                }
            });
            if resp.clicked() {
                app.search.clear();
                app.go(Route::Team(id));
            }
        }
        for team in teams {
            let shift = place(ui, team_id(team));
            team_row(app, ui, words, team, egui_phosphor::regular::USERS, None, 0.0, shift);
        }
    }
    if q.is_empty() { crate::recipes::list(app, ui); }
    if q.is_empty() && !app.snap.archived_threads.is_empty() {
        let open = egui::Id::unique("archived-threads");
        let on = ui.data(|d| d.get_temp::<bool>(open).unwrap_or(false));
        let label = format!("{} ({})", words.text("Archived"), app.snap.archived_threads.len());
        if quiet_row(ui, on, "\u{E00C}", &label).clicked() {
            ui.data_mut(|d| d.insert_temp(open, !on));
        }
        for (id, name) in on.then(|| app.snap.archived_threads.clone()).unwrap_or_default() {
            let resp = Row::new(Id::unique(("archived-row", &id)), &crate::home::title(words, &name)).show(ui, words);
            if resp.on_hover_text(words.text("Restore")).clicked() {
                app.restore_thread(&id);
            }
        }
    }
    any || !main.is_empty()
}

fn team_id(team: &ChatRow) -> Id {
    Id::unique(("team-row", team.0.as_deref().unwrap_or_default()))
}

/// The agents that work in a project. `tail` is room for a button at the end. Returns its place
/// and how much of its end a sign or a picture takes.
fn team_row(app: &mut JarvisApp, ui: &mut egui::Ui, words: crate::language::Words, team: &ChatRow, glyph: &str, path: Option<&str>, tail: f32, shift: f32) -> (egui::Rect, f32) {
    let (id, name, status, line, waits) = team;
    let id = id.as_deref().unwrap_or_default();
    let selected = matches!(&app.route, Route::Team(open) if open == id);
    let unread = !selected && !app.unread_for_user(id).is_empty();
    let scene = app.snap.team(id).and_then(|t| t.scene(jarvis_core::model::now_ms()));
    let sign = if scene.is_some() && *waits == 0 && status.is_busy() { 46.0 }
        else if *waits > 0 || unread || status.is_busy() || *status == RunStatus::Error { 30.0 } else { 0.0 };
    let resp = Row { scene, shift, selected, line, status: *status, waits: *waits, unread, glyph, tail, team: true, ..Row::new(team_id(team), name) }.show(ui, words);
    if resp.clicked() {
        app.search.clear();
        app.layout.tab = TeamTab::Conversation;
        app.go(Route::Team(id.to_owned()));
    }
    let rect = resp.rect;
    if let Some(path) = path { resp.on_hover_text(path); }
    (rect, sign)
}

/// Starts a thread in the project folder `path`. Drawn `inset` from the end of the project's row while the pointer is there.
fn new_thread_button(app: &mut JarvisApp, ui: &mut egui::Ui, words: crate::language::Words, path: &str, name: &str, row: egui::Rect, inset: f32) {
    let over = ui.rect_contains_pointer(row);
    let place = egui::Rect::from_center_size(egui::pos2(row.right() - 16.0 - inset, row.center().y), egui::vec2(28.0, 28.0));
    let mut end = ui.new_child(egui::UiBuilder::new().max_rect(place).layout(egui::Layout::left_to_right(egui::Align::Center)));
    let label = format!("{} · {name}", words.text("New thread"));
    let clicked = theme::reveal(&mut end, Id::unique(("new-thread", path)), over, |ui| {
        let add = ui.add_sized(place.size(), egui::Button::new(RichText::new("\u{E3D4}").size(14.0).color(pal().cover_dim)).frame(false));
        theme::accessible(ui, &add, egui::Role::Button, &label, add.rect, R_SM);
        add.on_hover_text(&label).clicked()
    });
    if clicked {
        app.new_thread(ui.ctx(), Some(path));
    }
}

/// One row for a thread or a team. A row that rests shows only its name.
struct Row<'a> {
    id: Id,
    /// What happens there now, as a picture in place of the dot.
    scene: Option<crate::scene::Look>,
    /// Draws the row away from its place while it moves there.
    shift: f32,
    selected: bool,
    name: &'a str,
    /// Drawn before the name.
    glyph: &'a str,
    /// What happens here. It has its own line while there is something to say.
    line: &'a str,
    status: RunStatus,
    waits: usize,
    unread: bool,
    /// Room for a button of its own, before the sign at the end.
    tail: f32,
    team: bool,
}

impl<'a> Row<'a> {
    fn new(id: Id, name: &'a str) -> Self {
        Row { id, scene: None, shift: 0.0, selected: false, name, glyph: "", line: "", status: RunStatus::Offline, waits: 0, unread: false, tail: 0.0, team: false }
    }

    fn show(self, ui: &mut egui::Ui, words: crate::language::Words) -> egui::Response {
        let Row { id, scene, shift, selected, name, glyph, line, status, waits, unread, tail, team } = self;
        let c = pal();
        let waiting = words.text("{count} waiting for you").replace("{count}", &waits.to_string());
        let state = if waits > 0 {
            waiting.as_str()
        } else if status.is_busy() || matches!(status, RunStatus::Paused) || team && status == RunStatus::Error {
            line
        } else if status == RunStatus::Error {
            words.text("Could not answer")
        } else if unread {
            words.text("New reply")
        } else if team && status == RunStatus::Offline {
            line
        } else { "" };
        // A new reply has its mark and a heavier name. Everything else also says what it is.
        let two = !state.is_empty() && (waits > 0 || status.is_busy() || matches!(status, RunStatus::Paused | RunStatus::Error));
        let tall = if crate::motion::reduced() { f32::from(two) } else {
            crate::motion::ease_out(ui.ctx().animate_bool_with_time(id.with("two"), two, crate::motion::BASE))
        };
        let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0 + 14.0 * tall), Sense::hover());
        let r = r.translate(egui::vec2(0.0, shift));
        // The row keeps its own id, so a press never lands on another row that took its place.
        let resp = ui.interact(r, id, Sense::click());
        let whole = if state.is_empty() { name.to_owned() } else { format!("{name}, {state}") };
        let label = if waits == 0 && (team || status == RunStatus::Paused) { name } else { whole.as_str() };
        theme::accessible(ui, &resp, egui::Role::Button, label, r, R_MD);
        if label != whole {
            ui.ctx().accesskit_node_builder(resp.id, |node| node.set_description(state.to_owned()));
        }
        // Most threads are outside a long list's visible part. They still answer the keyboard.
        if !ui.is_rect_visible(r) { return resp; }
        let h = crate::motion::hover(ui.ctx(), id, resp.hovered());
        let active = crate::motion::hover(ui.ctx(), id.with("selected"), selected);
        tab_shape(ui, r, crate::motion::ease_out(active), h);
        let p = ui.painter();
        let (ink, dim) = if selected { (c.ink, c.ink2) } else if unread || two || h > 0.5 { (c.cover_ink, c.cover_dim) } else { (c.cover_dim, c.cover_dim) };
        let font = if unread { semibold(14.0) } else if selected { medium(14.0) } else { egui::FontId::proportional(14.0) };
        let mut x = r.left() + 14.0;
        let top = r.center().y - 9.0 * tall;
        if !glyph.is_empty() {
            p.text(egui::pos2(x, top), egui::Align2::LEFT_CENTER, glyph, egui::FontId::proportional(14.0), dim);
            x += 22.0;
        }
        let end = r.right() - tail;
        let scene = scene.filter(|_| two && waits == 0 && status.is_busy());
        let width = end - x - if scene.is_some() { 50.0 } else if waits > 0 || two || unread { 36.0 } else { 14.0 };
        let shown = crate::home::trim_to(p, name, width, font.clone());
        p.text(egui::pos2(x, top), egui::Align2::LEFT_CENTER, shown, font, ink);
        if two {
            // The words for an approval name it. An open question has only its count.
            let text = if status == RunStatus::NeedsApproval && !line.is_empty() { line } else { state };
            let font = egui::FontId::proportional(12.0);
            let shown = crate::home::trim_to(p, text, width, font.clone());
            p.text(egui::pos2(x, r.center().y + 9.0 * tall), egui::Align2::LEFT_CENTER, shown, font, theme::alpha(dim, tall));
        }
        match scene {
            Some(scene) => crate::scene::mini(p, egui::pos2(r.right() - 27.0, r.center().y), 0.34, scene, name),
            None => mark(p, egui::pos2(r.right() - 18.0, r.center().y), waits, status, unread),
        }
        resp.on_hover_text(whole).on_hover_cursor(egui::CursorIcon::PointingHand)
    }
}

/// The one sign at the end of a row: how many things wait for the owner, work or an error, or a new reply.
fn mark(p: &egui::Painter, at: egui::Pos2, waits: usize, status: RunStatus, unread: bool) {
    if waits > 0 {
        let (fill, digits) = theme::waiting_badge();
        p.circle_filled(at, 10.0, fill);
        p.text(at, egui::Align2::CENTER_CENTER, waits.to_string(), semibold(12.0), digits);
    } else if status.is_busy() || status == RunStatus::Error {
        p.circle_filled(at, 4.0, status_color(status));
    } else if unread {
        p.circle_filled(at, 4.0, pal().accent_ink);
    }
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
    let fill = theme::mix(idle, theme::chosen(), active);
    ui.painter().rect_filled(r, CornerRadius::same(R_MD), fill);
}

/// The main chat. It keeps its picture and its place at the top.
fn anton_row(ui: &mut egui::Ui, words: crate::language::Words, selected: bool, line: &str, status: RunStatus, waits: usize, unread: bool) -> egui::Response {
    const NAME: &str = jarvis_core::assistant::NAME;
    let c = pal();
    let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 50.0), Sense::click());
    let waiting = words.text("{count} waiting for you").replace("{count}", &waits.to_string());
    let label = if waits > 0 { format!("{NAME}, {waiting}") } else { NAME.to_owned() };
    theme::accessible(ui, &resp, egui::Role::Button, &label, r, R_MD);
    let state = if waits > 0 { waiting.as_str() } else if unread && !status.is_busy() { words.text("New reply") } else { line };
    ui.ctx().accesskit_node_builder(resp.id, |node| node.set_description(state.to_owned()));
    let h = crate::motion::hover(ui.ctx(), resp.id, resp.hovered());
    let active = crate::motion::hover(ui.ctx(), resp.id.with("selected"), selected);
    tab_shape(ui, r, crate::motion::ease_out(active), h);
    let (ink, dim) = if selected { (c.ink, c.ink2) } else { (c.cover_ink, c.cover_dim) };
    let p = ui.painter();
    crate::horizon::paint(p, egui::pos2(r.left() + 26.0, r.center().y), 54.0);
    let x = r.left() + 53.0;
    let font = if unread { semibold(14.0) } else { medium(14.0) };
    p.text(egui::pos2(x, r.center().y - 9.0), egui::Align2::LEFT_CENTER, NAME, font, ink);
    let shown = crate::home::trim_to(p, state, r.right() - 36.0 - x, egui::FontId::proportional(12.0));
    p.text(egui::pos2(x, r.center().y + 9.0), egui::Align2::LEFT_CENTER, shown, egui::FontId::proportional(12.0), dim);
    mark(p, egui::pos2(r.right() - 18.0, r.center().y), waits, status, unread);
    resp.on_hover_text(format!("{NAME}\n{state}")).on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn search_hit_row(ui: &mut egui::Ui, team: &str, who: &str, at: i64, snippet: &str) -> egui::Response {
    let c = pal();
    let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 50.0), Sense::click());
    let a11y = format!("{team}, {who}: {snippet}");
    theme::accessible(ui, &resp, egui::Role::Button, &a11y, r, R_MD);
    let h = crate::motion::hover(ui.ctx(), resp.id, resp.hovered());
    tab_shape(ui, r, 0.0, h);
    let p = ui.painter();
    let x = r.left() + 14.0;
    let right = r.right() - 14.0;
    let when = theme::ago(at);
    let time_g = p.layout_no_wrap(when, egui::FontId::proportional(12.0), c.cover_dim);
    let time_w = time_g.size().x;
    p.galley(egui::pos2(right - time_w, r.top() + 8.0), time_g, c.cover_dim);
    let head = crate::home::trim_to(p, &format!("{team} · {who}"), (right - x - time_w - 8.0).max(40.0), medium(14.0));
    p.text(egui::pos2(x, r.top() + 6.0), egui::Align2::LEFT_TOP, head, medium(14.0), c.cover_ink);
    let shown = crate::home::trim_to(p, snippet, right - x, egui::FontId::proportional(12.0));
    p.text(egui::pos2(x, r.top() + 30.0), egui::Align2::LEFT_TOP, shown, egui::FontId::proportional(12.0), c.cover_dim);
    resp.on_hover_text(crate::language::tr_text(format!("{team} · {who}\n{snippet}"))).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A page as only its picture, for a low window.
fn icon_row(ui: &mut egui::Ui, selected: bool, glyph: &str, text: &str) -> egui::Response {
    let c = pal();
    let (r, resp) = ui.allocate_exact_size(egui::vec2(40.0, 36.0), Sense::click());
    theme::accessible(ui, &resp, egui::Role::Button, text, r, R_MD);
    let h = crate::motion::hover(ui.ctx(), resp.id, resp.hovered());
    let active = crate::motion::hover(ui.ctx(), resp.id.with("selected"), selected);
    tab_shape(ui, r, crate::motion::ease_out(active), h);
    let ink = if selected { c.ink } else { theme::mix(c.cover_dim, c.cover_ink, h) };
    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, glyph, egui::FontId::proportional(16.0), ink);
    resp.on_hover_text(text).on_hover_cursor(egui::CursorIcon::PointingHand)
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
    let font = if selected { medium(14.0) } else { egui::FontId::proportional(14.0) };
    let shown = crate::home::trim_to(p, text, r.width() - 48.0, font.clone());
    p.text(egui::pos2(r.left() + 38.0, r.center().y), egui::Align2::LEFT_CENTER, shown, font, ink);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// App-wide keys. Ctrl+N new task, Ctrl+K search, Ctrl+H home, Ctrl+1..9 a team, Alt+1..5 a team view, F1 the key list.
fn shortcuts(app: &mut JarvisApp, ui: &mut egui::Ui) {
    if app.dialog.is_some() {
        return;
    }
    let nums = [egui::Key::Num1, egui::Key::Num2, egui::Key::Num3, egui::Key::Num4, egui::Key::Num5, egui::Key::Num6, egui::Key::Num7, egui::Key::Num8, egui::Key::Num9];
    let ids: Vec<String> = app.snap.teams.iter().map(|t| t.id().to_string()).collect();
    if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::T)) {
        app.new_thread(ui.ctx(), None);
    }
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
        crate::finder::open(app, app.search.clone().trim());
        app.search.clear();
    }
    if help {
        app.dialog = Some(crate::app::Dialog::Shortcuts);
    }
    if let Some(id) = team.and_then(|n| ids.get(n).cloned()) {
        app.go(Route::Team(id));
    }
    if let (Some(v), Route::Team(id)) = (view, &app.route) {
        if jarvis_core::assistant::is_direct(id) { return; }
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

/// How long a row must stay in its place before its buttons and keys work.
const SETTLE: f64 = 0.5;

/// For each row in `keys`, whether it has been in its place long enough to be the one the owner
/// means. Call it in every frame, also with no rows, so that a row that turns up counts as moved.
pub(crate) fn settled<'a>(ui: &egui::Ui, list: &'static str, keys: impl Iterator<Item = &'a str>) -> Vec<bool> {
    let now = ui.input(|i| i.time);
    let id = egui::Id::unique(("settled", list));
    // A list that is seen for the first time has not moved.
    let before = ui.data(|d| d.get_temp::<Vec<(egui::Id, f64)>>(id));
    let rows: Vec<(egui::Id, f64)> = keys.enumerate().map(|(i, key)| {
        let key = egui::Id::unique(key);
        let since = match &before {
            None => f64::NEG_INFINITY,
            Some(rows) => rows.get(i).filter(|(old, _)| *old == key).map_or(now, |(_, since)| *since),
        };
        (key, since)
    }).collect();
    let ready: Vec<bool> = rows.iter().map(|(_, since)| now - since >= SETTLE).collect();
    if let Some(wait) = rows.iter().filter(|(_, since)| now - since < SETTLE).map(|(_, since)| since + SETTLE - now).reduce(f64::max) {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(wait));
    }
    ui.data_mut(|d| d.insert_temp(id, rows));
    ready
}

fn approvals_open() -> Id {
    Id::unique("approvals-open")
}

fn approvals_banner(app: &mut JarvisApp, ui: &mut egui::Ui) {
    let mut pending: Vec<(String, jarvis_core::model::PermissionRequest)> = app
        .snap
        .chats()
        .flat_map(|t| t.perms.iter().map(move |p| (t.chat_name.clone(), p.clone())))
        .filter(|(_, p)| !app.resolved.iter().any(|r| r.key == p.id))
        .collect();
    // The oldest first, so that a new question never takes the place of the one being read.
    pending.sort_by_key(|(_, p)| p.created_at);
    // It stands above every page, so only the oldest is whole there until the owner wants the rest.
    let open_id = approvals_open();
    let open = pending.len() > 1 && ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
    // As many as the window has room for, so the buttons below them are always in it.
    let height = ui.ctx().content_rect().height();
    let each = request_height(height) + if ui.available_width() - 64.0 < 560.0 { 102.0 } else { 62.0 };
    let shown = if open { pending.len().min((((height - 52.0) / each) as usize).clamp(1, 4)) } else { pending.len().min(1) };
    let ready = settled(ui, "approvals", pending.iter().take(shown).map(|(_, p)| p.id.as_str()));
    ui.data_mut(|d| d.insert_temp(open_id, open));
    if pending.is_empty() {
        return;
    }
    let words = crate::language::Words::new(&app.prefs.ui_language);
    // A dialog or focused editor owns the keyboard, even when the banner is visible.
    if app.dialog.is_none() && ui.ctx().memory(|m| m.focused().is_none()) {
        let (yes, no) = ui.input_mut(decision_keys);
        if (yes || no) && ready[0] {
            app.decide(&pending[0].1.id, yes);
        }
    }
    egui::Panel::top("approvals")
        .frame(
            egui::Frame::new()
                .fill(theme::wash(pal().ochre))
                .inner_margin(Margin::symmetric(32, 10)),
        )
        .show(ui, |ui| {
            // Too narrow for one line: the whole request first, then its buttons.
            let narrow = ui.available_width() < 560.0;
            for ((team, p), ready) in pending.iter().zip(&ready) {
                let cut = std::cell::Cell::new(false);
                let say = |ui: &mut egui::Ui| {
                    ui.label(RichText::new("\u{E4E0}").size(16.0).color(pal().ochre));
                    ui.label(RichText::new(crate::language::tr_text(format!("{team} · {}", p.member))).font(medium(14.0)).color(pal().ink));
                    let request = words.text("wants to use {tool}").replace("{tool}", &friendly_in(words, &p.tool));
                    ui.label(RichText::new(format!("{request}:")).size(14.0).color(pal().ink));
                    let cmd = summarize(&p.input);
                    let wide = ui.painter().layout_no_wrap(cmd.clone(), egui::FontId::monospace(12.0), pal().ink2).size().x;
                    cut.set(!narrow && wide > ui.available_width());
                    let label = egui::Label::new(RichText::new(&cmd).monospace().size(12.0).color(pal().ink2));
                    // What does not fit here is shown whole below.
                    if !cut.get() || whole_request(&p.input).is_some() {
                        ui.add(if narrow { label.wrap() } else { label.truncate() }).on_hover_text(cmd);
                    }
                };
                if narrow {
                    ui.horizontal_wrapped(say);
                }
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
                    let saving = app.deciding(&p.id);
                    // The filled button is the one the keys press.
                    let allow = if first { primary(words.text("Allow")) } else { secondary(words.text("Allow")) };
                    if ui.add_enabled(!saving && *ready, allow).on_hover_text(words.text("Ctrl+Enter allows the first request")).clicked() {
                        app.decide(&p.id, true);
                    }
                    if ui.add_enabled(!saving && *ready, secondary(words.text("Deny"))).on_hover_text(words.text("Ctrl+Backspace denies the first request")).clicked() {
                        app.decide(&p.id, false);
                    }
                    if saving {
                        ui.spinner();
                    }
                    // Keycaps on the first request when there is room: visible, not only in a tooltip.
                    if first && ui.available_width() > 900.0 {
                        let hint = words.text("Ctrl+Enter to allow · Ctrl+Backspace to deny");
                        ui.label(RichText::new(hint).size(12.0).color(pal().ink2));
                    }
                    if !narrow {
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), say);
                    }
                });
                // Nothing is allowed before all of it can be read.
                if let Some(full) = whole_request(&p.input).or_else(|| cut.get().then(|| summarize(&p.input))) {
                    request_block(ui, &p.id, &full);
                }
            }
            // Names such as "lead" are shared across teams. The owner approves
            // only the displayed requests belonging to that member of this team.
            let (team, first) = &pending[0];
            let same: Vec<&str> = pending.iter().take(shown)
                .filter(|(_, p)| p.team_id == first.team_id && p.member == first.member)
                .map(|(_, p)| p.id.as_str())
                .collect();
            if pending.len() > 1 {
                ui.horizontal(|ui| {
                    let label = if open { words.text("Show fewer").to_owned() } else {
                        words.text("Show all {count} pending items").replace("{count}", &pending.len().to_string())
                    };
                    if ui.add(quiet(&label)).clicked() {
                        ui.data_mut(|d| d.insert_temp(open_id, !open));
                    }
                    if open && pending.len() > shown {
                        let more = words.text("+ {count} more. Open the team to see all.").replace("{count}", &(pending.len() - shown).to_string());
                        ui.label(small(more));
                    }
                    if same.len() > 1 {
                        let layout = egui::Layout::right_to_left(egui::Align::Center);
                        ui.scope_builder(egui::UiBuilder::new().id_salt(&same).layout(layout), |ui| {
                            let allow = words.text("Allow all from {member}").replace("{member}", &first.member);
                            let label = format!("{allow} · {team} ({})", same.len());
                            let ready = ready.iter().all(|r| *r) && same.iter().all(|id| !app.deciding(id));
                            if ui.add_enabled(ready, secondary(&label)).clicked() {
                                app.decide_many(&same, true);
                            }
                        });
                    }
                });
            }
        });
}

pub fn friendly(tool: &str) -> String {
    friendly_in(crate::language::Words::new("sv"), tool)
}

pub(crate) fn friendly_in(words: crate::language::Words, tool: &str) -> String {
    match tool {
        "Bash" | "PowerShell" => words.text("the terminal").into(),
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => words.text("file editing").into(),
        "WebFetch" | "WebSearch" => words.text("the web").into(),
        other => other.trim_start_matches("mcp__").trim_start_matches("claude_ai_").replace("__", " › ").replace('_', " "),
    }
}

/// Everything the agent asks for, when the short summary leaves something out.
/// Line breaks and invisible characters are written as escapes, so text inside the
/// request cannot hide or reorder what the owner approves.
pub fn whole_request(input: &str) -> Option<String> {
    let v = serde_json::from_str::<serde_json::Value>(input).ok();
    let text = match &v {
        Some(serde_json::Value::Object(fields)) => {
            let summary = summarize(input);
            if fields.is_empty() || fields.len() == 1 && fields.values().all(|v| v.as_str() == Some(summary.as_str())) {
                return None;
            }
            serde_json::to_string_pretty(fields).unwrap_or_else(|_| input.to_owned())
        }
        _ => input.to_owned(),
    };
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let hidden = matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}');
        if hidden || c.is_control() && c != '\n' {
            out.push_str(&format!("\\u{:04x}", c as u32));
        } else {
            out.push(c);
        }
    }
    Some(out)
}

fn request_height(window: f32) -> f32 {
    (window * 0.2 - 40.0).clamp(32.0, 120.0)
}

/// The whole request in a block of its own, which scrolls when it is long. It is lower in a
/// low window, so the buttons below it stay on screen.
pub fn request_block(ui: &mut egui::Ui, id: &str, text: &str) {
    let height = request_height(ui.ctx().content_rect().height());
    egui::Frame::new().fill(pal().sunken).corner_radius(CornerRadius::same(6)).inner_margin(Margin::symmetric(8, 6)).show(ui, |ui| {
        egui::ScrollArea::vertical().id_salt(("request", id)).max_height(height).min_scrolled_height(height).auto_shrink([false, true]).show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(text).monospace().size(12.0).color(pal().ink)).wrap());
        });
    });
}

pub fn summarize(input: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(input).unwrap_or(serde_json::Value::Null);
    let s = jarvis_core::providers::summarize_tool_input("", &v);
    jarvis_core::supervisor::one_line(&s, 110)
}
