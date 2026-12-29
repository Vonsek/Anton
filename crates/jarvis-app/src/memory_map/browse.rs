//! Ephemeral selection and history in a single open chat.

use jarvis_core::brain::map::{Edge, Graph, Kind, Relation, RECENT_NOTES};
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct Browse {
    pub query: String,
    pub memories_only: bool,
    pub hide_word_links: bool,
    selected: Option<String>,
    observed: HashSet<String>,
    pending: HashSet<String>,
    last_save: Option<i64>,
    // At the right edge, follow new entries. Otherwise stay on a stable entry,
    // even when new activity displaces it from its old index.
    until: Option<(i64, String)>,
}

pub(super) struct Shown {
    pub list: Vec<usize>,
    visible: Vec<bool>,
    hide_word_links: bool,
    pub selected: Option<usize>,
    pub messages: usize,
    pub memories: usize,
    pub new_memories: usize,
}

impl Shown {
    pub fn connects(&self, edge: &Edge) -> bool {
        self.visible[edge.a] && self.visible[edge.b]
            && !(self.hide_word_links && matches!(&edge.relation, Relation::Related(_)))
    }
}

impl Browse {
    /// Only keep identities from this open chat. Older entries can move
    /// into a full window when a newer one is forgotten or replaced.
    pub fn observe(&mut self, graph: &Graph) {
        let mut current = HashSet::new();
        let mut newest = self.last_save.unwrap_or(i64::MIN);
        // Search can append older matches. They did not just arrive, even
        // when an import gave every entry the same timestamp.
        for node in graph.nodes.iter().filter(|n| n.kind != Kind::Message).take(RECENT_NOTES) {
            if self.last_save.is_some_and(|at| node.at >= at) && !self.observed.contains(&node.id) {
                self.pending.insert(node.id.clone());
            }
            current.insert(node.id.clone());
            newest = newest.max(node.at);
        }
        self.pending.retain(|id| current.contains(id));
        self.observed = current;
        self.last_save = Some(newest);
        if graph.nodes.is_empty() { self.seek(graph, 0); }
    }

    pub fn select(&mut self, graph: &Graph, index: usize) {
        self.pending.remove(&graph.nodes[index].id);
        self.selected = Some(graph.nodes[index].id.clone());
    }

    pub fn select_new(&mut self, graph: &Graph, shown: &Shown) {
        if let Some(i) = shown.list.iter().copied().find(|&i| self.pending.contains(&graph.nodes[i].id)) {
            self.select(graph, i);
        }
    }

    pub fn live(&self) -> bool { self.until.is_none() }

    pub fn seek(&mut self, graph: &Graph, count: usize) {
        let length = graph.nodes.len();
        self.until = (count < length && length > 0).then(|| {
            let node = &graph.nodes[length - count.max(1)];
            (node.at, node.id.clone())
        });
    }

    pub fn start(&self, graph: &Graph) -> usize {
        let Some((at, id)) = &self.until else { return 0 };
        graph.nodes.iter().position(|node| node.at == *at && node.id == *id)
            .unwrap_or_else(|| graph.nodes.partition_point(|node| node.at >= *at))
    }

    pub fn shown(&self, graph: &Graph) -> Shown {
        let query = self.query.trim().to_lowercase();
        let mut visible = vec![false; graph.nodes.len()];
        let mut list = Vec::new();
        let (mut selected, mut first_memory, mut messages) = (None, None, 0);
        for (i, node) in graph.nodes.iter().enumerate().skip(self.start(graph)) {
            if self.memories_only && node.kind == Kind::Message { continue; }
            if !query.is_empty() && !node.text.to_lowercase().contains(&query) { continue; }
            if self.selected.as_ref() == Some(&node.id) { selected = Some(i); }
            if node.kind == Kind::Message { messages += 1; }
            else { first_memory.get_or_insert(i); }
            list.push(i);
            visible[i] = true;
        }
        let selected = selected.or(first_memory).or_else(|| list.first().copied());
        let new_memories = list.iter().filter(|&&i| self.pending.contains(&graph.nodes[i].id)).count();
        Shown { memories: list.len() - messages, list, selected, messages, visible, new_memories,
            hide_word_links: self.hide_word_links }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jarvis_core::brain::map::Node;

    fn graph() -> Graph {
        let mut graph = Graph::default();
        for (i, (kind, text)) in [
            (Kind::Message, "Nytt samtal"),
            (Kind::Private, "Resan till Göteborg"),
            (Kind::Rule, "Skriv på svenska"),
            (Kind::Message, "Planera resan"),
        ].into_iter().enumerate() {
            graph.nodes.push(Node {
                id: i.to_string(), kind, text: text.into(), at: 40 - i as i64,
                from: None, source: None, pinned: false,
            });
        }
        graph
    }

    #[test]
    fn search_and_filter_never_leave_the_wrong_detail_visible() {
        let mut graph = graph();
        let mut browse = Browse::default();
        browse.select(&graph, 1);
        assert_eq!(browse.shown(&graph).selected, Some(1));
        browse.query = "  RESAN ".into();
        assert_eq!(browse.shown(&graph).list, [1, 3]);
        browse.memories_only = true;
        assert_eq!(browse.shown(&graph).list, [1]);
        graph.nodes.remove(1);
        assert_eq!(browse.shown(&graph).selected, None);
        assert!(browse.shown(&graph).list.is_empty());
        browse.query.clear();
        let visible = browse.shown(&graph);
        assert_eq!((visible.messages, visible.memories), (0, 1));
        assert_eq!(visible.selected, Some(1));
    }

    #[test]
    fn paused_history_stays_on_the_same_event_across_new_arrivals_and_forgetting() {
        let mut graph = graph();
        let mut browse = Browse::default();
        browse.seek(&graph, 2);
        browse.select(&graph, 3);
        assert_eq!(browse.shown(&graph).list, [2, 3]);
        let mut newest = graph.nodes[0].clone();
        newest.id = "new".into();
        newest.at += 1;
        graph.nodes.insert(0, newest);
        let mut visible = browse.shown(&graph);
        assert_eq!(visible.list, [3, 4]);
        assert_eq!(visible.selected, Some(4));
        graph.nodes.remove(3);
        visible = browse.shown(&graph);
        assert_eq!(visible.list, [3]);
        browse.seek(&graph, graph.nodes.len());
        assert_eq!(browse.shown(&graph).list, [0, 1, 2, 3]);
        assert!(browse.live());
    }

    #[test]
    fn new_memories_can_be_reviewed_without_replacing_the_selection_or_revealing_hidden_text() {
        let mut graph = graph();
        let mut browse = Browse::default();
        browse.observe(&graph);
        assert_eq!(browse.shown(&graph).new_memories, 0);
        browse.select(&graph, 2);
        let mut note = graph.nodes[1].clone();
        note.id = "p:new".into();
        note.text = "Ta med biljetten".into();
        note.at = 42;
        graph.nodes.insert(0, note);
        browse.observe(&graph);
        browse.observe(&graph);
        assert_eq!(browse.shown(&graph).selected, Some(3));
        assert_eq!(browse.shown(&graph).new_memories, 1);
        browse.query = "Göteborg".into();
        assert_eq!(browse.shown(&graph).new_memories, 0);
        browse.query.clear();
        browse.seek(&graph, 4);
        assert_eq!(browse.shown(&graph).new_memories, 0);
        browse.seek(&graph, 5);
        let shown = browse.shown(&graph);
        browse.select_new(&graph, &shown);
        assert_eq!(browse.shown(&graph).selected, Some(0));
        assert_eq!(browse.shown(&graph).new_memories, 0);
    }

    #[test]
    fn first_save_counts_but_backfill_after_forgetting_and_incoming_messages_do_not() {
        let mut browse = Browse::default();
        browse.observe(&Graph::default());
        let mut graph = graph();
        let older = graph.nodes.remove(2);
        browse.observe(&graph);
        assert_eq!(browse.shown(&graph).new_memories, 1);
        graph.nodes.remove(1);
        graph.nodes.insert(1, older);
        browse.observe(&graph);
        assert_eq!(browse.shown(&graph).new_memories, 0);
        // Distinct writes can share a millisecond.
        let mut next = graph.nodes[1].clone();
        next.id = "l:other".into();
        next.at = 39;
        graph.nodes.insert(1, next);
        browse.observe(&graph);
        assert_eq!(browse.shown(&graph).new_memories, 1);
        browse.select(&graph, 1);
        assert_eq!(browse.shown(&graph).new_memories, 0);
    }

    #[test]
    fn hiding_word_matches_leaves_the_saved_connections_and_selection_intact() {
        let mut graph = graph();
        graph.edges.push(Edge { a: 1, b: 3, relation: Relation::Source });
        graph.edges.push(Edge { a: 2, b: 0, relation: Relation::Used });
        graph.edges.push(Edge { a: 1, b: 0, relation: Relation::Related("samtal".into()) });
        let mut browse = Browse::default();
        let before = browse.shown(&graph);
        assert!(graph.edges.iter().all(|edge| before.connects(edge)));
        browse.hide_word_links = true;
        let after = browse.shown(&graph);
        assert_eq!(before.selected, after.selected);
        assert!(after.connects(&graph.edges[0]) && after.connects(&graph.edges[1]));
        assert!(!after.connects(&graph.edges[2]));
        browse.memories_only = true;
        let memories = browse.shown(&graph);
        assert!(!graph.edges.iter().any(|edge| memories.connects(edge)));
    }

    #[test]
    fn ties_in_the_timeline_are_distinguished_and_empty_maps_are_valid() {
        let mut graph = graph();
        for node in &mut graph.nodes { node.at = 1; }
        let mut browse = Browse::default();
        browse.seek(&graph, 1);
        assert_eq!(browse.shown(&graph).list, [3]);
        graph.nodes.clear();
        assert_eq!(browse.shown(&graph).selected, None);
        browse.seek(&graph, 0);
        assert!(browse.live());
    }
}
