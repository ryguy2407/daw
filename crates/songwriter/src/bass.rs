//! Basslines that follow a chord progression: a style (rhythm and which chord notes
//! it uses), Movement (from plain roots to passing and approach notes that lead into
//! the next chord), a register, and a Take (re-roll the choices).

use engine::{ClipNote, MidiClip};

use crate::chords::ProgChord;
use crate::theory::{Chord, Key, Quality};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BassStyle {
    /// The root, held for each chord (or each bar).
    Roots,
    /// Root on every eighth: driving rock.
    RockEighths,
    /// Root on 1, fifth on 3: country / folk "boom-chick".
    RootFifth,
    /// Root and its octave alternating in eighths: disco, pop.
    Octaves,
    /// 3+3+2 syncopation on the root: modern pop.
    PopPush,
    /// Quarter notes walking to the next chord: folk, jazz, rockabilly.
    Walking,
    /// Eighth + two sixteenths: the western "riding" gallop.
    Gallop,
    /// Root, third, fifth, octave: ballads, folk.
    Arpeggio,
}

pub const BASS_STYLES: [BassStyle; 8] = [
    BassStyle::Roots,
    BassStyle::RockEighths,
    BassStyle::RootFifth,
    BassStyle::Octaves,
    BassStyle::PopPush,
    BassStyle::Walking,
    BassStyle::Gallop,
    BassStyle::Arpeggio,
];

impl BassStyle {
    pub fn name(self) -> &'static str {
        match self {
            BassStyle::Roots => "Roots",
            BassStyle::RockEighths => "Rock eighths",
            BassStyle::RootFifth => "Root–fifth",
            BassStyle::Octaves => "Octaves",
            BassStyle::PopPush => "Pop push",
            BassStyle::Walking => "Walking",
            BassStyle::Gallop => "Western gallop",
            BassStyle::Arpeggio => "Arpeggio",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            BassStyle::Roots => "Long root notes: ballads, pads, a solid start",
            BassStyle::RockEighths => "Driving root eighths",
            BassStyle::RootFifth => "Root on 1, fifth on 3: country, folk, western",
            BassStyle::Octaves => "Jumping octaves: disco, dance-pop",
            BassStyle::PopPush => "Syncopated 3+3+2: modern pop",
            BassStyle::Walking => "A note a beat, walking into each chord: folk, rockabilly",
            BassStyle::Gallop => "Da-da-dum riding rhythm: westerns, surf",
            BassStyle::Arpeggio => "Up through the chord: ballads, folk",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BassSettings {
    pub style: BassStyle,
    /// 0 = chord notes only; 1 = lots of passing and approach notes.
    pub movement: f32,
    /// Lowest note the roots sit on or above (MIDI; 28 = E1, the low string).
    pub low: u8,
    /// Another take makes different choices with the same settings.
    pub take: u32,
}

impl Default for BassSettings {
    fn default() -> Self {
        Self {
            style: BassStyle::RootFifth,
            movement: 0.4,
            low: 28,
            take: 0,
        }
    }
}

/// Which note a hit plays.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Role {
    Root,
    Third,
    Fifth,
    Octave,
    /// A scale note between this chord's root and the next one's.
    Passing,
}

/// One hit of a style's one-bar pattern: when, how long, how loud, which note.
#[derive(Clone, Copy)]
struct Hit {
    at: f64,
    length: f64,
    velocity: f32,
    role: Role,
}

fn pattern(style: BassStyle) -> Vec<Hit> {
    use Role::*;
    let h = |at, length, velocity, role| Hit {
        at,
        length,
        velocity,
        role,
    };
    match style {
        BassStyle::Roots => vec![h(0.0, 4.0, 0.8, Root)],
        BassStyle::RockEighths => (0..8)
            .map(|e| {
                let v = if e % 2 == 0 { 0.82 } else { 0.68 };
                h(e as f64 * 0.5, 0.42, v, Root)
            })
            .collect(),
        BassStyle::RootFifth => vec![h(0.0, 1.8, 0.85, Root), h(2.0, 1.8, 0.75, Fifth)],
        BassStyle::Octaves => (0..8)
            .map(|e| {
                let (v, r) = if e % 2 == 0 {
                    (0.82, Root)
                } else {
                    (0.7, Octave)
                };
                h(e as f64 * 0.5, 0.4, v, r)
            })
            .collect(),
        BassStyle::PopPush => vec![
            h(0.0, 1.3, 0.85, Root),
            h(1.5, 1.3, 0.75, Root),
            h(3.0, 0.9, 0.72, Root),
        ],
        BassStyle::Walking => vec![
            h(0.0, 0.92, 0.85, Root),
            h(1.0, 0.92, 0.72, Third),
            h(2.0, 0.92, 0.76, Fifth),
            h(3.0, 0.92, 0.7, Passing),
        ],
        BassStyle::Gallop => (0..4)
            .flat_map(|b| {
                let at = b as f64;
                let r = if b == 2 { Fifth } else { Root };
                let v = if b % 2 == 0 { 0.85 } else { 0.75 };
                [
                    h(at, 0.45, v, r),
                    h(at + 0.5, 0.22, v - 0.15, r),
                    h(at + 0.75, 0.22, v - 0.12, r),
                ]
            })
            .collect(),
        BassStyle::Arpeggio => vec![
            h(0.0, 0.95, 0.85, Root),
            h(1.0, 0.95, 0.7, Third),
            h(2.0, 0.95, 0.74, Fifth),
            h(3.0, 0.95, 0.7, Octave),
        ],
    }
}

/// Deterministic dice 0..1 from (take, chord, hit): the same settings always give
/// the same line, and any part can be worked out on its own.
pub(crate) fn dice(take: u32, chord: usize, hit: usize, salt: u64) -> f32 {
    let mut x = (take as u64) << 40 ^ (chord as u64) << 20 ^ hit as u64 ^ salt << 56;
    // splitmix64
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    (x >> 40) as f32 / (1u64 << 24) as f32
}

/// The chord's third (or what stands in for it: the 2nd/4th of a sus chord, the
/// fifth of a power chord), in semitones above the root.
fn third_of(chord: Chord) -> u8 {
    match chord.quality {
        Quality::Power => 7,
        q => q.intervals()[1].min(11),
    }
}

fn fifth_of(chord: Chord) -> u8 {
    let i = chord.quality.intervals();
    i.iter()
        .copied()
        .find(|&x| (6..=8).contains(&x))
        .unwrap_or(7)
}

/// Each chord's root as a MIDI note in the bass register: the one nearest the last
/// (so the line doesn't leap about), within `low ..= low + 14`.
fn roots(key: Key, progression: &[ProgChord], low: u8) -> Vec<i32> {
    let low = low as i32;
    let mut out: Vec<i32> = Vec::with_capacity(progression.len());
    for p in progression {
        let pc = ((key.tonic + p.chord.root) % 12) as i32;
        let first = low + (pc - low).rem_euclid(12);
        let candidates = [first, first + 12].into_iter().filter(|&n| n <= low + 14);
        let target = out.last().copied().unwrap_or(low + 5);
        let best = candidates
            .min_by_key(|&n| ((n - target).abs(), n))
            .unwrap_or(first);
        out.push(best);
    }
    out
}

/// A scale note leading from `from` toward `to` (one step short of it), else a
/// chromatic neighbour of `to`.
fn approach(key: Key, to: i32, from_above: bool) -> i32 {
    let in_scale = |n: i32| {
        key.scale
            .contains(((n - key.tonic as i32).rem_euclid(12)) as u8)
    };
    let dir = if from_above { 1 } else { -1 };
    for step in 1..=2 {
        let n = to + dir * step;
        if in_scale(n) {
            return n;
        }
    }
    to + dir
}

/// Beats 2 and 3 (`k` = 1, 2) of a walking bar from `root` toward `target` (the
/// next root): far away, step along the scale toward it; close by and going up,
/// through the chord (third, fifth); close and going down, the third then the
/// scale note above the root, so the last beat can lead down into it.
fn walk(key: Key, root: i32, third: i32, fifth: i32, target: i32, k: usize) -> i32 {
    let in_scale = |n: i32| {
        key.scale
            .contains(((n - key.tonic as i32).rem_euclid(12)) as u8)
    };
    let nearest_in_scale = |x: f64| {
        let n = x.round() as i32;
        [0, 1, -1, 2, -2]
            .iter()
            .map(|d| n + d)
            .find(|&m| in_scale(m))
            .unwrap_or(n)
    };
    let d = target - root;
    if d.abs() >= 7 {
        // Four steps to the target (beat 4 is the approach note) when it's near,
        // three when it's far.
        let steps = if d.abs() < 10 { 4.0 } else { 3.0 };
        return nearest_in_scale(root as f64 + d as f64 * k as f64 / steps);
    }
    match (d >= 0, k) {
        (true, 1) => third,
        (true, _) => fifth,
        (false, 1) => third,
        (false, _) => (root + 1..=root + 2)
            .find(|&n| in_scale(n))
            .unwrap_or(root + 2),
    }
}

/// The bassline for `progression` as a clip, named "Bass C-G-Am-F".
pub fn make_clip(key: Key, progression: &[ProgChord], s: &BassSettings) -> MidiClip {
    let roots = roots(key, progression, s.low);
    let hits = pattern(s.style);
    let m = s.movement.clamp(0.0, 1.0);
    let mut notes: Vec<ClipNote> = Vec::new();
    let mut start = 0.0;
    for (ci, p) in progression.iter().enumerate() {
        if p.beats <= 0.0 {
            continue;
        }
        let root = roots[ci];
        let next_root = roots.get(ci + 1).copied().unwrap_or(roots[0]);
        let third = root + third_of(p.chord) as i32;
        let fifth = root + fifth_of(p.chord) as i32;
        // Approach the next chord from the side the line is on (a walk from where
        // its third beat ended up); sometimes the other way for variety.
        let walking_to = walk(key, root, third, fifth, next_root, 2);
        let from = if s.style == BassStyle::Walking {
            walking_to
        } else {
            root
        };
        let mut from_above = next_root < from;
        if dice(s.take, ci, 999, 3) < 0.3 * m {
            from_above = !from_above;
        }
        let mut lead_in = approach(key, next_root, from_above);
        if lead_in == root || (s.style == BassStyle::Walking && lead_in == walking_to) {
            // Don't repeat the note before: a chromatic step instead.
            lead_in = next_root + if from_above { 1 } else { -1 };
        }
        if lead_in == root {
            // A root a semitone from the next one (E to F): come from the other side.
            lead_in = approach(key, next_root, !from_above);
        }
        // (The last chord leads back into the first: the clip loops.)
        let changes = progression.len() > 1;
        let mut bar = 0.0;
        let mut k = 0;
        while bar < p.beats {
            for hit in &hits {
                let at = bar + hit.at;
                if at >= p.beats - 1e-9 {
                    continue;
                }
                k += 1;
                let length = hit.length.min(p.beats - at);
                let downbeat = at.fract() == 0.0 && (at % 2.0 == 0.0);
                let last_beat = at >= p.beats - 1.0;
                let walking = s.style == BassStyle::Walking;
                let mut note = match hit.role {
                    Role::Root => root,
                    Role::Third if walking => walk(key, root, third, fifth, next_root, 1),
                    Role::Fifth if walking => walk(key, root, third, fifth, next_root, 2),
                    Role::Third => third,
                    Role::Fifth => fifth,
                    Role::Octave => root + 12,
                    Role::Passing => lead_in,
                };
                // Movement: swap some off-beat roots for the fifth or octave.
                if hit.role == Role::Root && !downbeat && dice(s.take, ci, k, 1) < 0.4 * m {
                    note = if dice(s.take, ci, k, 2) < 0.5 {
                        fifth
                    } else {
                        root + 12
                    };
                }
                // Movement: lead into the next chord on the last note before it.
                let is_last = hits
                    .iter()
                    .all(|h2| bar + h2.at <= at || bar + h2.at >= p.beats - 1e-9);
                if changes && last_beat && is_last && at > 0.0 && dice(s.take, ci, 0, 4) < m {
                    note = lead_in;
                }
                notes.push(ClipNote {
                    start: start + at,
                    length,
                    note: note.clamp(0, 127) as u8,
                    velocity: (hit.velocity + 0.06 * (dice(s.take, ci, k, 5) - 0.5))
                        .clamp(0.05, 1.0),
                });
            }
            bar += 4.0;
        }
        // Sparse styles (long notes) get a pick-up note into the change.
        let has_last_beat = notes
            .last()
            .is_some_and(|n| n.start >= start + p.beats - 1.0 - 1e-9);
        if changes && !has_last_beat && p.beats >= 2.0 && dice(s.take, ci, 0, 6) < m * 0.8 {
            let at = start + p.beats - 0.5;
            if let Some(last) = notes.last_mut()
                && last.end() > at
            {
                last.length = (at - last.start).max(0.1);
            }
            // It must lead somewhere: not the note it follows.
            let mut pick = lead_in;
            if notes.last().is_some_and(|n| n.note as i32 == pick) {
                pick = approach(key, next_root, !from_above);
            }
            notes.push(ClipNote {
                start: at,
                length: 0.45,
                note: pick.clamp(0, 127) as u8,
                velocity: 0.68,
            });
        }
        start += p.beats;
    }
    let names: Vec<String> = progression
        .iter()
        .map(|p| key.chord_name(p.chord))
        .collect();
    let mut name = format!("Bass {}", names.join("-"));
    if name.len() > 40 {
        name = format!("Bass in {}", key.name());
    }
    MidiClip::new(name, start.max(1.0), notes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chords::PRESETS;
    use crate::theory::Scale;

    fn chord_starts(progression: &[ProgChord]) -> Vec<f64> {
        let mut t = 0.0;
        progression
            .iter()
            .map(|p| {
                let s = t;
                t += p.beats;
                s
            })
            .collect()
    }

    #[test]
    fn every_style_lands_on_the_root_at_each_change_and_stays_in_range() {
        let key = Key::new(4, Scale::Minor);
        for preset in PRESETS {
            let prog = preset.progression();
            for style in BASS_STYLES {
                for movement in [0.0, 0.5, 1.0] {
                    let s = BassSettings {
                        style,
                        movement,
                        ..Default::default()
                    };
                    let clip = make_clip(key, &prog, &s);
                    let total: f64 = prog.iter().map(|p| p.beats).sum();
                    assert_eq!(clip.length, total);
                    for n in clip.notes() {
                        // (An approach note may dip a step below the lowest root.)
                        assert!(
                            (s.low - 2..=s.low + 14 + 12).contains(&n.note),
                            "{style:?} {n:?}"
                        );
                        assert!(n.end() <= clip.length + 1e-9);
                    }
                    for (p, at) in prog.iter().zip(chord_starts(&prog)) {
                        let first = clip
                            .notes()
                            .iter()
                            .find(|n| (n.start - at).abs() < 1e-9)
                            .unwrap_or_else(|| panic!("{style:?}: nothing at {at}"));
                        assert_eq!(
                            (first.note as i32 - key.tonic as i32).rem_euclid(12) as u8,
                            p.chord.root,
                            "{} {style:?} at {at}",
                            preset.name
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn no_movement_plays_only_chord_notes() {
        let key = Key::new(0, Scale::Major);
        let prog = PRESETS[0].progression(); // C G Am F
        for style in BASS_STYLES {
            let s = BassSettings {
                style,
                movement: 0.0,
                ..Default::default()
            };
            let clip = make_clip(key, &prog, &s);
            for (n, (p, at)) in clip
                .notes()
                .iter()
                .flat_map(|n| prog.iter().zip(chord_starts(&prog)).map(move |pa| (n, pa)))
                .filter(|(n, (p, at))| n.start >= *at && n.start < at + p.beats)
            {
                let rel = (n.note as i32 - (key.tonic + p.chord.root) as i32).rem_euclid(12) as u8;
                let tones: Vec<u8> = p.chord.quality.intervals().iter().map(|i| i % 12).collect();
                // (Walking's 4th beat leads in even at 0: that's the style.)
                if style != BassStyle::Walking {
                    assert!(tones.contains(&rel), "{style:?}: {n:?} over {at}");
                }
            }
        }
    }

    #[test]
    fn walking_leads_into_the_next_chord() {
        let key = Key::new(0, Scale::Major);
        let prog = PRESETS[0].progression();
        let s = BassSettings {
            style: BassStyle::Walking,
            movement: 1.0,
            ..Default::default()
        };
        let clip = make_clip(key, &prog, &s);
        let roots = roots(key, &prog, s.low);
        for (i, at) in chord_starts(&prog).iter().enumerate().skip(1) {
            let before = clip.notes().iter().rfind(|n| n.start < *at).unwrap();
            assert!(
                (before.note as i32 - roots[i]).abs() <= 2,
                "{before:?} then root {}",
                roots[i]
            );
        }
    }

    #[test]
    fn takes_repeat_and_differ() {
        let key = Key::new(9, Scale::Minor);
        let prog = PRESETS[7].progression();
        let s = BassSettings {
            style: BassStyle::RockEighths,
            movement: 0.8,
            take: 1,
            ..Default::default()
        };
        assert_eq!(make_clip(key, &prog, &s), make_clip(key, &prog, &s));
        let other = BassSettings { take: 2, ..s };
        assert_ne!(
            make_clip(key, &prog, &s).notes(),
            make_clip(key, &prog, &other).notes()
        );
    }

    /// A pick-up note leads somewhere: never the note it follows (that re-strike
    /// clicked), even when the next root is a semitone up (Em to F).
    #[test]
    fn pick_ups_never_repeat_the_note_before() {
        for preset in PRESETS {
            let key = Key::new(4, preset.scale);
            let prog = preset.progression();
            for style in [BassStyle::Roots, BassStyle::RootFifth, BassStyle::PopPush] {
                for take in 0..4 {
                    let s = BassSettings {
                        style,
                        movement: 1.0,
                        take,
                        ..Default::default()
                    };
                    let clip = make_clip(key, &prog, &s);
                    for w in clip.notes().windows(2) {
                        if w[1].start.fract() != 0.0 && w[1].length < 0.5 {
                            assert_ne!(w[0].note, w[1].note, "{} {style:?} {w:?}", preset.name);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_line_moves_to_the_nearest_root() {
        let key = Key::new(0, Scale::Major);
        // C to B: down a semitone, not up eleven.
        let prog = [
            ProgChord {
                chord: Chord::new(0, Quality::Major),
                beats: 4.0,
            },
            ProgChord {
                chord: Chord::new(11, Quality::Dim),
                beats: 4.0,
            },
        ];
        let r = roots(key, &prog, 31);
        assert_eq!(r[1] - r[0], -1, "{r:?}");
    }
}
