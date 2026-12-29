//! Point and ask: Ctrl+Alt+P in any program, mark something on the screen, and ask Anton about it.
//! The owner sees the picture before it goes anywhere, and nothing but the marked area is in it.

use crate::app::{Dialog, JarvisApp, Route};
use crate::language::tr;
use crate::reviewed_png::{Preview, Selection};
use crate::theme::*;
use egui::{vec2, Align, ColorImage, Id, Key, Layout, Modifiers, Stroke, TextureHandle, TextureOptions};
#[cfg(test)]
use image::RgbImage;
use std::sync::Arc;

pub(crate) mod screen;
#[cfg(test)]
mod tests;

pub const KEYS: &str = "Ctrl+Alt+P";
/// Questions that are asked with one click.
const COMMON: [&str; 4] = ["Vad är det här?", "Vad är fel här?", "Hur gör jag det här?", "Översätt till svenska"];

#[derive(Default)]
pub struct Point {
    #[cfg(windows)]
    shortcut: Option<screen::Shortcut>,
    /// The keys belong to another program. Marking from Anton's own button still works.
    pub taken: bool,
    /// Waits until the owner has closed the dialog that was open.
    waiting: Option<screen::Picture>,
}

pub struct View {
    picture: Arc<Selection>,
    shown: TextureHandle,
    text: String,
    /// The conversation that was open, and its name, if its writing field is free.
    chat: Option<(String, String)>,
    /// Ask there and not in a new thread.
    here: bool,
}

impl View {
    pub fn text(&self) -> &str { &self.text }
}

/// Every frame, also while the window is minimized.
#[cfg(windows)]
pub fn tick(app: &mut JarvisApp, ctx: &egui::Context) {
    if !app.prefs.point_and_ask {
        app.point = Point::default();
        return;
    }
    if app.point.shortcut.is_none() && !app.point.taken {
        match screen::register(ctx.clone()) {
            Ok(shortcut) => app.point.shortcut = Some(shortcut),
            Err(_) => app.point.taken = true,
        }
    }
    let Some(shortcut) = &app.point.shortcut else { return };
    for picture in shortcut.pictures.try_iter().collect::<Vec<_>>() {
        match picture {
            Ok(picture) => {
                app.point.waiting = Some(picture);
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
            // The first answer tells whether the keys were free.
            Err(why) if app.point.taken => app.toast_err(why),
            Err(_) => app.point.taken = true,
        }
    }
    show_waiting(app, ctx);
}

/// The button in a conversation: Anton steps aside so that the rest of the screen can be marked.
pub fn start(app: &mut JarvisApp, ctx: &egui::Context, chat: &str) {
    #[cfg(windows)]
    if let Some(shortcut) = &app.point.shortcut {
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        shortcut.mark(chat);
    }
    #[cfg(not(windows))]
    let _ = (app, ctx, chat);
}

/// Whether there is something to press the button for.
pub fn can_start(app: &JarvisApp) -> bool {
    #[cfg(windows)]
    let ready = app.point.shortcut.is_some();
    #[cfg(not(windows))]
    let ready = { let _ = app; false };
    ready
}

fn show_waiting(app: &mut JarvisApp, ctx: &egui::Context) {
    if app.dialog.is_none() {
        if let Some(picture) = app.point.waiting.take() { open_picture(app, ctx, picture); }
    }
}

/// The writing field's name for a conversation with Anton.
fn field(chat: &str) -> &str {
    if chat == jarvis_core::assistant::ID { "home" } else { chat }
}

fn is_free(app: &mut JarvisApp, ctx: &egui::Context, chat: &str) -> bool {
    let written = if chat == jarvis_core::assistant::ID { !app.idea.trim().is_empty() } else { !app.ui_for(chat).draft.trim().is_empty() };
    !written && !app.sending(field(chat)) && !crate::conv::has_crop(ctx, field(chat))
        && app.attachments.get(field(chat)).is_none_or(|files| files.is_empty())
}

#[cfg(test)]
pub(crate) fn open(app: &mut JarvisApp, ctx: &egui::Context, picture: RgbImage) {
    open_picture(app, ctx, screen::Picture { image: picture, from: None });
}

fn open_picture(app: &mut JarvisApp, ctx: &egui::Context, picture: screen::Picture) {
    let preview = Preview::from_pixels(picture.image);
    let pixels = preview.pixels();
    let shown = ColorImage::from_rgb([pixels.width() as usize, pixels.height() as usize], pixels.as_raw());
    let (w, h) = pixels.dimensions();
    let Some(selection) = app.act(preview.export(0..w, 0..h)) else { return };
    app.welcome = None;
    let from = picture.from;
    let here = from.is_some();
    let open = from.or_else(|| match &app.route {
        Route::Home => Some(jarvis_core::assistant::ID.to_owned()),
        Route::Team(id) if jarvis_core::assistant::is_direct(id) => Some(id.clone()),
        _ => None,
    });
    let words = crate::language::Words::new(&app.prefs.ui_language);
    let chat = open.filter(|id| is_free(app, ctx, id)).and_then(|id| {
        let name = crate::home::title(words, &app.snap.team(&id)?.chat_name);
        Some((id, name.to_string()))
    });
    app.dialog = Some(Dialog::Point(Box::new(View {
        picture: Arc::new(selection), shown: ctx.load_texture("pointed", shown, TextureOptions::LINEAR),
        text: String::new(), here: here && chat.is_some(), chat,
    })));
}

/// Puts the question in the conversation's writing field and sends it from there, so that
/// it is still there if it cannot be delivered. False keeps the question in the preview.
fn ask(app: &mut JarvisApp, ctx: &egui::Context, view: &View, question: &str) -> bool {
    let chat = match &view.chat {
        Some((id, _)) if view.here && is_free(app, ctx, id) => id.clone(),
        _ => {
            if !app.new_thread(ctx, None) { return false; }
            let Route::Team(id) = &app.route else { return false };
            id.clone()
        }
    };
    let (key, main) = (field(&chat).to_owned(), chat == jarvis_core::assistant::ID);
    app.go(if main { Route::Home } else { Route::Team(chat.clone()) });
    crate::conv::attach_crop(ctx, &key, view.picture.clone());
    if main { app.idea = question.to_owned() } else { app.ui_for(&chat).draft = question.to_owned() }
    let sent = crate::conv::Sent { text: question.to_owned(), files: vec![], crop: Some(view.picture.clone()) };
    app.submit_composer(ctx, &key, question, sent, (!main).then_some((chat.as_str(), jarvis_core::assistant::NAME)));
    true
}

pub(crate) fn show(app: &mut JarvisApp, ctx: &egui::Context, mut view: Box<View>) -> Option<Dialog> {
    let content = ctx.content_rect();
    let width = (content.width() - 96.0).clamp(320.0, 760.0);
    let mut question = None;
    let (cancel, close) = crate::dialogs::modal(ctx, "point", width, |ui| {
        ui.label(heading(tr("Fråga om det här")));
        ui.add_space(S3);
        let size = view.shown.resolution_vec2();
        let room = vec2(ui.available_width() - 24.0, (content.height() - 380.0).clamp(80.0, 420.0));
        // Small marks are enlarged a little, but never so that they get blurry.
        let scale = (room.x / size.x).min(room.y / size.y).min(1.5);
        egui::Frame::new().fill(pal().sunken).corner_radius(R_MD).inner_margin(12.0).show(ui, |ui| {
            ui.vertical_centered(|ui| {
                let picture = ui.add(egui::Image::new(&view.shown).fit_to_exact_size(size * scale).corner_radius(6.0));
                ui.painter().rect_stroke(picture.rect, 6.0, Stroke::new(1.0, pal().border), egui::StrokeKind::Outside);
                picture.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, tr("Det du markerade")));
            });
        });
        ui.add_space(S3);
        let enter = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
        let id = Id::unique("point-question");
        let field = ui.add(egui::TextEdit::singleline(&mut view.text).id(id).desired_width(f32::INFINITY)
            .font(egui::FontId::proportional(16.0)).margin(egui::Margin::symmetric(12, 10)).hint_text(tr("Vad vill du veta?")));
        let new = ui.data_mut(|d| {
            let new = d.get_temp::<egui::TextureId>(id) != Some(view.shown.id());
            d.insert_temp(id, view.shown.id());
            new
        });
        if new || ui.memory(|m| m.focused().is_none()) { field.request_focus(); }
        crate::text_menu::attach(field, &mut view.text);
        ui.add_space(S2);
        ui.horizontal_wrapped(|ui| for text in COMMON {
            if ui.add(secondary(tr(text))).clicked() { question = Some(tr(text).to_owned()); }
        });
        ui.add_space(S3);
        if let Some((_, name)) = view.chat.clone() {
            let name = jarvis_core::supervisor::one_line(&name, 40);
            crate::prefs_ui::segmented(ui, &mut view.here, &[(false, tr("I en ny tråd")), (true, &tr("I {name}").replace("{name}", &name))]);
            ui.add_space(S2);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let written = !view.text.trim().is_empty();
            let send = primary_when(ui, written, tr("Fråga"), tr("Skriv en fråga eller välj en av dem ovanför."));
            if written && (send.clicked() || enter) { question = Some(view.text.trim().to_owned()); }
            ui.add(ghost(tr("Avbryt"))).clicked()
        }).inner
    });
    if let Some(question) = question {
        if ask(app, ctx, &view, &question) { return None; }
    }
    (!cancel && !close).then_some(Dialog::Point(view))
}
