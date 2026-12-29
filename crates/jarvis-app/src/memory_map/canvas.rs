//! The graph is drawn from background-computed world positions. Only interaction,
//! label placement and brief transitions happen on a frame.

use super::{browse::Shown, reader::Scene, short, tint};
use crate::{language::Words, motion, theme::{self, alpha, mix, pal}};
use egui::{vec2, Align2, Color32, CursorIcon, FontId, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2};
use jarvis_core::brain::map::{Kind, Relation};
use std::collections::HashMap;
use std::sync::{Arc, Weak};

struct Transform {
    center: Pos2,
    origin: Pos2,
    scale: f32,
}

impl Transform {
    fn project(&self, point: Pos2) -> Pos2 {
        self.center + (point - self.origin) * self.scale
    }
}

pub(super) struct Canvas {
    scene: Option<Weak<Scene>>,
    // No retained text from an earlier snapshot, especially after forgetting.
    positions: HashMap<String, Pos2>,
    previous: HashMap<String, Pos2>,
    first: bool,
    since: f64,
    moved: HashMap<String, Vec2>,
    dragging: Option<String>,
    pan: Vec2,
    zoom: f32,
    center: bool,
}

impl Default for Canvas {
    fn default() -> Self {
        Self {
            scene: None, positions: HashMap::new(), previous: HashMap::new(),
            first: true, since: 0.0, moved: HashMap::new(), dragging: None,
            pan: Vec2::ZERO, zoom: 1.0, center: false,
        }
    }
}

impl Canvas {
    pub fn reset(&mut self) {
        self.zoom = 1.0;
        self.pan = Vec2::ZERO;
        self.center = false;
        self.moved.clear();
    }

    pub fn center_selection(&mut self) { self.center = true; }

    pub fn zoom(&mut self, scale: f32) { self.zoom_at(Vec2::ZERO, scale); }

    fn zoom_at(&mut self, offset: Vec2, factor: f32) {
        let next = crate::graph::zoom_step(self.zoom, 0.0, factor);
        self.pan = offset + (self.pan - offset) * (next / self.zoom);
        self.zoom = next;
    }

    fn transform(&self, rect: Rect, scene: &Scene) -> Transform {
        let space = rect.shrink2(vec2(38.0, 40.0));
        let bounds = scene.places.bounds();
        let fit = (space.width() / bounds.width()).min(space.height() / bounds.height()).clamp(0.01, 1.55);
        Transform { center: rect.center() + self.pan, origin: bounds.center(), scale: fit * self.zoom }
    }

    pub(super) fn receive(&mut self, scene: &Arc<Scene>, now: f64) -> bool {
        if self.scene.as_ref().is_some_and(|last| last.as_ptr() == Arc::as_ptr(scene)) { return false; }
        self.first = self.scene.is_none();
        self.scene = Some(Arc::downgrade(scene));
        self.since = now;
        self.previous = std::mem::take(&mut self.positions);
        for (i, node) in scene.graph.nodes.iter().enumerate() {
            self.positions.insert(node.id.clone(), scene.places.at(i));
        }
        self.previous.retain(|id, _| self.positions.contains_key(id));
        self.moved.retain(|id, _| self.positions.contains_key(id));
        if self.positions.is_empty() { self.reset(); }
        if self.dragging.as_ref().is_some_and(|id| !self.positions.contains_key(id)) {
            self.dragging = None;
        }
        true
    }

    fn arriving(&self, id: &str) -> bool { !self.first && !self.previous.contains_key(id) }

    pub fn show(&mut self, ui: &mut Ui, rect: Rect, scene: &Arc<Scene>, shown: &Shown, words: Words) -> Option<usize> {
        let p = ui.painter_at(rect);
        p.rect_filled(rect, theme::R_MD, pal().cover);
        let now = ui.input(|i| i.time);
        let Some(selected) = shown.selected else {
            p.text(rect.center(), Align2::CENTER_CENTER, words.text("No matches"), FontId::proportional(14.0), pal().ink3);
            return None;
        };
        let graph = &scene.graph;
        // The list below the inspector has a keyboard button for every point.
        let response = ui.interact(rect, ui.scope_id().with("memory-canvas"), Sense::CLICK | Sense::DRAG);
        if self.center {
            let at = scene.places.at(selected) + self.moved.get(&graph.nodes[selected].id).copied().unwrap_or_default();
            self.pan = Vec2::ZERO;
            self.pan = rect.center() - self.transform(rect, scene).project(at);
            self.center = false;
        }
        if let Some(at) = response.hover_pos() {
            let factor = ui.input_mut(|input| {
                let wheel = std::mem::take(&mut input.smooth_scroll_delta.y);
                (1.0 + wheel * 0.0025) * input.zoom_delta()
            });
            if (factor - 1.0).abs() > 0.0001 { self.zoom_at(at - rect.center(), factor); }
        }
        let transform = self.transform(rect, scene);
        let t = if motion::reduced() || self.first { 1.0 } else { motion::ease_out(((now - self.since) as f32) / motion::BASE) };
        if t < 1.0 { ui.ctx().request_repaint(); }
        let points: Vec<_> = graph.nodes.iter().enumerate().map(|(i, node)| {
            let target = scene.places.at(i);
            let start = self.previous.get(&node.id).copied().unwrap_or(target);
            let offset = self.moved.get(&node.id).copied().unwrap_or_default();
            transform.project(start + (target - start) * t + offset)
        }).collect();

        let nearest = |pointer: Pos2| shown.list.iter().copied()
            .filter(|&i| points[i].distance_sq(pointer) <= 16.0 * 16.0)
            .min_by(|&a, &b| points[a].distance_sq(pointer).total_cmp(&points[b].distance_sq(pointer)));
        let hovered = response.hover_pos().and_then(nearest);
        let mut clicked = None;
        if response.drag_started() {
            self.dragging = ui.input(|i| i.pointer.press_origin()).and_then(nearest).map(|i| graph.nodes[i].id.clone());
        }
        if response.dragged() {
            if let Some(id) = &self.dragging {
                *self.moved.entry(id.clone()).or_default() += response.drag_delta() / transform.scale;
            } else {
                self.pan += response.drag_delta();
            }
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            ui.ctx().request_repaint();
        } else if let Some(i) = hovered {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            if response.clicked() { clicked = Some(i); }
            if response.double_clicked() { self.center = true; }
            response.clone().on_hover_text(short(&graph.nodes[i].text, 230));
        } else if response.double_clicked() {
            self.reset();
        } else if response.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        }
        if response.drag_stopped() { self.dragging = None; }

        let focus = hovered.unwrap_or(selected);
        let mut neighbors = vec![false; graph.nodes.len()];
        let mut degree = vec![0_u16; graph.nodes.len()];
        let mut lines = Vec::new();
        for edge in &graph.edges {
            if !shown.connects(edge) { continue; }
            let active = edge.a == focus || edge.b == focus;
            if active { neighbors[edge.a] = true; neighbors[edge.b] = true; }
            degree[edge.a] += 1;
            degree[edge.b] += 1;
            lines.push((active, edge));
        }
        // Keep the focused path legible above the rest of the map.
        for active in [false, true] {
            for &(_, edge) in lines.iter().filter(|(on, _)| *on == active) {
                let (a, b) = (points[edge.a], points[edge.b]);
                let fresh = self.arriving(&graph.nodes[edge.a].id) || self.arriving(&graph.nodes[edge.b].id);
                let path = if fresh && t < 1.0 {
                    let (from, to) = if self.arriving(&graph.nodes[edge.a].id) { (b, a) } else { (a, b) };
                    [from, from + (to - from) * t]
                } else { [a, b] };
                if path[0].distance_sq(path[1]) < 0.01 { continue; }
                let (color, weight) = match edge.relation {
                    Relation::Source => (pal().accent_ink, 1.6),
                    Relation::Used => (pal().blue, 1.6),
                    Relation::Feedback => (tint(graph.nodes[edge.a].kind), 1.6),
                    Relation::Related(_) => (pal().ink2, 1.0),
                };
                let stroke = Stroke::new(weight + if active { 0.7 } else { 0.0 },
                    alpha(color, if active { 0.92 } else if weight > 1.0 { 0.46 } else { 0.24 }));
                if matches!(edge.relation, Relation::Related(_)) {
                    p.add(Shape::dashed_line(&path, stroke, 4.0, 4.0));
                } else {
                    p.line_segment(path, stroke);
                }
            }
        }

        let mut occupied = Vec::new();
        let mut labels = Vec::new();
        for &i in &shown.list {
            let at = points[i];
            if !rect.expand(14.0).contains(at) { continue; }
            let node = &graph.nodes[i];
            let message = node.kind == Kind::Message;
            let emph = i == focus || selected == i;
            let r = (if message { 4.2 } else { 7.0 }) + f32::from(degree[i].min(6)) * 0.52;
            let r = r * if self.arriving(&node.id) { 0.3 + t * 0.7 } else { 1.0 };
            let ink = tint(node.kind);
            let color = if emph || neighbors[i] { ink } else { mix(pal().cover, ink, if message { 0.64 } else { 0.86 }) };
            p.circle_filled(at, r + 2.5, pal().cover);
            if emph { p.circle_stroke(at, r + 4.0, Stroke::new(1.7, color)); }
            point(&p, at, node.kind, r, color);
            if node.pinned { p.circle_filled(at, 2.3, pal().cover); }
            occupied.push(Rect::from_center_size(at, Vec2::splat(2.0 * (r + 3.0))));
            labels.push((i, r));
        }
        labels.sort_by_key(|&(i, _)| (i != focus, i != selected, !neighbors[i],
            graph.nodes[i].kind == Kind::Message, std::cmp::Reverse(degree[i])));
        for (i, r) in labels {
            let node = &graph.nodes[i];
            let emph = i == focus || i == selected;
            let message = node.kind == Kind::Message;
            let muted = message && !emph && !neighbors[i];
            if muted && shown.list.len() > 20 && self.zoom < 1.35 && degree[i] > 0 { continue; }
            let color = if emph { pal().ink } else if muted { pal().ink3 } else { pal().ink2 };
            let font = if emph { theme::semibold(14.0) } else if message { FontId::proportional(12.0) } else { theme::medium(14.0) };
            let label = short(&node.text, if emph { 34 } else if message { 18 } else { 24 });
            let g = p.layout_no_wrap(label, font, color);
            let size = g.size() + vec2(8.0, 4.0);
            let Some(place) = label_rect(rect.shrink(5.0), points[i], r + 4.0, size, &occupied) else { continue };
            occupied.push(place.expand(2.0));
            let over = hovered.is_none() && !response.dragged()
                && response.hover_pos().is_some_and(|at| place.contains(at));
            if over {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                response.clone().on_hover_text(short(&node.text, 230));
                if response.clicked() { clicked = Some(i); }
                if response.double_clicked() { self.center = true; }
            }
            p.rect_filled(place, 4, if over { theme::chosen() } else { alpha(pal().cover, 0.95) });
            p.galley(place.min + vec2(4.0, 2.0), g, color);
        }
        clicked
    }
}

pub(super) fn point(p: &egui::Painter, at: Pos2, kind: Kind, r: f32, ink: Color32) {
    match kind {
        Kind::Rule | Kind::Correction | Kind::Worked | Kind::Failed => {
            let (x, y) = (vec2(r, 0.0), vec2(0.0, r));
            p.add(Shape::convex_polygon(vec![at - y, at + x, at + y, at - x], ink, Stroke::NONE));
        }
        Kind::Shared => {
            p.rect_filled(Rect::from_center_size(at, Vec2::splat(1.8 * r)), 3, ink);
        }
        Kind::Message | Kind::Private => { p.circle_filled(at, r, ink); }
    }
}

fn label_rect(bounds: Rect, at: Pos2, radius: f32, size: Vec2, occupied: &[Rect]) -> Option<Rect> {
    let (dx, dy) = (radius + 4.0 + size.x / 2.0, radius + 4.0 + size.y / 2.0);
    [vec2(0.0, dy), vec2(0.0, -dy), vec2(dx, 0.0), vec2(-dx, 0.0)]
        .into_iter().map(|delta| Rect::from_center_size(at + delta, size))
        .find(|r| bounds.contains_rect(*r) && !occupied.iter().any(|o| o.intersects(*r)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::pos2;
    use super::super::layout::Places;
    use jarvis_core::brain::map::{Graph, Node};

    fn scene(names: &[&str]) -> Arc<Scene> {
        let mut graph = Graph::default();
        for id in names {
            graph.nodes.push(Node { id: id.to_string(), text: id.to_string(), kind: Kind::Message,
                from: None, source: None, at: 0, pinned: false });
        }
        let mut places = Places::default();
        places.sync(&graph);
        Arc::new(Scene { graph, places })
    }

    #[test]
    fn zoom_preserves_the_world_point_under_the_pointer_and_reset_fits_all_points() {
        let mut canvas = Canvas::default();
        let data = scene(&["a", "b", "c", "d", "e"]);
        let rect = Rect::from_min_size(pos2(40.0, 60.0), vec2(506.0, 325.0));
        let at = data.places.at(2);
        let before = canvas.transform(rect, &data).project(at);
        canvas.zoom_at(before - rect.center(), 1.5);
        let after = canvas.transform(rect, &data).project(at);
        assert!(after.distance(before) < 0.01);
        canvas.pan += vec2(-400.0, 100.0);
        canvas.reset();
        for i in 0..5 { assert!(rect.shrink(16.0).contains(canvas.transform(rect, &data).project(data.places.at(i)))); }
    }

    #[test]
    fn refreshed_entries_are_quiet_but_new_connections_get_a_single_arrival() {
        let mut canvas = Canvas::default();
        let one = scene(&["a", "b"]);
        canvas.receive(&one, 1.0);
        assert!(!canvas.arriving("a"));
        let two = scene(&["c", "b", "a"]);
        canvas.receive(&two, 3.0);
        assert!(canvas.arriving("c"));
        assert!(!canvas.arriving("a"));
        canvas.receive(&two, 4.0);
        assert_eq!(canvas.since, 3.0);
        canvas.moved.insert("c".into(), vec2(50.0, 0.0));
        canvas.receive(&one, 5.0);
        assert!(!canvas.moved.contains_key("c"));
        assert!(!canvas.arriving("a"));
    }

    #[test]
    fn a_first_message_grows_into_a_blank_map_and_forgotten_positions_are_dropped() {
        let mut canvas = Canvas::default();
        let empty = scene(&[]);
        let single = scene(&["first"]);
        canvas.receive(&empty, 1.0);
        canvas.receive(&single, 2.0);
        assert!(canvas.arriving("first"));
        canvas.pan = vec2(1080.0, -160.0);
        canvas.moved.insert("first".into(), vec2(40.0, 0.0));
        canvas.receive(&empty, 3.0);
        assert!(canvas.positions.is_empty() && canvas.previous.is_empty() && canvas.moved.is_empty());
        assert_eq!(canvas.pan, Vec2::ZERO);
        canvas.receive(&scene(&["new"]), 4.0);
        assert!(canvas.arriving("new"));
    }

    #[test]
    fn captions_never_cover_a_point_another_caption_or_the_edge() {
        let bounds = Rect::from_min_size(Pos2::ZERO, vec2(280.0, 200.0));
        let p = pos2(120.0, 90.0);
        let size = vec2(90.0, 20.0);
        let mut taken = vec![Rect::from_center_size(p, vec2(20.0, 20.0))];
        let first = label_rect(bounds, p, 10.0, size, &taken).unwrap();
        taken.push(first);
        let second = label_rect(bounds, p, 10.0, size, &taken).unwrap();
        assert!(!second.intersects(first) && bounds.contains_rect(second));
        assert!(label_rect(bounds, p, 10.0, vec2(350.0, 30.0), &taken).is_none());
    }
}
