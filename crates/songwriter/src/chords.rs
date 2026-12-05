//! Chord progressions: preset progressions by style, and rhythm patterns that turn
//! a progression into a MIDI clip.

use engine::{ClipNote, MidiClip};

use crate::theory::{Chord, Key, Quality, Scale, Voicing, voice};

/// One chord of a progression and how long it lasts.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ProgChord {
    pub chord: Chord,
    pub beats: f64,
}

/// The styles the presets (and later the bass and melody generators) aim at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    PopRock,
    Cinematic,
    Folk,
}

pub const STYLES: [Style; 3] = [Style::PopRock, Style::Cinematic, Style::Folk];

impl Style {
    pub fn name(self) -> &'static str {
        match self {
            Style::PopRock => "Pop / Rock",
            Style::Cinematic => "Cinematic / Western",
            Style::Folk => "Folk",
        }
    }
}

/// A named progression. Chords are (semitones above the tonic, quality, beats).
pub struct Preset {
    pub name: &'static str,
    pub style: Style,
    /// The scale it's written for (picking it sets the panel's scale).
    pub scale: Scale,
    pub description: &'static str,
    pub chords: &'static [(u8, Quality, f64)],
}

impl Preset {
    pub fn progression(&self) -> Vec<ProgChord> {
        self.chords
            .iter()
            .map(|&(root, q, beats)| ProgChord {
                chord: Chord::new(root, q),
                beats,
            })
            .collect()
    }
}

use Quality::{Major as M, Minor as Mi};

pub const PRESETS: &[Preset] = &[
    // Pop / Rock
    Preset {
        name: "I–V–vi–IV",
        style: Style::PopRock,
        scale: Scale::Major,
        description: "The pop anthem progression: hundreds of hits",
        chords: &[(0, M, 4.0), (7, M, 4.0), (9, Mi, 4.0), (5, M, 4.0)],
    },
    Preset {
        name: "vi–IV–I–V",
        style: Style::PopRock,
        scale: Scale::Major,
        description: "The same chords starting on the minor: more emotional",
        chords: &[(9, Mi, 4.0), (5, M, 4.0), (0, M, 4.0), (7, M, 4.0)],
    },
    Preset {
        name: "I–vi–IV–V",
        style: Style::PopRock,
        scale: Scale::Major,
        description: "The 50s doo-wop progression",
        chords: &[(0, M, 4.0), (9, Mi, 4.0), (5, M, 4.0), (7, M, 4.0)],
    },
    Preset {
        name: "I–IV–vi–V",
        style: Style::PopRock,
        scale: Scale::Major,
        description: "Uplifting, keeps moving",
        chords: &[(0, M, 4.0), (5, M, 4.0), (9, Mi, 4.0), (7, M, 4.0)],
    },
    Preset {
        name: "I–bVII–IV–I",
        style: Style::PopRock,
        scale: Scale::Mixolydian,
        description: "Classic rock (Mixolydian flat seven)",
        chords: &[(0, M, 4.0), (10, M, 4.0), (5, M, 4.0), (0, M, 4.0)],
    },
    Preset {
        name: "I–IV–V–IV",
        style: Style::PopRock,
        scale: Scale::Major,
        description: "Garage rock / three-chord rock'n'roll",
        chords: &[(0, M, 4.0), (5, M, 4.0), (7, M, 4.0), (5, M, 4.0)],
    },
    Preset {
        name: "i–VI–III–VII",
        style: Style::PopRock,
        scale: Scale::Minor,
        description: "Minor-key pop / rock ballad",
        chords: &[(0, Mi, 4.0), (8, M, 4.0), (3, M, 4.0), (10, M, 4.0)],
    },
    // Cinematic / Western
    Preset {
        name: "Andalusian i–VII–VI–V",
        style: Style::Cinematic,
        scale: Scale::Minor,
        description: "Stepping down to a major V: Spanish, western, dramatic",
        chords: &[(0, Mi, 4.0), (10, M, 4.0), (8, M, 4.0), (7, M, 4.0)],
    },
    Preset {
        name: "Flamenco iv–bIII–bII–I",
        style: Style::Cinematic,
        scale: Scale::PhrygianDominant,
        description: "The same descent ending on a major chord: a showdown",
        chords: &[(5, Mi, 4.0), (3, M, 4.0), (1, M, 4.0), (0, M, 4.0)],
    },
    Preset {
        name: "Desert i–VII–VI–VII",
        style: Style::Cinematic,
        scale: Scale::Minor,
        description: "Wide open spaces, rocking between two chords",
        chords: &[(0, Mi, 4.0), (10, M, 4.0), (8, M, 4.0), (10, M, 4.0)],
    },
    Preset {
        name: "Epic i–VI–VII–i",
        style: Style::Cinematic,
        scale: Scale::Minor,
        description: "Film-trailer rise back to the minor home",
        chords: &[(0, Mi, 4.0), (8, M, 4.0), (10, M, 4.0), (0, Mi, 4.0)],
    },
    Preset {
        name: "Drama i–iv–V–i",
        style: Style::Cinematic,
        scale: Scale::HarmonicMinor,
        description: "Classical minor cadence with the pull of a major V",
        chords: &[(0, Mi, 4.0), (5, Mi, 4.0), (7, M, 4.0), (0, Mi, 4.0)],
    },
    Preset {
        name: "Standoff i–bII",
        style: Style::Cinematic,
        scale: Scale::Phrygian,
        description: "Two chords a half step apart: tension, menace",
        chords: &[(0, Mi, 8.0), (1, M, 8.0)],
    },
    Preset {
        name: "Lament i–v–VI–V",
        style: Style::Cinematic,
        scale: Scale::Minor,
        description: "Sad and searching, ending on the major V",
        chords: &[(0, Mi, 4.0), (7, Mi, 4.0), (8, M, 4.0), (7, M, 4.0)],
    },
    // Folk
    Preset {
        name: "Campfire I–IV–I–V",
        style: Style::Folk,
        scale: Scale::Major,
        description: "Simple and singable",
        chords: &[(0, M, 4.0), (5, M, 4.0), (0, M, 4.0), (7, M, 4.0)],
    },
    Preset {
        name: "Three chords I–IV–V–I",
        style: Style::Folk,
        scale: Scale::Major,
        description: "The folk and country staple",
        chords: &[(0, M, 4.0), (5, M, 4.0), (7, M, 4.0), (0, M, 4.0)],
    },
    Preset {
        name: "Mixolydian I–bVII–IV",
        style: Style::Folk,
        scale: Scale::Mixolydian,
        description: "Celtic / roots-rock lilt",
        chords: &[(0, M, 4.0), (10, M, 4.0), (5, M, 8.0)],
    },
    Preset {
        name: "Dorian i–IV",
        style: Style::Folk,
        scale: Scale::Dorian,
        description: "Minor with a hopeful major four: modal folk",
        chords: &[(0, Mi, 8.0), (5, M, 8.0)],
    },
    Preset {
        name: "Canon I–V–vi–iii–IV–I–IV–V",
        style: Style::Folk,
        scale: Scale::Major,
        description: "The Pachelbel sequence, two beats a chord",
        chords: &[
            (0, M, 2.0),
            (7, M, 2.0),
            (9, Mi, 2.0),
            (4, Mi, 2.0),
            (5, M, 2.0),
            (0, M, 2.0),
            (5, M, 2.0),
            (7, M, 2.0),
        ],
    },
    Preset {
        name: "Open Isus2–I–IV–vi",
        style: Style::Folk,
        scale: Scale::Major,
        description: "Ringing open-string colours",
        chords: &[
            (0, Quality::Sus2, 2.0),
            (0, M, 2.0),
            (5, M, 4.0),
            (9, Mi, 4.0),
            (5, Quality::Add9, 4.0),
        ],
    },
];

/// How each chord is played.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Rhythm {
    /// One long chord (pads, organ).
    Held,
    /// Every two beats.
    Halves,
    /// Every beat, accent on the one (piano ballad).
    Quarters,
    /// Driving eighths (rock).
    Eighths,
    /// 3+3+2 eighths: the syncopated pop pulse.
    Pushed,
    /// Guitar strum: down, down-up, up-down-up, notes rolled.
    Strum,
    /// Notes one at a time, up, in eighths.
    ArpUp,
    /// Up and back down, in eighths.
    ArpUpDown,
    /// Bass note on the beat, upper notes between (fingerpicking).
    FolkPick,
    /// Bass on 1, chord on 2 and 3 (3/4 feel in 4: the waltz "oom-pah-pah" squeezed
    /// into a bar of four, used in western ballads).
    OomPah,
}

pub const RHYTHMS: [Rhythm; 10] = [
    Rhythm::Held,
    Rhythm::Halves,
    Rhythm::Quarters,
    Rhythm::Eighths,
    Rhythm::Pushed,
    Rhythm::Strum,
    Rhythm::ArpUp,
    Rhythm::ArpUpDown,
    Rhythm::FolkPick,
    Rhythm::OomPah,
];

impl Rhythm {
    pub fn name(self) -> &'static str {
        match self {
            Rhythm::Held => "Held",
            Rhythm::Halves => "Halves",
            Rhythm::Quarters => "Quarters",
            Rhythm::Eighths => "Rock eighths",
            Rhythm::Pushed => "Pop push (3+3+2)",
            Rhythm::Strum => "Guitar strum",
            Rhythm::ArpUp => "Arpeggio up",
            Rhythm::ArpUpDown => "Arpeggio up/down",
            Rhythm::FolkPick => "Fingerpicking",
            Rhythm::OomPah => "Oom-pah",
        }
    }
}

/// Every chord's notes, voiced one after another so each moves smoothly from the
/// last.
pub fn voiced(key: Key, progression: &[ProgChord], voicing: &Voicing) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = Vec::with_capacity(progression.len());
    for p in progression {
        // Lead from the last chord's upper notes (not an added bass note).
        let prev = out.last().map(|n: &Vec<u8>| {
            if voicing.bass && n.len() > 1 {
                n[1..].to_vec()
            } else {
                n.clone()
            }
        });
        let mut notes = voice(key, p.chord, prev.as_deref(), voicing);
        notes.sort_unstable();
        out.push(notes);
    }
    out
}

/// A hit in a rhythm pattern: when (beats into the bar), how long, how loud, and
/// which notes.
struct Hit {
    at: f64,
    length: f64,
    velocity: f32,
    notes: Pick,
}

#[derive(Clone, Copy)]
enum Pick {
    /// The whole chord.
    All,
    /// The whole chord rolled low to high (down strum) or only the top notes high to
    /// low (up strum).
    Down,
    Up,
    /// One note by position (0 = lowest; wraps).
    Index(usize),
    /// The lowest note (bass), or the next one up (alternating bass).
    Bass,
    AltBass,
    /// Everything but the lowest note.
    Upper,
}

/// One bar (4 beats) of a rhythm. Patterns repeat over longer chords and stop at
/// the chord's end.
fn pattern(rhythm: Rhythm, notes: usize) -> Vec<Hit> {
    let h = |at, length, velocity, notes| Hit {
        at,
        length,
        velocity,
        notes,
    };
    match rhythm {
        Rhythm::Held => vec![h(0.0, 4.0, 0.75, Pick::All)],
        Rhythm::Halves => vec![h(0.0, 1.95, 0.78, Pick::All), h(2.0, 1.95, 0.68, Pick::All)],
        Rhythm::Quarters => (0..4)
            .map(|b| h(b as f64, 0.9, if b == 0 { 0.8 } else { 0.62 }, Pick::All))
            .collect(),
        Rhythm::Eighths => (0..8)
            .map(|e| {
                let v = match e {
                    0 => 0.85,
                    _ if e % 2 == 0 => 0.72,
                    _ => 0.58,
                };
                h(e as f64 * 0.5, 0.42, v, Pick::All)
            })
            .collect(),
        Rhythm::Pushed => vec![
            h(0.0, 1.4, 0.82, Pick::All),
            h(1.5, 1.4, 0.7, Pick::All),
            h(3.0, 0.9, 0.66, Pick::All),
        ],
        // D . D U . U D U
        Rhythm::Strum => vec![
            h(0.0, 0.95, 0.82, Pick::Down),
            h(1.0, 0.45, 0.7, Pick::Down),
            h(1.5, 0.45, 0.5, Pick::Up),
            h(2.5, 0.45, 0.52, Pick::Up),
            h(3.0, 0.45, 0.7, Pick::Down),
            h(3.5, 0.45, 0.5, Pick::Up),
        ],
        Rhythm::ArpUp => (0..8)
            .map(|e| {
                h(
                    e as f64 * 0.5,
                    0.5,
                    if e % 2 == 0 { 0.72 } else { 0.6 },
                    Pick::Index(e),
                )
            })
            .collect(),
        Rhythm::ArpUpDown => {
            // 0 1 2 3 2 1 0 1 ... over the chord's notes.
            let n = notes.max(1);
            let cycle = if n > 1 { 2 * n - 2 } else { 1 };
            (0..8)
                .map(|e| {
                    let k = e % cycle;
                    let i = if k < n { k } else { cycle - k };
                    h(
                        e as f64 * 0.5,
                        0.5,
                        if e % 2 == 0 { 0.72 } else { 0.6 },
                        Pick::Index(i),
                    )
                })
                .collect()
        }
        // Bass on the beats (alternating), upper notes on the off-beats.
        Rhythm::FolkPick => vec![
            h(0.0, 1.0, 0.78, Pick::Bass),
            h(0.5, 0.5, 0.55, Pick::Index(notes.saturating_sub(1))),
            h(1.0, 1.0, 0.68, Pick::AltBass),
            h(1.5, 0.5, 0.55, Pick::Index(notes.saturating_sub(2))),
            h(2.0, 1.0, 0.72, Pick::Bass),
            h(2.5, 0.5, 0.55, Pick::Index(notes.saturating_sub(1))),
            h(3.0, 1.0, 0.68, Pick::AltBass),
            h(3.5, 0.5, 0.55, Pick::Index(notes.saturating_sub(3).max(1))),
        ],
        Rhythm::OomPah => vec![
            h(0.0, 0.9, 0.8, Pick::Bass),
            h(1.0, 0.45, 0.6, Pick::Upper),
            h(2.0, 0.45, 0.6, Pick::Upper),
            h(3.0, 0.9, 0.72, Pick::AltBass),
        ],
    }
}

/// Beats between the notes of a rolled (strummed) chord.
const ROLL: f64 = 0.025;

/// The progression as a clip: each chord voiced, played with `rhythm`. Named after
/// its chords.
pub fn make_clip(
    key: Key,
    progression: &[ProgChord],
    voicing: &Voicing,
    rhythm: Rhythm,
) -> MidiClip {
    let voiced = voiced(key, progression, voicing);
    let mut notes = Vec::new();
    let mut start = 0.0;
    for (p, chord) in progression.iter().zip(&voiced) {
        if chord.is_empty() || p.beats <= 0.0 {
            start += p.beats.max(0.0);
            continue;
        }
        let hits = pattern(rhythm, chord.len());
        let mut bar = 0.0;
        while bar < p.beats {
            for hit in &hits {
                let at = bar + hit.at;
                if at >= p.beats - 1e-9 {
                    continue;
                }
                let length = hit.length.min(p.beats - at);
                let mut add = |note: u8, offset: f64, velocity: f32| {
                    let s = start + at + offset;
                    notes.push(ClipNote {
                        start: s,
                        length: (length - offset).max(0.05),
                        note,
                        velocity,
                    });
                };
                let n = chord.len();
                match hit.notes {
                    Pick::All => chord.iter().for_each(|&x| add(x, 0.0, hit.velocity)),
                    Pick::Down => chord
                        .iter()
                        .enumerate()
                        .for_each(|(i, &x)| add(x, i as f64 * ROLL, hit.velocity)),
                    Pick::Up => chord
                        .iter()
                        .rev()
                        .take(3)
                        .enumerate()
                        .for_each(|(i, &x)| add(x, i as f64 * ROLL, hit.velocity)),
                    Pick::Index(i) => add(chord[i % n], 0.0, hit.velocity),
                    Pick::Bass => add(chord[0], 0.0, hit.velocity),
                    Pick::AltBass => add(chord[1.min(n - 1)], 0.0, hit.velocity),
                    Pick::Upper => chord
                        .iter()
                        .skip(1)
                        .for_each(|&x| add(x, 0.0, hit.velocity)),
                }
            }
            bar += 4.0;
        }
        start += p.beats;
    }
    let names: Vec<String> = progression
        .iter()
        .map(|p| key.chord_name(p.chord))
        .collect();
    let mut name = names.join("-");
    if name.len() > 40 {
        name = format!("Chords in {}", key.name());
    }
    MidiClip::new(name, start.max(1.0), notes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theory::{Inversion, KEY_NAMES};

    fn key(name: &str, scale: Scale) -> Key {
        Key::new(
            KEY_NAMES.iter().position(|&n| n == name).unwrap() as u8,
            scale,
        )
    }

    #[test]
    fn presets_name_their_chords_and_fill_whole_bars() {
        for p in PRESETS {
            let total: f64 = p.chords.iter().map(|c| c.2).sum();
            assert!(total % 4.0 == 0.0, "{} lasts {total} beats", p.name);
            assert!(!p.description.is_empty());
        }
        let andalusian = PRESETS
            .iter()
            .find(|p| p.name.starts_with("Andalusian"))
            .unwrap();
        let a = key("A", andalusian.scale);
        let names: Vec<_> = andalusian
            .progression()
            .iter()
            .map(|c| a.chord_name(c.chord))
            .collect();
        assert_eq!(names, ["Am", "G", "F", "E"]);
        let flamenco = PRESETS
            .iter()
            .find(|p| p.name.starts_with("Flamenco"))
            .unwrap();
        let e = key("E", flamenco.scale);
        let names: Vec<_> = flamenco
            .progression()
            .iter()
            .map(|c| e.chord_name(c.chord))
            .collect();
        assert_eq!(
            names,
            ["Am", "G", "F", "E"],
            "the same chords, heard from E"
        );
    }

    #[test]
    fn every_rhythm_makes_a_tidy_clip_of_the_right_length() {
        let c = key("C", Scale::Major);
        for preset in PRESETS {
            for rhythm in RHYTHMS {
                for bass in [false, true] {
                    let v = Voicing {
                        bass,
                        ..Voicing::default()
                    };
                    let clip = make_clip(c, &preset.progression(), &v, rhythm);
                    let total: f64 = preset.chords.iter().map(|c| c.2).sum();
                    assert_eq!(clip.length, total);
                    assert!(!clip.notes().is_empty());
                    for n in clip.notes() {
                        assert!(n.end() <= clip.length + 1e-9, "{rhythm:?} {n:?}");
                        assert!(n.length > 0.0 && (0.0..=1.0).contains(&n.velocity));
                    }
                }
            }
        }
    }

    #[test]
    fn chords_change_on_time_and_play_their_own_notes() {
        let c = key("C", Scale::Major);
        let prog = PRESETS[0].progression(); // C G Am F, a bar each
        let clip = make_clip(c, &prog, &Voicing::default(), Rhythm::Quarters);
        assert_eq!(clip.name, "C-G-Am-F");
        let classes = |from: f64, to: f64| {
            let mut pcs: Vec<u8> = clip
                .notes()
                .iter()
                .filter(|n| n.start >= from && n.start < to)
                .map(|n| n.note % 12)
                .collect();
            pcs.sort_unstable();
            pcs.dedup();
            pcs
        };
        assert_eq!(classes(0.0, 4.0), [0, 4, 7]);
        assert_eq!(classes(4.0, 8.0), [2, 7, 11]);
        assert_eq!(classes(8.0, 12.0), [0, 4, 9]);
        assert_eq!(classes(12.0, 16.0), [0, 5, 9]);
        // Four hits of three notes per bar.
        assert_eq!(clip.notes().len(), 4 * 4 * 3);
    }

    #[test]
    fn strums_roll_and_picking_starts_on_the_bass() {
        let c = key("C", Scale::Major);
        let prog = [ProgChord {
            chord: Chord::new(0, Quality::Major),
            beats: 4.0,
        }];
        let v = Voicing {
            bass: true,
            inversion: Inversion::Root,
            ..Voicing::default()
        };
        let strum = make_clip(c, &prog, &v, Rhythm::Strum);
        let first: Vec<_> = strum.notes().iter().filter(|n| n.start < 0.5).collect();
        assert_eq!(first.len(), 4);
        assert!(
            first
                .windows(2)
                .all(|w| w[0].start < w[1].start && w[0].note < w[1].note)
        );
        let pick = make_clip(c, &prog, &v, Rhythm::FolkPick);
        let lowest = pick.notes().iter().map(|n| n.note).min().unwrap();
        assert_eq!(pick.notes()[0].note, lowest, "beat one is the bass note");
        assert_eq!(lowest % 12, 0);
    }
}
