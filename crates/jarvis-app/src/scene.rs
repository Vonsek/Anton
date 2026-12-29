//! What Anton does, as small moving pictures. A picture is drawn from the kind of step alone.
//! Its lines stand for text and are never the text itself, so nothing private can show in it.
//! With less motion each picture stands still at a moment that still says what it is about.
use crate::motion::{self, ease_in_out, ease_out, ease_out_back};
use crate::theme::{self, alpha, mix, pal};
use egui::{vec2, Align2, Color32, CornerRadius, FontId, Mesh, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2};
use egui_phosphor::regular as icon;
use jarvis_core::model::RunStatus;
use jarvis_core::turn;
use std::f32::consts::{PI, TAU};

/// Every picture fits in a box of this size around its middle, before it is scaled.
pub const BOX: Vec2 = vec2(120.0, 96.0);
/// The moment that stands for the whole picture when nothing may move.
pub const STILL: f32 = 2.2;
/// Long after the start: a mark that draws itself is then complete.
pub const SETTLED: f32 = 60.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scene { Think, Write, Read, Search, Web, Edit, Plan, Test, Build, Git, Run, Send, Wait, Rest, Done, Fault }

/// The colour of thinking and searching. It is no state, so the palette does not have it.
fn violet() -> Color32 {
    if theme::is_dark() { Color32::from_rgb(178, 165, 255) } else { Color32::from_rgb(96, 76, 190) }
}

impl Scene {
    #[cfg(test)]
    pub const ALL: [Scene; 16] = {
        use Scene::*;
        [Think, Write, Read, Search, Web, Edit, Plan, Test, Build, Git, Run, Send, Wait, Rest, Done, Fault]
    };

    /// The name of the same picture on the phone page.
    pub fn id(self) -> &'static str {
        match self {
            Scene::Think => "think", Scene::Write => "write", Scene::Read => "read", Scene::Search => "search",
            Scene::Web => "web", Scene::Edit => "edit", Scene::Plan => "plan", Scene::Test => "test",
            Scene::Build => "build", Scene::Git => "git", Scene::Run => "run", Scene::Send => "send",
            Scene::Wait => "wait", Scene::Rest => "rest", Scene::Done => "done", Scene::Fault => "fault",
        }
    }

    /// By the names in `turn::What::id` and `live::Live::kind`.
    pub fn of(kind: &str) -> Scene {
        match kind {
            "writing" => Scene::Write,
            "read" | "notes" => Scene::Read,
            "search" | "status" => Scene::Search,
            "web" | "page" => Scene::Web,
            "edit" => Scene::Edit,
            "plan" => Scene::Plan,
            "test" => Scene::Test,
            "build" => Scene::Build,
            "git" => Scene::Git,
            "run" | "tool" => Scene::Run,
            "thread" | "team" | "message" | "helper" => Scene::Send,
            "waiting" => Scene::Wait,
            _ => Scene::Think,
        }
    }

    /// By the line the supervisor keeps for an agent: "Ändrar: src/main.rs", or what it says.
    pub fn of_activity(line: &str) -> Scene {
        let (verb, detail) = line.split_once(": ").or_else(|| line.split_once(" → ")).unwrap_or((line, ""));
        match verb {
            "" | "Tänker" | "Startar" | "Startar…" | "Jobbar" | "Jobbar…" => Scene::Think,
            "Läser" | "Läser en uppgift" | "Använder anteckningarna" => Scene::Read,
            "Ändrar" | "Redigerar" => Scene::Edit,
            "Söker" | "Kollar tavlan" | "Kollar teamen" | "Kollar läget" | "Kollar Antons hälsa" => Scene::Search,
            "Söker på webben" => Scene::Web,
            "Skapar uppgift" | "Uppdaterar uppgift" | "Kommenterar" | "Uppdaterar planen" | "Ordnar påminnelser" => Scene::Plan,
            "Skickar meddelande" | "Skickar ett meddelande" | "Skickar till ett team" | "Rapporterar till Anton"
            | "Startar ett team" | "Startar en tråd" => Scene::Send,
            "Arbetar med Git" => Scene::Git,
            "Kör kommando" => Scene::of(turn::command(detail).id()),
            // Another service's own tool name, or the text the agent writes right now.
            _ => match turn::describe(line).0 {
                turn::What::Other if verb.contains(' ') || verb.ends_with(['.', '!', '?', '…']) => Scene::Write,
                what => Scene::of(what.id()),
            },
        }
    }

    /// What an agent looks like in the state it is in.
    pub fn of_agent(status: RunStatus, activity: &str) -> Scene {
        match status {
            RunStatus::NeedsApproval => Scene::Wait,
            RunStatus::Error => Scene::Fault,
            s if s.is_busy() => Scene::of_activity(activity),
            _ => Scene::Rest,
        }
    }

    pub fn tint(self) -> Color32 {
        let c = pal();
        match self {
            Scene::Think | Scene::Search | Scene::Plan => violet(),
            Scene::Read | Scene::Web | Scene::Send => c.blue,
            Scene::Edit | Scene::Write => c.accent_ink,
            Scene::Test | Scene::Run | Scene::Done => c.green,
            Scene::Build | Scene::Git | Scene::Wait => c.ochre,
            Scene::Fault => c.red,
            Scene::Rest => c.ink3,
        }
    }

    /// The sign of a finished step. Thinking has Glöd instead.
    pub fn glyph(self) -> &'static str {
        match self {
            Scene::Think => icon::SPARKLE,
            Scene::Write => icon::CHAT_CIRCLE,
            Scene::Read => icon::FILE_TEXT,
            Scene::Search => icon::MAGNIFYING_GLASS,
            Scene::Web => icon::GLOBE,
            Scene::Edit => icon::PENCIL_SIMPLE,
            Scene::Plan => icon::LIST_CHECKS,
            Scene::Test => icon::FLASK,
            Scene::Build => icon::HAMMER,
            Scene::Git => icon::GIT_BRANCH,
            Scene::Run => icon::TERMINAL_WINDOW,
            Scene::Send => icon::PAPER_PLANE_TILT,
            Scene::Wait => icon::HAND_PALM,
            Scene::Rest => icon::DOTS_THREE,
            Scene::Done => icon::CHECK,
            Scene::Fault => icon::X,
        }
    }

    pub fn moves(self) -> bool {
        !matches!(self, Scene::Rest | Scene::Done | Scene::Fault)
    }
}

/// A picture in a list. `quiet`: nothing has been heard for so long that it must not look like
/// progress. It is then weaker and stands still.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look { pub scene: Scene, pub quiet: bool }

/// The clock for pictures. It starts over every hour, or the steps would grow coarse in a
/// window that stays open for days.
pub fn clock(ctx: &egui::Context) -> f32 {
    (ctx.input(|i| i.time) % 3600.0) as f32
}

/// Draw again soon, for as long as the picture moves. A window behind others needs no more than
/// the 24 frames of its glow.
pub fn stir(ctx: &egui::Context, scene: Scene) {
    if scene.moves() && !motion::reduced() {
        let wait = if ctx.input(|i| i.focused) { 33 } else { 42 };
        ctx.request_repaint_after(std::time::Duration::from_millis(wait));
    }
}

/// A picture in a list. `seed` keeps several of them out of step with each other.
pub fn mini(p: &Painter, at: Pos2, k: f32, Look { scene, quiet }: Look, seed: &str) {
    if !p.clip_rect().intersects(Rect::from_center_size(at, BOX * k)) { return; }
    if quiet {
        let mut p = p.clone();
        p.multiply_opacity(0.5);
        draw(&p, at, k, scene, STILL);
        // Glöd is the same in all places and never stands still. Thinking also takes long.
        if scene == Scene::Think { stir(p.ctx(), scene); }
        return;
    }
    let offset = seed.bytes().fold(0u32, |sum, b| sum.wrapping_mul(31).wrapping_add(u32::from(b))) % 700;
    draw(p, at, k, scene, if scene.moves() { clock(p.ctx()) + offset as f32 / 100.0 } else { SETTLED });
    stir(p.ctx(), scene);
}

/// A soft light behind a picture.
pub fn glow(p: &Painter, at: Pos2, r: f32, color: Color32, strength: f32) {
    const N: u32 = 40;
    let mut mesh = Mesh::default();
    mesh.colored_vertex(at, alpha(color, strength));
    for (part, light) in [(0.5, 0.36), (1.0, 0.0)] {
        for i in 0..N {
            let a = TAU * i as f32 / N as f32;
            mesh.colored_vertex(at + vec2(a.cos(), a.sin()) * r * part, alpha(color, strength * light));
        }
    }
    for i in 0..N {
        let (a, b) = (1 + i, 1 + (i + 1) % N);
        mesh.add_triangle(0, a, b);
        mesh.add_triangle(a, a + N, b + N);
        mesh.add_triangle(a, b + N, b);
    }
    p.add(mesh);
}

/// `t` is the time in seconds since the picture came.
pub fn draw(p: &Painter, at: Pos2, k: f32, scene: Scene, t: f32) {
    let pen = Pen { p: p.clone(), at, k };
    let t = if motion::reduced() { if scene.moves() { STILL } else { SETTLED } } else { t.max(0.0) };
    match scene {
        Scene::Think => crate::horizon::thinking(p, at, 130.0 * k),
        Scene::Write => write(&pen, t),
        Scene::Read => read(&pen, t),
        Scene::Search => search(&pen, t),
        Scene::Web => web(&pen, t),
        Scene::Edit => edit(&pen, t),
        Scene::Plan => plan(&pen, t),
        Scene::Test => test(&pen, t),
        Scene::Build => build(&pen, t),
        Scene::Git => git(&pen, t),
        Scene::Run => run(&pen, t),
        Scene::Send => send(&pen, t),
        Scene::Wait => wait(&pen, t),
        Scene::Rest => rest(&pen),
        Scene::Done => done(&pen, t),
        Scene::Fault => fault(&pen, t),
    }
}

/// Draws in the units of `BOX`, with 0, 0 in the middle.
struct Pen { p: Painter, at: Pos2, k: f32 }

impl Pen {
    fn pt(&self, x: f32, y: f32) -> Pos2 { self.at + vec2(x, y) * self.k }
    fn area(&self, x: f32, y: f32, w: f32, h: f32) -> Rect { Rect::from_min_size(self.pt(x, y), vec2(w, h) * self.k) }
    fn round(&self, r: f32) -> CornerRadius { CornerRadius::same((r * self.k).round() as u8) }
    fn stroke(&self, width: f32, color: Color32) -> Stroke { Stroke::new((width * self.k).max(0.8), color) }

    fn bar(&self, x: f32, y: f32, w: f32, h: f32, r: f32, color: Color32) {
        if w > 0.0 && h > 0.0 { self.p.rect_filled(self.area(x, y, w, h), self.round(r), color); }
    }
    fn edge(&self, x: f32, y: f32, w: f32, h: f32, r: f32, width: f32, color: Color32) {
        self.p.rect_stroke(self.area(x, y, w, h), self.round(r), self.stroke(width, color), StrokeKind::Inside);
    }
    /// A sheet of paper or a window: fill and a quiet edge.
    fn sheet(&self, x: f32, y: f32, w: f32, h: f32, r: f32) {
        self.bar(x, y, w, h, r, mix(pal().sunken, pal().ink, 0.06));
        self.edge(x, y, w, h, r, 1.0, alpha(pal().border, 0.55));
    }
    fn dot(&self, x: f32, y: f32, r: f32, color: Color32) {
        if r > 0.0 { self.p.circle_filled(self.pt(x, y), r * self.k, color); }
    }
    fn arc(&self, x: f32, y: f32, r: f32, width: f32, color: Color32, from: f32, to: f32) {
        let n = ((to - from).abs() * 8.0).ceil().max(2.0) as usize;
        let path = (0..=n).map(|i| {
            let a = from + (to - from) * i as f32 / n as f32;
            self.pt(x + a.cos() * r, y + a.sin() * r)
        }).collect();
        self.p.add(Shape::line(path, self.stroke(width, color)));
    }
    fn ring(&self, x: f32, y: f32, r: f32, width: f32, color: Color32) {
        self.p.circle_stroke(self.pt(x, y), r * self.k, self.stroke(width, color));
    }
    fn line(&self, path: &[(f32, f32)], width: f32, color: Color32) {
        self.p.add(Shape::line(path.iter().map(|p| self.pt(p.0, p.1)).collect(), self.stroke(width, color)));
    }
    /// A thick line with round ends.
    fn mark(&self, path: &[(f32, f32)], width: f32, color: Color32) {
        self.line(path, width, color);
        for (x, y) in path { self.dot(*x, *y, width / 2.0, color); }
    }
    fn icon(&self, x: f32, y: f32, size: f32, glyph: &str, color: Color32) {
        // Whole sizes only: each size is drawn once and then kept for all pictures.
        self.p.text(self.pt(x, y), Align2::CENTER_CENTER, glyph, FontId::proportional((size * self.k).round().max(6.0)), color);
    }
    /// Light that fades from `top` to `bottom`.
    fn fade(&self, x: f32, y: f32, w: f32, h: f32, top: Color32, bottom: Color32) {
        let r = self.area(x, y, w, h);
        let mut mesh = Mesh::default();
        for (at, color) in [(r.left_top(), top), (r.right_top(), top), (r.right_bottom(), bottom), (r.left_bottom(), bottom)] {
            mesh.colored_vertex(at, color);
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        self.p.add(mesh);
    }
    fn inside(&self, x: f32, y: f32, w: f32, h: f32) -> Pen {
        Pen { p: self.p.with_clip_rect(self.area(x, y, w, h).intersect(self.p.clip_rect())), ..*self }
    }
    fn moved(&self, x: f32, y: f32, k: f32) -> Pen { Pen { p: self.p.clone(), at: self.pt(x, y), k: self.k * k } }
    fn faded(&self, a: f32) -> Pen {
        let mut p = self.p.clone();
        p.multiply_opacity(a.clamp(0.0, 1.0));
        Pen { p, ..*self }
    }
}

/// How long the lines of a text are, and how far in they start. Made up, and always the same.
const WIDTHS: [f32; 16] = [0.82, 0.55, 0.7, 0.38, 0.9, 0.62, 0.48, 0.76, 0.3, 0.66, 0.85, 0.5, 0.72, 0.42, 0.6, 0.8];
const INDENT: [f32; 16] = [0.0, 1.0, 2.0, 2.0, 1.0, 0.0, 1.0, 2.0, 1.0, 0.0, 0.0, 1.0, 1.0, 2.0, 1.0, 0.0];

/// How far `t` has come from `from` to `to`, 0 to 1.
fn part(t: f32, from: f32, to: f32) -> f32 { ((t - from) / (to - from)).clamp(0.0, 1.0) }
fn lerp(a: f32, b: f32, t: f32) -> f32 { a + (b - a) * t }

/// A page. A light runs down its lines, and then the next page comes.
fn read(pen: &Pen, t: f32) {
    const CYCLE: f32 = 1.9;
    let (w, h, x, y) = (74.0, 92.0, -37.0, -46.0);
    let (n, u) = ((t / CYCLE) as usize, (t / CYCLE).fract());
    let (turn, scan) = (ease_in_out(part(u, 0.82, 1.0)), lerp(-6.0, h + 4.0, part(u, 0.0, 0.84)));
    let blue = Scene::Read.tint();
    pen.bar(x + 7.0, y - 5.0, w, h, 7.0, alpha(pal().sunken, 0.7));
    pen.sheet(x, y, w, h, 7.0);
    let page = pen.inside(x + 1.0, y + 1.0, w - 2.0, h - 2.0);
    for sheet in 0..2usize {
        for i in 0..8usize {
            let top = y + 12.0 + i as f32 * 10.0 + (sheet as f32 - turn) * h;
            let near = if sheet == 0 { (1.0 - (top - y - scan).abs() / 13.0).clamp(0.0, 1.0) } else { 0.0 };
            let read = sheet == 0 && top - y < scan;
            let (tone, strength) = if read { (0.65, 0.5) } else { (0.0, 0.24) };
            let color = alpha(mix(pal().ink3, blue, near.max(tone)), near.max(strength));
            page.bar(x + 10.0, top - 2.0, (w - 20.0) * WIDTHS[(i + (n + sheet) * 5) % 16], 4.0, 2.0, color);
        }
    }
    if turn < 0.02 {
        page.fade(x, y + scan - 22.0, w, 23.0, alpha(blue, 0.0), alpha(blue, 0.26));
        page.bar(x, y + scan + 1.0, w, 1.4, 0.0, blue);
    }
}

/// A lens that wanders over many small pages. The one under it lights up.
fn search(pen: &Pen, t: f32) {
    let (lx, ly) = ((t * 1.35).sin() * 34.0, (t * 2.2 + 1.0).sin() * 17.0);
    let tint = Scene::Search.tint();
    for i in 0..8usize {
        let (cx, cy) = (-45.0 + (i % 4) as f32 * 30.0, if i < 4 { -23.0 } else { 23.0 });
        let near = (1.25 - (cx - lx).hypot(cy - ly) / 26.0).clamp(0.0, 1.0);
        let page = pen.moved(cx, cy, 1.0 + near * 0.16);
        page.bar(-11.0, -15.0, 22.0, 30.0, 4.0, mix(mix(pal().sunken, pal().ink, 0.05), tint, near * 0.3));
        page.edge(-11.0, -15.0, 22.0, 30.0, 4.0, 1.0, alpha(mix(pal().border, tint, near), 0.4 + near * 0.6));
        for k in 0..4usize {
            page.bar(-7.0, -9.0 + k as f32 * 5.5, 14.0 * WIDTHS[(i * 3 + k) % 16], 2.2, 1.0, alpha(mix(pal().ink3, tint, near), 0.35 + near * 0.65));
        }
    }
    pen.dot(lx, ly, 15.0, alpha(tint, 0.14));
    pen.ring(lx, ly, 15.0, 2.6, pal().ink);
    pen.mark(&[(lx + 11.0, ly + 11.0), (lx + 20.0, ly + 20.0)], 4.0, pal().ink);
}

/// A globe that turns, with something small on its way round it.
fn web(pen: &Pen, t: f32) {
    const R: f32 = 38.0;
    let blue = Scene::Web.tint();
    pen.dot(0.0, 0.0, R, alpha(blue, 0.09));
    for k in 0..4 {
        let a = (t * 0.35 + k as f32 / 4.0).fract() * PI;
        let half = a.cos() * R;
        let side: Vec<_> = (0..=20).map(|i| {
            let v = -PI / 2.0 + PI * i as f32 / 20.0;
            (v.cos() * half, v.sin() * R)
        }).collect();
        pen.line(&side, 1.3, alpha(blue, 0.25 + 0.35 * a.sin()));
    }
    for y in [-18.0f32, 0.0, 18.0] {
        let x = (R * R - y * y).sqrt();
        pen.line(&[(-x, y), (x, y)], 1.2, alpha(blue, 0.32));
    }
    pen.ring(0.0, 0.0, R, 1.8, blue);
    let a = t * 1.7;
    pen.dot(a.cos() * 50.0, a.sin() * 17.0, 3.6, pal().ink);
}

/// Lines of code: some are taken away and new ones are written.
fn edit(pen: &Pen, t: f32) {
    let (w, h, x, y) = (116.0, 92.0, -58.0, -46.0);
    let now = t / 0.52;
    let (n, u, scroll) = (now as usize, now.fract(), (now - 5.2).max(0.0));
    pen.sheet(x, y, w, h, 8.0);
    let page = pen.inside(x + 1.0, y + 1.0, w - 2.0, h - 2.0);
    for i in (scroll as usize).saturating_sub(2)..=n {
        let top = y + 14.0 + (i as f32 - scroll) * 12.0;
        let gone = matches!(i % 7, 2 | 3);
        let color = if gone { pal().red } else { pal().green };
        let grow = if i == n { ease_out(u * 1.15) } else { 1.0 };
        let left = x + 20.0 + INDENT[i % 16] * 9.0;
        let long = (w - 38.0 - INDENT[i % 16] * 9.0) * WIDTHS[i % 16] * grow;
        page.bar(x, top - 6.0, w, 12.0, 0.0, alpha(color, 0.12 * grow));
        page.bar(x + 6.0, top - 0.7, 6.0, 1.4, 0.0, color);
        if !gone { page.bar(x + 8.3, top - 3.0, 1.4, 6.0, 0.0, color); }
        page.bar(left, top - 2.0, long, 4.0, 2.0, alpha(color, if gone { 0.55 } else { 0.95 }));
        if i == n && !gone { page.bar(left + 2.0 + long, top - 5.0, 2.0, 10.0, 1.0, pal().ink); }
    }
}

/// An answer that is being written, line by line.
fn write(pen: &Pen, t: f32) {
    let (w, h, x, y) = (104.0, 78.0, -52.0, -42.0);
    let now = t / 0.7;
    let (n, u, scroll) = (now as usize, now.fract(), (now - 3.9).max(0.0));
    let tint = Scene::Write.tint();
    pen.sheet(x, y, w, h, 14.0);
    pen.mark(&[(x + 20.0, y + h), (x + 20.0, y + h + 8.0), (x + 30.0, y + h)], 1.6, alpha(pal().border, 0.8));
    let page = pen.inside(x + 1.0, y + 6.0, w - 2.0, h - 12.0);
    for i in (scroll as usize).saturating_sub(2)..=n {
        let top = y + 17.0 + (i as f32 - scroll) * 14.0;
        let long = (w - 34.0) * (0.45 + 0.55 * WIDTHS[i % 16]) * if i == n { ease_in_out(u) } else { 1.0 };
        page.bar(x + 14.0, top - 2.5, long, 5.0, 2.5, if i == n { tint } else { alpha(pal().ink2, 0.6) });
        if i == n { page.bar(x + 17.0 + long, top - 6.0, 2.0, 12.0, 1.0, pal().ink); }
    }
}

/// A list where one row after the other is ticked off.
fn plan(pen: &Pen, t: f32) {
    let (w, h, x, y) = (96.0, 88.0, -48.0, -44.0);
    let u = t % 4.4;
    let (tint, away) = (Scene::Plan.tint(), 1.0 - part(u, 4.0, 4.3));
    pen.sheet(x, y, w, h, 9.0);
    for i in 0..4usize {
        let top = y + 16.0 + i as f32 * 18.5;
        let on = part(u, 0.5 + i as f32 * 0.8, 0.85 + i as f32 * 0.8) * away;
        pen.edge(x + 11.0, top - 6.0, 12.0, 12.0, 4.0, 1.4, alpha(pal().border, 0.8));
        if on > 0.0 {
            let tick = pen.moved(x + 17.0, top, ease_out_back(on));
            tick.bar(-6.0, -6.0, 12.0, 12.0, 4.0, tint);
            tick.mark(&[(-3.0, 0.2), (-0.8, 2.4), (3.2, -2.2)], 1.6, pal().raised);
        }
        pen.bar(x + 32.0, top - 2.2, (w - 46.0) * (0.4 + 0.6 * WIDTHS[i * 3]), 4.4, 2.2, alpha(mix(pal().ink2, tint, on), 0.75 - 0.35 * on));
    }
}

/// Many small checks, with a wave of light over them.
fn test(pen: &Pen, t: f32) {
    const S: f32 = 10.0;
    const STEP: f32 = 13.2;
    let green = Scene::Test.tint();
    let dim = mix(pal().sunken, pal().ink, 0.1);
    for row in 0..6 {
        for col in 0..9 {
            let (c, r) = (col as f32, row as f32);
            let wave = (t * 3.4 - c * 0.55 - r * 0.38).sin().max(0.0).powi(2);
            let one = pen.moved((c - 4.0) * STEP, (r - 2.5) * STEP, 0.8 + wave * 0.26);
            one.bar(-S / 2.0, -S / 2.0, S, S, 3.0, mix(dim, green, 0.12 + wave * 0.88));
        }
    }
}

/// Blocks that fall into place and become a wall.
fn build(pen: &Pen, t: f32) {
    let u = t % 3.6;
    let wall = 1.0 - part(u, 3.25, 3.55);
    for i in 0..12 {
        let from = i as f32 * 0.24;
        let f = part(u, from, from + 0.34);
        if f <= 0.0 { continue; }
        // The upper rows have less room to fall.
        let place = 23.0 - (i / 4) as f32 * 21.0;
        let (x, y) = (-51.0 + (i % 4) as f32 * 26.0, place - (1.0 - ease_out(f)) * (place + 48.0).min(46.0));
        let block = pen.faded(wall * (f * 3.0).min(1.0));
        block.bar(x, y, 24.0, 19.0, 4.0, alpha(mix(pal().ochre, pal().accent_ink, (i % 5) as f32 / 5.0), 0.3 + 0.1 * ((i * 7) % 5) as f32));
        block.edge(x, y, 24.0, 19.0, 4.0, 1.0, alpha(pal().ochre, 0.8));
    }
    pen.line(&[(-54.0, 44.0), (54.0, 44.0)], 1.5, alpha(pal().border, 0.6));
}

/// A branch leaves the main line, gets its own steps and comes back.
fn git(pen: &Pen, t: f32) {
    let u = t % 4.0;
    let away = pen.faded(1.0 - part(u, 3.6, 3.95));
    let (main, side) = (pal().ink3, Scene::Git.tint());
    let go = ease_in_out(part(u, 0.2, 2.8));
    away.line(&[(-52.0, 20.0), (52.0, 20.0)], 2.4, alpha(main, 0.5));
    let path = |s: f32| {
        // Out in the first quarter, straight ahead, back in the last.
        let up = ease_in_out(part(s, 0.0, 0.28)) - ease_in_out(part(s, 0.72, 1.0));
        (lerp(-32.0, 34.0, s), 20.0 - 40.0 * up)
    };
    let n = (go * 40.0) as usize;
    if n > 0 {
        let drawn: Vec<_> = (0..=n).map(|i| path(i as f32 / 40.0)).collect();
        away.line(&drawn, 2.4, side);
    }
    for (x, from) in [(-50.0, 0.0), (-32.0, 0.0), (34.0, 2.7)] {
        away.dot(x, 20.0, 5.0 * ease_out_back(part(u, from, from + 0.3)), main);
    }
    for s in [0.36, 0.64] {
        let (x, y) = path(s);
        let on = ease_out_back(part(go, s - 0.02, s + 0.14));
        away.dot(x, y, 6.5 * on, side);
        away.dot(x, y, 2.6 * on, pal().raised);
    }
}

/// A command window: something is typed, and lines come out.
fn run(pen: &Pen, t: f32) {
    let (w, h, x, y) = (112.0, 84.0, -56.0, -42.0);
    let (round, u) = ((t / 3.2) as usize, t % 3.2);
    let tint = Scene::Run.tint();
    pen.sheet(x, y, w, h, 9.0);
    for i in 0..3 { pen.dot(x + 11.0 + i as f32 * 8.0, y + 10.0, 2.3, alpha(pal().border, 0.8)); }
    pen.line(&[(x, y + 19.0), (x + w, y + 19.0)], 1.0, alpha(pal().border, 0.35));
    pen.mark(&[(x + 11.0, y + 28.0), (x + 15.0, y + 32.0), (x + 11.0, y + 36.0)], 1.8, tint);
    let typed = 58.0 * WIDTHS[(round * 4) % 16].max(0.55) * part(u, 0.15, 1.0);
    pen.bar(x + 23.0, y + 29.8, typed, 4.4, 2.2, pal().ink2);
    if u < 1.1 || (t * 2.0) as usize % 2 == 0 { pen.bar(x + 26.0 + typed, y + 26.5, 2.0, 11.0, 1.0, pal().ink); }
    for i in 0..3usize {
        let on = part(u, 1.25 + i as f32 * 0.3, 1.45 + i as f32 * 0.3) * (1.0 - part(u, 3.0, 3.2));
        pen.bar(x + 11.0, y + 44.0 + i as f32 * 12.0, (w - 30.0) * WIDTHS[(round * 3 + i) % 16], 4.4, 2.2, alpha(mix(pal().ink3, tint, 0.4), 0.7 * on));
    }
}

/// A message on its way.
fn send(pen: &Pen, t: f32) {
    let way = |u: f32| (lerp(-48.0, 44.0, u), 18.0 - (u * PI).sin() * 36.0);
    let blue = Scene::Send.tint();
    for i in 0..12 { let (x, y) = way((i as f32 + 0.5) / 12.0); pen.dot(x, y, 1.3, alpha(pal().border, 0.7)); }
    let u = ease_in_out(((t * 0.62) % 1.0 / 0.86).min(1.0));
    for i in 1..8 {
        let (x, y) = way((u - i as f32 * 0.022).max(0.0));
        pen.dot(x, y, 5.0 - i as f32 * 0.55, alpha(blue, 0.32 - i as f32 * 0.04));
    }
    let (x, y) = way(u);
    pen.icon(x, y, 28.0, icon::PAPER_PLANE_TILT, blue);
}

/// A raised hand with calm rings: it is your turn.
fn wait(pen: &Pen, t: f32) {
    let ochre = Scene::Wait.tint();
    if !motion::reduced() {
        for k in 0..2 {
            let u = (t * 0.55 + k as f32 / 2.0).fract();
            pen.ring(0.0, 0.0, 26.0 + u * 20.0, 2.0, alpha(ochre, (1.0 - u) * 0.55));
        }
    }
    pen.dot(0.0, 0.0, 26.0, alpha(ochre, 0.16));
    pen.ring(0.0, 0.0, 26.0, 2.0, ochre);
    pen.icon(0.0, 0.0, 28.0, icon::HAND_PALM, ochre);
}

fn rest(pen: &Pen) {
    pen.ring(0.0, 0.0, 24.0, 2.0, alpha(pal().border, 0.55));
    for x in [-10.0, 0.0, 10.0] { pen.dot(x, 0.0, 3.0, alpha(pal().border, 0.8)); }
}

/// The ring closes, and then the tick is drawn.
fn done(pen: &Pen, t: f32) {
    let green = Scene::Done.tint();
    pen.dot(0.0, 0.0, 30.0 * ease_out_back(t * 2.6), alpha(green, 0.16));
    pen.arc(0.0, 0.0, 30.0, 3.4, green, -PI / 2.0, -PI / 2.0 + TAU * ease_in_out(t * 1.9));
    let (a, b, c) = ((-12.0, 1.0), (-3.0, 10.0), (14.0, -9.0));
    let u = ease_out(part(t, 0.3, 0.62));
    if u <= 0.0 { return; }
    let toward = |a: (f32, f32), b: (f32, f32), u: f32| (lerp(a.0, b.0, u), lerp(a.1, b.1, u));
    if u < 0.4 { pen.mark(&[a, toward(a, b, u / 0.4)], 4.4, green) } else { pen.mark(&[a, b, toward(b, c, (u - 0.4) / 0.6)], 4.4, green) }
}

fn fault(pen: &Pen, t: f32) {
    let (red, on) = (Scene::Fault.tint(), ease_out(t * 3.0));
    pen.dot(0.0, 0.0, 30.0 * on, alpha(red, 0.16));
    pen.ring(0.0, 0.0, 30.0, 3.4, red);
    let r = 9.5 * on;
    pen.mark(&[(-r, -r), (r, r)], 4.4, red);
    pen.mark(&[(-r, r), (r, -r)], 4.4, red);
}

#[cfg(test)]
mod tests;
