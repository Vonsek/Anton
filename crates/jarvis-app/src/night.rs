//! The night and the morning on one page: the queue in the evening, and what came of it in the morning.
//! The sky at the top is the clock. Each job is a star, lit when the job is done.

use crate::app::{JarvisApp, Route, TeamTab};
use crate::language::tr;
use crate::motion;
use crate::theme::{self, *};
use egui::{pos2, vec2, Align, Align2, Color32, CornerRadius, Id, Layout, Painter, Pos2, Rect, RichText, Sense, Stroke};
use egui_phosphor::regular as icon;
use jarvis_core::model::*;
use jarvis_core::night::{self, Job, Plan, State};
use jarvis_core::store::Store;

/// What the page shows, read with the rest of the window's data.
#[derive(Clone, Default)]
pub struct View {
    pub plan: Plan,
    pub spent: f64,
    /// Percent left of a week for each account.
    pub accounts: Vec<(Provider, String, u8)>,
    /// Jobs that are not over.
    pub queue: Vec<Job>,
    /// The latest night with a job, named by its morning.
    pub morning: Option<i64>,
    pub jobs: Vec<Job>,
    /// The owner has opened the page after that night.
    pub seen: bool,
}

const SEEN: &str = "night_seen";

impl View {
    pub fn load(s: &Store) -> anyhow::Result<View> {
        let now = now_ms();
        let morning = night::last_morning(s)?;
        Ok(View {
            plan: Plan::load(s),
            spent: night::spent(s, now)?,
            // Rules that cannot be read are shown on the page for subscriptions.
            accounts: night::accounts(s, now).unwrap_or_default(),
            queue: night::queue(s)?,
            jobs: morning.map(|m| night::of_night(s, m)).transpose()?.unwrap_or_default(),
            seen: morning.is_none_or(|m| s.get_meta(SEEN).and_then(|v| v.parse::<i64>().ok()).is_some_and(|seen| seen >= m)),
            morning,
        })
    }

    /// The night has passed and the owner has not looked at it yet.
    pub fn is_news(&self, now: i64) -> bool {
        !self.seen && !self.jobs.is_empty() && self.morning.is_some_and(|m| now >= m)
    }

    fn count(&self, state: State) -> usize {
        self.jobs.iter().filter(|j| j.state == state).count()
    }

    fn running(&self) -> Option<&Job> {
        self.queue.iter().find(|j| j.state == State::Running)
    }
}

/// What the owner writes on the page.
#[derive(Default)]
pub struct Form {
    text: String,
    project: String,
    /// The slider while it is moved.
    limit: Option<u8>,
    /// Another time of day, for the tests.
    pub clock: Option<i64>,
}

impl Form {
    /// Only queued jobs survive a restart. The selected project stays after queuing.
    pub(crate) fn has_unsent_job(&self) -> bool {
        !self.text.trim().is_empty()
    }
}

/// The line in the list to the left.
pub fn label(app: &JarvisApp) -> String {
    let (view, now) = (&app.snap.night, now_ms());
    if view.is_news(now) {
        return tr("Morgonkoll · {count} jobb").replace("{count}", &view.jobs.len().to_string());
    }
    if view.running().is_some() {
        return tr("Nattskift · arbetar").to_owned();
    }
    match view.queue.len() {
        0 => tr("Natt och morgon").to_owned(),
        n => tr("Nattskift · {count} i kö").replace("{count}", &n.to_string()),
    }
}

/// Nobody should be woken by a job that they left for the night.
pub fn is_quiet(app: &JarvisApp, chat: &str) -> bool {
    let of = |j: &Job| j.thread.as_deref() == Some(chat);
    (night::is_night(now_ms()) || now_ms() < app.snap.night.plan.open_until)
        && (app.snap.night.queue.iter().any(of) || app.snap.night.jobs.iter().any(of))
}

pub fn page(app: &mut JarvisApp, ui: &mut egui::Ui) {
    let now = app.night.clock.unwrap_or_else(now_ms);
    let view = app.snap.night.clone();
    if view.is_news(now) {
        if let Some(morning) = view.morning {
            app.snap.night.seen = true;
            let seen = app.store.set_meta(SEEN, &morning.to_string());
            app.act(seen);
        }
    }
    let evening = view.plan.is_open(now) || theme_hour(now) >= 17.0;
    egui::ScrollArea::vertical().id_salt("night-page").auto_shrink([false, false]).show(ui, |ui| {
        egui::Frame::new().inner_margin(egui::Margin { left: 40, right: 40, top: 24, bottom: 40 }).show(ui, |ui| {
            let width = ui.available_width().min(980.0);
            ui.set_max_width(width);
            sky(app, ui, &view, now);
            ui.add_space(S4);
            if evening {
                queue(app, ui, &view, now);
            }
            if !view.jobs.iter().all(|j| j.state == State::Running) {
                results(app, ui, &view, now);
            }
            if !evening {
                crate::home::needs_you_limited(app, ui, false, Some(5));
                ui.add_space(S4);
                suggestions(app, ui, &view, now);
                queue(app, ui, &view, now);
            }
        });
    });
}

// The sky

fn theme_hour(now: i64) -> f32 {
    use chrono::Timelike;
    chrono::DateTime::from_timestamp_millis(now).map_or(12.0, |t| {
        let t = t.with_timezone(&chrono::Local);
        t.hour() as f32 + t.minute() as f32 / 60.0
    })
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// Hour, then the colours at the top, in the middle and at the horizon.
const HOURS: [(f32, [Color32; 3]); 9] = [
    (0.0, [rgb(0x0A0E24), rgb(0x171D45), rgb(0x322F60)]),
    (4.0, [rgb(0x0D1230), rgb(0x232756), rgb(0x54406F)]),
    (5.5, [rgb(0x1B2650), rgb(0x59487A), rgb(0xC97F67)]),
    (7.0, [rgb(0x33548C), rgb(0xB98797), rgb(0xF5B87F)]),
    (10.0, [rgb(0x4B82B5), rgb(0x9CC4DE), rgb(0xF3E3C6)]),
    (16.0, [rgb(0x4B82B5), rgb(0xA3C3D6), rgb(0xF4DDB6)]),
    (19.0, [rgb(0x34427A), rgb(0x9C6188), rgb(0xEC8D5C)]),
    (21.5, [rgb(0x12183A), rgb(0x322F68), rgb(0x7C4A6D)]),
    (24.0, [rgb(0x0A0E24), rgb(0x171D45), rgb(0x322F60)]),
];

fn colors(hour: f32) -> [Color32; 3] {
    let at = HOURS.iter().rposition(|(h, _)| *h <= hour).unwrap_or(0).min(HOURS.len() - 2);
    let ((from, a), (to, b)) = (HOURS[at], HOURS[at + 1]);
    let t = ((hour - from) / (to - from)).clamp(0.0, 1.0);
    std::array::from_fn(|i| theme::mix(a[i], b[i], t))
}

/// How dark it is, from 0 at day to 1 at night.
fn darkness(hour: f32) -> f32 {
    let lit = if hour < 12.0 { (hour - 4.5) / 2.5 } else { (21.5 - hour) / 2.5 };
    1.0 - lit.clamp(0.0, 1.0)
}

/// A number from 0 to 1 that is always the same for the same place.
fn scatter(n: u32) -> f32 {
    let mut x = n.wrapping_mul(0x9E37_79B9) ^ 0x5F35_6495;
    x ^= x >> 15;
    x = x.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 13;
    (x % 10_000) as f32 / 10_000.0
}

fn gradient(p: &Painter, rect: Rect, [top, middle, bottom]: [Color32; 3]) {
    let mut mesh = egui::Mesh::default();
    let split = rect.top() + rect.height() * 0.58;
    for (y, color) in [(rect.top(), top), (split, middle), (rect.bottom(), bottom)] {
        mesh.colored_vertex(pos2(rect.left(), y), color);
        mesh.colored_vertex(pos2(rect.right(), y), color);
    }
    for row in [0, 2] {
        mesh.add_triangle(row, row + 1, row + 2);
        mesh.add_triangle(row + 1, row + 2, row + 3);
    }
    p.add(mesh);
}

/// Light that fades out around a point.
fn glow(p: &Painter, at: Pos2, radius: f32, color: Color32, strength: f32) {
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(at, theme::alpha(color, strength));
    const N: u32 = 32;
    for i in 0..=N {
        let turn = std::f32::consts::TAU * i as f32 / N as f32;
        mesh.colored_vertex(at + vec2(turn.cos(), turn.sin()) * radius, Color32::TRANSPARENT);
        if i > 0 { mesh.add_triangle(0, i, i + 1); }
    }
    p.add(mesh);
}

/// Where the night is at `share` of its way from the evening to the morning.
fn arc(rect: Rect, share: f32) -> Pos2 {
    let x = rect.left() + rect.width() * (0.07 + 0.86 * share);
    let height = 1.0 - (2.0 * share - 1.0).powi(2);
    pos2(x, rect.bottom() - 74.0 - height * (rect.height() - 142.0))
}

fn hills(p: &Painter, rect: Rect, base: f32, size: f32, phase: f32, color: Color32) {
    const N: u32 = 48;
    let mut mesh = egui::Mesh::default();
    for i in 0..=N {
        let t = i as f32 / N as f32;
        let wave = (t * 7.1 + phase).sin() * 0.5 + (t * 13.7 + phase * 2.3).sin() * 0.25;
        let x = rect.left() + rect.width() * t;
        mesh.colored_vertex(pos2(x, rect.bottom() - base - wave * size), color);
        mesh.colored_vertex(pos2(x, rect.bottom()), color);
        if i > 0 {
            let k = i * 2;
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k - 1, k, k + 1);
        }
    }
    p.add(mesh);
}

/// Hides the corners of what was drawn as a rectangle.
fn round_off(p: &Painter, rect: Rect, radius: f32, page: Color32) {
    for (corner, from) in [(rect.left_top(), 180.0_f32), (rect.right_top(), 270.0), (rect.right_bottom(), 0.0), (rect.left_bottom(), 90.0)] {
        let center = pos2(
            if corner.x == rect.left() { corner.x + radius } else { corner.x - radius },
            if corner.y == rect.top() { corner.y + radius } else { corner.y - radius },
        );
        let out = (corner - center).normalized();
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(corner + out, page);
        const N: u32 = 12;
        for i in 0..=N {
            let turn = (from + 90.0 * i as f32 / N as f32).to_radians();
            mesh.colored_vertex(center + vec2(turn.cos(), turn.sin()) * radius, page);
            if i > 0 { mesh.add_triangle(0, i, i + 1); }
        }
        p.add(mesh);
    }
}

fn headline(app: &JarvisApp, view: &View, now: i64) -> (String, String) {
    let hour = theme_hour(now);
    let name = crate::welcome::user_name(app);
    let hello = |text: &str| if name.is_empty() { text.to_owned() } else { format!("{text}, {name}") };
    let count = |text: &str, n: usize| tr(text).replace("{count}", &n.to_string());
    if let Some(job) = view.running() {
        return (tr("Anton arbetar i natt").to_owned(), jarvis_core::supervisor::one_line(&job.text, 90));
    }
    if (5.0..17.0).contains(&hour) {
        let title = hello(tr(if hour < 10.0 { "God morgon" } else { "Hej" }));
        if view.jobs.is_empty() {
            return (title, tr("Lägg något i kön i kväll, så är det klart när du vaknar.").to_owned());
        }
        let parts: Vec<String> = [("{count} klara", State::Done), ("{count} väntar på dig", State::Asks), ("{count} gick inte", State::Failed), ("{count} fortsätter i natt", State::Paused)]
            .into_iter().map(|(text, state)| (text, view.count(state))).filter(|(_, n)| *n > 0).map(|(text, n)| if n == 1 && text == "{count} klara" { tr("1 klar").to_owned() } else { count(text, n) }).collect();
        return (title, format!("{}: {}", tr("Senaste natten"), parts.join(" · ")));
    }
    let line = match view.queue.len() {
        0 => tr("Vad ska Anton göra medan du sover?").to_owned(),
        1 => tr("1 jobb väntar på natten.").to_owned(),
        n => count("{count} jobb väntar på natten.", n),
    };
    (hello(tr(if hour >= 21.0 || hour < 5.0 { "God natt" } else { "God kväll" })), line)
}

/// The time without seconds.
fn minute(ms: i64) -> String { clock(ms).chars().take(5).collect() }

fn sky(app: &JarvisApp, ui: &mut egui::Ui, view: &View, now: i64) {
    let height = if ui.available_width() < 620.0 { 220.0 } else { 264.0 };
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let hour = theme_hour(now);
    let (dark, shades) = (darkness(hour), colors(hour));
    let (title, line) = headline(app, view, now);
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    gradient(&p, rect, shades);
    let time = ui.input(|i| i.time) as f32;
    let alive = view.running().is_some() && !motion::reduced();
    for n in 0..110 {
        let at = pos2(rect.left() + rect.width() * scatter(n * 3), rect.top() + rect.height() * 0.72 * scatter(n * 3 + 1));
        let size = scatter(n * 3 + 2);
        let twinkle = if alive { 0.75 + 0.25 * (time * (0.6 + size) + n as f32).sin() } else { 1.0 };
        p.circle_filled(at, 0.5 + size * 0.9, theme::alpha(Color32::WHITE, dark * twinkle * (0.18 + 0.5 * size)));
    }
    // The moon keeps the time of the night. By day the sun stands over the other end.
    let since = |t: i64| (t - night::evening_before(night::morning_after(t).unwrap_or(t)).unwrap_or(t)) as f32 / (7.0 * 3_600_000.0);
    let share = since(now);
    if (0.0..=1.0).contains(&share) {
        for n in 0..=28 {
            p.circle_filled(arc(rect, n as f32 / 28.0), 0.8, theme::alpha(Color32::WHITE, 0.22));
        }
        let at = arc(rect, share);
        glow(&p, at, 74.0, rgb(0xE8E4FF), 0.26);
        p.circle_filled(at, 17.0, rgb(0xF6F1E4));
        for (x, y, r) in [(-5.0, -4.0, 3.4), (5.5, 1.0, 2.4), (-1.5, 7.0, 2.0)] {
            p.circle_filled(at + vec2(x, y), r, rgb(0xE0D8C8));
        }
    } else {
        let up = ((hour - 6.0) / 15.0 * std::f32::consts::PI).sin().max(0.0);
        let at = pos2(rect.left() + rect.width() * 0.84, rect.bottom() - 46.0 - up * (rect.height() - 112.0));
        glow(&p, at, 120.0, rgb(0xFFE3B0), 0.55);
        p.circle_filled(at, 21.0, rgb(0xFFF3D6));
    }
    stars(&p, rect, view, now, share, if alive { time } else { 0.0 });
    let far = theme::mix(shades[2], rgb(0x15193A), 0.35 + 0.35 * dark);
    let near = theme::mix(shades[1], rgb(0x0B0E22), 0.55 + 0.35 * dark);
    hills(&p, rect, 40.0, 16.0, 0.4, far);
    hills(&p, rect, 22.0, 13.0, 2.6, near);
    if (0.0..=1.0).contains(&share) {
        for h in [23, 1, 3, 5, 6] {
            let part = ((h + 24 - 23) % 24) as f32 / 7.0;
            p.text(pos2(arc(rect, part).x, rect.bottom() - 12.0), Align2::CENTER_BOTTOM, format!("{h:02}"), medium(12.0), theme::alpha(Color32::WHITE, 0.75));
        }
    }
    let ink = if dark > 0.35 || hour < 8.5 { Color32::WHITE } else { rgb(0x10203A) };
    let room = rect.width() * if (0.0..=1.0).contains(&share) { 0.86 } else { 0.66 };
    for (text, y, font) in [(&title, 20.0, theme::display(32.0)), (&line, 62.0, medium(16.0))] {
        let shown = crate::home::trim_to(&p, text, room, font.clone());
        p.text(rect.left_top() + vec2(26.0, y), Align2::LEFT_TOP, shown, font, ink);
    }
    round_off(&p, rect, R_LG as f32, pal().page);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, format!("{title}. {line}")));
    if alive {
        // Slow light needs few frames.
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(80));
    }
}

/// The night's jobs as stars on a line, in the order they are done.
fn stars(p: &Painter, rect: Rect, view: &View, now: i64, share: f32, time: f32) {
    let tonight = (0.0..=1.0).contains(&share);
    let begun: Vec<&Job> = view.jobs.iter().filter(|j| j.state != State::Running && (!tonight || view.morning.is_some_and(|m| m > now))).collect();
    let mut all: Vec<(&Job, Option<i64>)> = begun.into_iter().map(|j| (j, j.ended)).collect();
    all.extend(view.queue.iter().filter(|j| !(j.state == State::Paused && all.iter().any(|(b, _)| b.id == j.id))).map(|j| (j, None)).collect::<Vec<_>>());
    all.truncate(12);
    if all.is_empty() { return; }
    let n = all.len() as f32;
    let points: Vec<Pos2> = (0..all.len()).map(|i| {
        let t = (i as f32 + 0.5) / n;
        let lift = (scatter(i as u32 + 71) - 0.5) * 34.0;
        pos2(rect.left() + rect.width() * (0.12 + 0.66 * t), rect.top() + rect.height() * 0.56 + lift)
    }).collect();
    for (i, pair) in points.windows(2).enumerate() {
        let lit = all[i + 1].0.state.is_over();
        p.line_segment([pair[0], pair[1]], Stroke::new(1.0, theme::alpha(Color32::WHITE, if lit { 0.6 } else { 0.25 })));
    }
    for ((job, _), at) in all.iter().zip(points) {
        let (color, size) = match job.state {
            State::Done => (rgb(0xFFE9A8), 5.0),
            State::Asks => (rgb(0xFFBE5C), 5.0),
            State::Failed => (rgb(0xFF8A7A), 4.5),
            State::Running => (rgb(0xA9C8FF), 5.5 + 0.8 * (time * 2.2).sin()),
            State::Waiting | State::Paused => (Color32::WHITE, 3.5),
        };
        if matches!(job.state, State::Waiting | State::Paused) {
            p.circle_stroke(at, size, Stroke::new(1.5, theme::alpha(color, 0.85)));
            continue;
        }
        glow(p, at, size * 5.0, color, 0.5);
        // Four rays make it a star and not a dot.
        for (dx, dy) in [(1.0, 0.0), (0.0, 1.0)] {
            let ray = vec2(dx, dy) * size * 2.4;
            p.line_segment([at - ray, at + ray], Stroke::new(1.0, theme::alpha(color, 0.7)));
        }
        p.circle_filled(at, size, color);
    }
}

// The morning

fn look(state: State) -> (&'static str, Color32, &'static str) {
    match state {
        State::Done => (icon::CHECK_CIRCLE, pal().green, "Klart"),
        State::Asks => (icon::QUESTION, pal().ochre, "Väntar på ditt svar"),
        State::Failed => (icon::WARNING_CIRCLE, pal().red, "Blev inte klart"),
        State::Running => (icon::CIRCLE_NOTCH, pal().blue, "Arbetar"),
        State::Paused => (icon::MOON, pal().ink3, "Fortsätter nästa natt"),
        State::Waiting => (icon::CIRCLE, pal().ink3, "Väntar"),
    }
}

fn section(ui: &mut egui::Ui, name: &str) {
    ui.label(RichText::new(name).font(semibold(20.0)).color(pal().ink));
    ui.add_space(S2);
}

fn percent(value: f64) -> String {
    format!("{value:.0} %")
}

fn project_name(app: &JarvisApp, path: &str) -> Option<String> {
    (!path.is_empty()).then(|| app.snap.project_label(path).to_owned())
}

fn results(app: &mut JarvisApp, ui: &mut egui::Ui, view: &View, now: i64) {
    let shown: Vec<&Job> = view.jobs.iter().filter(|j| j.state != State::Running).collect();
    if shown.is_empty() { return; }
    let tonight = view.morning.is_some_and(|m| now < m);
    section(ui, tr(if tonight { "Hittills i natt" } else { "Det här blev gjort i natt" }));
    for (i, job) in shown.into_iter().enumerate() {
        motion::enter(ui, Id::unique(("night-job", &job.id)), i, 8.0, |ui| ui.push_id(&job.id, |ui| result(app, ui, job, now)));
        ui.add_space(S2);
    }
    ui.add_space(S3);
}

fn result(app: &mut JarvisApp, ui: &mut egui::Ui, job: &Job, now: i64) {
    let (glyph, color, state) = look(job.state);
    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::hover());
            ui.painter().circle_filled(r.center(), 18.0, wash(color));
            ui.painter().text(r.center(), Align2::CENTER_CENTER, glyph, egui::FontId::proportional(20.0), color);
            ui.add_space(S2);
            ui.vertical(|ui| {
                ui.label(RichText::new(jarvis_core::supervisor::one_line(&job.text, 110)).font(semibold(16.0)).color(pal().ink));
                if !job.said.is_empty() {
                    ui.label(RichText::new(tr(&job.said)).size(14.0).color(pal().ink2));
                }
                let mut facts = vec![tr(state).to_owned()];
                if let (Some(from), Some(to)) = (job.started, job.ended) {
                    facts.push(format!("{}–{}", minute(from), minute(to)));
                }
                if job.used >= 1.0 {
                    facts.push(tr("{part} av veckan").replace("{part}", &percent(job.used)));
                }
                facts.extend(project_name(app, &job.project));
                ui.add_space(S1);
                ui.horizontal_wrapped(|ui| {
                    ui.label(small(facts.join(" · ")));
                    if let Some(chat) = job.thread.as_ref().filter(|id| app.snap.team(id).is_some()) {
                        if ui.add(ghost(tr("Öppna"))).clicked() {
                            app.layout.tab = TeamTab::Conversation;
                            app.go(Route::Team(chat.clone()));
                        }
                    }
                    if job.state == State::Failed && ui.add(ghost(tr("Försök igen i natt"))).clicked() {
                        let again = night::add(&app.store, &job.text, &job.project, now);
                        if app.act(again).is_some() { app.toast(tr("Jobbet ligger i kön.")); }
                    }
                });
            });
        });
    });
}

/// Work that is already written down and could be next. No model is asked.
fn suggested(app: &JarvisApp, view: &View) -> Vec<(String, String, String)> {
    let mut out: Vec<(i64, String, String, String)> = vec![];
    for t in app.snap.teams.iter().filter(|t| t.team.is_some()) {
        let folder = &t.team().project_path;
        // The one that was started and left, else the first in line.
        let next = t.tasks.iter().filter(|x| matches!(x.status, TaskStatus::Todo | TaskStatus::InProgress))
            .min_by_key(|x| (x.status != TaskStatus::InProgress, x.number));
        let Some(task) = next.filter(|_| t.working() == 0) else { continue };
        let brief = if task.description.trim().is_empty() { task.title.clone() } else { format!("{}\n\n{}", task.title, task.description) };
        let brief: String = brief.chars().take(4000).collect();
        if view.queue.iter().any(|j| j.project == folder.trim() && j.text == brief.trim()) { continue; }
        let used = app.snap.projects.iter().find(|p| p.path == *folder).map_or(0, |p| p.last_used);
        out.push((used, format!("{} · {}", t.chat_name, task.title), brief, folder.clone()));
    }
    out.sort_by_key(|x| std::cmp::Reverse(x.0));
    out.into_iter().take(3).map(|(_, title, brief, folder)| (title, brief, folder)).collect()
}

fn suggestions(app: &mut JarvisApp, ui: &mut egui::Ui, view: &View, now: i64) {
    let all = suggested(app, view);
    if all.is_empty() { return; }
    section(ui, tr("Det här skulle Anton kunna göra i natt"));
    for (title, brief, folder) in all {
        ui.horizontal(|ui| {
            ui.label(RichText::new(icon::SPARKLE).size(16.0).color(pal().accent_ink));
            let button = 150.0;
            ui.scope(|ui| {
                ui.set_width((ui.available_width() - button).max(120.0));
                ui.add(egui::Label::new(RichText::new(title.as_str()).size(14.0).color(pal().ink)).truncate());
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let add = ui.add(secondary(tr("Lägg i kön")));
                add.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{}: {title}", tr("Lägg i kön"))));
                if add.clicked() {
                    let added = night::add(&app.store, &brief, &folder, now);
                    app.act(added);
                }
            });
        });
        ui.add_space(S1);
    }
    ui.add_space(S4);
}

// The evening

fn queue(app: &mut JarvisApp, ui: &mut egui::Ui, view: &View, now: i64) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(tr("Att göra i natt")).font(semibold(20.0)).color(pal().ink));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if view.queue.iter().all(|j| j.state == State::Running) || night::is_night(now) { return; }
            if now < view.plan.open_until {
                if ui.add(secondary(tr("Vänta till klockan 23"))).clicked() {
                    let done = night::wait_for_night(&app.store);
                    app.act(done);
                }
            } else if ui.add(secondary(&format!("{} {}", icon::MOON, tr("God natt, börja nu"))))
                .on_hover_text(tr("Anton börjar direkt i stället för klockan 23, även om datorn nyss användes.")).clicked() {
                let done = night::begin(&app.store, now);
                app.act(done);
                app.sup.signal_work();
            }
        });
    });
    ui.add_space(S1);
    ui.label(small(tr("Anton gör ett jobb i taget mellan 23 och 6, när datorn är ledig. Varje jobb får ett eget samtal. Inget skickas, publiceras eller slås ihop utan ditt ja.")));
    ui.add_space(S3);
    let waiting = view.queue.iter().filter(|j| j.state == State::Waiting).count();
    let mut place = 0;
    for (i, job) in view.queue.iter().enumerate() {
        let at = (job.state == State::Waiting).then_some(place);
        if at.is_some() { place += 1; }
        motion::enter(ui, Id::unique(("night-queue", &job.id)), i, 6.0, |ui| ui.push_id(&job.id, |ui| row(app, ui, job, at, waiting)));
        ui.add_space(S1);
    }
    if !view.queue.is_empty() { ui.add_space(S2); }
    form(app, ui, now);
    ui.add_space(S4);
    limit(app, ui, view, now);
    ui.add_space(S4);
}

fn icon_button(ui: &mut egui::Ui, on: bool, glyph: &str, name: &str) -> bool {
    let button = ui.add_enabled(on, egui::Button::new(RichText::new(glyph).size(16.0).color(pal().ink2)).frame(false).min_size(vec2(32.0, 32.0)));
    theme::accessible(ui, &button, egui::Role::Button, name, button.rect, R_SM);
    button.on_hover_text(name).clicked()
}

fn row(app: &mut JarvisApp, ui: &mut egui::Ui, job: &Job, place: Option<usize>, waiting: usize) {
    let (glyph, color, state) = look(job.state);
    egui::Frame::new().fill(pal().raised).stroke(Stroke::new(1.0, pal().rule)).corner_radius(CornerRadius::same(R_MD))
        .inner_margin(egui::Margin::symmetric(14, 8)).show(ui, |ui| {
        ui.horizontal(|ui| {
            match place {
                Some(n) => ui.add_sized([14.0, 20.0], egui::Label::new(RichText::new(format!("{}", n + 1)).font(semibold(16.0)).color(pal().accent_ink))),
                None => ui.label(RichText::new(glyph).size(16.0).color(color)),
            };
            ui.scope(|ui| {
                ui.set_width((ui.available_width() - 116.0).max(120.0));
                ui.vertical(|ui| {
                    ui.add(egui::Label::new(RichText::new(jarvis_core::supervisor::one_line(&job.text, 200)).size(14.0).color(pal().ink)).truncate())
                        .on_hover_text(&job.text);
                    let mut facts: Vec<String> = place.is_none().then(|| tr(state).to_owned()).into_iter().collect();
                    facts.extend(project_name(app, &job.project));
                    if !facts.is_empty() { ui.label(small(facts.join(" · "))); }
                });
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if job.state == State::Running {
                    if let Some(chat) = &job.thread {
                        if ui.add(ghost(tr("Öppna"))).clicked() { app.go(Route::Team(chat.clone())); }
                    }
                    return;
                }
                let words = crate::language::current();
                if icon_button(ui, true, icon::X, words.text("Remove from queue")) {
                    let done = night::remove(&app.store, &job.id);
                    app.act(done);
                }
                let Some(n) = place else { return };
                if icon_button(ui, n + 1 < waiting, icon::ARROW_DOWN, tr("Gör senare")) {
                    let done = night::shift(&app.store, &job.id, 1);
                    app.act(done);
                }
                if icon_button(ui, n > 0, icon::ARROW_UP, tr("Gör tidigare")) {
                    let done = night::shift(&app.store, &job.id, -1);
                    app.act(done);
                }
            });
        });
    });
}

fn form(app: &mut JarvisApp, ui: &mut egui::Ui, now: i64) {
    let (mut text, mut project) = (std::mem::take(&mut app.night.text), std::mem::take(&mut app.night.project));
    let field = ui.add(egui::TextEdit::multiline(&mut text).id(Id::unique("night-job")).char_limit(4000).desired_rows(3).desired_width(f32::INFINITY)
        .hint_text(tr("Skriv vad Anton ska göra. Ett jobb i taget, och säg hur du vill att det ska bli.")));
    crate::text_menu::attach(field, &mut text);
    ui.add_space(S2);
    ui.horizontal(|ui| {
        let none = tr("Inget projekt");
        let name = project_name(app, &project).unwrap_or_else(|| none.to_owned());
        let picker = egui::ComboBox::from_id_salt("night-project").selected_text(name.as_str()).width(220.0).show_ui(ui, |ui| {
            ui.selectable_value(&mut project, String::new(), none);
            for p in app.snap.projects.iter().take(20) {
                ui.selectable_value(&mut project, p.path.clone(), app.snap.project_label(&p.path)).on_hover_text(&p.path);
            }
        }).response;
        theme::accessible(ui, &picker, egui::Role::ComboBox, &format!("{}: {name}", tr("Projekt")), picker.rect, R_SM);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if primary_when(ui, !text.trim().is_empty(), tr("Lägg i kön"), tr("Skriv först vad Anton ska göra.")).clicked() {
                let added = night::add(&app.store, &text, &project, now);
                if app.act(added).is_some() { text.clear(); }
            }
        });
    });
    (app.night.text, app.night.project) = (text, project);
}

/// How much of a week the night may take, drawn on what is left.
fn limit(app: &mut JarvisApp, ui: &mut egui::Ui, view: &View, now: i64) {
    ui.label(RichText::new(tr("Så mycket får natten ta")).font(semibold(16.0)).color(pal().ink));
    ui.add_space(S1);
    let mut value = app.night.limit.unwrap_or(view.plan.limit);
    ui.horizontal(|ui| {
        ui.spacing_mut().slider_width = (ui.available_width() - 110.0).clamp(120.0, 420.0);
        let slider = ui.add(egui::Slider::new(&mut value, 0..=night::MOST).show_value(false));
        slider.widget_info(|| egui::WidgetInfo::slider(true, value.into(), tr("Så mycket får natten ta")));
        ui.label(RichText::new(format!("{value} %")).font(semibold(20.0)).color(pal().accent_ink));
        if slider.changed() { app.night.limit = Some(value); }
        if app.night.limit.is_some() && !slider.dragged() {
            let saved = Plan { limit: value, ..Plan::load(&app.store) }.save(&app.store);
            if app.act(saved).is_some() { app.snap.night.plan.limit = value; }
            app.night.limit = None;
        }
    });
    let text = if value == 0 { tr("Ingenting startar på natten.").to_owned() } else {
        tr("Högst {part} av en veckas kvot per natt. Där stannar Anton, och resten av kön väntar till nästa natt.").replace("{part}", &percent(value.into()))
    };
    ui.label(small(text));
    if view.spent >= 1.0 && view.plan.is_open(now) {
        ui.label(small(tr("Hittills i natt: {part}").replace("{part}", &percent(view.spent))));
    }
    ui.add_space(S2);
    if view.accounts.is_empty() {
        ui.colored_label(pal().ochre, tr("Anton vet inte hur mycket kvot som finns kvar än, och startar inget förrän det går att mäta."));
    }
    let left = (f64::from(value) - if view.plan.is_open(now) { view.spent } else { 0.0 }).max(0.0) as f32;
    for (provider, name, room) in &view.accounts {
        let who = if name.is_empty() { provider.label().to_owned() } else { format!("{} · {name}", provider.label()) };
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(170.0, 20.0), Sense::hover());
            let shown = crate::home::trim_to(ui.painter(), &who, 166.0, medium(14.0));
            ui.painter().text(r.left_center(), Align2::LEFT_CENTER, shown, medium(14.0), pal().ink2);
            let (bar, resp) = ui.allocate_exact_size(vec2((ui.available_width() - 110.0).clamp(80.0, 420.0), 12.0), Sense::hover());
            let p = ui.painter();
            let part = |pct: f32| bar.left() + bar.width() * (pct / 100.0).clamp(0.0, 1.0);
            p.rect_filled(bar, 6, pal().sunken);
            p.rect_filled(Rect::from_min_max(bar.min, pos2(part(f32::from(*room)), bar.bottom())), 6, theme::mix(pal().sunken, pal().ink3, 0.55));
            // The night takes from the end of what is left.
            let from = (f32::from(*room) - left).max(0.0);
            p.rect_filled(Rect::from_min_max(pos2(part(from), bar.top()), pos2(part(f32::from(*room)), bar.bottom())), 6, pal().accent);
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, format!("{who}: {room} %")));
            ui.label(small(tr("{part} kvar").replace("{part}", &format!("{room} %"))));
        });
        ui.add_space(S1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_approved_update_waits_for_an_unsent_night_job() {
        use crate::services::auto_update;
        use jarvis_core::supervisor::Supervisor;
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let sup = Supervisor::new(dir.path().join("jarvis.db"), dir.path().into(), "fixture".into(), Arc::new(|_| None));
        let mut app = JarvisApp::headless(&ctx, dir.path().into(), sup.clone()).unwrap();
        app.prefs.self_install = true;
        app.release.ready = true;
        // A busy snapshot exercises restart preparation without installing an update.
        app.snap.teams = vec![crate::state::TeamView {
            quick_answering: true,
            team: Some(Team {
                id: "busy".into(), name: "Busy".into(), description: String::new(), project_path: String::new(),
                permission_mode: PermissionMode::Ask, isolate_plugins: false, created_at: 0,
            }),
            ..Default::default()
        }];
        auto_update(&mut app, &ctx);
        assert!(sup.is_draining(), "the approved update should be waiting for the busy team");

        app.night.project = "shop".into();
        app.night.text = "Check the export before morning".into();
        // Unlike a chat draft, this still exists only in the form after typing stops.
        assert!(!app.typing());
        for _ in 0..2 {
            auto_update(&mut app, &ctx);
            assert!(!sup.is_draining(), "a restart would discard the unsent night job");
        }
        assert_eq!(app.night.text, "Check the export before morning");
        assert!(night::queue(&app.store).unwrap().is_empty());

        // The form retains the selected project after clearing a successfully queued job.
        app.night.text.clear();
        auto_update(&mut app, &ctx);
        assert!(sup.is_draining(), "a cleared night job should release the update");
    }

    #[test]
    fn the_sky_is_dark_at_night_and_has_no_jumps() {
        assert_eq!((darkness(0.0), darkness(3.0), darkness(12.0), darkness(23.0)), (1.0, 1.0, 0.0, 1.0));
        let mut last = colors(0.0);
        for step in 1..=24 * 20 {
            let next = colors(step as f32 / 20.0);
            for (a, b) in last.iter().zip(next) {
                let jump = (0..3).map(|i| a.to_array()[i].abs_diff(b.to_array()[i])).max().unwrap();
                assert!(jump <= 12, "a jump at {}", step as f32 / 20.0);
            }
            last = next;
        }
        assert_eq!(last, colors(0.0), "midnight must be the same from both sides");
    }
}
