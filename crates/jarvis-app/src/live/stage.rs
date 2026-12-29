//! The card under a conversation: a small moving picture of what happens now, the words for it and
//! the latest steps as signs. A click opens it: a large picture and every step in a list.
use super::*;
use crate::motion::{ease_in_out, ease_out, ease_out_back};
use crate::scene::{self, Scene};
use egui::{pos2, Align2, CornerRadius, FontId, Rect, Stroke};

/// The closed card: two lines while somebody works, one when it is done.
const WORK_H: f32 = 52.0;
const DONE_H: f32 = 40.0;
const TRACK_H: f32 = 52.0;
const SLOT: f32 = 44.0;
/// A picture stays this long at least, or a row of quick steps would flicker.
const DWELL: f64 = 0.9;
/// One picture leaves and the next one comes, in seconds.
const SWAP: f32 = 0.5;

/// What the card shows. It lags a little behind the log.
#[derive(Clone)]
struct Shown {
    live: Live,
    scene: Scene,
    /// When this picture came, and when its words did.
    since: f64,
    read: f64,
    /// The picture before this one, and when that came.
    left: Option<(Scene, f64)>,
    ended: Option<f64>,
    /// When it was last on the screen. After a while on another page the card starts afresh.
    frame: u64,
}

impl Shown {
    fn title(&self, words: Words) -> String {
        if self.live.kind == "writing" { words.text("Writing…").to_owned() } else { self.live.short(words) }
    }
}

/// Steps of the same kind in a row are one sign. `key` is when the first of them came, and its
/// number among those that came at the same time.
struct Group { scene: Scene, key: (i64, usize), failed: bool }

fn groups(steps: &[Step]) -> Vec<Group> {
    let mut out: Vec<Group> = Vec::new();
    for step in steps {
        let scene = Scene::of(step.what.id());
        match out.last_mut() {
            Some(last) if last.scene == scene => last.failed = step.failed,
            last => {
                let same = last.filter(|last| last.key.0 == step.at).map_or(0, |last| last.key.1 + 1);
                out.push(Group { scene, key: (step.at, same), failed: step.failed });
            }
        }
    }
    out
}

fn lerp(a: f32, b: f32, t: f32) -> f32 { a + (b - a) * t }

impl Under {
    /// The picture and the words that belong together right now.
    fn keep(&self, ui: &egui::Ui, id: Id, now: f64) -> Option<Shown> {
        let frame = ui.ctx().cumulative_frame_nr();
        let old = ui.data(|d| d.get_temp::<Shown>(id)).filter(|s| frame.saturating_sub(s.frame) <= 1);
        let mut next = match (&self.live, old) {
            (Some(live), Some(mut s)) if s.ended.is_none() => {
                let wait = if matches!(live.kind, "waiting" | "writing") { 0.0 } else { DWELL - (now - s.read) };
                if s.live.kind == live.kind && s.live.object == live.object {
                    s.live = live.clone();
                } else if wait > 0.0 {
                    ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(wait));
                } else {
                    let scene = Scene::of(live.kind);
                    if scene != s.scene { (s.left, s.scene, s.since) = (Some((s.scene, s.since)), scene, now); }
                    (s.live, s.read) = (live.clone(), now);
                }
                s
            }
            (Some(live), _) => Shown { live: live.clone(), scene: Scene::of(live.kind), since: now, read: now, left: None, ended: None, frame },
            (None, Some(mut s)) => { s.ended.get_or_insert(now); s }
            (None, None) => return None,
        };
        next.frame = frame;
        ui.data_mut(|d| d.insert_temp(id, next.clone()));
        Some(next)
    }

    pub fn show(&self, ui: &mut egui::Ui, words: Words, name: &str, key: &str) {
        let id = Id::unique(("turn-steps", key));
        let steps = self.turn.as_ref().map_or(&[][..], |t| t.steps.as_slice());
        let hidden = self.turn.as_ref().map_or(0, |t| t.count - steps.len());
        let groups = groups(steps);
        let now = ui.input(|i| i.time);
        let shown = self.keep(ui, id.with("shown"), now);
        let (width, view) = (ui.available_width(), ui.clip_rect().height());
        let ctx = ui.ctx().clone();
        let glide = |name: &str, on: bool, time: f32| if motion::reduced() { f32::from(on) } else {
            ease_in_out(ctx.animate_bool_with_time(id.with(name), on, time))
        };
        let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
        // The large picture is for the one who asks for it, and never in the way of an answer.
        // It can only be closed where there are steps, so it does not open before them.
        let big = glide("big", open && !steps.is_empty() && view >= 250.0 && self.live.as_ref().is_some_and(|l| l.kind != "writing"), 0.32);
        let track = glide("track", !groups.is_empty(), motion::BASE);
        let list = if steps.is_empty() { 0.0 } else { glide("list", open, motion::BASE) };
        let roomy = width >= 460.0 && view >= 430.0;
        let scene_h = if roomy { 168.0 } else { 108.0 };
        let rows = steps.len() + usize::from(hidden > 0);
        let list_h = rows as f32 * STEP_H + S3;

        ui.add_space(S2);
        let row_h = lerp(DONE_H, WORK_H, glide("work", self.live.is_some(), motion::BASE));
        let head_h = lerp(row_h, scene_h + TRACK_H * track, big);
        let (card, _) = ui.allocate_exact_size(vec2(width, head_h + list_h * list), Sense::hover());
        let head = Rect::from_min_size(card.min, vec2(width, head_h));
        let (text, time) = self.text(words, name);
        let said = ui.interact(head, id.with("said"), Sense::hover());
        theme::accessible(ui, &said, egui::Role::Label, &text, head, R_MD);
        let mut over = 0.0;
        if !steps.is_empty() {
            // The whole card folds the steps out and in. An own ID, so a click counts even when
            // the text changes between press and release.
            let label = words.text(if open { "Hide steps" } else { "Show steps" });
            let button = ui.interact(head, id.with("toggle"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            theme::accessible(ui, &button, egui::Role::Button, label, head, R_MD);
            over = motion::hover(ui.ctx(), button.id, button.hovered());
            if button.on_hover_text(label).clicked() {
                open = !open;
                ui.data_mut(|d| d.insert_temp(id, open));
            }
        }

        let p = ui.painter().with_clip_rect(card.intersect(ui.clip_rect()));
        p.rect_filled(card, CornerRadius::same(R_MD), theme::mix(pal().raised, pal().sunken, 0.6 * over));
        // A picture that moves must not look like progress when nothing has been heard for a while.
        let quiet = self.live.as_ref().is_some_and(|l| l.quiet(self.now));
        let light = 1.0 - 0.5 * glide("quiet", quiet, 0.5);
        if let Some(shown) = shown.as_ref().filter(|_| big > 0.0) {
            let mut inner = p.clone();
            inner.multiply_opacity(big);
            let stage = Stage { id, head, scene_h, roomy, name, now, track, light, quiet, live: self.live.is_some(), cut: hidden > 0 };
            stage.draw(ui, &inner, words, shown, &groups, &time);
        }
        if big < 1.0 {
            let mut inner = p.clone();
            inner.multiply_opacity(1.0 - big);
            let row = Row { id, place: Rect::from_min_size(head.min, vec2(width, row_h)), groups: &groups, now, light, quiet, cut: hidden > 0 };
            match shown.as_ref().filter(|_| self.live.is_some()) {
                Some(shown) => row.work(ui, &inner, words, name, shown, &time),
                None => row.done(ui, &inner, &text, self.end, shown.as_ref().and_then(|s| s.ended).map_or(scene::SETTLED, |at| (now - at) as f32)),
            }
        }
        if !steps.is_empty() {
            let at = pos2(head.right() - S4, head.bottom() - lerp(row_h, TRACK_H, big) / 2.0);
            let caret = if open { egui_phosphor::regular::CARET_UP } else { egui_phosphor::regular::CARET_DOWN };
            p.text(at, Align2::CENTER_CENTER, caret, FontId::proportional(14.0), theme::mix(pal().ink3, pal().ink, over));
        }
        if list > 0.0 { self.list(ui, Rect::from_min_max(head.left_bottom(), card.max), list_h, steps, hidden, words); }
    }

    fn list(&self, ui: &mut egui::Ui, place: Rect, height: f32, steps: &[Step], hidden: usize, words: Words) {
        let full = Rect::from_min_size(place.min + vec2(S3, 0.0), vec2(place.width() - 2.0 * S3, height));
        let mut list = ui.new_child(egui::UiBuilder::new().max_rect(full).layout(egui::Layout::top_down(egui::Align::Min)));
        list.set_clip_rect(place.intersect(ui.clip_rect()));
        list.spacing_mut().item_spacing = vec2(10.0, 0.0);
        let mut row = |time: String, sign: Option<(Scene, bool)>, text: String| {
            list.allocate_ui_with_layout(vec2(full.width(), STEP_H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_min_height(STEP_H);
                ui.label(RichText::new(time).monospace().size(12.0).color(pal().ink3));
                if let Some((scene, failed)) = sign {
                    let (at, _) = ui.allocate_exact_size(vec2(16.0, STEP_H), Sense::hover());
                    let (glyph, color) = if failed { (Scene::Fault.glyph(), pal().red) } else { (scene.glyph(), scene.tint()) };
                    ui.painter().text(at.center(), Align2::CENTER_CENTER, glyph, FontId::proportional(14.0), color);
                }
                ui.add(egui::Label::new(RichText::new(text).size(14.0).color(pal().ink2)).truncate());
            });
        };
        if hidden > 0 { row("…".into(), None, words.text("{count} more").replace("{count}", &hidden.to_string())); }
        for step in steps {
            // The minute is enough. Seconds make the list restless.
            let mut time = theme::clock(step.at);
            time.truncate(5);
            row(time, Some((Scene::of(step.what.id()), step.failed)), step_text(words, step));
        }
    }
}

/// Which step it is and for how long the work has gone on.
fn facts(ui: &mut egui::Ui, p: &egui::Painter, place: Rect, words: Words, steps: usize, time: &str, size: f32) {
    let mut line = ui.new_child(egui::UiBuilder::new().max_rect(place).layout(egui::Layout::left_to_right(egui::Align::Center)));
    line.set_clip_rect(p.clip_rect());
    line.set_opacity(p.opacity());
    line.spacing_mut().item_spacing.x = 10.0;
    let mut quiet = |text: String| { line.add(egui::Label::new(RichText::new(text).size(size).color(pal().ink3)).truncate().selectable(false)); };
    if steps > 0 { quiet(words.text("Step {count}").replace("{count}", &steps.to_string())); }
    if !time.is_empty() { quiet(time.to_owned()); }
}

/// The closed card.
struct Row<'a> { id: Id, place: Rect, groups: &'a [Group], now: f64, light: f32, quiet: bool, cut: bool }

impl Row<'_> {
    fn work(&self, ui: &mut egui::Ui, p: &egui::Painter, words: Words, name: &str, shown: &Shown, time: &str) {
        let (r, still) = (self.place, motion::reduced());
        let at = pos2(r.left() + 38.0, r.center().y);
        let age = (self.now - shown.since) as f32;
        let swap = if still { 1.0 } else { (age / SWAP).min(1.0) };
        let faded = |a: f32| { let mut p = p.clone(); p.multiply_opacity(a.clamp(0.0, 1.0)); p };
        let tint = shown.left.map_or(shown.scene.tint(), |(old, _)| theme::mix(old.tint(), shown.scene.tint(), ease_out(swap)));
        scene::glow(p, at, 72.0, tint, self.light * if theme::is_dark() { 0.17 } else { 0.10 });
        // The old picture leaves upwards and the new one comes from below.
        if let Some((old, came)) = shown.left.filter(|_| swap < 1.0) {
            scene::draw(&faded(1.0 - 1.6 * swap), at - vec2(0.0, 12.0 * ease_in_out(swap)), 0.42, old, (self.now - came) as f32);
            ui.ctx().request_repaint();
        }
        let come = if shown.left.is_none() { 1.0 } else { ease_out(swap) };
        let age = if self.quiet { scene::STILL } else { age };
        scene::draw(&faded(come * self.light), at + vec2(0.0, 12.0 * (1.0 - come)), 0.42 * lerp(0.86, 1.0, come), shown.scene, age);
        if !self.quiet || shown.scene == Scene::Think { scene::stir(ui.ctx(), shown.scene); }

        let end = self.signs(ui, p, Some(shown.scene), scene::SETTLED);
        let left = r.left() + 76.0;
        let title = if name == jarvis_core::assistant::NAME { shown.title(words) } else { shown.live.sentence(words, name) };
        let come = ease_out(motion::appear_with(ui.ctx(), self.id.with(("line", &title)), 0.0, 0.26));
        let rise = if still { 0.0 } else { ((1.0 - come) * 6.0).round() };
        let title = crate::home::trim_to(p, &title, end - left, semibold(14.0));
        // Before the first step there may be nothing to say below it.
        let up = if shown.live.steps == 0 && time.is_empty() { 0.0 } else { 9.0 };
        faded(come).text(pos2(left, r.center().y - up + rise), Align2::LEFT_CENTER, title, semibold(14.0), pal().ink);
        facts(ui, p, Rect::from_min_size(pos2(left, r.center().y + 1.0), vec2(end - left, 18.0)), words, shown.live.steps, time, 12.0);
    }

    /// How much work it took.
    fn done(&self, ui: &egui::Ui, p: &egui::Painter, text: &str, end: Scene, age: f32) {
        let r = self.place;
        scene::draw(p, pos2(r.left() + 24.0, r.center().y), 0.3, end, age);
        if age < 1.0 && !motion::reduced() { ui.ctx().request_repaint(); }
        let (left, end) = (r.left() + 46.0, self.signs(ui, p, None, age));
        let text = crate::home::trim_to(p, text, end - left, FontId::proportional(14.0));
        p.text(pos2(left, r.center().y), Align2::LEFT_CENTER, text, FontId::proportional(14.0), pal().ink2);
    }

    /// The latest steps on top of each other, the newest in front. Gives where they begin.
    fn signs(&self, ui: &egui::Ui, p: &egui::Painter, working: Option<Scene>, age: f32) -> f32 {
        const STEP: f32 = 19.0;
        let (r, still) = (self.place, motion::reduced());
        let end = r.right() - S4 - 22.0;
        let fit = (((r.width() - 380.0) / STEP).max(0.0) as usize).min(7);
        let first = self.groups.len().saturating_sub(fit);
        for (i, g) in self.groups.iter().enumerate().skip(first) {
            let x = end - (self.groups.len() - i) as f32 * STEP + 8.0;
            let x = x + motion::settle(ui.ctx(), self.id.with(("small", g.key)), self.groups.len() - i, x);
            // The oldest sign loses its first steps all the time and is never new.
            let pop = if still || i == first && (first > 0 || self.cut) { 1.0 } else if working.is_none() { ease_out_back((age - (i - first) as f32 * 0.05) / 0.35) } else {
                ease_out_back(motion::appear_with(ui.ctx(), self.id.with(("small-new", g.key)), 0.0, 0.36))
            };
            let (at, tint) = (pos2(x, r.center().y), if g.failed { pal().red } else { g.scene.tint() });
            p.circle_filled(at, 13.0 * pop, pal().raised);
            p.circle_filled(at, 11.5 * pop, theme::mix(pal().raised, tint, 0.2));
            if pop > 0.6 { p.text(at, Align2::CENTER_CENTER, g.scene.glyph(), FontId::proportional(12.0), tint); }
            if g.failed { p.circle_stroke(at, 11.5 * pop, Stroke::new(1.0, tint)); }
            if !still && !self.quiet && i + 1 == self.groups.len() && working == Some(g.scene) { turning(p, at, 13.0, scene::clock(ui.ctx()), tint); }
        }
        if first < self.groups.len() { end - (self.groups.len() - first) as f32 * STEP - S3 } else { end }
    }
}

/// The part of a ring that goes round the step that is being done.
fn turning(p: &egui::Painter, at: egui::Pos2, r: f32, t: f32, tint: egui::Color32) {
    let arc = (0..=20).map(|n| {
        let a = t * 3.0 + 1.9 * n as f32 / 20.0;
        at + vec2(a.cos(), a.sin()) * r
    }).collect();
    p.add(egui::Shape::line(arc, Stroke::new(2.0, tint)));
}

struct Stage<'a> {
    id: Id,
    head: Rect,
    scene_h: f32,
    roomy: bool,
    name: &'a str,
    now: f64,
    /// How far the row of steps has folded out.
    track: f32,
    /// Weaker when nothing new has come for a while.
    light: f32,
    quiet: bool,
    live: bool,
    /// There are older steps than those in the row.
    cut: bool,
}

impl Stage<'_> {
    fn draw(&self, ui: &mut egui::Ui, p: &egui::Painter, words: Words, shown: &Shown, groups: &[Group], time: &str) {
        let still = motion::reduced();
        let top = Rect::from_min_size(self.head.min, vec2(self.head.width(), self.scene_h));
        let k = if self.roomy { 1.4 } else { 0.92 };
        let mid = pos2(top.left() + top.width() * if self.roomy { 0.27 } else { 0.24 }, top.center().y);
        let age = (self.now - shown.since) as f32;
        let swap = if still { 1.0 } else { (age / SWAP).min(1.0) };
        let faded = |a: f32| { let mut p = p.clone(); p.multiply_opacity(a.clamp(0.0, 1.0)); p };

        let tint = shown.scene.tint();
        let tint = shown.left.map_or(tint, |(old, _)| theme::mix(old.tint(), tint, ease_out(swap)));
        scene::glow(p, mid, self.scene_h * 1.1, tint, self.light * if theme::is_dark() { 0.17 } else { 0.10 });

        // The latest steps that fit. Older ones move out to the left.
        let fit = (((top.width() - 2.0 * S4 - 40.0) / SLOT) as usize).max(1);
        let first = groups.len().saturating_sub(fit);
        let slot = |i: usize| pos2(top.left() + S4 + S2 + (i - first) as f32 * SLOT, top.bottom() + TRACK_H / 2.0);

        if let Some((old, came)) = shown.left.filter(|_| swap < 1.0) {
            // What is finished flies down to its sign in the row.
            let e = ease_in_out(swap);
            let place = groups.iter().rposition(|g| g.scene == old).filter(|i| *i >= first);
            let (at, size, seen) = match place {
                Some(i) => (mid + (slot(i) - mid) * e, lerp(k, 0.2, e), 1.0 - e.powi(3)),
                None => (mid, lerp(k, k * 0.9, e), 1.0 - e),
            };
            scene::draw(&faded(seen), at, size, old, (self.now - came) as f32);
            ui.ctx().request_repaint();
        }
        let come = if shown.left.is_none() { 1.0 } else { ease_out(swap) };
        let age = if self.quiet { scene::STILL } else { age };
        scene::draw(&faded(come * self.light), mid + vec2((1.0 - come) * 40.0, 0.0), k * lerp(0.86, 1.0, come), shown.scene, age);
        if !self.quiet || shown.scene == Scene::Think { scene::stir(ui.ctx(), shown.scene); }

        self.words(ui, p, words, shown, top, time);
        if self.track > 0.0 { self.steps(ui, &faded(self.track), shown, groups, first, slot); }
    }

    fn words(&self, ui: &mut egui::Ui, p: &egui::Painter, words: Words, shown: &Shown, top: Rect, time: &str) {
        let left = top.left() + top.width() * if self.roomy { 0.5 } else { 0.44 };
        let room = top.right() - S3 - left;
        let title = shown.title(words);
        let come = ease_out(motion::appear_with(ui.ctx(), self.id.with(("title", &title)), 0.0, 0.26));
        let mut job = egui::text::LayoutJob::simple(title, semibold(if self.roomy { 20.0 } else { 16.0 }), pal().ink, room);
        job.wrap.max_rows = 2;
        job.wrap.break_anywhere = false;
        let title = p.layout_job(job);
        let who = (self.name != jarvis_core::assistant::NAME).then_some(self.name);
        let above = if who.is_some() { 20.0 } else { 0.0 };
        let mut y = (top.center().y - (above + title.size().y + 28.0) / 2.0).round();
        if let Some(who) = who { p.text(pos2(left, y), Align2::LEFT_TOP, who, medium(12.0), pal().ink3); }
        y += above;
        let below = y + title.size().y + S2;
        let rise = if motion::reduced() { 0.0 } else { ((1.0 - come) * 8.0).round() };
        let mut fresh = p.clone();
        fresh.multiply_opacity(come);
        fresh.galley(pos2(left, y + rise), title, pal().ink);

        facts(ui, p, Rect::from_min_size(pos2(left, below), vec2(room, 20.0)), words, shown.live.steps, time, 14.0);
    }

    fn steps(&self, ui: &egui::Ui, p: &egui::Painter, shown: &Shown, groups: &[Group], first: usize, slot: impl Fn(usize) -> egui::Pos2) {
        let Some(last) = groups.len().checked_sub(1) else { return };
        let still = motion::reduced();
        p.hline(self.head.x_range(), self.head.top() + self.scene_h, Stroke::new(1.0, pal().rule));
        p.line_segment([slot(first), slot(last)], Stroke::new(2.0, theme::alpha(pal().border, 0.5)));
        for (i, g) in groups.iter().enumerate().skip(first) {
            let x = (i - first) as f32 * SLOT;
            let at = slot(i) + vec2(motion::settle(ui.ctx(), self.id.with(("slot", g.key)), i - first, x), 0.0);
            // The oldest sign loses its first steps all the time and is never new.
            let pop = if still || self.cut && i == first { 1.0 } else {
                ease_out_back(motion::appear_with(ui.ctx(), self.id.with(("sign", g.key)), 0.0, 0.36))
            };
            let tint = g.scene.tint();
            let on = self.live && i == last && g.scene == shown.scene;
            p.circle_filled(at, 18.0 * pop, pal().raised);
            p.circle_filled(at, 15.0 * pop, theme::mix(pal().raised, tint, if on { 0.26 } else { 0.15 }));
            if pop > 0.4 { p.text(at, Align2::CENTER_CENTER, g.scene.glyph(), FontId::proportional((16.0 * pop).round()), tint); }
            if g.failed {
                p.circle_filled(at + vec2(11.0, 11.0), 6.0, pal().raised);
                p.circle_filled(at + vec2(11.0, 11.0), 4.0, pal().red);
            }
            if on && !still && !self.quiet { turning(p, at, 18.5, scene::clock(ui.ctx()), tint); }
        }
    }
}
