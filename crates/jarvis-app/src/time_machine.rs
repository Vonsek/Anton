//! The time machine: drag along the thread's history, see what each step did, and go back there.
//! Every stop is a bar as tall as what changed, so the history reads like a sound wave.
//! Git runs on worker threads only, and nothing changes before the owner says so.

use crate::app::{Dialog, JarvisApp};
use crate::changes::{self as code, Job};
use crate::language::{tr, tr_text, Words};
use crate::motion;
use crate::theme::{self, *};
use egui::{pos2, vec2, Align2, ColorImage, CornerRadius, Margin, Rect, RichText, Sense, Stroke, TextureHandle, TextureOptions};
use egui_phosphor::regular as icon;
use jarvis_core::threads::changes::{history::{Point, PointKind}, Changes, Diff, FileChange, Kind, CHANGED};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

pub const ICON: &str = icon::CLOCK_COUNTER_CLOCKWISE;
const TRACK: f32 = 118.0;
/// Seconds at each stop while it plays.
const PACE: f64 = 0.9;
const PICTURE_EDGE: u32 = 1200;

pub(crate) enum Shown {
    Diff(Diff),
    /// How the picture was before this step and after it.
    Picture(Vec<(&'static str, TextureHandle)>),
}

pub(crate) enum Read {
    Diff(Diff),
    Picture(Vec<(&'static str, ColorImage)>),
}

impl Read {
    /// Only what a picture became, where there is less room.
    pub fn only_after(self) -> Self {
        match self {
            Read::Picture(mut all) => { Read::Picture(all.pop().into_iter().collect()) }
            other => other,
        }
    }

    /// Textures are made where the window is drawn.
    pub fn upload(self, ctx: &egui::Context, key: &str) -> Shown {
        match self {
            Read::Diff(diff) => Shown::Diff(diff),
            Read::Picture(all) => Shown::Picture(all.into_iter().enumerate()
                .map(|(n, (name, image))| (name, ctx.load_texture(format!("{key}-{n}"), image, TextureOptions::LINEAR))).collect()),
        }
    }
}

/// The stop, whether it is compared with now, and the file.
type Key = (usize, bool, String);
type Files = Result<Vec<FileChange>, String>;

pub struct View {
    pub id: String,
    now: Arc<Changes>,
    points: Option<Result<Vec<Point>, String>>,
    loading: Option<Receiver<anyhow::Result<Vec<Point>>>>,
    /// What each step changed. The last is from the last point to now.
    steps: Vec<Option<Files>>,
    counting: Option<Receiver<(usize, Files)>>,
    at: usize,
    against_now: bool,
    now_files: Option<(usize, Option<Files>)>,
    comparing: Option<Receiver<anyhow::Result<Vec<FileChange>>>>,
    file: Option<String>,
    shown: Option<(Key, Result<Shown, String>)>,
    reading: Option<(Key, Receiver<anyhow::Result<Read>>)>,
    /// When the next step comes while it plays.
    play: Option<f64>,
    problem: Option<String>,
}

impl View {
    pub fn new(id: &str, now: Arc<Changes>) -> Self {
        View {
            id: id.into(), now, points: None, loading: None, steps: Vec::new(), counting: None, at: 0, against_now: false,
            now_files: None, comparing: None, file: None, shown: None, reading: None, play: None, problem: None,
        }
    }

    /// Going back was refused. After a change in the files the owner has to see them first.
    pub fn refused(&mut self, why: String) {
        self.problem = Some(why);
    }

    fn list(&self) -> &[Point] {
        match &self.points { Some(Ok(points)) => points, _ => &[] }
    }

    fn go(&mut self, to: usize) {
        let to = to.min(self.list().len());
        if to != self.at { (self.at, self.problem) = (to, None); }
    }

    /// The two versions that are compared at a stop.
    fn pair(&self, at: usize) -> (Option<String>, String) {
        let points = self.list();
        let tree = |n: usize| points.get(n).map_or_else(|| self.now.tree.clone(), |p| p.tree.clone());
        if self.against_now && at < points.len() { return (Some(tree(at)), self.now.tree.clone()); }
        (at.checked_sub(1).map(tree), tree(at))
    }

    fn files(&self) -> Option<&Files> {
        if self.against_now && self.at < self.list().len() {
            return self.now_files.as_ref().filter(|n| n.0 == self.at).and_then(|n| n.1.as_ref());
        }
        self.steps.get(self.at).and_then(Option::as_ref)
    }
}

fn plain<T>(result: anyhow::Result<T>) -> Result<T, String> {
    result.map_err(|e| format!("{e:#}"))
}

/// Starts what is missing and takes in what is ready.
fn load(app: &mut JarvisApp, ctx: &egui::Context, view: &mut View) {
    if view.points.is_none() {
        let loading = view.loading.get_or_insert_with(|| {
            let (now, id, db) = (view.now.clone(), view.id.clone(), app.store.path().to_owned());
            code::work(app, move || now.history(&jarvis_core::store::Store::open(&db)?, &id))
        });
        let Some(points) = code::receive(loading) else { return };
        view.loading = None;
        view.points = Some(plain(points));
        let points = view.list().to_vec();
        view.at = points.len();
        view.steps = (0..=points.len()).map(|_| None).collect();
        let (tx, rx) = channel();
        let (now, wake) = (view.now.clone(), ctx.clone());
        // The newest first, because that is where the owner looks. It ends when the window closes.
        app.sup.spawn_worker(move || {
            for n in (0..=points.len()).rev() {
                let to = points.get(n).map_or(&now.tree, |p| &p.tree);
                let files = plain(now.between(n.checked_sub(1).map(|n| points[n].tree.as_str()), to));
                if tx.send((n, files)).is_err() { break; }
                wake.request_repaint();
            }
        });
        view.counting = Some(rx);
    }
    if let Some(rx) = &view.counting {
        for (n, files) in rx.try_iter() { view.steps[n] = Some(files); }
    }
    if view.against_now && view.at < view.list().len() {
        if view.now_files.as_ref().is_none_or(|n| n.0 != view.at) {
            let (from, to) = view.pair(view.at);
            let now = view.now.clone();
            view.now_files = Some((view.at, None));
            view.comparing = Some(code::work(app, move || now.between(from.as_deref(), &to)));
        }
        if let Some(files) = view.comparing.as_ref().and_then(code::receive) {
            view.comparing = None;
            view.now_files = Some((view.at, Some(plain(files))));
        }
    }
    let Some(Ok(files)) = view.files() else { return };
    let Some(file) = files.iter().find(|f| Some(&f.path) == view.file.as_ref()).or_else(|| lead(files)).cloned() else { return };
    let key: Key = (view.at, view.against_now, file.path.clone());
    if let Some(read) = view.reading.as_ref().and_then(|(_, rx)| code::receive(rx)) {
        let shown = plain(read).map(|read| read.upload(ctx, "time-machine"));
        view.shown = view.reading.take().map(|(key, _)| (key, shown));
    }
    if view.shown.as_ref().is_some_and(|s| s.0 == key) || view.reading.as_ref().is_some_and(|r| r.0 == key) { return; }
    let ((from, to), now) = (view.pair(view.at), view.now.clone());
    view.reading = Some((key, code::work(app, move || read(&now, from.as_deref(), &to, &file))));
}

/// A picture says more than code, so it is shown first. Otherwise the file that changed the most.
fn lead(files: &[FileChange]) -> Option<&FileChange> {
    files.iter().find(|f| is_picture(&f.path) && f.kind != Kind::Deleted).or_else(|| files.iter().max_by_key(|f| f.added + f.removed))
}

pub(crate) fn is_picture(path: &str) -> bool {
    path.to_lowercase().ends_with(".png")
}

pub(crate) fn read(now: &Changes, from: Option<&str>, to: &str, file: &FileChange) -> anyhow::Result<Read> {
    if is_picture(&file.path) {
        let old = from.filter(|_| file.kind != Kind::New).map(|v| (v, file.old.as_ref().unwrap_or(&file.path)));
        let new = Some((to, &file.path)).filter(|_| file.kind != Kind::Deleted);
        let mut all = Vec::new();
        for (name, place) in [("Före", old), ("Efter", new)] {
            let Some((version, path)) = place else { continue };
            // Something that only is called a picture is described as any other file.
            if let Some(image) = now.file_at(version, path)?.and_then(|bytes| picture(&bytes)) { all.push((name, image)); }
        }
        if !all.is_empty() { return Ok(Read::Picture(all)); }
    }
    Ok(Read::Diff(now.compare(from, to, file)?))
}

fn picture(bytes: &[u8]) -> Option<ColorImage> {
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Png);
    // A small file can claim to be enormous.
    let mut limits = image::Limits::default();
    (limits.max_image_width, limits.max_image_height, limits.max_alloc) = (Some(16_000), Some(16_000), Some(400 * 1024 * 1024));
    reader.limits(limits);
    let image = reader.decode().ok()?;
    let image = if image.width().max(image.height()) > PICTURE_EDGE { image.thumbnail(PICTURE_EDGE, PICTURE_EDGE) } else { image }.into_rgba8();
    Some(ColorImage::from_rgba_unmultiplied([image.width() as usize, image.height() as usize], image.as_raw()))
}

pub fn show(app: &mut JarvisApp, ctx: &egui::Context, mut view: Box<View>) -> Option<Dialog> {
    // The files are no longer what the window shows. Read again, and stay on the same stop if it is there.
    if view.problem.as_deref() == Some(CHANGED) {
        if let Some(now) = code::latest(app, &view.id).filter(|now| now.looked() != view.now.looked()) {
            let chosen = view.list().get(view.at).map(|p| p.commit.clone());
            let mut fresh = View::new(&view.id, now);
            fresh.problem = view.problem.take();
            *view = fresh;
            load(app, ctx, &mut view);
            if let Some(n) = chosen.and_then(|c| view.list().iter().position(|p| p.commit == c)) { view.at = n; }
        }
    }
    load(app, ctx, &mut view);
    let words = Words::new(&app.prefs.ui_language);
    let screen = ctx.content_rect().size();
    let (width, height) = ((screen.x - 112.0).clamp(280.0, 1240.0), (screen.y - 420.0).max(90.0));
    let (working, running) = (code::busy(app, &view.id), code::running(app, &view.id));
    keys(ctx, &mut view);
    playing(ctx, &mut view);
    let (mut back, mut closed) = (false, false);
    let (_, outside) = crate::dialogs::modal(ctx, "time-machine", width, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(ICON).size(24.0).color(pal().accent_ink));
            ui.label(heading(tr("Tidsmaskin")));
        });
        ui.add_space(S1);
        let failed = match &view.points { Some(Err(why)) => Some(tr_text(why)), _ => None };
        if view.points.is_none() || failed.is_some() {
            ui.allocate_ui_with_layout(vec2(width, height + TRACK), egui::Layout::centered_and_justified(egui::Direction::TopDown), |ui| match &failed {
                Some(why) => { ui.label(RichText::new(why).size(14.0).color(pal().red)); }
                None => { ui.add(egui::Spinner::new().size(24.0)); }
            });
        } else {
            about(ui, words, &view);
            ui.add_space(S2);
            let (area, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
            body(ui, words, &mut view, area);
            ui.advance_cursor_after_rect(area);
            ui.add_space(S3);
            track(ui, &mut view, width);
        }
        ui.add_space(S2);
        let at_now = view.at == view.list().len();
        if let Some(why) = &view.problem {
            ui.add(egui::Label::new(RichText::new(tr_text(why)).size(14.0).color(pal().red)).wrap());
        } else if !at_now {
            ui.label(small(tr("Bara filerna ändras. Allt som finns nu sparas först, så du kan alltid ångra.")));
        } else {
            ui.label(small(tr("Dra längs linjen för att se hur projektet växte fram.")));
        }
        ui.add_space(S1);
        ui.horizontal(|ui| {
            let (glyph, name) = if view.play.is_some() { (icon::PAUSE, tr("Pausa")) } else { (icon::PLAY, tr("Spela upp")) };
            if ui.add_enabled(!view.list().is_empty(), secondary(&format!("{glyph}  {name}"))).clicked() {
                view.play = if view.play.is_some() { None } else {
                    if at_now { view.go(0); }
                    Some(ui.input(|i| i.time) + PACE)
                };
            }
            ui.add_space(S2);
            if ui.add_enabled(!at_now, egui::Checkbox::new(&mut view.against_now, tr("Jämför med nu"))).changed() { view.file = None; }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if running {
                    ui.add(egui::Spinner::new().size(20.0));
                } else {
                    let missing = if working { words.text("The thread is working. Wait until it is done or stop it first.") } else { tr("Så här ser det ut nu.") };
                    back = primary_when(ui, !working && !at_now && !view.list().is_empty(), tr("Gå tillbaka hit"), missing).clicked();
                }
                closed = ui.add(secondary(words.text("Close"))).clicked();
            });
        });
    });
    if back {
        if let Some(version) = view.list().get(view.at).map(|p| p.commit.clone()) {
            (view.problem, view.play) = (None, None);
            code::start(app, &view.id, Job::Back(Some(view.now.looked()), version));
        }
    }
    (!closed && !outside).then_some(Dialog::Time(view))
}

fn keys(ctx: &egui::Context, view: &mut View) {
    if view.points.is_none() { return; }
    let (left, right) = ctx.input_mut(|i| (i.count_and_consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft), i.count_and_consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight)));
    if left + right > 0 {
        view.play = None;
        view.go((view.at + right).saturating_sub(left));
    }
}

fn playing(ctx: &egui::Context, view: &mut View) {
    let Some(next) = view.play else { return };
    let now = ctx.input(|i| i.time);
    if now >= next {
        view.go(view.at + 1);
        view.play = (view.at < view.list().len()).then_some(now + PACE);
    }
    ctx.request_repaint_after(std::time::Duration::from_secs_f64((next - now).clamp(0.02, PACE)));
}

/// What happened at this stop, in the owner's own words when there are any.
fn name(view: &View) -> String {
    let Some(p) = view.list().get(view.at) else { return tr("Nu").into() };
    match p.kind {
        PointKind::Before => tr("Innan du gick tillbaka").into(),
        _ if !p.title.is_empty() => p.title.clone(),
        PointKind::Turn => tr("Efter ett svar från Anton").into(),
        PointKind::Commit => tr("Sparat i git").into(),
    }
}

fn about(ui: &mut egui::Ui, words: Words, view: &View) {
    let point = view.list().get(view.at);
    ui.add(egui::Label::new(RichText::new(name(view)).font(medium(20.0)).color(pal().ink)).truncate());
    let mut text = egui::text::LayoutJob::default();
    let quiet = egui::TextFormat::simple(egui::FontId::proportional(14.0), pal().ink2);
    if let Some(p) = point {
        let kind = match p.kind { PointKind::Commit => tr("Sparat i git"), PointKind::Turn => tr("Sparat av Anton efter svaret"), PointKind::Before => tr("Sparat av Anton") };
        let start = if p.start { format!("  ·  {}", tr("Här började tråden")) } else { String::new() };
        text.append(&format!("{}  ·  {kind}{start}  ·  ", ago_in(words, p.at)), 0.0, quiet.clone());
    }
    match view.files() {
        Some(Ok(files)) => {
            text.append(&code::count(words, files.len()), 0.0, quiet);
            code::plus_minus(&mut text, files.iter().map(|f| f.added).sum(), files.iter().map(|f| f.removed).sum());
        }
        _ => text.append("…", 0.0, quiet),
    }
    ui.label(text);
}

fn body(ui: &mut egui::Ui, words: Words, view: &mut View, area: Rect) {
    let (list, text) = if area.width() >= 720.0 {
        let x = area.left() + 280.0;
        (Rect::from_min_max(area.min, pos2(x, area.bottom())), Rect::from_min_max(pos2(x + S3, area.top()), area.max))
    } else {
        let y = area.top() + (area.height() * 0.3).max(code::FILE_ROW);
        (Rect::from_min_max(area.min, pos2(area.right(), y)), Rect::from_min_max(pos2(area.left(), y + S2), area.max))
    };
    ui.painter().rect(text, CornerRadius::same(R_SM), pal().page, Stroke::new(1.0, pal().rule), egui::StrokeKind::Inside);
    let say = |ui: &mut egui::Ui, text: &str| {
        ui.painter().text(area.center(), Align2::CENTER_CENTER, text, egui::FontId::proportional(14.0), pal().ink2);
    };
    let files = match view.files() {
        None => return,
        Some(Err(why)) => { let why = tr_text(why); return say(ui, &why) }
        Some(Ok(files)) if files.is_empty() => return say(ui, tr("Inget skiljer.")),
        Some(Ok(files)) => files.clone(),
    };
    let chosen = files.iter().find(|f| Some(&f.path) == view.file.as_ref()).or_else(|| lead(&files)).map(|f| f.path.clone());
    let mut pick = None;
    ui.scope_builder(egui::UiBuilder::new().max_rect(list), |ui| {
        ui.set_clip_rect(list.intersect(ui.clip_rect()));
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().id_salt("time-files").auto_shrink([false, false]).show_rows(ui, code::FILE_ROW, files.len(), |ui, range| {
            for file in &files[range] {
                if code::file_row(ui, words, file, chosen.as_ref() == Some(&file.path)).clicked() { pick = Some(file.path.clone()); }
            }
        });
    });
    if pick.is_some() { view.file = pick; }
    let inner = text.shrink(1.0);
    ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
        ui.set_clip_rect(inner.intersect(ui.clip_rect()));
        // The earlier text stays until the new one is here, so that dragging never flickers.
        let Some(((_, _, path), shown)) = &view.shown else { return };
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::Frame::new().inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(path).font(medium(14.0)).color(pal().ink)).truncate());
        });
        ui.separator();
        let note = match shown {
            Err(why) => tr_text(why),
            Ok(Shown::Picture(all)) => return pictures(ui, all),
            Ok(Shown::Diff(diff)) if diff.lines.is_empty() => words.text("No lines have changed.").into(),
            Ok(Shown::Diff(diff)) => return code::lines(ui, words, path, diff),
        };
        egui::Frame::new().inner_margin(Margin::same(12)).show(ui, |ui| ui.label(RichText::new(note).size(14.0).color(pal().ink2)));
    });
}

pub(crate) fn pictures(ui: &mut egui::Ui, all: &[(&'static str, TextureHandle)]) {
    let area = ui.available_rect_before_wrap().shrink(S3);
    let each = (area.width() - S3 * (all.len() - 1) as f32) / all.len() as f32;
    for (n, (name, texture)) in all.iter().enumerate() {
        let place = Rect::from_min_size(area.min + vec2((each + S3) * n as f32, 0.0), vec2(each, area.height()));
        let room = place.size() - vec2(0.0, 24.0);
        if room.y <= 0.0 { continue; }
        let size = texture.resolution_vec2();
        // A small icon grows a little, so that it can be seen.
        let scale = (room.x / size.x).min(room.y / size.y).min(4.0);
        let rect = Rect::from_center_size(place.min + room / 2.0, size * scale);
        ui.put(rect, egui::Image::new(texture).fit_to_exact_size(rect.size()).corner_radius(CornerRadius::same(6)).alt_text(tr(name)));
        ui.painter().text(pos2(place.center().x, place.bottom()), Align2::CENTER_BOTTOM, tr(name), egui::FontId::proportional(12.0), pal().ink2);
    }
}

/// Where a stop lies along the line.
fn place(line: Rect, n: usize, last: usize) -> f32 {
    egui::lerp(line.left()..=line.right(), if last == 0 { 1.0 } else { n as f32 / last as f32 })
}

fn track(ui: &mut egui::Ui, view: &mut View, width: f32) {
    let (rect, resp) = ui.allocate_exact_size(vec2(width, TRACK), Sense::click_and_drag());
    let last = view.list().len();
    let line = Rect::from_min_max(rect.min + vec2(24.0, 8.0), rect.max - vec2(24.0, 28.0));
    if let Some(at) = resp.interact_pointer_pos().filter(|_| resp.is_pointer_button_down_on() || resp.clicked()) {
        view.play = None;
        view.go((((at.x - line.left()) / line.width()).clamp(0.0, 1.0) * last as f32).round() as usize);
    }
    theme::accessible(ui, &resp, egui::Role::Slider, &format!("{}: {}", tr("Tidslinje"), name(view)), rect, R_MD);
    let p = ui.painter().with_clip_rect(rect.expand(3.0));
    p.rect_filled(rect, CornerRadius::same(R_MD), pal().sunken);
    let middle = line.top() + line.height() * 0.62;
    // Glides between the stops. The number itself never waits for the picture.
    let head = ui.ctx().animate_value_with_time(resp.id.with("head"), place(line, view.at, last), if motion::reduced() { 0.0 } else { motion::BASE });
    p.hline(line.x_range(), middle, Stroke::new(1.0, pal().rule));
    p.hline(line.left()..=head, middle, Stroke::new(2.0, pal().accent));
    let gap = line.width() / last.max(1) as f32;
    let wide = (gap * 0.55).clamp(2.0, 14.0);
    let tall = |n: usize, room: f32| if n == 0 { 0.0 } else { (((n + 1) as f32).ln() / 7.0).clamp(0.08, 1.0) * room };
    let mut said = (rect.left(), String::new());
    for n in 0..=last {
        let x = place(line, n, last);
        let passed = x <= head + 0.5;
        let (added, removed) = match view.steps.get(n) {
            Some(Some(Ok(files))) => (files.iter().map(|f| f.added).sum(), files.iter().map(|f| f.removed).sum()),
            _ => (0, 0),
        };
        let ready = matches!(view.steps.get(n), Some(Some(_)));
        let grow = ui.ctx().animate_bool_with_time(resp.id.with(("bar", n)), ready, if motion::reduced() { 0.0 } else { motion::BASE });
        let shade = |c| if passed { c } else { mix(pal().sunken, c, 0.38) };
        let up = tall(added, middle - line.top()) * grow;
        let down = tall(removed, line.bottom() - middle) * grow;
        let round = CornerRadius::same((wide / 2.0).min(3.0) as u8);
        p.rect_filled(Rect::from_x_y_ranges(x - wide / 2.0..=x + wide / 2.0, middle - up..=middle), round, shade(pal().green));
        p.rect_filled(Rect::from_x_y_ranges(x - wide / 2.0..=x + wide / 2.0, middle..=middle + down), round, shade(pal().red));
        let point = view.list().get(n);
        if gap >= 7.0 || n == last {
            // Filled is saved in Git, a ring is kept by Anton.
            let r = if n == last { 5.0 } else { 3.5 };
            let own = point.is_some_and(|p| p.kind != PointKind::Commit);
            p.circle(pos2(x, middle), r, if own { pal().sunken } else { shade(pal().accent) }, Stroke::new(1.5, shade(pal().accent)));
        }
        // Only the days, and only where there is room.
        let day = point.map_or_else(|| tr("Nu").to_owned(), |p| day(p.at));
        if day != said.1 && (n == last || x - said.0 > 64.0 || n == 0) && (n == last || line.right() - x > 64.0) {
            let align = if n == 0 && last > 0 { Align2::LEFT_BOTTOM } else if n == last { Align2::RIGHT_BOTTOM } else { Align2::CENTER_BOTTOM };
            let at = if n == 0 && last > 0 { x - 8.0 } else if n == last { x + 8.0 } else { x };
            p.text(pos2(at, rect.bottom() - 7.0), align, &day, egui::FontId::proportional(12.0), pal().ink2);
            said = (x, day);
        }
    }
    p.vline(head, rect.top() + 6.0..=rect.bottom() - 26.0, Stroke::new(2.0, pal().accent));
    p.circle(pos2(head, rect.top() + 9.0), 6.0, pal().accent, Stroke::new(2.0, pal().raised));
    let near = resp.hover_pos().map(|at| (((at.x - line.left()) / line.width()).clamp(0.0, 1.0) * last as f32).round() as usize);
    let resp = resp.on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
    if let Some(p) = near.filter(|n| *n != view.at && !resp.dragged()).and_then(|n| view.list().get(n)).filter(|p| !p.title.is_empty()) {
        resp.on_hover_text_at_pointer(p.title.as_str());
    }
}

fn day(at: i64) -> String {
    let time = |t: chrono::DateTime<chrono::Utc>| t.with_timezone(&chrono::Local).date_naive();
    let Some(date) = chrono::DateTime::from_timestamp_millis(at).map(time) else { return String::new() };
    let today = chrono::Local::now().date_naive();
    if date == today { tr("Idag").into() } else if Some(date) == today.pred_opt() { tr("Igår").into() } else { date.format("%Y-%m-%d").to_string() }
}
