//! Viterbi decoding for this pinned unigram vocabulary. SentencePiece still
//! owns normalization, IDs and scores. Look up prefixes of the actual input
//! instead of scanning every piece that starts with the same byte.
use super::reported;
use anyhow::{bail, ensure, Result};
use sentencepiece_rs::{ModelType, PieceType, SentencePieceProcessor};

pub(super) struct Unigram {
    max_bytes: usize,
    unknown: f32,
}

#[derive(Clone, Copy)]
struct Step {
    score: f32,
    start: usize,
    id: usize,
}

impl Unigram {
    pub(super) fn new(processor: &SentencePieceProcessor) -> Result<Self> {
        let model = processor.model();
        ensure!(model.model_type() == ModelType::Unigram && model.unk_id() == 0, "unsupported vocabulary");
        let (mut max_bytes, mut lowest) = (0, f32::INFINITY);
        for piece in model.pieces() {
            match piece.kind {
                PieceType::Normal => {
                    max_bytes = max_bytes.max(piece.piece.len());
                    lowest = lowest.min(piece.score);
                }
                PieceType::Control | PieceType::Unknown | PieceType::Unused => (),
                PieceType::UserDefined | PieceType::Byte => bail!("unsupported special symbols"),
            }
        }
        ensure!(max_bytes > 0 && lowest.is_finite(), "empty vocabulary");
        // SentencePiece applies a penalty of ten to an unknown character.
        Ok(Self { max_bytes, unknown: lowest - 10.0 })
    }

    pub(super) fn ids(&self, processor: &SentencePieceProcessor, text: &str) -> Result<Vec<usize>> {
        let input = processor.normalize(text).map_err(reported)?;
        ensure!(input.len() <= 8192, "normalized message too long");
        let model = processor.model();
        let mut path = vec![Step { score: f32::NEG_INFINITY, start: 0, id: 0 }; input.len() + 1];
        path[0].score = 0.0;
        for (start, ch) in input.char_indices() {
            let base = path[start].score;
            let single = start + ch.len_utf8();
            let ends = input[start..].char_indices().skip(1).map(|(i, _)| start + i)
                .chain(std::iter::once(input.len()));
            for end in ends.take_while(|&end| end - start <= self.max_bytes) {
                let piece = model.try_piece_to_id(&input[start..end])
                    .filter(|&id| model.pieces()[id].kind == PieceType::Normal);
                let (id, cost) = match piece {
                    Some(id) => (id, model.pieces()[id].score),
                    None if end == single => (0, self.unknown),
                    None => continue,
                };
                let score = base + cost;
                // Keep the earlier start when segmentations have equal scores.
                if score > path[end].score { path[end] = Step { score, start, id }; }
            }
        }
        let mut ids = Vec::new();
        let mut end = input.len();
        while end > 0 {
            let Step { score, start, id } = path[end];
            ensure!(score.is_finite() && start < end, "no token path");
            if id != 0 || ids.last() != Some(&0) { ids.push(id); }
            end = start;
        }
        ids.reverse();
        Ok(ids)
    }
}
