//! Note lengths for tempo-synced times ("1/8 dotted" etc.), shared by effects.
//!
//! T = triplet (three in the time of two: 2/3 as long), D = dotted (half as long
//! again: 3/2 as long). A bar is taken to be 4 beats.

/// Labels for a `Unit::Choice` parameter, and the length of each in beats.
pub const DIVISION_LABELS: &[&str] = &[
    "1/32", "1/16T", "1/16", "1/16D", "1/8T", "1/8", "1/8D", "1/4T", "1/4", "1/4D", "1/2", "1 bar",
];
const DIVISION_BEATS: [f64; 12] = [
    0.125,
    1.0 / 6.0,
    0.25,
    0.375,
    1.0 / 3.0,
    0.5,
    0.75,
    2.0 / 3.0,
    1.0,
    1.5,
    2.0,
    4.0,
];

/// Length in beats of division `index` (a parameter value).
pub fn division_beats(index: f32) -> f64 {
    DIVISION_BEATS[(index.round().max(0.0) as usize).min(DIVISION_BEATS.len() - 1)]
}

/// Seconds in `beats` at `bpm`.
pub fn beats_to_seconds(beats: f64, bpm: f64) -> f64 {
    beats * 60.0 / bpm.max(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn divisions_line_up_with_their_labels() {
        assert_eq!(DIVISION_LABELS.len(), DIVISION_BEATS.len());
        let at = |label: &str| DIVISION_LABELS.iter().position(|l| *l == label).unwrap() as f32;
        // At 120 BPM a beat is 0.5 s: a dotted eighth is 0.375 s.
        assert!((beats_to_seconds(division_beats(at("1/8D")), 120.0) - 0.375).abs() < 1e-12);
        assert_eq!(division_beats(at("1 bar")), 4.0);
        assert_eq!(division_beats(99.0), 4.0);
    }
}
