//! World positions only. Recompute on a topology change, never on a paint or text edit.
use egui::{Pos2, Rect, Vec2, pos2, vec2};
use jarvis_core::brain::map::{Graph, Relation};

#[derive(Clone, Default)]
pub(super) struct Places {
    // Sorted by id, with repeated ids kept as distinct occurrences.
    ids: Vec<String>,
    links: Vec<(usize, usize, bool)>,
    points: Vec<Pos2>,
    index: Vec<usize>,
}

impl Places {
    pub(super) fn at(&self, index: usize) -> Pos2 {
        self.points[self.index[index]]
    }

    pub(super) fn bounds(&self) -> Rect {
        extent(&self.points).expand(0.5)
    }

    pub(super) fn sync(&mut self, graph: &Graph) {
        let n = graph.nodes.len();
        let mut order: Vec<_> = (0..n).collect();
        order.sort_by_key(|&i| &graph.nodes[i].id);
        self.index.resize(n, 0);
        for (slot, &i) in order.iter().enumerate() {
            self.index[i] = slot;
        }
        let ids: Vec<_> = order.iter().map(|&i| graph.nodes[i].id.clone()).collect();
        let mut links = Vec::new();
        for edge in &graph.edges {
            if edge.a >= n || edge.b >= n || edge.a == edge.b { continue; }
            let (a, b) = (self.index[edge.a], self.index[edge.b]);
            let weak = matches!(&edge.relation, Relation::Related(_));
            links.push((a.min(b), a.max(b), weak));
        }
        links.sort_unstable();
        // A structural link sorts first and outweighs all hints between this pair.
        links.dedup_by_key(|link| (link.0, link.1));
        if self.ids == ids && self.links == links { return; }

        let mut previous = self.ids.iter().zip(&self.points).peekable();
        let mut anchors = Vec::with_capacity(n);
        for id in &ids {
            while previous.peek().is_some_and(|(key, _)| *key < id) { previous.next(); }
            anchors.push(previous.next_if(|(key, _)| *key == id).map(|(_, p)| *p));
        }
        self.ids = ids;
        self.links = links;
        self.points = solve(&anchors, &self.links);
    }
}

fn extent(points: &[Pos2]) -> Rect {
    let first = points.first().copied().unwrap_or(Pos2::ZERO);
    let mut rect = Rect::from_min_max(first, first);
    for &p in points { rect.extend_with(p); }
    rect
}

// Two incommensurate steps scatter seeds without a random generator or rows.
fn seed(i: usize, n: usize) -> Pos2 {
    let t = (i + 1) as f32;
    let x = (t * 0.7548777).fract() - 0.5;
    let y = (t * 0.5698403).fract() - 0.5;
    (vec2(x * 114.0, y * 79.0) * (n as f32).sqrt()).to_pos2()
}

fn direction(i: usize) -> Vec2 {
    let (y, x) = (i as f32 * 2.3999631).sin_cos();
    vec2(x, y)
}

fn solve(anchors: &[Option<Pos2>], links: &[(usize, usize, bool)]) -> Vec<Pos2> {
    let n = anchors.len();
    if n < 2 { return vec![Pos2::ZERO; n]; }
    let fresh = anchors.iter().all(Option::is_none);
    let mut points: Vec<_> = anchors.iter().enumerate()
        .map(|(i, p)| p.unwrap_or_else(|| seed(i, n))).collect();
    let mut degree = vec![0.0_f32; n];
    let mut placed: Vec<_> = anchors.iter().map(Option::is_some).collect();
    // Plant close relatives together before letting distant groups interact.
    for &(a, b, weak) in links {
        let weight = if weak { 0.2 } else { 1.0 };
        degree[a] += weight;
        degree[b] += weight;
        if weak { continue; }
        let (root, child) = if placed[b] { (b, a) } else { (a, b) };
        if !placed[child] {
            points[child] = points[root] + direction(child + 3 * root) * 96.0;
            placed[child] = true;
            placed[root] = true;
        }
    }
    let mut forces = vec![Vec2::ZERO; n];
    let mut velocity = vec![Vec2::ZERO; n];
    for iteration in 0..128 {
        for (i, p) in points.iter().enumerate() {
            forces[i] = match anchors[i] {
                Some(anchor) => (anchor - *p) * 0.55,
                None => vec2(-0.009 * p.x, -0.018 * p.y),
            };
        }
        for i in 0..n {
            for j in 0..i {
                let delta = points[i] - points[j];
                let distance = delta.length();
                if distance >= 164.0 { continue; }
                let unit = if distance > 0.001 { delta / distance } else { direction(i + j) };
                let push = unit * (0.092 * (164.0 - distance) + (62.0 - distance).max(0.0));
                forces[i] += push;
                forces[j] -= push;
            }
        }
        for &(a, b, weak) in links {
            let delta = points[b] - points[a];
            let d = delta.length().max(0.001);
            let (rest, stiffness) = if weak { (142.0, 0.075) } else { (84.0, 0.42) };
            let spring = delta * (stiffness * (d - rest) / d);
            forces[a] += spring;
            forces[b] -= spring;
        }
        let limit = 14.0 - iteration as f32 * 0.1;
        for i in 0..n {
            // A hub has more inertia, so many simultaneous pulls cannot fling it away.
            let step = velocity[i] * 0.57 + forces[i] * (0.42 / (1.0 + degree[i] * 0.32));
            velocity[i] = step * (limit / step.length().max(limit));
            points[i] += velocity[i];
        }
    }
    if fresh {
        let rect = extent(&points);
        let ratio = rect.width() / rect.height().max(1.0);
        let stretch = if n >= 8 { (1.45 / ratio).clamp(0.72, 1.45).sqrt() } else { 1.0 };
        for p in &mut points {
            let v = *p - rect.center();
            *p = pos2(v.x * stretch, v.y / stretch);
        }
    }
    separate(&mut points);
    points
}

fn separate(points: &mut [Pos2]) {
    // Project collisions apart even when many springs all point at one hub.
    for _ in 0..64 {
        let mut close = false;
        for i in 0..points.len() {
            for j in 0..i {
                let delta = points[i] - points[j];
                if delta.length_sq() >= 52.0 * 52.0 { continue; }
                let d = delta.length();
                let unit = if d > 0.001 { delta / d } else { direction(i + j) };
                let shift = unit * ((52.1 - d) * 0.5);
                points[i] += shift;
                points[j] -= shift;
                close = true;
            }
        }
        if !close { break; }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jarvis_core::brain::map::{Edge, Kind, Node};

    fn sample(n: usize) -> Graph {
        let mut graph = Graph::default();
        for i in 0..n {
            graph.nodes.push(Node {
                id: format!("memory-{i}"), kind: Kind::Message, text: "same".into(),
                from: None, at: 0, source: None, pinned: false,
            });
        }
        graph
    }

    fn layout(graph: &Graph) -> Places {
        let mut places = Places::default();
        places.sync(graph);
        places
    }

    fn spaced(places: &Places, n: usize) {
        let bounds = places.bounds();
        assert!(bounds.width().is_finite() && bounds.height().is_finite());
        for i in 0..n {
            assert!(bounds.contains(places.at(i)));
            for j in 0..i {
                assert!(places.at(i).distance(places.at(j)) >= 48.0, "{i} touches {j}");
            }
        }
    }

    #[test]
    fn disconnected_points_fit_a_landscape_and_repeat_exactly() {
        for n in [0, 1, 2, 8, 41, 112] {
            let graph = sample(n);
            let first = layout(&graph);
            let second = layout(&graph);
            spaced(&first, n);
            for i in 0..n {
                assert_eq!(first.at(i), second.at(i));
            }
            if n >= 8 {
                let area = first.bounds();
                assert!((1.2..1.8).contains(&(area.width() / area.height())));
            }
        }
    }

    #[test]
    fn even_a_dense_hub_with_duplicate_ids_and_links_keeps_its_clearance() {
        let mut graph = sample(112);
        for i in 1..112 {
            graph.nodes[i].id = "duplicate".into();
            for j in [0, 0, i - 1, i / 2, i] {
                graph.edges.push(Edge { a: j, b: i, relation: Relation::Used });
            }
        }
        let mut places = layout(&graph);
        spaced(&places, 112);
        let last = places.at(111);
        places.sync(&graph);
        assert_eq!(places.at(111), last);
    }

    #[test]
    fn a_weak_bridge_keeps_two_source_groups_distinct() {
        let mut graph = sample(6);
        for (a, b) in [(0, 1), (0, 2), (1, 2), (3, 4), (3, 5), (4, 5)] {
            graph.edges.push(Edge { a, b, relation: Relation::Source });
        }
        graph.edges.push(Edge { a: 2, b: 3, relation: Relation::Related("topic".into()) });
        let p = layout(&graph);
        let center = |i| (p.at(i).to_vec2() + p.at(i + 1).to_vec2() + p.at(i + 2).to_vec2()) / 3.0;
        assert!((center(0) - center(3)).length() > p.at(0).distance(p.at(1)));
        spaced(&p, 6);
    }

    #[test]
    fn refresh_and_reordering_follow_ids_and_a_new_node_stays_local() {
        let mut graph = sample(12);
        graph.edges.push(Edge { a: 0, b: 3, relation: Relation::Source });
        let mut p = layout(&graph);
        let original = p.clone();
        graph.nodes.swap(0, 1);
        graph.edges[0].a = 1;
        graph.nodes[1].text.push('!');
        p.sync(&graph);
        assert_eq!(p.at(1), original.at(0));
        assert_eq!(p.at(0), original.at(1));
        graph.nodes.push(sample(13).nodes.pop().unwrap());
        graph.edges.push(Edge { a: 1, b: 12, relation: Relation::Used });
        p.sync(&graph);
        spaced(&p, 13);
        assert!(p.at(1).distance(original.at(0)) < 45.0);
        assert!(p.at(1).distance(p.at(12)) < 165.0);
    }
}
