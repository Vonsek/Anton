//! "Se direkt": the page that Anton builds is shown beside the chat, alive. It can be clicked and
//! written in, it loads again when a file changes, and what goes wrong in it can be given to Anton.
mod browser;
mod serve;
mod site;

use crate::app::JarvisApp;
use crate::language::tr;
use crate::motion;
use crate::scene::{self, Scene};
use crate::theme::{self, *};
use browser::{Browser, Heard, Say};
use egui::{pos2, vec2, Align2, Color32, CornerRadius, FontId, Id, Key, Margin, Rect, RichText, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions};
use egui_phosphor::regular as icon;
use serve::{Serve, Told};
use site::{Site, Source};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{channel, Receiver};
use std::time::Instant;

/// From this width the chat and the page have room beside each other.
const BESIDE: f32 = 900.0;
const COMPUTER: (u32, u32) = (1280, 800);
const PHONE: (u32, u32) = (390, 844);
/// How many lines of what a project says are kept.
const LINES: usize = 6;
/// How long the frame shines after a change, in seconds.
const SHINE: f32 = 1.4;

pub struct Panel {
    thread: String,
    looking: Option<Receiver<Vec<Source>>>,
    found: Vec<Source>,
    typed: String,
    wrong: bool,
    site: Option<(Site, u64)>,
    serve: Option<Serve>,
    said: Vec<String>,
    browser: Option<Browser>,
    first: Option<String>,
    at: String,
    picture: Option<TextureHandle>,
    phone: bool,
    size: (u32, u32),
    fault: Option<String>,
    gone: Option<String>,
    changed: Option<Instant>,
    /// Which mouse button is held down in the page.
    held: bool,
    /// False in tests: nothing is started.
    real: bool,
}

/// The folder a thread works in, if it has one.
fn folder(app: &JarvisApp, id: &str) -> Option<PathBuf> {
    if !jarvis_core::threads::is_thread(id) { return None; }
    let team = app.snap.team(id)?;
    let path = jarvis_core::gate::work_folder(&app.store, id, &team.members.first()?.name).ok()?;
    (!path.as_os_str().is_empty()).then_some(path)
}

pub fn is_open(app: &JarvisApp, id: &str) -> bool {
    app.preview.as_ref().is_some_and(|p| p.thread == id)
}

/// The button in the header of a thread that has a project.
pub fn button(app: &mut JarvisApp, ui: &mut egui::Ui, id: &str) {
    let Some(team) = app.snap.team(id).filter(|_| jarvis_core::threads::is_thread(id)) else { return };
    let path = &team.team().project_path;
    // A conversation without a project has nothing to show until Anton has made a page in its folder.
    if path.is_empty() || path.contains(jarvis_core::assistant::ID) && !Path::new(path).join("index.html").exists() { return; }
    let open = is_open(app, id);
    let hit = crate::conv::icon_button(ui, icon::BROWSER, tr(if open { "Stäng Se direkt" } else { "Se direkt" }));
    if open { ui.painter().circle_filled(hit.rect.right_top() + vec2(-8.0, 8.0), 3.5, pal().accent); }
    if hit.clicked() {
        if open { app.preview = None; } else { start(app, ui.ctx(), id); }
    }
}

fn start(app: &mut JarvisApp, ctx: &egui::Context, id: &str) {
    let Some(folder) = folder(app, id) else { return };
    let (tell, looking) = channel();
    let ctx = ctx.clone();
    app.sup.spawn_worker(move || {
        tell.send(site::find(&folder)).ok();
        ctx.request_repaint();
    });
    app.preview = Some(Panel::new(id, Some(looking), app.run_provider_checks));
}

impl Panel {
    fn new(thread: &str, looking: Option<Receiver<Vec<Source>>>, real: bool) -> Self {
        Panel {
            thread: thread.into(), looking, found: vec![], typed: String::new(), wrong: false, site: None, serve: None, said: vec![], browser: None,
            first: None, at: String::new(), picture: None, phone: false, size: COMPUTER, fault: None, gone: None, changed: None, held: false, real,
        }
    }

    fn say(&self, say: Say) {
        if let Some(b) = &self.browser { b.say.send(say).ok(); }
    }

    /// Back to the choice of what to show. What runs is stopped.
    fn stop(&mut self) {
        (self.site, self.serve, self.browser, self.picture, self.first) = (None, None, None, None, None);
        (self.fault, self.gone, self.changed, self.held) = (None, None, None, false);
        self.said.clear();
        self.at.clear();
    }

    fn running(&self) -> bool {
        self.browser.is_some() || self.serve.is_some() || self.picture.is_some()
    }

    fn set_phone(&mut self, phone: bool) {
        (self.phone, self.size) = (phone, if phone { PHONE } else { COMPUTER });
        self.say(self.sized());
    }

    fn sized(&self) -> Say {
        Say::Size { width: self.size.0, height: self.size.1, phone: self.phone }
    }
}

fn spawner(app: &JarvisApp) -> impl FnOnce(Box<dyn FnOnce() + Send>) {
    let sup = app.sup.clone();
    move |job| sup.spawn_worker(job)
}

fn waker(ctx: &egui::Context) -> impl Fn() + Send + 'static {
    let ctx = ctx.clone();
    move || ctx.request_repaint()
}

fn visit(app: &JarvisApp, ctx: &egui::Context, panel: &mut Panel, address: String) {
    panel.gone = None;
    panel.first = Some(address.clone());
    panel.at.clone_from(&address);
    if !panel.real { return; }
    if panel.browser.is_none() { panel.browser = Some(Browser::open(panel.sized(), spawner(app), waker(ctx))); }
    panel.say(Say::Go(address));
}

fn choose(app: &JarvisApp, ctx: &egui::Context, panel: &mut Panel, source: Source) {
    panel.stop();
    match source {
        Source::Pages { root, first } => match Site::open(&root, waker(ctx)) {
            Ok(site) => {
                let mut address = site.address.clone();
                if !first.eq_ignore_ascii_case("index.html") {
                    if let Ok(mut url) = url::Url::parse(&address) { url.set_path(&first); address = url.into(); }
                }
                panel.site = Some((site, 0));
                visit(app, ctx, panel, address);
            }
            Err(why) => panel.gone = Some(format!("{why:#}")),
        },
        Source::Start { dir, command } => if panel.real { panel.serve = Some(Serve::start(&dir, &command, spawner(app), waker(ctx))); },
    }
}

/// Takes in what has happened since the last frame.
fn listen(app: &JarvisApp, ctx: &egui::Context, panel: &mut Panel) {
    if let Some(found) = panel.looking.as_ref().and_then(|r| r.try_recv().ok()) {
        panel.looking = None;
        panel.found = found;
        // Plain pages can be shown at once: nothing of the project's is run.
        if let [only @ Source::Pages { .. }] = panel.found.as_slice() { let only = only.clone(); choose(app, ctx, panel, only); }
    }
    while let Some(told) = panel.serve.as_ref().and_then(|s| s.told.try_recv().ok()) {
        match told {
            Told::Line(line) => {
                panel.said.push(line);
                if panel.said.len() > LINES { panel.said.remove(0); }
            }
            Told::Ready(address) => visit(app, ctx, panel, address),
            Told::Ended(why) => {
                (panel.serve, panel.browser, panel.picture) = (None, None, None);
                panel.gone = Some(why);
            }
        }
    }
    if let Some((site, seen)) = &mut panel.site {
        let now = site.version.load(Ordering::Relaxed);
        if *seen != now {
            *seen = now;
            panel.changed = Some(Instant::now());
            panel.fault = None;
            panel.say(Say::Reload);
        }
    }
    while let Some(heard) = panel.browser.as_ref().and_then(|b| b.heard.try_recv().ok()) {
        match heard {
            Heard::Picture(picture) => {
                match &mut panel.picture {
                    Some(old) => old.set(picture, TextureOptions::LINEAR),
                    None => panel.picture = Some(ctx.load_texture("preview", picture, TextureOptions::LINEAR)),
                }
                panel.say(Say::Seen);
            }
            Heard::At(address) => if address != "about:blank" { panel.at = address; panel.fault = None; },
            Heard::Fault(text) => panel.fault = Some(text.chars().take(300).collect()),
            Heard::Gone(why) => {
                (panel.browser, panel.picture) = (None, None);
                panel.gone = Some(why);
            }
        }
    }
}

/// How much of a chat the panel takes, or none when it is not open here.
pub fn split(app: &JarvisApp, id: &str, area: Rect) -> Option<(Rect, Rect)> {
    if !is_open(app, id) { return None; }
    // In a narrow window the page takes all of it. Its cross leads back to the chat.
    let width = if area.width() < BESIDE { area.width() } else { (area.width() * 0.56).max(area.width() - 760.0) };
    Some(area.split_left_right_at_x(area.right() - width))
}

pub fn show(app: &mut JarvisApp, ui: &mut egui::Ui, area: Rect) {
    let Some(mut panel) = app.preview.take() else { return };
    let ctx = ui.ctx().clone();
    listen(app, &ctx, &mut panel);
    let t = motion::appear(&ctx, Id::unique(("preview", &panel.thread)), 0);
    let mut close = false;
    let area = area.shrink2(vec2(12.0, 16.0));
    ui.scope_builder(egui::UiBuilder::new().max_rect(area).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
        let dx = if motion::reduced() { 0.0 } else { 24.0 * (1.0 - t) };
        motion::shifted(ui, t, vec2(dx, 0.0), |ui| {
            ui.set_clip_rect(area.expand(8.0));
            ui.painter().rect_filled(area, CornerRadius::same(20), pal().cover);
            egui::Frame::new().inner_margin(Margin { left: 16, right: 12, top: 8, bottom: 12 }).show(ui, |ui| {
                close = bar(ui, &mut panel);
                ui.add_space(S2);
                if panel.fault.is_some() { fault(app, ui, &mut panel); }
                let room = Rect::from_min_max(ui.cursor().min, area.max - vec2(16.0, 16.0));
                if panel.picture.is_some() { page(ui, &mut panel, room); }
                else if panel.running() || panel.looking.is_some() { wait(ui, &panel, room); }
                else { choices(app, ui, &mut panel, room); }
            });
        });
    });
    if !close { app.preview = Some(panel); }
}

/// The row above the page. Answers whether the panel is to be closed.
fn bar(ui: &mut egui::Ui, panel: &mut Panel) -> bool {
    let mut close = false;
    ui.horizontal(|ui| {
        ui.set_min_height(34.0);
        ui.spacing_mut().item_spacing.x = 2.0;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            use crate::conv::icon_button;
            close = icon_button(ui, icon::X, tr("Stäng Se direkt")).clicked();
            let page = panel.running();
            if page {
                if icon_button(ui, icon::ARROW_SQUARE_OUT, tr("Öppna i webbläsaren")).clicked() {
                    if let Some(address) = serve::local(&panel.at) { ui.ctx().open_url(egui::OpenUrl::new_tab(address)); }
                }
                let (glyph, name) = if panel.phone { (icon::DESKTOP, tr("Visa som på datorn")) } else { (icon::DEVICE_MOBILE, tr("Visa som på mobilen")) };
                if icon_button(ui, glyph, name).clicked() { panel.set_phone(!panel.phone); }
                if icon_button(ui, icon::ARROW_CLOCKWISE, tr("Ladda om sidan")).clicked() {
                    panel.fault = None;
                    panel.say(Say::Reload);
                }
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                if !page {
                    ui.label(RichText::new(tr("Se direkt")).font(semibold(16.0)).color(pal().ink));
                    return;
                }
                if icon_button(ui, icon::CARET_LEFT, tr("Tillbaka på sidan")).clicked() { panel.say(Say::Back); }
                if panel.found.len() > 1 && icon_button(ui, icon::LIST, tr("Visa något annat")).clicked() { panel.stop(); }
                ui.add_space(S2);
                let shown = panel.at.trim_start_matches("http://").trim_end_matches('/');
                ui.add(egui::Label::new(RichText::new(shown).size(14.0).color(pal().ink2)).truncate());
            });
        });
    });
    close
}

/// What went wrong in the page, with a way to give it to Anton. He gets it when the owner sends it.
fn fault(app: &mut JarvisApp, ui: &mut egui::Ui, panel: &mut Panel) {
    let Some(text) = panel.fault.clone() else { return };
    egui::Frame::new().fill(pal().raised).corner_radius(CornerRadius::same(R_SM)).inner_margin(Margin::symmetric(12, 6)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(icon::WARNING).size(16.0).color(status_color(jarvis_core::model::RunStatus::Error)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(secondary(tr("Be Anton rätta det"))).clicked() {
                    let draft = &mut app.ui_for(&panel.thread).draft;
                    if !draft.trim().is_empty() { draft.push_str("\n\n"); }
                    draft.push_str(&tr("Sidan {page} visar ett fel. Rätta det:\n{error}").replace("{page}", &panel.at).replace("{error}", &text));
                    ui.ctx().memory_mut(|m| m.request_focus(Id::unique(("composer", panel.thread.as_str()))));
                    panel.fault = None;
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(&text).size(14.0).color(pal().ink)).truncate()).on_hover_text(&text);
                });
            });
        });
    });
    ui.add_space(S2);
}

fn wait(ui: &mut egui::Ui, panel: &Panel, room: Rect) {
    let at = room.center() - vec2(0.0, 70.0);
    let p = ui.painter().clone();
    scene::glow(&p, at, 150.0, pal().accent, 0.12);
    let now = if panel.serve.is_some() && panel.browser.is_none() { Scene::Build } else { Scene::Web };
    scene::draw(&p, at, 1.0, now, scene::clock(ui.ctx()));
    scene::stir(ui.ctx(), now);
    let text = tr(if panel.looking.is_some() { "Letar efter något att visa…" } else if now == Scene::Build { "Startar projektet…" } else { "Öppnar sidan…" });
    ui.scope_builder(egui::UiBuilder::new().max_rect(Rect::from_min_max(pos2(room.left(), at.y + 90.0), room.max)), |ui| {
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(text).font(semibold(16.0)).color(pal().ink));
            ui.add_space(S2);
            if let Some(last) = panel.said.last() { ui.add(egui::Label::new(RichText::new(last).monospace().size(12.0).color(pal().ink2)).truncate()); }
        });
    });
}

/// What there is to show. A project that must be started says how, and is started by the owner.
fn choices(app: &JarvisApp, ui: &mut egui::Ui, panel: &mut Panel, room: Rect) {
    let mut chosen = None;
    ui.scope_builder(egui::UiBuilder::new().max_rect(room.shrink2(vec2((room.width() - 460.0).max(0.0) / 2.0, 0.0))), |ui| {
        ui.add_space((room.height() * 0.1).min(80.0));
        if let Some(why) = &panel.gone {
            ui.label(RichText::new(tr("Sidan kunde inte visas")).font(semibold(20.0)).color(pal().ink));
            ui.add_space(S2);
            for line in panel.said.iter().filter(|l| *l != why) { ui.add(egui::Label::new(RichText::new(line).monospace().size(12.0).color(pal().ink2)).truncate()); }
            ui.add(egui::Label::new(RichText::new(crate::language::tr_text(why)).size(14.0).color(pal().ink2)).wrap());
        } else {
            ui.label(RichText::new(tr("Se det Anton bygger")).font(semibold(20.0)).color(pal().ink));
            ui.add_space(S2);
            let text = if panel.found.is_empty() { "Här finns ingen sida ännu. När Anton har byggt en visas den här, och den ändras medan han arbetar." } else { "Sidan visas här och ändras medan Anton arbetar." };
            ui.add(egui::Label::new(RichText::new(tr(text)).size(14.0).color(pal().ink2)).wrap());
        }
        ui.add_space(20.0);
        for (i, source) in panel.found.iter().enumerate() {
            let (name, detail, action) = match source {
                Source::Start { dir, command } => (tr("Projektet"), format!("{command}\n{}", last(dir)), tr("Starta och visa")),
                Source::Pages { root, first } => (tr("Sidan"), format!("{}/{first}", last(root)), tr("Visa sidan")),
            };
            egui::Frame::new().fill(pal().raised).corner_radius(CornerRadius::same(14)).inner_margin(Margin::same(16)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.set_min_width(ui.available_width());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let button = if i == 0 { primary(action) } else { secondary(action) };
                        if ui.add(button).clicked() { chosen = Some(source.clone()); }
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.label(RichText::new(name).font(semibold(14.0)).color(pal().ink));
                            for line in detail.lines() { ui.add(egui::Label::new(RichText::new(line).monospace().size(12.0).color(pal().ink2)).truncate()); }
                        });
                    });
                });
            });
            ui.add_space(S2);
        }
        if panel.found.iter().any(|s| matches!(s, Source::Start { .. })) {
            ui.label(RichText::new(tr("Projektets egen kod körs på datorn och stoppas när du stänger.")).size(12.0).color(pal().ink2));
        }
        ui.add_space(20.0);
        ui.label(RichText::new(tr("Eller en adress på den här datorn")).size(14.0).color(pal().ink2));
        let field = ui.add(egui::TextEdit::singleline(&mut panel.typed).hint_text("localhost:3000").desired_width(f32::INFINITY).margin(Margin::symmetric(12, 8)));
        if field.changed() { panel.wrong = false; }
        if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            match serve::local(&panel.typed) {
                Some(address) => { panel.stop(); visit(app, ui.ctx(), panel, address); }
                None => panel.wrong = true,
            }
        }
        if panel.wrong { ui.label(RichText::new(tr("Skriv en adress på den här datorn, till exempel localhost:3000.")).size(12.0).color(status_color(jarvis_core::model::RunStatus::Error))); }
    });
    if let Some(source) = chosen { choose(app, ui.ctx(), panel, source); }
}

fn last(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

/// The page itself, as large as it fits, and everything done with it.
fn page(ui: &mut egui::Ui, panel: &mut Panel, room: Rect) {
    let Some(picture) = panel.picture.clone() else { return };
    let size = vec2(panel.size.0 as f32, panel.size.1 as f32);
    let frame = if panel.phone { 10.0 } else { 0.0 };
    let k = ((room.width() - 2.0 * frame) / size.x).min((room.height() - 2.0 * frame) / size.y).clamp(0.05, 1.5);
    let mut rect = Rect::from_center_size(room.center(), size * k);
    if !panel.phone { rect = Rect::from_min_size(pos2(rect.left(), room.top()), rect.size()); }
    let radius = if panel.phone { 28 } else { 10 };
    let hit = ui.interact(rect, Id::unique("preview-page"), Sense::click_and_drag());
    theme::accessible(ui, &hit, egui::Role::Image, tr("Sidan som Anton bygger"), rect, radius);
    let p = ui.painter();
    if panel.phone { p.rect_filled(rect.expand(frame), CornerRadius::same(radius + 10), Color32::from_gray(24)); }
    // A page that has just changed shines for a moment.
    if let Some(since) = panel.changed.map(|c| c.elapsed().as_secs_f32()) {
        if since < SHINE && !motion::reduced() {
            let light = 1.0 - motion::ease_out(since / SHINE);
            for (grow, part) in [(2.0, 0.9), (5.0, 0.4), (9.0, 0.18)] {
                p.rect_stroke(rect.expand(frame + grow), CornerRadius::same(radius + 10), Stroke::new(3.0, alpha(pal().accent, light * part)), StrokeKind::Middle);
            }
            ui.ctx().request_repaint();
        } else { panel.changed = None; }
    }
    p.add(egui::epaint::RectShape::filled(rect, CornerRadius::same(radius), Color32::WHITE).with_texture(picture.id(), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))));
    let focused = hit.has_focus();
    p.rect_stroke(rect, CornerRadius::same(radius), if focused { Stroke::new(2.0, pal().accent) } else { Stroke::new(1.0, pal().rule) }, StrokeKind::Outside);
    if !panel.phone && room.bottom() - rect.bottom() > 40.0 {
        p.text(pos2(rect.left(), rect.bottom() + 12.0), Align2::LEFT_TOP, tr("Klicka och skriv på sidan som vanligt."), FontId::proportional(12.0), pal().ink2);
    }
    if hit.clicked() { hit.request_focus(); }
    if focused {
        // Tab and the arrows belong to the page while it is used. Escape leaves it.
        let all = egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: false };
        ui.memory_mut(|m| m.set_focus_lock_filter(hit.id, all));
    }
    if panel.browser.is_none() { return; }
    let events = ui.input(|i| i.events.clone());
    let spot = |at: egui::Pos2| ((at - rect.min) / k).clamp(vec2(0.0, 0.0), size);
    for event in events {
        match event {
            egui::Event::PointerMoved(at) if panel.held || hit.hovered() => {
                let at = spot(at);
                panel.say(Say::Mouse { kind: "mouseMoved", x: at.x, y: at.y, button: if panel.held { "left" } else { "none" }, clicks: 0 });
            }
            egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, .. } if if pressed { hit.contains_pointer() } else { panel.held } => {
                panel.held = pressed;
                let at = spot(pos);
                let clicks = if hit.triple_clicked() { 3 } else if hit.double_clicked() { 2 } else { 1 };
                panel.say(Say::Mouse { kind: if pressed { "mousePressed" } else { "mouseReleased" }, x: at.x, y: at.y, button: "left", clicks });
            }
            egui::Event::Text(text) | egui::Event::Paste(text) if focused => panel.say(Say::Text(text)),
            egui::Event::Key { key, pressed, modifiers, .. } if focused && !modifiers.command && !modifiers.alt => {
                if let Some((name, code)) = named(key) { panel.say(Say::Key { down: pressed, name, code }); }
            }
            _ => {}
        }
    }
    if hit.hovered() {
        let turned = ui.input(|i| i.smooth_scroll_delta);
        if turned != egui::Vec2::ZERO {
            if let Some(at) = ui.input(|i| i.pointer.hover_pos()).map(spot) { panel.say(Say::Wheel { x: at.x, y: at.y, dx: -turned.x / k, dy: -turned.y / k }); }
        }
    }
}

/// Keys that write nothing, with the names and numbers that a page knows them by.
fn named(key: Key) -> Option<(&'static str, u32)> {
    Some(match key {
        Key::Backspace => ("Backspace", 8),
        Key::Tab => ("Tab", 9),
        Key::Enter => ("Enter", 13),
        Key::PageUp => ("PageUp", 33),
        Key::PageDown => ("PageDown", 34),
        Key::End => ("End", 35),
        Key::Home => ("Home", 36),
        Key::ArrowLeft => ("ArrowLeft", 37),
        Key::ArrowUp => ("ArrowUp", 38),
        Key::ArrowRight => ("ArrowRight", 39),
        Key::ArrowDown => ("ArrowDown", 40),
        Key::Delete => ("Delete", 46),
        _ => return None,
    })
}

/// For the pictures of the window: a page without a browser behind it.
#[cfg(test)]
pub(crate) fn pretend(app: &mut JarvisApp, ctx: &egui::Context, id: &str, picture: egui::ColorImage, phone: bool, fault: Option<&str>) {
    let mut panel = Panel::new(id, None, false);
    panel.set_phone(phone);
    panel.at = "http://localhost:5173/".into();
    panel.fault = fault.map(Into::into);
    panel.picture = Some(ctx.load_texture("preview", picture, TextureOptions::LINEAR));
    app.preview = Some(panel);
}
