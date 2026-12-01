//! Snapping pitches to the notes of a scale ("pitch quantise", the auto-tune effect).

/// Which of the 12 notes (counting up from the key) are in the scale, one bit each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scale(pub u16);

impl Scale {
    pub const CHROMATIC: Scale = Scale(0b1111_1111_1111);
    /// Steps 0 2 4 5 7 9 11 (do re mi fa so la ti).
    pub const MAJOR: Scale = Scale(0b1010_1011_0101);
    /// Natural minor: 0 2 3 5 7 8 10.
    pub const MINOR: Scale = Scale(0b0101_1010_1101);
    /// 0 2 4 7 9.
    pub const MAJOR_PENTATONIC: Scale = Scale(0b0010_1001_0101);
    /// 0 3 5 7 10.
    pub const MINOR_PENTATONIC: Scale = Scale(0b0100_1010_1001);

    /// Is this MIDI note in the scale, in the given key (0 = C, 1 = C#, ... 11 = B)?
    pub fn contains(self, note: i32, key: i32) -> bool {
        let step = (note - key).rem_euclid(12);
        self.0 & (1 << step) != 0
    }

    /// The scale note closest to a (fractional) MIDI note.
    pub fn nearest(self, note: f32, key: i32) -> f32 {
        if self.0 & 0xfff == 0 {
            return note; // empty scale: leave it alone
        }
        let centre = note.round() as i32;
        let mut best = centre;
        let mut best_dist = f32::MAX;
        for offset in -6..=6 {
            let n = centre + offset;
            let dist = (n as f32 - note).abs();
            if self.contains(n, key) && dist < best_dist {
                best = n;
                best_dist = dist;
            }
        }
        best as f32
    }
}

/// Snaps a stream of pitches to a scale, with *hysteresis*: it only moves to a new note
/// once the singer is clearly closer to it, so a voice wobbling between two notes
/// doesn't make the output flicker back and forth.
#[derive(Debug, Clone)]
pub struct Quantizer {
    held: Option<f32>,
}

/// How much closer (in semitones) a new note must be before switching to it.
const HYSTERESIS: f32 = 0.2;

impl Quantizer {
    pub fn new() -> Self {
        Self { held: None }
    }

    pub fn reset(&mut self) {
        self.held = None;
    }

    /// `scale = None` means no snapping (free pitch).
    pub fn quantize(&mut self, note: f32, scale: Option<Scale>, key: i32) -> f32 {
        let Some(scale) = scale else {
            self.held = None;
            return note;
        };
        let nearest = scale.nearest(note, key);
        let keep = match self.held {
            Some(held) if scale.contains(held as i32, key) => {
                (held - note).abs() <= (nearest - note).abs() + HYSTERESIS
            }
            _ => false,
        };
        if !keep {
            self.held = Some(nearest);
        }
        self.held.unwrap_or(nearest)
    }
}

impl Default for Quantizer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_have_the_right_notes() {
        let notes = |s: Scale, key| (60..72).filter(|&n| s.contains(n, key)).collect::<Vec<_>>();
        assert_eq!(notes(Scale::MAJOR, 0), [60, 62, 64, 65, 67, 69, 71]);
        assert_eq!(notes(Scale::MINOR, 9), [60, 62, 64, 65, 67, 69, 71]); // A minor
        assert_eq!(notes(Scale::MAJOR_PENTATONIC, 0), [60, 62, 64, 67, 69]);
        assert_eq!(notes(Scale::MINOR_PENTATONIC, 2), [60, 62, 65, 67, 69]); // D
        assert_eq!(notes(Scale::CHROMATIC, 5).len(), 12);
    }

    #[test]
    fn snaps_to_the_nearest_scale_note() {
        assert_eq!(Scale::CHROMATIC.nearest(60.4, 0), 60.0);
        assert_eq!(Scale::CHROMATIC.nearest(60.6, 0), 61.0);
        assert_eq!(Scale::MAJOR.nearest(61.4, 0), 62.0); // C# -> D (D is closer)
        assert_eq!(Scale::MAJOR.nearest(65.9, 0), 65.0); // flat F# -> F
        assert_eq!(Scale::MAJOR.nearest(66.2, 0), 67.0); // sharp F# -> G
        assert_eq!(Scale::MAJOR.nearest(47.4, 0), 47.0); // B below middle C
        assert_eq!(Scale::MINOR_PENTATONIC.nearest(64.0, 9), 64.0); // E in A minor pent.
    }

    #[test]
    fn hysteresis_stops_flicker() {
        let mut q = Quantizer::new();
        let s = Some(Scale::CHROMATIC);
        assert_eq!(q.quantize(60.0, s, 0), 60.0);
        // Wobbling around the midpoint stays put...
        for n in [60.55, 60.45, 60.6, 60.5] {
            assert_eq!(q.quantize(n, s, 0), 60.0, "{n}");
        }
        // ...until clearly on the next note.
        assert_eq!(q.quantize(60.75, s, 0), 61.0);
        assert_eq!(q.quantize(60.4, s, 0), 61.0);
        // Free mode passes through.
        assert_eq!(q.quantize(60.3, None, 0), 60.3);
    }
}
