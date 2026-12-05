//! Songwriting helpers for the app's Songwriter panel: music theory, and generators
//! that turn a key and a chord progression into MIDI clips (chords, basslines and
//! melodies). Pure logic: no sound, no UI, nothing real-time.

pub mod bass;
pub mod chords;
pub mod melody;
pub mod theory;

use bass::BassSettings;
use chords::{PRESETS, ProgChord, Rhythm};
use melody::MelodySettings;
use theory::{Key, Voicing};

/// Most chords in a progression.
pub const MAX_CHORDS: usize = 16;
/// Longest a single chord may last, in beats.
pub const MAX_BEATS: f64 = 16.0;

/// Everything the Songwriter panel remembers, as saved in a set: the key, the
/// progression and how each part is made. Missing fields load as their defaults.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Settings {
    pub key: Key,
    /// Show the palette's chords as sevenths.
    pub sevenths: bool,
    pub rhythm: Rhythm,
    pub voicing: Voicing,
    pub progression: Vec<ProgChord>,
    /// The preset the progression came from, while unchanged.
    pub preset: Option<String>,
    pub bass: BassSettings,
    pub melody: MelodySettings,
    /// Which track each part's clip goes to, counted from 0 in the set's track
    /// order; None = the selected track.
    pub chords_to: Option<usize>,
    pub bass_to: Option<usize>,
    pub melody_to: Option<usize>,
}

impl Default for Settings {
    fn default() -> Self {
        let preset = &PRESETS[0];
        Self {
            key: Key::new(0, preset.scale),
            sevenths: false,
            rhythm: Rhythm::Quarters,
            voicing: Voicing::default(),
            progression: preset.progression(),
            preset: Some(preset.name.to_string()),
            bass: BassSettings::default(),
            melody: MelodySettings::default(),
            chords_to: None,
            bass_to: None,
            melody_to: None,
        }
    }
}

impl Settings {
    /// The same settings with anything out of range (from a hand-edited or damaged
    /// file) brought back into the range the panel allows.
    pub fn tidied(mut self) -> Self {
        self.key.tonic %= 12;
        self.voicing.center = self.voicing.center.clamp(36, 84);
        self.progression.truncate(MAX_CHORDS);
        for p in &mut self.progression {
            p.chord.root %= 12;
            p.beats = if p.beats.is_finite() {
                p.beats.clamp(1.0, MAX_BEATS)
            } else {
                4.0
            };
        }
        if self.progression.is_empty() {
            self.progression = Settings::default().progression;
            self.preset = None;
        }
        // Only keep the preset name if it's a real preset.
        if let Some(name) = &self.preset
            && !PRESETS.iter().any(|p| p.name == name)
        {
            self.preset = None;
        }
        self.bass.movement = finite_unit(self.bass.movement, 0.4);
        self.bass.low = self.bass.low.clamp(16, 52);
        self.melody.density = finite_unit(self.melody.density, 0.5);
        self.melody.leaps = finite_unit(self.melody.leaps, 0.3);
        self.melody.center = self.melody.center.clamp(48, 96);
        self
    }
}

fn finite_unit(x: f32, default: f32) -> f32 {
    if x.is_finite() {
        x.clamp(0.0, 1.0)
    } else {
        default
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_already_tidy() {
        assert_eq!(Settings::default().tidied(), Settings::default());
    }

    #[test]
    fn tidied_fixes_out_of_range_values() {
        let mut s = Settings {
            preset: Some("Not a preset".into()),
            ..Settings::default()
        };
        s.key.tonic = 14;
        s.voicing.center = 200;
        s.progression[0].beats = f64::NAN;
        s.progression[1].beats = 99.0;
        s.progression[2].chord.root = 13;
        s.bass.movement = -3.0;
        s.melody.density = f32::INFINITY;
        let t = s.tidied();
        assert_eq!(t.key.tonic, 2);
        assert_eq!(t.voicing.center, 84);
        assert_eq!(t.progression[0].beats, 4.0);
        assert_eq!(t.progression[1].beats, MAX_BEATS);
        assert_eq!(t.progression[2].chord.root, 1);
        assert_eq!(t.bass.movement, 0.0);
        assert_eq!(t.melody.density, 0.5);
        assert_eq!(t.preset, None);
    }

    #[test]
    fn empty_progression_gets_the_default() {
        let s = Settings {
            progression: Vec::new(),
            ..Settings::default()
        }
        .tidied();
        assert!(!s.progression.is_empty());
    }
}
