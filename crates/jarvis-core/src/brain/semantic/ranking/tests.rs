use super::*;

#[test]
fn missing_vectors_neither_shift_indices_nor_count_as_competitors() {
    assert_eq!(scored_winner(&[None, Some(0.82), Some(0.24)]), Some(1));
    assert_eq!(scored_winner(&[Some(0.65), None]), None);
    assert_eq!(scored_winner(&[None, None]), None);
    assert_eq!(scored_winner(&[Some(0.66), None, Some(0.75)]), None);
    assert_eq!(scored_winner(&[None, Some(0.84), Some(f32::NAN)]), None);
}

#[test]
fn require_both_similarity_and_a_clear_margin() {
    assert_eq!(winner(&[0.4, 0.84, 0.08]), Some(1));
    assert_eq!(winner(&[0.09, 0.53, 0.29]), None);
    assert_eq!(winner(&[0.70, 0.78, 0.4]), None);
    assert_eq!(winner(&[0.9, 0.9]), None);
    assert_eq!(winner(&[]), None);
    assert_eq!(winner(&[0.70]), None);
    assert_eq!(winner(&[0.92]), Some(0));
    assert_eq!(winner(&[f32::NAN, 0.88]), None);
    assert_eq!(winner(&[0.88, f32::INFINITY]), None);
    assert_eq!(winner(&[1.2, 0.15]), None);
}
