//! The team map: how work flows from the lead through the agents to what is done. Each agent is
//! a card with a picture of what it does. A task is a small tag at the one who has it, and it
//! travels along the lines when it changes hands. Everything is drawn from the board and the log.

use crate::language::Words;
use crate::motion::{self, ease_in_out, ease_out_back};
use crate::scene::{self, Scene};
use crate::state::TeamView;
use crate::theme::{self, *};
use egui::{pos2, vec2, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Shape, Stroke, StrokeKind};
use egui_phosphor::regular as icon;
use jarvis_core::model::*;
use std::collections::HashMap;
use std::f32::consts::{PI, TAU};

const TRAVEL_MS: f32 = 1400.0;
const LINGER_MS: f32 = 2600.0;
/// A task on its way from one card to the next, in seconds.
const MOVE_S: f64 = 1.5;
/// The owner's disc and the space down to the lead's card.
const USER_R: f32 = 18.0;
const USER_GAP: f32 = 22.0;
/// The place of everything that is done. No member can have this name.
const PILE: &str = "\u{0}done";

pub enum GraphAction {
    Select(String),
    OpenChat(String),
}

/// How a card looks. The largest kind that gives everybody a place is used.
#[derive(Clone, Copy, Debug)]
struct Kind {
    size: egui::Vec2,
    gap: egui::Vec2,
    /// The size of the picture. It is above the text, or beside it on a low card.
    picture: f32,
    above: bool,
    lines: usize,
    pile: f32,
}

const KINDS: [Kind; 7] = [
    Kind { size: vec2(184.0, 148.0), gap: vec2(56.0, 44.0), picture: 0.74, above: true, lines: 2, pile: 104.0 },
    Kind { size: vec2(160.0, 122.0), gap: vec2(44.0, 38.0), picture: 0.54, above: true, lines: 2, pile: 96.0 },
    Kind { size: vec2(148.0, 102.0), gap: vec2(36.0, 22.0), picture: 0.38, above: true, lines: 2, pile: 84.0 },
    Kind { size: vec2(184.0, 54.0), gap: vec2(40.0, 30.0), picture: 0.35, above: false, lines: 2, pile: 88.0 },
    Kind { size: vec2(150.0, 50.0), gap: vec2(34.0, 26.0), picture: 0.32, above: false, lines: 2, pile: 80.0 },
    Kind { size: vec2(132.0, 38.0), gap: vec2(28.0, 26.0), picture: 0.25, above: false, lines: 1, pile: 76.0 },
    Kind { size: vec2(96.0, 32.0), gap: vec2(22.0, 22.0), picture: 0.18, above: false, lines: 1, pile: 64.0 },
];

struct Map {
    kind: Kind,
    /// From the sizes in `Kind` to the screen.
    k: f32,
    user: Pos2,
    lead: Option<(String, Rect)>,
    agents: HashMap<String, Rect>,
    reviewer: Option<(String, Rect)>,
    pile: Rect,
    /// The box around all agents.
    grid: Rect,
}

/// Who looks at the work of the others before it counts as done.
fn reviewer(tv: &TeamView) -> Option<&str> {
    tv.members.iter().find(|m| !m.is_lead && matches!(m.name.to_lowercase().as_str(), "reviewer" | "granskare")).map(|m| m.name.as_str())
}

/// Everybody's place: the lead, the agents in even columns, the reviewer and what is done.
fn placed(rect: Rect, lead: Option<&str>, agents: &[&str], reviewer: Option<&str>, zoom: f32, pan: egui::Vec2) -> Map {
    let inner = rect.shrink2(vec2(S5.min(rect.width() * 0.03), S3));
    let n = agents.len();
    let need = |kind: &Kind, cols: usize, gap: f32| {
        let cards = usize::from(lead.is_some()) + cols + usize::from(reviewer.is_some());
        cards as f32 * (kind.size.x + gap) + kind.pile
    };
    let tall = |kind: &Kind, rows: usize| {
        let grid = rows as f32 * (kind.size.y + kind.gap.y);
        grid.max(kind.size.y + 2.0 * (USER_GAP + 2.0 * USER_R))
    };
    let mut chosen = None;
    for kind in KINDS {
        let most = ((inner.height() / (kind.size.y + kind.gap.y)) as usize).max(1);
        // As few columns as possible: then the lines are easy to follow.
        let cols = n.div_ceil(most);
        let fits = need(&kind, cols, kind.gap.x) <= inner.width() && tall(&kind, n.div_ceil(cols.max(1))) <= inner.height();
        chosen = Some((kind, cols, fits));
        if fits { break; }
    }
    let (kind, mut cols, fits) = chosen.unwrap_or((KINDS[0], 1, true));
    if !fits {
        // More agents than even the smallest cards have room for: shrink all of it evenly.
        cols = (1..=n.max(1)).max_by(|a, b| {
            let scale = |cols: usize| (inner.width() / need(&kind, cols, kind.gap.x)).min(inner.height() / tall(&kind, n.div_ceil(cols)));
            scale(*a).total_cmp(&scale(*b))
        }).unwrap_or(1);
    }
    let rows = n.div_ceil(cols.max(1));
    let fit = (inner.width() / need(&kind, cols, kind.gap.x)).min(inner.height() / tall(&kind, rows)).min(1.3);
    // What is left over in width goes to the gaps, where the lines are.
    let cards = usize::from(lead.is_some()) + cols + usize::from(reviewer.is_some());
    let spare = inner.width() / fit - need(&kind, cols, kind.gap.x);
    let gap = kind.gap.x + (spare / cards.max(1) as f32).clamp(0.0, kind.gap.x * 1.1);

    // In the sizes of `Kind`, with the middle of the map at 0, 0.
    let (w, h) = (kind.size.x, kind.size.y);
    let mut x = -need(&kind, cols, gap) / 2.0;
    let mut column = |w: f32| { let left = x; x += w + gap; left };
    let k = fit * zoom;
    let at = |r: Rect| Rect::from_min_max(rect.center() + r.min.to_vec2() * k + pan, rect.center() + r.max.to_vec2() * k + pan);
    let middle = |left: f32| at(Rect::from_min_size(pos2(left, -h / 2.0), kind.size));
    let lead = lead.map(|name| (name.to_owned(), middle(column(w))));
    let mut places = HashMap::new();
    let lefts: Vec<f32> = (0..cols).map(|_| column(w)).collect();
    let top = -(rows as f32 * (h + kind.gap.y) - kind.gap.y) / 2.0;
    for (i, name) in agents.iter().enumerate() {
        // Column by column, so that the last one is the one with free places.
        let (col, row) = (i / rows, i % rows);
        let r = Rect::from_min_size(pos2(lefts[col], top + row as f32 * (h + kind.gap.y)), kind.size);
        places.insert(name.to_string(), at(r));
    }
    let grid = places.values().copied().reduce(|a, b| a.union(b));
    let reviewer = reviewer.map(|name| (name.to_owned(), middle(column(w))));
    let pile = at(Rect::from_center_size(pos2(column(kind.pile) + kind.pile / 2.0, 0.0), vec2(kind.pile, kind.pile.min(h + 40.0))));
    let first = lead.as_ref().map_or(pile, |l| l.1);
    Map {
        kind, k, user: first.center_top() - vec2(0.0, (USER_GAP + USER_R) * k),
        grid: grid.unwrap_or(Rect::from_center_size(first.right_center(), vec2(0.0, 0.0))),
        lead, agents: places, reviewer, pile,
    }
}

/// A soft bend that leaves `a` and arrives at `b` level.
fn bend(a: Pos2, b: Pos2) -> Vec<Pos2> {
    let mid = (a.x + b.x) / 2.0;
    (0..=20).map(|i| {
        let t = i as f32 / 20.0;
        let u = 1.0 - t;
        let (start, end) = (u * u * u + 3.0 * u * u * t, 3.0 * u * t * t + t * t * t);
        pos2(u * u * u * a.x + 3.0 * u * t * mid + t * t * t * b.x, start * a.y + end * b.y)
    }).collect()
}

fn arc(a: Pos2, b: Pos2) -> Vec<Pos2> {
    let top = pos2((a.x + b.x) / 2.0, a.y.min(b.y) - 60.0 - (a.x - b.x).abs() * 0.2);
    (0..=24).map(|i| {
        let t = i as f32 / 24.0;
        let u = 1.0 - t;
        pos2(u * u * a.x + 2.0 * u * t * top.x + t * t * b.x, u * u * a.y + 2.0 * u * t * top.y + t * t * b.y)
    }).collect()
}

/// A line with a soft bend between each two stops.
fn through(stops: &[Pos2]) -> Vec<Pos2> {
    stops.windows(2).flat_map(|p| if p[0].y == p[1].y { vec![p[0], p[1]] } else { bend(p[0], p[1]) }).collect()
}

/// The point `t` (0 to 1) along a line, measured by length so that things move evenly.
fn along(path: &[Pos2], t: f32) -> Pos2 {
    let total: f32 = path.windows(2).map(|p| p[0].distance(p[1])).sum();
    let mut left = total * t.clamp(0.0, 1.0);
    for pair in path.windows(2) {
        let step = pair[0].distance(pair[1]);
        if step > 0.0 && left <= step {
            return pair[0] + (pair[1] - pair[0]) * (left / step);
        }
        left -= step;
    }
    path.last().copied().unwrap_or_default()
}

impl Map {
    fn place(&self, name: &str) -> Option<Rect> {
        if name == PILE { return Some(self.pile); }
        let of = |one: &Option<(String, Rect)>| one.as_ref().filter(|(n, _)| n == name).map(|(_, r)| *r);
        of(&self.lead).or_else(|| of(&self.reviewer)).or_else(|| self.agents.get(name).copied())
    }

    fn gap(&self) -> f32 { self.kind.gap.y * self.k }

    /// Above the agents' cards, where a line that passes all of them has free way.
    fn over(&self) -> f32 { self.grid.top() - self.gap() * 0.25 }

    /// From the lead to an agent, between the rows and never over a card.
    fn inward(&self, lead: Rect, card: Rect) -> Vec<Pos2> {
        if card.left() - self.grid.left() < 1.0 { return bend(lead.right_center(), card.left_center()); }
        let lane = card.top() - self.gap() * 0.25;
        let turn = card.left() - self.kind.gap.x * self.k * 0.9;
        through(&[lead.right_center(), pos2(self.grid.left(), lane), pos2(turn, lane), card.left_center()])
    }

    /// From an agent to what comes after all agents.
    fn outward(&self, card: Rect, to: Pos2) -> Vec<Pos2> {
        let end = self.grid.right();
        let free = !self.agents.values().any(|r| r.left() > card.right() && (r.center().y - card.center().y).abs() < 1.0);
        if free { return through(&[card.right_center(), pos2(end.max(card.right()), card.center().y), to]); }
        let lane = card.bottom() + self.gap() * 0.6;
        let turn = card.right() + self.kind.gap.x * self.k * 0.9;
        through(&[card.right_center(), pos2(turn, lane), pos2(end, lane), to])
    }

    /// Past the reviewer to the pile.
    fn finish(&self) -> Vec<Pos2> {
        match &self.reviewer {
            Some((_, r)) => {
                let y = r.top() - self.gap() * 0.25;
                vec![pos2(r.left(), y), pos2(r.right(), y), self.pile.left_center()]
            }
            None => vec![self.pile.left_center()],
        }
    }

    /// The way from one place to another, along the lines that are drawn where there are any.
    fn way(&self, from: &str, to: &str) -> Option<Vec<Pos2>> {
        let is = |one: &Option<(String, Rect)>, name: &str| one.as_ref().is_some_and(|(n, _)| n == name);
        let lead = self.lead.as_ref().map(|l| l.1);
        if from == USER || to == USER {
            let lead = lead?;
            let mut path = vec![self.user, lead.center_top()];
            let other = if from == USER { to } else { from };
            if !is(&self.lead, other) { path.extend(self.way(&self.lead.as_ref()?.0, other)?); }
            if to == USER { path.reverse(); }
            return Some(path);
        }
        let (a, b) = (self.place(from)?, self.place(to)?);
        let back = |mut path: Vec<Pos2>| { path.reverse(); path };
        Some(if is(&self.lead, from) && self.agents.contains_key(to) {
            self.inward(a, b)
        } else if is(&self.lead, to) && self.agents.contains_key(from) {
            back(self.inward(b, a))
        } else if self.agents.contains_key(from) && is(&self.reviewer, to) {
            self.outward(a, b.left_center())
        } else if is(&self.reviewer, from) && self.agents.contains_key(to) {
            back(self.outward(b, a.left_center()))
        } else if is(&self.reviewer, from) && to == PILE {
            bend(a.right_center(), b.left_center())
        } else if self.agents.contains_key(from) && to == PILE {
            let stops = self.finish();
            let mut path = self.outward(a, stops[0]);
            path.extend(through(&stops));
            path
        } else if is(&self.lead, from) && (to == PILE || is(&self.reviewer, to)) {
            self.past(a, to)
        } else if is(&self.lead, to) && is(&self.reviewer, from) {
            back(self.past(b, from))
        } else {
            arc(a.center(), b.center())
        })
    }

    /// From the lead over all agents to the reviewer or the pile.
    fn past(&self, lead: Rect, to: &str) -> Vec<Pos2> {
        let mut stops = vec![lead.right_center()];
        if !self.agents.is_empty() { stops.extend([pos2(self.grid.left(), self.over()), pos2(self.grid.right(), self.over())]); }
        if to == PILE { stops.extend(self.finish()) } else { stops.extend(self.reviewer.as_ref().map(|(_, r)| r.left_center())) }
        through(&stops)
    }
}

/// Who has a task now. What waits is with the lead, who gives it out.
fn holder<'a>(tv: &'a TeamView, map: &'a Map, task: &'a Task) -> Option<&'a str> {
    let lead = map.lead.as_ref().map(|(n, _)| n.as_str());
    let worker = task.checkout_by.as_deref().or(task.assignee.as_deref()).filter(|n| tv.member(n).is_some());
    match task.status {
        TaskStatus::Todo => lead,
        TaskStatus::InProgress => worker.or(lead),
        TaskStatus::Review => map.reviewer.as_ref().map(|(n, _)| n.as_str()).or(worker).or(lead),
        TaskStatus::Done => Some(PILE),
    }
}

/// Where a task was, and since when it has been where it is.
#[derive(Clone)]
struct Moved { from: String, to: String, at: f64, back: bool }

#[derive(Clone, Default)]
struct Seen { tasks: HashMap<String, Moved>, frame: u64 }

/// The new zoom after one frame of wheel scrolling and pinch (multiplicative gesture).
pub fn zoom_step(zoom: f32, scroll_y: f32, pinch: f32) -> f32 {
    let pinch = if pinch.is_finite() { pinch } else { 1.0 };
    (zoom * (1.0 + scroll_y * 0.0006) * pinch).clamp(crate::app::TeamUi::ZOOM_MIN, crate::app::TeamUi::ZOOM_MAX)
}

/// Text on the map grows with the zoom, in whole steps so that few sizes are made.
fn sized(font: FontId, k: f32) -> FontId {
    FontId::new((font.size * k).round().clamp(7.0, 36.0), font.family)
}

fn tag(p: &egui::Painter, at: Pos2, k: f32, text: &str, tint: Color32) {
    if k <= 0.0 { return; }
    let text = p.layout_no_wrap(text.to_owned(), sized(medium(12.0), k), tint);
    let r = Rect::from_center_size(at, vec2(text.size().x + 14.0 * k, 18.0 * k));
    p.rect_filled(r, CornerRadius::same(theme::R_SM.min((r.height() / 2.0) as u8)), theme::mix(pal().raised, tint, 0.16));
    p.rect_stroke(r, CornerRadius::same(theme::R_SM.min((r.height() / 2.0) as u8)), Stroke::new(1.0, theme::alpha(tint, 0.65)), StrokeKind::Inside);
    p.galley(r.center() - text.size() / 2.0, text, tint);
}

/// Draws the map filling `rect`. `zoom` and `pan` come from the team's saved view
/// (1.0 / zero when untouched).
pub fn draw(ui: &mut egui::Ui, tv: &TeamView, words: Words, rect: Rect, selected: Option<&str>, zoom: f32, pan: egui::Vec2) -> Option<GraphAction> {
    let now = now_ms();
    let time = ui.input(|i| i.time);
    let still = motion::reduced();
    let painter = ui.painter_at(rect);
    if tv.members.is_empty() {
        painter.text(rect.center(), Align2::CENTER_CENTER, words.text("The agents and how they work together are shown here. Add the first one under Agents."), FontId::proportional(14.0), pal().ink2);
        return None;
    }
    let lead = tv.lead().map(|l| l.name.as_str());
    let checks = reviewer(tv);
    let agents: Vec<&str> = tv.members.iter().filter(|m| !m.is_lead && Some(m.name.as_str()) != checks).map(|m| m.name.as_str()).collect();
    let map = placed(rect, lead, &agents, checks, zoom, pan);
    let k = map.k;
    let state = |m: &Member| {
        let (status, look) = tv.look(m, now);
        (status, look, tv.rt(&m.id))
    };

    // The lines. One that leads to somebody who works has the colour of that work.
    let line = Stroke::new(1.0, theme::mix(pal().rule, pal().border, 0.4));
    let mut busy = Vec::new();
    let mut lines = |path: Option<Vec<Pos2>>, tint: Option<Color32>| match (path, tint) {
        (Some(path), Some(tint)) => busy.push(Shape::line(path, Stroke::new(1.8, theme::alpha(tint, 0.6)))),
        (Some(path), None) => { painter.add(Shape::line(path, line)); }
        _ => {}
    };
    for m in &tv.members {
        let (status, look) = tv.look(m, now);
        let tint = status.is_busy().then(|| look.scene.tint());
        if m.is_lead {
            painter.add(Shape::dashed_line(&[map.user, map.place(&m.name).map_or(map.user, |r| r.center_top())], line, 4.0, 4.0));
        } else if Some(m.name.as_str()) == checks {
            lines(map.way(&m.name, PILE), tint);
            if agents.is_empty() { lines(lead.and_then(|l| map.way(l, &m.name)), None); }
        } else {
            lines(lead.and_then(|l| map.way(l, &m.name)), tint);
            lines(map.way(&m.name, checks.unwrap_or(PILE)), None);
        }
    }
    if tv.members.len() == 1 { lines(lead.and_then(|l| map.way(l, PILE)), None); }
    painter.extend(busy);

    // Messages on their way.
    for msg in tv.messages.iter().rev().take(40) {
        let age = (now - msg.created_at) as f32;
        if !(0.0..=TRAVEL_MS + LINGER_MS).contains(&age) {
            continue;
        }
        let targets: Vec<&str> = if msg.to == EVERYONE {
            tv.members.iter().map(|m| m.name.as_str()).filter(|n| *n != msg.from).collect()
        } else {
            vec![msg.to.as_str()]
        };
        for name in targets {
            let Some(path) = map.way(&msg.from, name) else { continue };
            // The line lights up while the message is fresh, then fades back to a hairline.
            let fresh = 1.0 - age / (TRAVEL_MS + LINGER_MS);
            let head = (!still && age < TRAVEL_MS).then(|| crate::shell::ease(age / TRAVEL_MS));
            let blue = Scene::Send.tint();
            if let Some(head) = head {
                for i in 0..6 {
                    painter.circle_filled(along(&path, head - i as f32 * 0.02), (4.5 - i as f32 * 0.5) * k.max(0.7), theme::alpha(blue, 0.9 - i as f32 * 0.14));
                }
            }
            painter.add(Shape::line(path, Stroke::new(1.5, theme::alpha(blue, 0.55 * fresh))));
        }
    }

    if lead.is_some() {
        let waiting = !tv.perms.is_empty();
        let ink = if waiting { pal().ochre } else { pal().ink2 };
        painter.circle_filled(map.user, USER_R * k, pal().raised);
        painter.circle_stroke(map.user, USER_R * k, Stroke::new(if waiting { 2.0 } else { 1.0 }, if waiting { ink } else { pal().border }));
        painter.text(map.user, Align2::CENTER_CENTER, words.text("You"), sized(semibold(12.0), k), ink);
        let left = map.user.x + USER_R * k + 8.0;
        let end = map.agents.values().filter(|r| r.top() < map.user.y + 14.0 * k).map(|r| r.left()).fold(rect.right(), f32::min);
        if waiting && end - left > 60.0 {
            // The banner above says what waits; this only says that it is you.
            let font = sized(FontId::proportional(14.0), k);
            painter.text(pos2(left, map.user.y), Align2::LEFT_CENTER, crate::home::trim_to(&painter, words.text("Waiting for you"), end - left - 8.0, font.clone()), font, ink);
        }
    }

    // Where every task is, and which of them have just moved.
    let id = egui::Id::unique(("map-tasks", tv.id()));
    let old = ui.data_mut(|d| d.remove_temp::<Seen>(id));
    // What moved while another page was open is simply in its new place.
    let frame = ui.ctx().cumulative_frame_nr();
    let watched = old.as_ref().is_some_and(|s| frame.saturating_sub(s.frame) <= 1) && !still;
    let mut seen = old.unwrap_or_default();
    seen.frame = frame;
    let held: Vec<(&Task, &str)> = tv.tasks.iter().filter_map(|task| Some((task, holder(tv, &map, task)?))).collect();
    for (task, to) in &held {
        let to = *to;
        let moved = match seen.tasks.get(&task.id) {
            Some(m) if m.to == to => continue,
            Some(m) if watched => Moved { from: m.to.clone(), to: to.into(), at: time, back: m.to == PILE || Some(m.to.as_str()) == checks && to != PILE },
            None if watched => Moved { from: to.into(), to: to.into(), at: time, back: false },
            _ => Moved { from: to.into(), to: to.into(), at: f64::MIN, back: false },
        };
        seen.tasks.insert(task.id.clone(), moved);
    }
    if seen.tasks.len() > held.len() {
        let left: std::collections::HashSet<&str> = held.iter().map(|(task, _)| task.id.as_str()).collect();
        seen.tasks.retain(|id, _| left.contains(id.as_str()));
    }

    let mut action = None;
    for m in &tv.members {
        let Some(card) = map.place(&m.name) else { continue };
        let (status, look, rt) = state(m);
        let scene = look.scene;
        let area = card.intersect(rect);
        if !area.is_positive() { continue; }
        let c = status_color(status);
        let id = egui::Id::unique(("node", tv.id(), &m.name));
        let resp = ui.interact(area, id, Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{}, {}", m.name, words.sv(status.label()))));
        let hover = motion::hover(ui.ctx(), id, resp.hovered());
        let doing = if status.is_busy() && status != RunStatus::NeedsApproval && !rt.activity.is_empty() {
            crate::language::tr_activity(&rt.activity)
        } else {
            words.sv(status.label()).to_owned()
        };
        let silence = tv.silence(m, now, words);
        let doing = crate::live::listed(silence.clone(), doing);

        let round = CornerRadius::same((if map.kind.above { R_MD } else { R_SM } as f32 * k.min(1.3)).min(card.height() / 2.0) as u8);
        painter.rect_filled(card, round, theme::mix(pal().raised, pal().sunken, 0.6 * hover));
        let inside = painter.with_clip_rect(card.shrink(1.0).intersect(painter.clip_rect()));
        let picture = if map.kind.above { card.center_top() + vec2(0.0, 48.0 * map.kind.picture + 10.0) * k } else { card.left_center() + vec2(66.0 * map.kind.picture, 0.0) * k };
        if status.is_busy() || status == RunStatus::Error {
            scene::glow(&inside, picture, 110.0 * map.kind.picture.max(0.5) * k, scene.tint(), if look.quiet { 0.5 } else { 1.0 } * if theme::is_dark() { 0.15 } else { 0.09 });
        }
        scene::mini(&inside, picture, map.kind.picture * k, look, &m.name);
        let edge = if status == RunStatus::Idle || status == RunStatus::Offline { theme::alpha(pal().border, 0.7) } else { theme::alpha(if status.is_busy() { scene.tint() } else { c }, 0.6) };
        painter.rect_stroke(card, round, Stroke::new(1.0, edge), StrokeKind::Inside);
        if resp.has_focus() || selected == Some(m.name.as_str()) {
            painter.rect_stroke(card.expand(3.0), CornerRadius::same(round.nw.saturating_add(3)), Stroke::new(2.0, if resp.has_focus() { pal().blue } else { pal().ink2 }), StrokeKind::Inside);
        }

        let (left, align) = if map.kind.above { (card.left() + 12.0 * k, Align2::CENTER_CENTER) } else { (card.left() + (134.0 * map.kind.picture + 4.0) * k, Align2::LEFT_CENTER) };
        let room = card.right() - 10.0 * k - left;
        let x = if map.kind.above { card.center().x } else { left };
        let below = if map.kind.above { card.bottom() - 46.0 * k } else if map.kind.lines > 1 { card.center().y - 9.0 * k } else { card.center().y };
        let font = sized(semibold(14.0), k);
        inside.text(pos2(x, below), align, crate::home::trim_to(&inside, &m.name, room, font.clone()), font, pal().ink);
        if map.kind.lines > 1 {
            let font = sized(FontId::proportional(12.0), k);
            let tone = if matches!(status, RunStatus::Error | RunStatus::NeedsApproval) { c } else { pal().ink2 };
            inside.text(pos2(x, below + 18.0 * k), align, crate::home::trim_to(&inside, &doing, room, font.clone()), font, tone);
        }

        let resp = resp.on_hover_ui(|ui| {
            ui.label(theme::title(&m.name));
            crate::team::state(ui, status, words.sv(status.label()));
            if status == RunStatus::Error {
                ui.label(crate::language::tr_text(jarvis_core::supervisor::humanize_error(rt.last_error.as_deref().unwrap_or(""))));
            } else if status != RunStatus::NeedsApproval && !rt.activity.is_empty() {
                ui.label(crate::language::tr_activity(&rt.activity));
            }
            if let Some(note) = &silence { ui.label(note.as_str()); }
            const MOST: usize = 6;
            let own = || held.iter().filter(|(_, who)| *who == m.name.as_str());
            for (task, _) in own().take(MOST) {
                ui.label(theme::small(format!("#{} {}", task.number, task.title)));
            }
            if let Some(more) = own().count().checked_sub(MOST).filter(|n| *n > 0) {
                ui.label(theme::small(words.text("{count} more").replace("{count}", &more.to_string())));
            }
            ui.label(theme::small(crate::team::plain_model(tv.model_of(m))));
            ui.label(theme::small(words.text("Click to see what the agent is doing, double-click to chat")));
        });
        if resp.double_clicked() {
            action = Some(GraphAction::OpenChat(m.name.clone()));
        } else if resp.clicked() {
            action = Some(GraphAction::Select(m.name.clone()));
        }
    }

    let arrived = |id: &str| seen.tasks.get(id).is_none_or(|m| time - m.at >= MOVE_S || m.from == m.to);
    let grown = |id: &str| seen.tasks.get(id).map_or(1.0, |m| {
        let since = time - m.at - if m.from == m.to { 0.0 } else { MOVE_S };
        ease_out_back((since / 0.35) as f32)
    });
    let color = |task: &Task| match task.status {
        TaskStatus::Todo => pal().ink2,
        TaskStatus::InProgress => pal().accent_ink,
        TaskStatus::Review => pal().ochre,
        TaskStatus::Done => pal().green,
    };

    // The tags hang on the lower edge of the card of the one who has the task.
    for m in &tv.members {
        let Some(card) = map.place(&m.name) else { continue };
        let here: Vec<&Task> = held.iter().filter(|(t, who)| *who == m.name.as_str() && arrived(&t.id)).map(|(t, _)| *t).collect();
        let (wait, own): (Vec<_>, Vec<_>) = here.into_iter().partition(|t| t.status == TaskStatus::Todo);
        let step = 40.0 * k;
        let most = (((card.width() - 8.0 * k) / step) as usize).max(1);
        let mut tags: Vec<(String, Color32, f32)> = own.iter().map(|t| (format!("#{}", t.number), color(t), grown(&t.id))).collect();
        let extra = usize::from(!wait.is_empty());
        if tags.len() + extra > most {
            let keep = most.saturating_sub(extra + 1);
            let more = tags.len() - keep;
            tags.truncate(keep);
            tags.push((format!("+{more}"), pal().ink2, 1.0));
        }
        if extra > 0 { tags.push((format!("{} {}", icon::LIST_CHECKS, wait.len()), pal().ink2, 1.0)); }
        let first = card.center().x - (tags.len() as f32 - 1.0) * step / 2.0;
        for (i, (text, tint, size)) in tags.iter().enumerate() {
            tag(&painter, pos2(first + i as f32 * step, card.bottom()), k * size, text, *tint);
        }
    }

    let total = tv.tasks.len();
    let done: Vec<&Task> = tv.tasks.iter().filter(|t| t.status == TaskStatus::Done && arrived(&t.id)).collect();
    pile(ui, &painter, words, tv, &map, done.len(), total, done.iter().map(|t| grown(&t.id)).fold(1.0, |a, b| if b < 1.0 { b } else { a }));

    // On top of all: tasks that change hands right now.
    for task in tv.tasks.iter() {
        let Some(moved) = seen.tasks.get(&task.id).filter(|m| m.from != m.to && time - m.at < MOVE_S) else { continue };
        let Some(path) = map.way(&moved.from, &moved.to) else { continue };
        let u = ease_in_out(((time - moved.at) / MOVE_S) as f32);
        let tint = if moved.back { pal().ochre } else { color(task) };
        for i in 1..10 {
            painter.circle_filled(along(&path, u - i as f32 * 0.018), (6.0 - i as f32 * 0.5) * k, theme::alpha(tint, 0.4 - i as f32 * 0.04));
        }
        tag(&painter, along(&path, u), k * 1.1, &format!("#{}", task.number), tint);
    }
    if !still && seen.tasks.values().any(|m| time - m.at < MOVE_S + 0.4) { ui.ctx().request_repaint(); }
    ui.data_mut(|d| d.insert_temp(id, seen));
    action
}

/// What is done, with a ring that closes when all of it is.
#[allow(clippy::too_many_arguments)]
fn pile(ui: &mut egui::Ui, p: &egui::Painter, words: Words, tv: &TeamView, map: &Map, done: usize, total: usize, pop: f32) {
    let (k, green) = (map.k, pal().green);
    let r = map.pile.width().min(map.pile.height()) / 2.0 - 12.0 * k;
    let at = map.pile.center() - vec2(0.0, 8.0 * k);
    let share = if total == 0 { 0.0 } else { done as f32 / total as f32 };
    let share = if motion::reduced() { share } else { ui.ctx().animate_value_with_time(egui::Id::unique(("map-done", tv.id())), share, 0.6) };
    p.circle_filled(at, r, pal().raised);
    p.circle_stroke(at, r, Stroke::new(3.0 * k, theme::mix(pal().rule, pal().border, 0.3)));
    if share > 0.0 {
        let n = (share * 60.0).ceil().max(2.0) as usize;
        let ring = (0..=n).map(|i| {
            let a = -PI / 2.0 + TAU * share * i as f32 / n as f32;
            at + vec2(a.cos(), a.sin()) * r
        }).collect();
        p.add(Shape::line(ring, Stroke::new(3.0 * k, green)));
    }
    // One sheet for each finished task, up to four.
    let sheet = vec2(r * 0.72, r * 0.86);
    let sheets = done.min(4);
    for i in 0..sheets {
        let off = (i as f32 - (sheets as f32 - 1.0) / 2.0) * 3.5 * k;
        let grow = if i + 1 == sheets { 0.8 + 0.2 * pop } else { 1.0 };
        let one = Rect::from_center_size(at + vec2(off, -off), sheet * grow);
        p.rect_filled(one, CornerRadius::same((4.0 * k) as u8), theme::mix(pal().raised, green, 0.16));
        p.rect_stroke(one, CornerRadius::same((4.0 * k) as u8), Stroke::new(1.0, theme::alpha(green, 0.6)), StrokeKind::Inside);
        if i + 1 == sheets { p.text(one.center(), Align2::CENTER_CENTER, icon::CHECK, FontId::proportional((r * 0.5 * grow).round().max(6.0)), green); }
    }
    if sheets == 0 { p.text(at, Align2::CENTER_CENTER, icon::CHECK, FontId::proportional((r * 0.5).round().max(6.0)), theme::alpha(pal().ink3, 0.6)); }
    let text = words.text("{done} of {total} done").replace("{done}", &done.to_string()).replace("{total}", &total.to_string());
    let font = sized(FontId::proportional(12.0), k);
    p.text(at + vec2(0.0, r + 14.0 * k), Align2::CENTER_CENTER, &text, font, pal().ink2);
    let area = map.pile.intersect(p.clip_rect());
    if area.is_positive() {
        let resp = ui.interact(area, egui::Id::unique(("map-pile", tv.id())), Sense::hover());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &text));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_start_and_end_where_they_should() {
        let (a, b) = (pos2(0.0, 0.0), pos2(100.0, 80.0));
        for path in [bend(a, b), arc(a, b)] {
            assert_eq!((path[0], *path.last().unwrap()), (a, b));
            assert!(along(&path, 0.0).distance(a) < 0.1 && along(&path, 1.0).distance(b) < 0.1);
        }
    }

    /// Many agents and small windows: everybody has a place, no card lies on another, and no
    /// line runs under a card.
    #[test]
    fn no_card_on_the_map_touches_a_line_or_another_card() {
        for (w, h, most) in [(1244.0, 690.0, 24), (2300.0, 1200.0, 24), (1024.0, 480.0, 16), (724.0, 300.0, 12), (500.0, 300.0, 6)] {
            let rect = Rect::from_min_size(pos2(256.0, 180.0), vec2(w, h));
            for n in 0..=most {
                let names: Vec<String> = (0..n).map(|i| format!("agent-{i}")).collect();
                let names: Vec<&str> = names.iter().map(String::as_str).collect();
                for (checks, zoom) in [(None, 1.0), (Some("reviewer"), 1.0), (Some("reviewer"), 2.0)] {
                    let map = placed(rect, Some("lead"), &names, checks, zoom, egui::Vec2::ZERO);
                    let shown = format!("{n} agents in {w}x{h}, {checks:?} at {zoom}");
                    let all: Vec<(&str, Rect)> = names.iter().copied().chain(["lead", PILE]).chain(checks).map(|name| (name, map.place(name).unwrap())).collect();
                    assert!(zoom > 1.0 || map.k >= 0.6, "{shown}: too small to read, {}", map.k);
                    assert!(zoom > 1.0 || rect.contains_rect(Rect::from_center_size(map.user, egui::Vec2::splat(2.0 * USER_R * map.k))), "{shown}: the owner is outside");
                    for (i, (name, card)) in all.iter().enumerate() {
                        assert!(zoom > 1.0 || rect.expand(0.5).contains_rect(*card), "{shown}: {name} is outside the map");
                        for (other, second) in &all[i + 1..] {
                            assert!(!card.intersects(*second), "{shown}: {name} is on {other}");
                        }
                    }
                    let mut ways = vec![("lead", PILE)];
                    for name in &names { ways.extend([("lead", *name), (*name, PILE)]); }
                    if let Some(checks) = checks {
                        ways.extend([("lead", checks), (checks, PILE)]);
                        for name in &names { ways.push((name, checks)); }
                    }
                    for (from, to) in ways {
                        let path = map.way(from, to).unwrap();
                        for step in 0..=200 {
                            let at = along(&path, step as f32 / 200.0);
                            for (name, card) in &all {
                                assert!(!card.shrink(1.0).contains(at), "{shown}: the line from {from} to {to} is under {name}");
                            }
                        }
                    }
                }
            }
        }
    }

    /// What waits is with the lead, what is done is in the pile, and a review is with the one who
    /// checks, if there is one.
    #[test]
    fn a_task_is_at_the_one_who_has_it() {
        let member = |name: &str| Member::new("t", name, name == "lead");
        let mut tv = TeamView { members: vec![member("lead"), member("engine"), member("reviewer")], ..Default::default() };
        let task = |status, who: Option<&str>, holds: Option<&str>| Task {
            id: "a".into(), team_id: "t".into(), number: 1, title: "x".into(), description: String::new(), status,
            assignee: who.map(Into::into), created_by: "lead".into(), created_at: 0, updated_at: 0, checkout_by: holds.map(Into::into), checkout_at: None,
        };
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 600.0));
        for (checks, review) in [(Some("reviewer"), "reviewer"), (None, "engine")] {
            if checks.is_none() { tv.members.pop(); }
            let map = placed(rect, Some("lead"), &["engine"], checks, 1.0, egui::Vec2::ZERO);
            let at = |task: Task| holder(&tv, &map, &task).unwrap().to_owned();
            assert_eq!(at(task(TaskStatus::Todo, Some("engine"), None)), "lead");
            assert_eq!(at(task(TaskStatus::InProgress, Some("engine"), None)), "engine");
            assert_eq!(at(task(TaskStatus::InProgress, Some("lead"), Some("engine"))), "engine", "the one who took it has it");
            assert_eq!(at(task(TaskStatus::InProgress, Some("gone"), None)), "lead", "somebody who left holds nothing");
            assert_eq!(at(task(TaskStatus::Review, Some("engine"), None)), review);
            assert_eq!(at(task(TaskStatus::Done, Some("engine"), None)), PILE);
        }
    }

    #[test]
    fn zoom_step_handles_wheel_pinch_and_limits() {
        assert!(zoom_step(1.0, 100.0, 1.0) > 1.0, "scrolling up zooms in");
        assert!(zoom_step(1.0, -100.0, 1.0) < 1.0, "scrolling down zooms out");
        assert_eq!(zoom_step(1.0, 0.0, 1.5), 1.5, "pinch scales the zoom");
        assert_eq!(zoom_step(1.0, 0.0, 1.0), 1.0, "no input keeps the zoom");
        assert_eq!(zoom_step(1.0, 100_000.0, 1.0), crate::app::TeamUi::ZOOM_MAX);
        assert_eq!(zoom_step(1.0, -100_000.0, 1.0), crate::app::TeamUi::ZOOM_MIN);
        assert_eq!(zoom_step(1.0, 0.0, f32::NAN), 1.0);
    }
}
