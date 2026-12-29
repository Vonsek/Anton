//! Ctrl+K: one box that finds conversations, messages, tasks, files and what Anton remembers.
//! The searching runs on worker threads and stops as soon as the text changes or the window closes.

use crate::app::{Dialog, JarvisApp, Route, SettingsTab, TeamTab};
use crate::language::tr;
use crate::theme::{self, *};
use egui::text::{LayoutJob, TextFormat};
use egui::{pos2, vec2, Align2, Color32, CornerRadius, FontId, Key, Modifiers, Rect, RichText, Sense, Stroke};
use egui_phosphor::regular as icon;
use jarvis_core::find::{Finder, Found, Hit, Kind, Query};
use jarvis_core::model::USER;
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const ROW: f32 = 54.0;
/// A pause in the typing before the disk is read.
const PAUSE: Duration = Duration::from_millis(120);
const RECENT: usize = 8;

struct Search {
    answers: Receiver<Result<Found, String>>,
    /// The search stops when this is dropped.
    _wanted: Arc<()>,
}

pub struct View {
    text: String,
    /// What the latest search was for, and when the text changed after it.
    asked: String,
    changed: Option<Instant>,
    only: Option<Kind>,
    chosen: usize,
    /// The chosen row was moved with the keys, so it must come into view.
    follow: bool,
    found: Found,
    problem: Option<String>,
    search: Option<Search>,
    /// Keeps the list of files between searches.
    finder: Arc<Mutex<Option<Finder>>>,
}

#[cfg(test)]
impl View {
    pub fn found(&self) -> &Found { &self.found }
}

pub fn open(app: &mut JarvisApp, text: &str) {
    app.dialog = Some(Dialog::Find(Box::new(View {
        text: text.to_owned(), asked: String::new(), changed: None, only: None, chosen: 0, follow: false,
        found: recent(app), problem: None, search: None, finder: Arc::default(),
    })));
}

/// Before anything is written: the latest conversations, so that the box is also a quick way between them.
fn recent(app: &JarvisApp) -> Found {
    let words = crate::language::Words::new(&app.prefs.ui_language);
    let mut chats: Vec<Hit> = app.snap.chats().filter_map(|t| {
        let last = t.messages.iter().rev().find(|m| t.owner_message(m))?;
        let text = jarvis_core::threads::links::plain(&last.text);
        Some(Hit::chat(t.id(), &crate::home::title(words, &t.chat_name), &text, last.created_at))
    }).collect();
    chats.sort_by_key(|h| std::cmp::Reverse(h.at));
    chats.truncate(RECENT);
    Found::of(chats)
}

fn look(kind: Kind) -> (&'static str, &'static str, Color32) {
    match kind {
        Kind::Chat => (icon::CHATS_CIRCLE, "Samtal", pal().accent_ink),
        Kind::Message => (icon::CHAT_TEXT, "Meddelanden", pal().blue),
        Kind::Task => (icon::CHECK_SQUARE, "Uppgifter", pal().green),
        Kind::File => (icon::FILE_TEXT, "Filer", pal().ochre),
        Kind::Memory => (icon::BRAIN, "Minnen", pal().red),
    }
}

/// Starts the next search and takes in what the current one has found.
fn work(app: &JarvisApp, ctx: &egui::Context, view: &mut View) {
    if view.text.trim() != view.asked {
        let since = *view.changed.get_or_insert_with(Instant::now);
        if since.elapsed() < PAUSE && !view.text.trim().is_empty() {
            ctx.request_repaint_after(PAUSE);
        } else {
            view.asked = view.text.trim().to_owned();
            (view.changed, view.problem, view.search) = (None, None, None);
            if view.asked.is_empty() {
                (view.found, view.chosen, view.only) = (recent(app), 0, None);
            } else {
                let (tx, answers) = channel();
                let wanted = Arc::new(());
                let (asked, text, finder) = (Arc::downgrade(&wanted), view.asked.clone(), view.finder.clone());
                let (db, wake) = (app.store.path().to_owned(), ctx.clone());
                app.sup.spawn_worker(move || {
                    // The one before stops at once, because nobody waits for it any more.
                    let mut finder = finder.lock().unwrap_or_else(|e| e.into_inner());
                    let result = (|| {
                        if finder.is_none() { *finder = Some(Finder::open(&db)?); }
                        finder.as_mut().unwrap().find(&text, &asked, |found| {
                            tx.send(Ok(found.clone())).ok();
                            wake.request_repaint();
                        })
                    })();
                    if let Err(e) = result { tx.send(Err(format!("{e:#}"))).ok(); }
                    wake.request_repaint();
                });
                view.search = Some(Search { answers, _wanted: wanted });
            }
        }
    } else {
        view.changed = None;
    }
    let Some(search) = &view.search else { return };
    for answer in search.answers.try_iter() {
        match answer {
            Ok(found) => {
                // More files can come in above or below. Stay on the same row.
                let on = shown(view).get(view.chosen).map(|h| h.id.clone()).filter(|_| view.chosen > 0);
                view.found = found;
                view.chosen = on.and_then(|id| shown(view).iter().position(|h| h.id == id)).unwrap_or(0);
            }
            Err(why) => { view.problem = Some(why); view.found.more = false; }
        }
    }
}

/// The rows in the order they are drawn. Among everything, a few of each kind.
fn shown(view: &View) -> Vec<&Hit> {
    let mut seen = [0; 5];
    view.found.hits.iter().filter(|h| {
        let n = &mut seen[h.kind as usize];
        *n += 1;
        match view.only { Some(kind) => h.kind == kind, None => *n <= if view.asked.is_empty() { RECENT } else { 5 } }
    }).collect()
}

/// One row of text with what was searched for marked.
fn marked(text: &str, q: Option<&Query>, font: FontId, ink: Color32, width: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = width;
    let plain = TextFormat::simple(font.clone(), ink);
    let mark = TextFormat { background: theme::alpha(pal().accent, 0.22), ..TextFormat::simple(font, pal().ink) };
    let mut at = 0;
    for range in q.map(|q| q.marks(text)).unwrap_or_default() {
        job.append(&text[at..range.start], 0.0, plain.clone());
        job.append(&text[range.clone()], 0.0, mark.clone());
        at = range.end;
    }
    job.append(&text[at..], 0.0, plain);
    job
}

fn one_row(mut job: LayoutJob) -> LayoutJob {
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job
}

fn title(hit: &Hit) -> String {
    match hit.kind {
        Kind::Message if hit.title == USER => tr("Du").to_owned(),
        Kind::Message if hit.title == "lead" => "Lead".into(),
        Kind::Message => hit.title.trim_start_matches('@').to_owned(),
        _ => hit.title.clone(),
    }
}

fn hit_row(ui: &mut egui::Ui, hit: &Hit, q: Option<&Query>, chosen: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
    let (glyph, kind, tint) = look(hit.kind);
    let name = title(hit);
    let label = format!("{}: {name}. {}", tr(kind), if hit.text.is_empty() { &hit.place } else { &hit.text });
    theme::accessible(ui, &resp, egui::Role::Button, &label, r, R_SM);
    let on = crate::motion::hover(ui.ctx(), resp.id.with("chosen"), chosen);
    let over = crate::motion::hover(ui.ctx(), resp.id, resp.hovered());
    let p = ui.painter();
    p.rect_filled(r.shrink2(vec2(0.0, 1.0)), CornerRadius::same(R_SM), theme::alpha(pal().sunken, on.max(over * 0.5)));
    if on > 0.0 {
        let bar = Rect::from_center_size(pos2(r.left() + 1.5, r.center().y), vec2(3.0, 24.0 * on));
        p.rect_filled(bar, CornerRadius::same(2), pal().accent);
    }
    let tile = Rect::from_center_size(pos2(r.left() + 28.0, r.center().y), vec2(32.0, 32.0));
    p.rect_filled(tile, CornerRadius::same(R_SM), theme::mix(pal().raised, tint, 0.16));
    p.text(tile.center(), Align2::CENTER_CENTER, glyph, FontId::proportional(16.0), tint);
    let (left, mut right) = (tile.right() + 12.0, r.right() - 12.0);
    if hit.at > 0 {
        right = p.text(pos2(right, r.top() + 18.0), Align2::RIGHT_CENTER, theme::ago(hit.at), FontId::proportional(12.0), pal().ink3).left() - 10.0;
    }
    // The place stands beside the name when the second row holds the text.
    let beside = !hit.text.is_empty() && hit.kind != Kind::Chat && !hit.place.is_empty();
    let room = if beside { (right - left) * 0.6 } else { right - left };
    let head = ui.fonts_mut(|f| f.layout_job(one_row(marked(&name, q, medium(14.0), pal().ink, room))));
    let end = left + head.size().x + 8.0;
    p.galley(pos2(left, r.top() + 18.0 - head.size().y / 2.0), head, pal().ink);
    if beside && right - end > 24.0 {
        let place = crate::home::trim_to(p, &hit.place, right - end, FontId::proportional(12.0));
        p.text(pos2(end, r.top() + 18.0), Align2::LEFT_CENTER, place, FontId::proportional(12.0), pal().ink3);
    }
    let below = if hit.text.is_empty() { &hit.place } else { &hit.text };
    let below = ui.fonts_mut(|f| f.layout_job(one_row(marked(below, q, FontId::proportional(12.0), pal().ink2, r.right() - 12.0 - left))));
    ui.painter().galley(pos2(left, r.top() + 37.0 - below.size().y / 2.0), below, pal().ink2);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// What a press on the row does, as the button says it.
fn action(kind: Kind) -> &'static str {
    match kind {
        Kind::Chat => "Öppna samtalet",
        Kind::Message => "Gå till meddelandet",
        Kind::Task => "Öppna uppgiften",
        Kind::File => "Visa i mappen",
        Kind::Memory => "Visa bland minnena",
    }
}

fn preview(ui: &mut egui::Ui, hit: &Hit, q: Option<&Query>) -> bool {
    let (glyph, kind, tint) = look(hit.kind);
    ui.horizontal(|ui| {
        ui.label(RichText::new(glyph).size(16.0).color(tint));
        ui.label(RichText::new(tr(kind)).font(medium(12.0)).color(tint));
        if hit.at > 0 { ui.label(RichText::new(theme::ago(hit.at)).size(12.0).color(pal().ink3)); }
    });
    ui.add_space(S1);
    if hit.kind != Kind::Memory {
        ui.add(egui::Label::new(RichText::new(title(hit)).font(semibold(16.0)).color(pal().ink)).wrap());
    }
    if !hit.place.is_empty() {
        ui.add(egui::Label::new(RichText::new(&hit.place).size(12.0).color(pal().ink3)).truncate());
    }
    ui.add_space(S2);
    let button = 44.0;
    let file = hit.kind == Kind::File;
    egui::ScrollArea::vertical().id_salt(("found", &hit.id)).auto_shrink([false, false]).max_height((ui.available_height() - button).max(40.0)).show(ui, |ui| {
        let font = if file { FontId::monospace(12.0) } else { FontId::proportional(14.0) };
        if hit.around.trim().is_empty() {
            ui.label(RichText::new(tr(if file { "Innehållet visas inte här." } else { "Ingen mer text." })).size(12.0).color(pal().ink3));
        } else if file {
            for (n, line) in hit.around.lines().enumerate() {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let number = RichText::new(format!("{:>4}", hit.line + n)).font(font.clone()).color(pal().ink3);
                    ui.add(egui::Label::new(number).selectable(false));
                    let width = ui.available_width();
                    ui.add(egui::Label::new(marked(line, q, font.clone(), pal().ink2, width)).wrap());
                });
            }
        } else {
            let width = ui.available_width();
            ui.add(egui::Label::new(marked(&hit.around, q, font, pal().ink, width)).wrap());
        }
    });
    ui.add_space(S2);
    ui.add(secondary(tr(action(hit.kind)))).clicked()
}

/// A filter with its count. Returns whether it was pressed.
fn chip(ui: &mut egui::Ui, name: &str, count: Option<usize>, on: bool) -> bool {
    let text = count.map_or(name.to_owned(), |n| format!("{name} {n}"));
    let ink = if on { pal().ink } else { pal().ink2 };
    let button = egui::Button::new(RichText::new(text).font(medium(12.0)).color(ink)).min_size(vec2(0.0, 28.0))
        .fill(if on { pal().sunken } else { pal().raised }).stroke(Stroke::new(1.0, if on { pal().accent } else { pal().rule }))
        .corner_radius(CornerRadius::same(14));
    ui.add(button).on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

pub fn show(app: &mut JarvisApp, ctx: &egui::Context, mut view: Box<View>) -> Option<Dialog> {
    work(app, ctx, &mut view);
    let count = shown(&view).len();
    let (up, down, enter) = ctx.input_mut(|i| (
        i.consume_key(Modifiers::NONE, Key::ArrowUp), i.consume_key(Modifiers::NONE, Key::ArrowDown), i.consume_key(Modifiers::NONE, Key::Enter)));
    if count > 0 && (up || down) {
        view.chosen = if down { (view.chosen + 1) % count } else { (view.chosen + count - 1) % count };
        view.follow = true;
    }
    view.chosen = view.chosen.min(count.saturating_sub(1));
    let screen = ctx.content_rect();
    let (width, height) = ((screen.width() - 112.0).min(940.0), (screen.height() * 0.72).min(640.0));
    let mut pressed = enter.then_some(view.chosen);
    let q = Query::new(&view.asked);
    let (_, close) = crate::dialogs::modal(ctx, "find", width, |ui| {
        ui.set_min_height(height);
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.horizontal(|ui| {
            ui.label(RichText::new(icon::MAGNIFYING_GLASS).size(20.0).color(pal().accent_ink));
            let id = egui::Id::unique("find-everything");
            let edit = egui::TextEdit::singleline(&mut view.text).id(id).frame(egui::Frame::NONE)
                .font(FontId::proportional(20.0)).text_color(pal().ink).desired_width(ui.available_width() - 40.0)
                .hint_text(RichText::new(tr("Sök i allt")).size(20.0).color(pal().ink3));
            let resp = ui.add(edit);
            // The box always takes the letters, also after a press on a filter.
            if ui.memory(|m| m.focused().is_none()) { resp.request_focus(); }
            crate::text_menu::attach(resp, &mut view.text);
            if view.found.more || view.changed.is_some() { ui.add(egui::Spinner::new().size(16.0).color(pal().accent)); }
        });
        ui.add_space(S2);
        if view.asked.is_empty() {
            ui.label(RichText::new(tr("Senaste samtalen")).font(medium(12.0)).color(pal().ink3));
        } else {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                if chip(ui, tr("Allt"), None, view.only.is_none()) { (view.only, view.chosen) = (None, 0); }
                for kind in Kind::ALL {
                    let n = view.found.count(kind);
                    if (n > 0 || view.only == Some(kind)) && chip(ui, tr(look(kind).1), Some(n), view.only == Some(kind)) {
                        (view.only, view.chosen) = (Some(kind), 0);
                    }
                }
            });
        }
        ui.add_space(S2);
        ui.separator();
        ui.add_space(S2);
        let foot = 28.0;
        let area = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), (height - (ui.cursor().top() - ui.min_rect().top()) - foot).max(160.0)));
        ui.allocate_rect(area, Sense::hover());
        let rows = shown(&view);
        if rows.is_empty() {
            let text = match &view.problem {
                Some(why) => format!("{} {}", tr("Sökningen gick inte att göra klar."), crate::language::tr_text(why)),
                None if view.found.more || view.changed.is_some() => tr("Letar…").to_owned(),
                None => tr("Inga träffar. Prova färre eller kortare ord.").to_owned(),
            };
            ui.painter().text(area.center() - vec2(0.0, 22.0), Align2::CENTER_CENTER, icon::BINOCULARS, FontId::proportional(28.0), pal().ink3);
            ui.put(Rect::from_center_size(area.center() + vec2(0.0, 14.0), vec2(area.width() - 40.0, 40.0)), egui::Label::new(RichText::new(text).size(14.0).color(pal().ink2)).wrap());
        } else {
            let wide = area.width() >= 640.0;
            let split = area.left() + if wide { area.width() * 0.54 } else { area.width() };
            let list = Rect::from_min_max(area.min, pos2(split, area.bottom()));
            let mut clicked = None;
            ui.scope_builder(egui::UiBuilder::new().max_rect(list), |ui| {
                ui.set_clip_rect(list.intersect(ui.clip_rect()));
                egui::ScrollArea::vertical().id_salt("find-list").auto_shrink([false, false]).show(ui, |ui| {
                    let mut last = None;
                    for (n, hit) in rows.iter().enumerate() {
                        if last != Some(hit.kind) && view.only.is_none() && !view.asked.is_empty() {
                            ui.add_space(if last.is_some() { S2 } else { 0.0 });
                            ui.label(RichText::new(tr(look(hit.kind).1)).font(medium(12.0)).color(pal().ink3));
                            ui.add_space(S1);
                        }
                        last = Some(hit.kind);
                        let resp = hit_row(ui, hit, q.as_ref(), n == view.chosen);
                        if n == view.chosen && view.follow { resp.scroll_to_me(None); }
                        // The first press shows it beside the list. Without room for that it opens at once.
                        if resp.double_clicked() || resp.clicked() && (!wide || n == view.chosen) { pressed = Some(n); }
                        else if resp.clicked() { clicked = Some(n); }
                    }
                });
            });
            if let Some(hit) = rows.get(view.chosen).filter(|_| wide) {
                let side = Rect::from_min_max(pos2(split + S3, area.top()), area.max);
                ui.painter().rect(side, CornerRadius::same(R_MD), pal().page, Stroke::new(1.0, pal().rule), egui::StrokeKind::Inside);
                ui.scope_builder(egui::UiBuilder::new().max_rect(side.shrink(S3)), |ui| {
                    ui.set_clip_rect(side.intersect(ui.clip_rect()));
                    crate::motion::enter(ui, egui::Id::unique(("found-in", &hit.id)), 0, 6.0, |ui| {
                        if preview(ui, hit, q.as_ref()) { pressed = Some(view.chosen); }
                    });
                });
            }
            if let Some(n) = clicked { view.chosen = n; }
        }
        let y = area.bottom() + foot / 2.0 + 4.0;
        ui.painter().text(pos2(area.left(), y), Align2::LEFT_CENTER, tr("↑ ↓ välj   Enter öppna   Esc stäng"), FontId::proportional(12.0), pal().ink3);
        if view.found.cut {
            ui.painter().text(pos2(area.right(), y), Align2::RIGHT_CENTER, tr("Alla filer hann inte läsas."), FontId::proportional(12.0), pal().ink3);
        }
        ui.allocate_space(vec2(1.0, foot));
    });
    view.follow = false;
    if let Some(hit) = pressed.and_then(|n| shown(&view).get(n).map(|h| (*h).clone())) {
        if go(app, &hit) { return None; }
    }
    (!close).then_some(Dialog::Find(view))
}

/// Opens what was found. False when the window should stay.
fn go(app: &mut JarvisApp, hit: &Hit) -> bool {
    match hit.kind {
        Kind::Chat => app.open_chat(&format!("#{}", hit.id)),
        Kind::Message => app.open_chat(&format!("#{}/{}", hit.team.as_deref().unwrap_or_default(), hit.id)),
        Kind::Task => {
            let Some(team) = &hit.team else { return false };
            let Some(task) = app.act(app.store.tasks(team)).and_then(|all| all.into_iter().find(|t| t.id == hit.id)) else {
                app.toast_err("Uppgiften finns inte längre");
                return false;
            };
            app.layout.tab = TeamTab::Tasks;
            app.go(Route::Team(team.clone()));
            crate::dialogs::open_task(app, &task);
        }
        // Only shown in its folder. A file from a project could be a program.
        Kind::File => { app.show_in_folder(std::path::Path::new(&hit.id)); return false; }
        Kind::Memory => app.go(Route::Settings(SettingsTab::Memory)),
    }
    true
}
