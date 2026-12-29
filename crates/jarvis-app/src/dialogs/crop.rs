//! Choose which part of a screenshot leaves the computer.
use super::{footer_why, modal};
use crate::app::{Dialog, JarvisApp};
use crate::language::Words;
use crate::reviewed_png::{Preview, Selection};
use crate::theme::{self, *};
use egui::{pos2, vec2, Color32, ColorImage, Pos2, Rect, RichText, Sense, Stroke, TextureHandle, TextureOptions, Vec2};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;

/// The preview only has to be sharp on screen. Export uses the full pixels.
const SHOWN_EDGE: u32 = 2048;
const STEP: f32 = 0.01;

type Loaded = anyhow::Result<(Preview, ColorImage)>;

enum Image {
    Loading(Receiver<Loaded>),
    Ready(Preview, TextureHandle),
}

pub struct CropState {
    key: String,
    source: PathBuf,
    image: Image,
    /// Fractions of the image, so resizing the window cannot move the choice.
    area: Option<Rect>,
    start: Option<Pos2>,
}

pub(crate) fn can_crop(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
}

pub(crate) fn open(app: &mut JarvisApp, ctx: &egui::Context, key: &str, source: PathBuf) {
    let (sender, result) = channel();
    let (path, wake) = (source.clone(), ctx.clone());
    // Decoding a large screenshot would freeze the window.
    std::thread::spawn(move || {
        let _ = sender.send(load(&path));
        wake.request_repaint();
    });
    app.dialog = Some(Dialog::Crop(CropState {
        key: key.to_owned(), source, image: Image::Loading(result), area: None, start: None,
    }));
}

fn load(path: &Path) -> Loaded {
    let preview = Preview::open(path)?;
    let pixels = preview.pixels();
    let shown = if pixels.width().max(pixels.height()) > SHOWN_EDGE {
        let scale = f64::from(SHOWN_EDGE) / f64::from(pixels.width().max(pixels.height()));
        let edge = |n: u32| ((f64::from(n) * scale) as u32).max(1);
        image::imageops::thumbnail(pixels, edge(pixels.width()), edge(pixels.height()))
    } else {
        pixels.clone()
    };
    let size = [shown.width() as usize, shown.height() as usize];
    let shown = ColorImage::from_rgb(size, shown.as_raw());
    Ok((preview, shown))
}

/// Every pixel the area touches, never outside the image.
fn pixels(area: Rect, (width, height): (u32, u32)) -> (Range<u32>, Range<u32>) {
    let span = |from: f32, to: f32, size: u32| {
        let at = |v: f32| f64::from(v.clamp(0.0, 1.0)) * f64::from(size);
        // Ignore rounding noise when an edge lies on a pixel boundary.
        ((at(from) + 1e-3).floor() as u32)..((at(to) - 1e-3).ceil() as u32).min(size)
    };
    (span(area.left(), area.right(), width), span(area.top(), area.bottom(), height))
}

/// Arrow keys move the area. With Shift they resize it from the lower right corner.
fn nudge(area: Option<Rect>, step: Vec2, resize: bool) -> Rect {
    let Some(area) = area else { return Rect::from_min_max(pos2(0.25, 0.25), pos2(0.75, 0.75)) };
    if resize {
        let max = (area.max + step).clamp(area.min + Vec2::splat(STEP), pos2(1.0, 1.0));
        return Rect::from_min_max(area.min, max);
    }
    let min = (area.min + step).clamp(Pos2::ZERO, (Vec2::splat(1.0) - area.size()).to_pos2());
    Rect::from_min_size(min, area.size())
}

fn choose(ui: &mut egui::Ui, words: Words, st: &mut CropState) {
    let Image::Ready(preview, texture) = &st.image else { return };
    let size = preview.pixels().dimensions();
    let full = vec2(size.0 as f32, size.1 as f32);
    let room = vec2(ui.available_width(), (ui.ctx().content_rect().height() - 290.0).max(120.0));
    // Enlarge small images so single pixels can be chosen.
    let scale = (room.x / full.x).min(room.y / full.y).min(8.0);
    let (rect, resp) = ui.allocate_exact_size(full * scale, Sense::click_and_drag());
    theme::accessible(ui, &resp, egui::Role::Button, words.text("Image preview"), rect, 0);
    let fraction = |p: Pos2| {
        let v = (p - rect.min) / rect.size();
        pos2(v.x.clamp(0.0, 1.0), v.y.clamp(0.0, 1.0))
    };
    if resp.drag_started() {
        st.start = ui.input(|i| i.pointer.press_origin()).map(fraction);
        resp.request_focus();
    }
    if let (Some(start), Some(now)) = (st.start, resp.interact_pointer_pos()) {
        st.area = Some(Rect::from_two_pos(start, fraction(now)));
    }
    if resp.drag_stopped() {
        st.start = None;
    }
    if resp.has_focus() {
        ui.memory_mut(|m| m.set_focus_lock_filter(resp.id, egui::EventFilter {
            horizontal_arrows: true, vertical_arrows: true, ..Default::default()
        }));
        for (key, step) in [
            (egui::Key::ArrowLeft, vec2(-STEP, 0.0)), (egui::Key::ArrowRight, vec2(STEP, 0.0)),
            (egui::Key::ArrowUp, vec2(0.0, -STEP)), (egui::Key::ArrowDown, vec2(0.0, STEP)),
        ] {
            let (pressed, shift) = ui.input(|i| (i.key_pressed(key), i.modifiers.shift));
            if pressed {
                st.area = Some(nudge(st.area, step, shift));
            }
        }
    }
    let painter = ui.painter().with_clip_rect(rect.expand(2.0));
    let whole = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
    painter.image(texture.id(), rect, whole, Color32::WHITE);
    let Some(area) = st.area else { return };
    // Outline the exact pixels that will be sent, not the raw pointer position.
    let (x, y) = pixels(area, size);
    let corner = |x: u32, y: u32| rect.min + vec2(x as f32, y as f32) * scale;
    let chosen = Rect::from_min_max(corner(x.start, y.start), corner(x.end, y.end));
    let shade = Color32::from_black_alpha(140);
    for outside in [
        Rect::from_min_max(rect.min, pos2(rect.right(), chosen.top())),
        Rect::from_min_max(pos2(rect.left(), chosen.bottom()), rect.max),
        Rect::from_min_max(pos2(rect.left(), chosen.top()), chosen.left_bottom()),
        Rect::from_min_max(chosen.right_top(), pos2(rect.right(), chosen.bottom())),
    ] {
        painter.rect_filled(outside, 0.0, shade);
    }
    painter.rect_stroke(chosen, 0.0, Stroke::new(2.0, pal().accent), egui::StrokeKind::Outside);
}

pub(super) fn show(app: &mut JarvisApp, ctx: &egui::Context, mut st: CropState) -> Option<Dialog> {
    if let Image::Loading(result) = &st.image {
        match result.try_recv() {
            Ok(Ok((preview, shown))) => {
                let texture = ctx.load_texture("crop-preview", shown, TextureOptions::LINEAR);
                st.image = Image::Ready(preview, texture);
            }
            Err(TryRecvError::Empty) => {}
            Ok(Err(error)) => {
                app.toast_err(format!("{error:#}"));
                return None;
            }
            Err(TryRecvError::Disconnected) => {
                app.toast_err("The image could not be opened.");
                return None;
            }
        }
    }
    let words = Words::new(&app.prefs.ui_language);
    let width = (ctx.content_rect().width() - 120.0).clamp(320.0, 1100.0);
    let ((ok, cancel), close) = modal(ctx, "crop", width, |ui| {
        super::head(ui, words.text("Crop image"), words.text("Drag over the part to send. Arrow keys move the area. Shift and the arrow keys resize it."));
        ui.add_space(8.0);
        let mut size = None;
        match &st.image {
            Image::Loading(_) => { ui.add(egui::Spinner::new().size(28.0)); }
            Image::Ready(..) => ui.vertical_centered(|ui| choose(ui, words, &mut st)).inner,
        }
        if let (Image::Ready(preview, _), Some(area)) = (&st.image, st.area) {
            let (x, y) = pixels(area, preview.pixels().dimensions());
            if !x.is_empty() && !y.is_empty() {
                size = Some(format!("{} × {} px", x.len(), y.len()));
            }
        }
        // Keep the line reserved so the image does not move when a drag starts.
        ui.label(RichText::new(size.as_deref().unwrap_or(" ")).size(12.0).color(pal().ink2));
        footer_why(ui, words, words.text("Use selection"), size.is_some(), "")
    });
    if ok {
        if let (Image::Ready(preview, _), Some(area)) = (&st.image, st.area) {
            let (x, y) = pixels(area, preview.pixels().dimensions());
            // ponytail: encodes on the UI thread, move to the worker if 16 MP crops stutter.
            let Some(crop): Option<Selection> = app.act(preview.export(x, y)) else {
                return Some(Dialog::Crop(st));
            };
            crate::conv::attach_crop(ctx, &st.key, Arc::new(crop));
            if let Some(files) = app.attachments.get_mut(&st.key) {
                files.retain(|file| *file != st.source);
            }
            return None;
        }
    }
    (!cancel && !close).then_some(Dialog::Crop(st))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_covers_touched_pixels_and_stays_inside() {
        let area = |a, b, c, d| Rect::from_min_max(pos2(a, b), pos2(c, d));
        assert_eq!(pixels(area(0.0, 0.0, 1.0, 1.0), (4, 3)), (0..4, 0..3));
        assert_eq!(pixels(area(0.25, 0.0, 0.5, 1.0), (4, 3)), (1..2, 0..3));
        assert_eq!(pixels(area(0.3, 0.4, 0.6, 0.5), (4, 3)), (1..3, 1..2));
        assert_eq!(pixels(area(-1.0, -1.0, 2.0, 2.0), (4, 3)), (0..4, 0..3));
        let (x, _) = pixels(area(0.5, 0.0, 0.5, 1.0), (4, 3));
        assert!(x.is_empty(), "a click without a drag selected something");
    }

    #[test]
    fn keyboard_selection_never_leaves_the_image() {
        let mut area = nudge(None, Vec2::ZERO, false);
        for _ in 0..200 { area = nudge(Some(area), vec2(STEP, STEP), false); }
        assert!((area.max - pos2(1.0, 1.0)).length() < 1e-4);
        assert!((area.size() - Vec2::splat(0.5)).length() < 1e-4, "moving changed the size");
        for _ in 0..200 { area = nudge(Some(area), vec2(-STEP, -STEP), true); }
        assert!(area.width() > 0.0 && area.height() > 0.0);
    }
}
