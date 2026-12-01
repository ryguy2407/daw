//! Helpers shared by the built-in instruments.

use engine::{Curve, ParamDef, Unit};

/// Shorthand for writing parameter tables.
pub const fn p(
    key: &'static str,
    name: &'static str,
    min: f32,
    max: f32,
    default: f32,
    unit: Unit,
    curve: Curve,
) -> ParamDef {
    ParamDef {
        key,
        name,
        min,
        max,
        default,
        unit,
        curve,
    }
}

/// Decibels to a gain multiplier; the bottom of the volume range (-60 dB) is silence.
pub fn db_to_gain(db: f32) -> f32 {
    if db <= -60.0 {
        0.0
    } else {
        10f32.powf(db / 20.0)
    }
}

/// What the voice picker needs to know about one voice.
pub struct VoiceState {
    pub note: u8,
    /// Still making sound (any envelope stage but idle).
    pub active: bool,
    /// Key released, fading out.
    pub releasing: bool,
    /// Current envelope level, 0..1.
    pub level: f32,
    /// Higher = started more recently.
    pub age: u64,
}

/// Pick a voice for a new note: the same note if it's already sounding (so repeated
/// notes don't pile up), else a free voice, else the quietest releasing voice, else
/// the oldest one. `state(i)` describes voice `i` of `count`.
pub fn pick_voice(note: u8, count: usize, state: impl Fn(usize) -> VoiceState) -> usize {
    let all = || (0..count).map(|i| (i, state(i)));
    all()
        .find(|(_, s)| s.active && s.note == note)
        .or_else(|| all().find(|(_, s)| !s.active))
        .or_else(|| {
            all()
                .filter(|(_, s)| s.releasing)
                .min_by(|a, b| a.1.level.total_cmp(&b.1.level))
        })
        .or_else(|| all().min_by_key(|(_, s)| s.age))
        .map_or(0, |(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(note: u8, active: bool, releasing: bool, level: f32, age: u64) -> VoiceState {
        VoiceState {
            note,
            active,
            releasing,
            level,
            age,
        }
    }

    #[test]
    fn picking_order() {
        let voices = [
            st(60, true, false, 1.0, 5),
            st(62, true, true, 0.3, 1),
            st(64, true, true, 0.1, 2),
            st(65, false, false, 0.0, 0),
        ];
        let pick = |note, n| {
            pick_voice(note, n, |i| {
                let v = &voices[i];
                st(v.note, v.active, v.releasing, v.level, v.age)
            })
        };
        assert_eq!(pick(62, 4), 1, "same note first");
        assert_eq!(pick(70, 4), 3, "then a free voice");
        assert_eq!(pick(70, 3), 2, "then the quietest releasing one");
        assert_eq!(pick(70, 1), 0, "then the oldest");
    }
}
