//! Prefers the owner's own words while the speech model writes. A port of the phrase boosting
//! that Klang publishes with the model, which follows NVIDIA NeMo's boosting tree (Apache 2.0).

use std::collections::{HashMap, VecDeque};

#[derive(Default)]
struct Node {
    next: HashMap<usize, usize>,
    own: f32,
    sum: f32,
    end: bool,
    fail: usize,
}

pub struct Boost {
    nodes: Vec<Node>,
}

impl Boost {
    pub fn new(phrases: &[String], pieces: &[String]) -> Self {
        let mut tree = Boost { nodes: vec![Node::default()] };
        if phrases.is_empty() {
            return tree;
        }
        let ids: HashMap<&str, usize> = pieces.iter().enumerate().map(|(i, p)| (p.as_str(), i)).collect();
        for phrase in phrases {
            if let Some(tokens) = split(phrase, &ids) {
                tree.add(&tokens);
            }
        }
        tree.link();
        tree
    }

    fn add(&mut self, tokens: &[usize]) {
        let mut at = 0;
        for (i, token) in tokens.iter().enumerate() {
            let last = i + 1 == tokens.len();
            let sum = self.nodes[at].sum;
            at = match self.nodes[at].next.get(token).copied() {
                Some(child) => {
                    let node = &mut self.nodes[child];
                    node.own = node.own.max(1.0);
                    node.sum = sum + node.own;
                    node.end |= last;
                    child
                }
                None => {
                    let own = if i > 0 { 2.0 + ((i + 1) as f32).ln() } else { 1.0 };
                    self.nodes.push(Node { own, sum: sum + own, end: last, ..Default::default() });
                    let child = self.nodes.len() - 1;
                    self.nodes[at].next.insert(*token, child);
                    child
                }
            };
        }
    }

    /// Where to go on when a phrase was begun but not finished.
    fn link(&mut self) {
        let mut queue: VecDeque<usize> = self.nodes[0].next.values().copied().collect();
        while let Some(at) = queue.pop_front() {
            let next: Vec<(usize, usize)> = self.nodes[at].next.iter().map(|(t, c)| (*t, *c)).collect();
            for (token, child) in next {
                let mut fail = self.nodes[at].fail;
                while fail != 0 && !self.nodes[fail].next.contains_key(&token) {
                    fail = self.nodes[fail].fail;
                }
                self.nodes[child].fail = self.nodes[fail].next.get(&token).copied().unwrap_or(0);
                queue.push_back(child);
            }
        }
    }

    /// The best token after `place` in the tree, and the new place.
    pub fn choose(&self, place: usize, scores: &[f32]) -> (usize, usize) {
        let mut offers: Vec<(usize, f32, usize)> = Vec::new();
        let (mut at, mut back) = (place, 0.0);
        loop {
            let node = &self.nodes[at];
            for (token, child) in &node.next {
                if !offers.iter().any(|(t, ..)| t == token) {
                    offers.push((*token, back + self.nodes[*child].own, *child));
                }
            }
            if at == 0 {
                break;
            }
            if !node.end {
                back += self.nodes[node.fail].sum - node.sum;
            }
            at = node.fail;
        }
        let plain = super::engine::highest(scores);
        let mut best = (plain, scores[plain] + back, 0);
        // The offer for the plain winner counts instead of its bare score.
        if let Some((_, bonus, child)) = offers.iter().find(|(t, ..)| *t == plain) {
            best = (plain, scores[plain] + bonus, *child);
        }
        for (token, bonus, child) in offers {
            let score = scores.get(token).copied().unwrap_or(f32::NEG_INFINITY) + bonus;
            if score > best.1 {
                best = (token, score, child);
            }
        }
        (best.0, best.2)
    }
}

/// The model's own pieces for a phrase: join the pair that comes first in its list until none is left.
fn split(phrase: &str, ids: &HashMap<&str, usize>) -> Option<Vec<usize>> {
    let marked = format!("▁{}", phrase.split_whitespace().collect::<Vec<_>>().join("▁"));
    let mut parts: Vec<String> = marked.chars().map(String::from).collect();
    loop {
        let pair = (1..parts.len()).filter_map(|i| ids.get(format!("{}{}", parts[i - 1], parts[i]).as_str()).map(|id| (*id, i))).min();
        let Some((_, i)) = pair else { break };
        let right = parts.remove(i);
        parts[i - 1].push_str(&right);
    }
    parts.iter().map(|p| ids.get(p.as_str()).copied()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pieces() -> Vec<String> {
        ["<unk>", "▁A", "nt", "▁An", "on", "▁Ant", "▁", "A", "n", "t", "o", "x"].map(String::from).to_vec()
    }

    #[test]
    fn a_phrase_is_split_the_way_the_model_was_taught() {
        let pieces = pieces();
        let ids = pieces.iter().enumerate().map(|(i, p)| (p.as_str(), i)).collect();
        assert_eq!(split("Anton", &ids), Some(vec![5, 4]), "pairs join until none is left");
        assert_eq!(split("Åsa", &ids), None, "a word the model cannot write is left out");
    }

    #[test]
    fn a_known_word_wins_when_it_is_close_and_loses_when_it_is_not() {
        let pieces = pieces();
        let boost = Boost::new(&["Anton".into()], &pieces);
        let mut scores = vec![-20.0; pieces.len()];
        (scores[6], scores[5]) = (-1.0, -1.5);
        let (token, place) = boost.choose(0, &scores);
        assert_eq!(token, 5);
        // Half a phrase gives its bonus back when something else follows.
        let mut other = vec![-20.0; pieces.len()];
        (other[11], other[4]) = (0.0, -9.0);
        assert_eq!(boost.choose(place, &other), (11, 0));
        assert_eq!(Boost::new(&[], &pieces).choose(0, &scores), (6, 0));
    }
}
