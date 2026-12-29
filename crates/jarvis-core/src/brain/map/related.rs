//! Connections between visible texts are hints, never evidence of what Anton was told.

use super::{Edge, Graph, Relation};
use crate::brain::text;
use std::collections::{BTreeMap, HashSet};

/// Keep the spelling in the message, even when its Swedish ending differs from the other one.
fn terms(line: &str) -> BTreeMap<String, &str> {
    let mut terms = BTreeMap::new();
    for token in line.split(|c: char| !c.is_alphabetic()).filter(|w| w.chars().count() >= 4).take(100) {
        if let Some(word) = text::words(token).first() {
            terms.entry(word.stem.clone()).or_insert(token);
        }
    }
    terms
}

/// Work solely on this chat's already filtered nodes. Prefer two specific shared terms to a
/// single long one. Ignore words used almost everywhere and cap suggestions at both ends.
pub(super) fn connect(graph: &mut Graph) {
    let size = graph.nodes.len();
    let mut mentions = BTreeMap::<String, Vec<(usize, &str)>>::new();
    for (i, node) in graph.nodes.iter().enumerate() {
        for (stem, word) in terms(&node.text) {
            mentions.entry(stem).or_default().push((i, word));
        }
    }
    let known: HashSet<_> = graph.edges.iter().map(|e| (e.a.min(e.b), e.a.max(e.b))).collect();
    let mut overlaps = BTreeMap::<(usize, usize), Vec<(usize, &str)>>::new();
    for group in mentions.values() {
        if !(2..=(size / 3).clamp(2, 12)).contains(&group.len()) { continue; }
        for (index, &(a, word)) in group.iter().enumerate() {
            for &(b, _) in &group[index + 1..] {
                if !known.contains(&(a, b)) {
                    overlaps.entry((a, b)).or_default().push((group.len(), word));
                }
            }
        }
    }

    let mut candidates = Vec::new();
    for ((a, b), mut common) in overlaps {
        if common.len() == 1 && (common[0].0 > 3 || common[0].1.chars().count() < 8) { continue; }
        common.sort_by_key(|&(count, word)| (count, std::cmp::Reverse(word.chars().count())));
        let score: usize = common.iter().take(3).map(|(count, _)| 120 / count).sum();
        let reason = common.iter().take(3).map(|w| w.1).collect::<Vec<_>>().join(", ");
        candidates.push((std::cmp::Reverse(score), a, b, reason));
    }
    candidates.sort_unstable();
    let mut degree = vec![0; size];
    for (_, a, b, words) in candidates {
        if degree[a] >= 3 || degree[b] >= 3 { continue; }
        graph.edges.push(Edge { a, b, relation: Relation::Related(words) });
        degree[a] += 1;
        degree[b] += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brain::map::{Kind, Node};

    fn sample(lines: &[&str]) -> Graph {
        let nodes = lines.iter().enumerate().map(|(i, line)| Node {
            id: format!("m:{i}"), kind: Kind::Message, from: Some(crate::model::USER.into()), text: line.to_string(),
            at: 100 - i as i64, source: Some(i.to_string()), pinned: false,
        }).collect();
        Graph { nodes, edges: Vec::new() }
    }

    #[test]
    fn inflections_keep_readable_spelling_and_do_not_invent_provenance() {
        let mut graph = sample(&[
            "Fakturorna för blåbärsodlingen är här.",
            "Skriv ut fakturan för blåbärsodlingen.",
            "Skriv ut en lista med telefonnummer.",
        ]);
        connect(&mut graph);
        assert_eq!(graph.edges.len(), 1);
        let edge = &graph.edges[0];
        assert_eq!((edge.a, edge.b), (0, 1));
        let Relation::Related(ref words) = edge.relation else { panic!("guessed a source") };
        assert!(words.contains("blåbärsodlingen") && words.contains("Fakturorna"), "{words}");
    }

    #[test]
    fn a_real_relation_wins_and_filler_is_not_a_topic() {
        let mut graph = sample(&[
            "Projektet 2026, gör alltid en databasbackup",
            "Projektet 2026, gör en databasbackup",
            "Projektet 2026, gör det du kan",
            "Projektet 2026, gör det du vill",
            "Projektet 2026, gör det i dag",
        ]);
        graph.edges.push(Edge { a: 1, b: 0, relation: Relation::Source });
        connect(&mut graph);
        assert_eq!(graph.edges, [Edge { a: 1, b: 0, relation: Relation::Source }]);
    }

    #[test]
    fn a_distinctive_term_can_link_two_chats_entries_but_not_fill_a_dense_graph() {
        let mut graph = sample(&["Kolla skattkistan", "Öppna skattkistan", "Gå ut"]);
        connect(&mut graph);
        assert_eq!(graph.edges, [Edge { a: 0, b: 1, relation: Relation::Related("skattkistan".into()) }]);

        let mut crowded = sample(&["Hej igen ritningsnummer 123 och abonnemang"; 64]);
        connect(&mut crowded);
        assert!(crowded.edges.is_empty());
    }
}
