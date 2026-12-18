//! The team map: who talks to whom. Agents are light discs, a message is a small dot on its way.

use crate::state::TeamView;
use crate::theme::{self, *};
use egui::{pos2, vec2, Align2, FontFamily, FontId, Pos2, Rect, Sense, Shape, Stroke};
use jarvis_core::model::*;
use std::collections::HashMap;
use std::f32::consts::TAU;

const TRAVEL_MS: f32 = 1400.0;
const LINGER_MS: f32 = 2600.0;

pub enum GraphAction {
    Select(String),
    OpenChat(String),
}

fn node_positions(tv: &TeamView, rect: Rect, compact: bool) -> HashMap<String, Pos2> {
    let mut pos = HashMap::new();
    // Keep room for the labels under each node and the legend at the edges.
    // On a big screen they grow too, so a 4K window is not a few dots in an empty field.
    let fit = (rect.height() / 560.0).min(rect.width() / 760.0).clamp(0.6, 1.35);
    let (top, bottom, side) = if compact { (22.0, 26.0, 30.0) } else { (40.0 * fit, 64.0 * fit, 110.0 * fit) };
    let inner = Rect::from_min_max(rect.min + vec2(side, top), rect.max - vec2(side, bottom));
    let user_y = inner.top();
    let others: Vec<&Member> = tv.members.iter().filter(|m| !m.is_lead).collect();
    // The lead sits between "Du" and the ring of members.
    let c = pos2(inner.center().x, user_y + (inner.height() * 0.42).max(if compact { 50.0 } else { 90.0 }));
    pos.insert(USER.to_string(), pos2(inner.center().x, user_y));
    if let Some(l) = tv.lead() {
        pos.insert(l.name.clone(), c);
    }
    let n = others.len().max(1) as f32;
    let rx = (inner.width() * 0.5).clamp(60.0, 420.0 * fit.max(1.0));
    let ry = (inner.bottom() - c.y).clamp(30.0, 260.0 * fit.max(1.0));
    // Spread members over the lower part so the top stays free for "Du".
    let start = TAU * 0.0 - TAU * 0.04;
    let span = TAU * 0.58;
    for (i, m) in others.iter().enumerate() {
        let a = if others.len() == 1 { TAU * 0.25 } else { start + span * i as f32 / (n - 1.0) };
        pos.insert(m.name.clone(), c + vec2(a.cos() * rx, a.sin() * ry));
    }
    pos
}
fn initials(name: &str) -> String {
    let parts: Vec<&str> = name.split(['-', '_']).filter(|s| !s.is_empty()).collect();
    let s: String = if parts.len() >= 2 {
        parts.iter().take(2).filter_map(|p| p.chars().next()).collect()
    } else {
        name.chars().take(2).collect()
    };
    s.to_uppercase()
}

fn bezier(a: Pos2, b: Pos2, bend: f32, t: f32) -> Pos2 {
    let mid = a + (b - a) * 0.5;
    let n = vec2(-(b - a).y, (b - a).x).normalized() * bend;
    let ctrl = mid + n;
    let u = 1.0 - t;
    pos2(u * u * a.x + 2.0 * u * t * ctrl.x + t * t * b.x, u * u * a.y + 2.0 * u * t * ctrl.y + t * t * b.y)
}

fn curve(a: Pos2, b: Pos2, bend: f32, steps: usize) -> Vec<Pos2> {
    (0..=steps).map(|i| bezier(a, b, bend, i as f32 / steps as f32)).collect()
}

/// Every node's screen position after zooming around the middle of the graph and panning.
pub(crate) fn placed_positions(tv: &TeamView, rect: Rect, compact: bool, zoom: f32, pan: egui::Vec2) -> HashMap<String, Pos2> {
    let anchor = rect.center();
    let tf = |p: Pos2| anchor + (p - anchor) * zoom + pan;
    node_positions(tv, rect, compact).into_iter().map(|(k, p)| (k, tf(p))).collect()
}

/// Generous rectangles around every node and its labels, so UI placed over the graph
/// (the zoom buttons) can pick a corner where it covers nobody.
pub(crate) fn node_avoid_rects(tv: &TeamView, rect: Rect, zoom: f32, pan: egui::Vec2) -> Vec<Rect> {
    let fit = (rect.height() / 560.0).min(rect.width() / 760.0).clamp(0.6, 1.35);
    let lead = tv.lead().map(|l| l.name.as_str()).unwrap_or("");
    placed_positions(tv, rect, false, zoom, pan)
        .into_iter()
        .map(|(name, p)| {
            let base = if name == USER {
                18.0
            } else if name == lead {
                30.0
            } else {
                24.0
            };
            let r = base * fit;
            // Cover the node circle and all label lines under it (name, activity, model).
            Rect::from_min_max(p - vec2(r + 70.0, r + 12.0), p + vec2(r + 70.0, r + 52.0))
        })
        .collect()
}

/// The new zoom after one frame of wheel scrolling and pinch (multiplicative gesture).
pub fn zoom_step(zoom: f32, scroll_y: f32, pinch: f32) -> f32 {
    let pinch = if pinch.is_finite() { pinch } else { 1.0 };
    (zoom * (1.0 + scroll_y * 0.0015) * pinch).clamp(crate::app::TeamUi::ZOOM_MIN, crate::app::TeamUi::ZOOM_MAX)
}

/// Draws the graph filling `rect`. `compact` = small preview on the overview cards.
/// `zoom` and `pan` come from the team's saved graph view (1.0 / zero when untouched).
///
/// Calm on purpose: light discs on the page, hairline edges, colour only for status.
/// A message is one small dot that walks along its edge; with reduced motion the edge
/// just darkens for a moment instead.
pub fn draw(ui: &mut egui::Ui, tv: &TeamView, rect: Rect, selected: Option<&str>, compact: bool, zoom: f32, pan: egui::Vec2) -> Option<GraphAction> {
    let time = ui.input(|i| i.time) as f32;
    let now = now_ms();
    let still = crate::motion::reduced();
    let painter = ui.painter_at(rect);
    // Nodes shrink with a small graph so they never pile on top of each other.
    // On a big screen they grow too, so a 4K window is not a few dots in an empty field.
    let fit = (rect.height() / 560.0).min(rect.width() / 760.0).clamp(0.6, 1.35);
    let scale = if compact { 0.55 } else { fit };
    // How much text fits under each node: name only, plus activity, plus model.
    let detail = if rect.height() > 470.0 && rect.width() > 700.0 { 3 } else if rect.height() > 330.0 { 2 } else { 1 };
    // Captions are measured in points, not characters, so they end exactly where the room ends.
    let label_w = (rect.width() / (tv.members.len().max(2) as f32) * 0.9).clamp(110.0, 300.0);
    let ts = scale.clamp(1.0, 1.2);
    let pos = placed_positions(tv, rect, compact, zoom, pan);

    let lead_name = tv.lead().map(|l| l.name.clone()).unwrap_or_default();
    // Each busy agent lights its own connection to the lead.
    let edge = Stroke::new(1.0, pal().border);
    for m in tv.members.iter().filter(|m| !m.is_lead) {
        if let (Some(a), Some(b)) = (pos.get(&lead_name), pos.get(&m.name)) {
            let path = curve(*a, *b, 18.0 * scale, 32);
            let state = tv.rt(&m.id).status;
            if tv.launched && state.is_busy() {
                let ink = status_color(state);
                painter.add(Shape::line(path.clone(), Stroke::new(6.*scale,theme::alpha(ink,0.09))));
                painter.add(Shape::line(path,Stroke::new(1.4,theme::alpha(ink,0.65))));
                if !still && state != RunStatus::NeedsApproval {
                    let u = (time * 0.42).fract();
                    let head = bezier(*a,*b,18.*scale,u);
                    painter.circle_filled(head,7.*scale,theme::alpha(ink,0.19));
                    painter.circle_filled(head,3.*scale,ink);
                }
            } else {
                painter.add(Shape::line(path,edge));
            }
        }
    }
    if let (Some(a), Some(b)) = (pos.get(USER), pos.get(&lead_name)) {
        painter.add(Shape::dashed_line(&[*a, *b], edge, 4.0, 4.0));
    }

    // Messages on their way.
    for msg in tv.messages.iter().rev().take(40) {
        let age = (now - msg.created_at) as f32;
        if age < 0.0 || age > TRAVEL_MS + LINGER_MS {
            continue;
        }
        let targets: Vec<String> = if msg.to == EVERYONE {
            tv.members.iter().map(|m| m.name.clone()).filter(|n| n != &msg.from).collect()
        } else {
            vec![msg.to.clone()]
        };
        let Some(from) = pos.get(&msg.from).copied() else { continue };
        let color = pal().accent_ink;
        for to_name in targets {
            let Some(to) = pos.get(&to_name).copied() else { continue };
            let bend = 18.0 * scale * if msg.from == lead_name { 1.0 } else { -1.0 };
            // The edge darkens while the message is fresh, then fades back to a hairline.
            let fresh = 1.0 - (age / (TRAVEL_MS + LINGER_MS));
            painter.add(Shape::line(curve(from, to, bend, 24), Stroke::new(1.5, theme::alpha(color, 0.6 * fresh))));
            let t = (age / TRAVEL_MS).clamp(0.0, 1.0);
            if !still && t < 1.0 {
                let head = bezier(from, to, bend, crate::shell::ease(t));
                painter.circle_filled(head, 9.0 * scale.max(0.8), theme::alpha(color,0.18));
                painter.circle_filled(head, 3.5 * scale.max(0.8), color);
            }
        }
    }

    let mut action = None;
    // The user node.
    if let Some(up) = pos.get(USER).copied() {
        let r = 18.0 * scale;
        let waiting = !tv.perms.is_empty();
        let c = if waiting { pal().ochre } else { pal().ink2 };
        painter.circle_filled(up, r, pal().raised);
        painter.circle_stroke(up, r, Stroke::new(if waiting { 2.0 } else { 1.0 }, if waiting { c } else { pal().border }));
        painter.text(up, Align2::CENTER_CENTER, "Du", FontId::new(12.0 * scale.max(1.0), FontFamily::Name("semibold".into())), c);
        if !compact && waiting {
            // The banner above says what waits; this only says that it is you.
            painter.text(up + vec2(r + 10.0, 0.0), Align2::LEFT_CENTER, "väntar på dig", FontId::proportional(12.0), pal().ochre);
        }
    }

    // Agent nodes.
    let done = tv.tasks_in(TaskStatus::Done) as f32;
    let total = tv.tasks.len() as f32;
    for m in &tv.members {
        let Some(p) = pos.get(&m.name).copied() else { continue };
        let rt = tv.rt(&m.id);
        let status = if tv.launched { rt.status } else { RunStatus::Offline };
        let c = status_color(status);
        let r = if m.is_lead { 30.0 } else { 24.0 } * scale;
        let id = egui::Id::unique(("node", tv.id(), &m.name, compact));
        let resp = ui.interact(Rect::from_center_size(p, vec2(r * 2.4, r * 2.4)), id, Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{}, {}", m.name, status.label())));
        let hover = crate::motion::hover(ui.ctx(), id, resp.hovered());
        let sel = selected == Some(m.name.as_str());

        if status.is_busy() {
            painter.circle_filled(p,r+10.*scale,theme::alpha(c,0.08));
        }
        painter.circle_filled(p,r,theme::mix(pal().raised,c,0.06+0.12*hover));
        painter.circle_stroke(p, r, Stroke::new(1.0, pal().border));
        // Status ring: quiet when idle or off, coloured when it matters.
        match status {
            RunStatus::Working | RunStatus::Starting => {
                if still {
                    painter.circle_stroke(p, r + 4.0, Stroke::new(2.0, c));
                } else {
                    // One slow arc that goes round, so "working" reads without a colour key.
                    let a0 = time * 1.2 + p.y * 0.01;
                    let pts: Vec<Pos2> = (0..=24).map(|i| {
                        let a = a0 + 1.9 * i as f32 / 24.0;
                        p + vec2(a.cos(), a.sin()) * (r + 4.0)
                    }).collect();
                    painter.add(Shape::line(pts, Stroke::new(2.0, c)));
                }
            }
            RunStatus::NeedsApproval | RunStatus::Error | RunStatus::Paused => {
                painter.circle_stroke(p, r + 4.0, Stroke::new(2.0, c));
            }
            _ => {}
        }
        if sel || resp.has_focus() {
            painter.circle_stroke(p, r + 9.0, Stroke::new(2.0, pal().accent_ink));
        }
        // Lead: how much of the work is done, as a thin inner ring.
        if m.is_lead && total > 0.0 && done > 0.0 {
            let frac = done / total;
            let pts: Vec<Pos2> = (0..=48).map(|i| {
                let a = -TAU / 4.0 + TAU * frac * i as f32 / 48.0;
                p + vec2(a.cos(), a.sin()) * (r - 4.0 * scale)
            }).collect();
            painter.add(Shape::line(pts, Stroke::new(2.0 * scale.max(0.7), pal().green)));
        }
        let font = FontId::new(if m.is_lead { 16.0 } else { 14.0 } * scale.max(0.86), FontFamily::Name("semibold".into()));
        painter.text(p, Align2::CENTER_CENTER, initials(&m.name), font, pal().ink);
        // Status dot, so the state never depends on a ring alone.
        let pd = p + vec2(r * 0.72, r * 0.72);
        painter.circle_filled(pd, 6.0 * scale.max(0.7), pal().page);
        painter.circle_filled(pd, 4.0 * scale.max(0.7), c);
        // Queued messages.
        let queued = tv.inbox.get(&m.id).copied().unwrap_or(0);
        if queued > 0 {
            let b = p + vec2(r * 0.8, -r * 0.8);
            painter.circle_filled(b, 9.0, pal().ink);
            painter.text(b, Align2::CENTER_CENTER, queued.to_string(), FontId::proportional(12.0), pal().page);
        }
        if !compact {
            let name_pos = p + vec2(0.0, r + 16.0 * ts);
            painter.text(name_pos, Align2::CENTER_CENTER, format!("{}{}", m.name, if m.is_lead && m.name != "lead" { " · lead" } else { "" }), FontId::new(14.0 * ts, FontFamily::Name("semibold".into())), pal().ink);
            let line = if !tv.launched {
                "Avstängd".to_string()
            } else if status == RunStatus::Error {
                jarvis_core::supervisor::humanize_error(rt.last_error.as_deref().unwrap_or(""))
            } else if rt.activity.is_empty() {
                status.label().to_string()
            } else {
                rt.activity.clone()
            };
            if detail >= 2 {
                let font = FontId::proportional(12.0 * ts);
                let line = crate::home::trim_to(&painter, &line, label_w, font.clone());
                let tone = if matches!(status, RunStatus::Error | RunStatus::NeedsApproval) { c } else { pal().ink2 };
                painter.text(name_pos + vec2(0.0, 17.0 * ts), Align2::CENTER_CENTER, line, font, tone);
            }
            if detail >= 3 {
                let font = FontId::proportional(12.0 * ts);
                let model = crate::home::trim_to(&painter, &m.model, label_w, font.clone());
                painter.text(name_pos + vec2(0.0, 32.0 * ts), Align2::CENTER_CENTER, model, font, pal().ink3);
            }
        }

        let resp = resp.on_hover_ui(|ui| {
            ui.label(theme::title(&m.name));
            ui.label(format!("{} · {} · {}", m.provider.label(), m.model, m.effort.label()));
            ui.label(RichTextExt::status(status));
            if !rt.activity.is_empty() {
                ui.label(theme::small(&rt.activity));
            }
            if let Some(e) = &rt.last_error {
                ui.colored_label(pal().red, e);
            }
            ui.label(theme::small(format!("{} turer · {} tokens", rt.turns, theme::tokens(rt.input_tokens + rt.output_tokens))));
            ui.label(theme::small("Klicka för att se vad agenten gör, dubbelklicka för att chatta"));
        });
        if resp.double_clicked() {
            action = Some(GraphAction::OpenChat(m.name.clone()));
        } else if resp.clicked() {
            action = Some(GraphAction::Select(m.name.clone()));
        }
    }

    if tv.members.is_empty() && !compact {
        painter.text(rect.center(), Align2::CENTER_CENTER, "Inga medlemmar", FontId::proportional(14.0), pal().ink2);
    }
    action
}

struct RichTextExt;
impl RichTextExt {
    fn status(s: RunStatus) -> egui::RichText {
        egui::RichText::new(format!("● {}", s.label())).color(status_color(s))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initials_work() {
        assert_eq!(initials("senior-codex"), "SC");
        assert_eq!(initials("qa"), "QA");
        assert_eq!(initials("developer"), "DE");
    }

    #[test]
    fn bezier_endpoints() {
        let a = pos2(0.0, 0.0);
        let b = pos2(10.0, 0.0);
        assert_eq!(bezier(a, b, 5.0, 0.0), a);
        assert_eq!(bezier(a, b, 5.0, 1.0), b);
    }

    fn demo_team() -> TeamView {
        let team = Team {
            id: "t".into(),
            name: "t".into(),
            description: String::new(),
            project_path: String::new(),
            permission_mode: Default::default(),
            isolate_plugins: false,
            created_at: 0,
        };
        let mut members = vec![Member::new(&team.id, "lead", true)];
        for n in ["engine", "netcode", "tester", "reviewer"] {
            members.push(Member::new(&team.id, n, false));
        }
        TeamView { team: Some(team), members, ..Default::default() }
    }

    #[test]
    fn zoom_controls_do_not_cover_any_node() {
        let tv = demo_team();
        let rect = Rect::from_min_size(pos2(330.0, 160.0), vec2(770.0, 422.0));
        for card in [None, Some(crate::focus::panel_rect(rect))] {
            for zoom in [1.0, 1.25, 1.5, 2.0] {
                let avoid = node_avoid_rects(&tv, rect, zoom, egui::Vec2::ZERO);
                let ctrl = crate::team::zoom_controls_rect(rect, &avoid, card);
                if let Some(c) = card {
                    assert!(!ctrl.intersects(c), "controls {ctrl:?} sit under the agent card at zoom {zoom}");
                }
                for (i, area) in avoid.iter().enumerate() {
                    assert!(!ctrl.intersects(*area), "node {i} at {area:?} is covered by the zoom controls {ctrl:?} at zoom {zoom} card={card:?}");
                }
            }
        }
    }

    #[test]
    fn legend_hint_never_intersects_zoom_controls() {
        let tv = demo_team();
        let rect = Rect::from_min_size(pos2(0.0, 200.0), vec2(1000.0, 720.0));
        for card in [None, Some(crate::focus::panel_rect(rect))] {
            for zoom in [1.0, 1.25, 1.5, 2.0] {
                let mut avoid = node_avoid_rects(&tv, rect, zoom, egui::Vec2::ZERO);
                avoid.push(crate::team::legend_rect(rect));
                let ctrl = crate::team::zoom_controls_rect(rect, &avoid, card);
                let hint = crate::team::legend_hint_rect(rect, ctrl, &avoid, card, 620.0);
                assert!(!hint.intersects(ctrl), "hint {hint:?} overlaps controls {ctrl:?} at zoom {zoom} card={card:?}");
                if let Some(c) = card {
                    assert!(!hint.intersects(c), "hint {hint:?} sits under the agent card at zoom {zoom}");
                }
            }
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
