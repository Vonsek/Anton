//! Scores are cosines, not probabilities. A good match still needs to beat the alternative.
const MINIMUM: f32 = 0.60;
const MARGIN: f32 = 0.15;
const ALONE: f32 = 0.80;

/// Rank only available scores, then resolve the original source index.
pub(in crate::brain) fn scored_winner(scores: &[Option<f32>]) -> Option<usize> {
    let (indices, available): (Vec<_>, Vec<_>) = scores.iter().enumerate()
        .filter_map(|(i, score)| score.map(|value| (i, value))).unzip();
    winner(&available).map(|i| indices[i])
}

/// Calibrated against the development examples only. Be stricter when we
/// cannot compare against a runner-up. Two near-ties leave recall alone.
fn winner(scores: &[f32]) -> Option<usize> {
    let mut best = None;
    let (mut top, mut second) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
    for (i, &score) in scores.iter().enumerate() {
        if !(-1.00001..=1.00001).contains(&score) { return None; }
        if score > top {
            second = top;
            top = score;
            best = Some(i);
        } else {
            second = second.max(score);
        }
    }
    let floor = if scores.len() == 1 { ALONE } else { MINIMUM };
    best.filter(|_| top >= floor && top - second >= MARGIN)
}

#[cfg(test)]
mod tests;
