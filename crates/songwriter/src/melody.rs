//! Melodies over a chord progression. A style sets the rhythm feel, the register
//! and how the melody moves; Notes (density) and Leaps tune it; a Take re-rolls it.
//!
//! How a melody is written:
//! - **Phrases**: bars go in 4-bar phrases with a form such as A B A cadence. A bar
//!   that repeats a part repeats its rhythm and its shape (the same scale steps up
//!   and down), moved to fit the chord underneath: a "sequence", which is what
//!   makes a tune memorable.
//! - **Pitches**: notes on beats 1 and 3, long notes and notes where the chord
//!   changes are chord tones; the others step along the scale (pentatonic for pop,
//!   folk and riffs). Over a chord with notes outside the key, the scale bends to
//!   fit it.
//! - **Shape**: mostly steps, sometimes a leap, and after a leap a step back the
//!   other way; the line drifts back toward the middle of its range; each phrase
//!   ends on a long chord tone, the last one on the key note when the chord has it.

use engine::{ClipNote, MidiClip};

use crate::bass::dice;
use crate::chords::ProgChord;
use crate::theory::{Chord, Key, Quality};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MelodyStyle {
    /// Short, syncopated, repetitive: a chorus hook.
    PopHook,
    /// Longer notes moving by step in long arcs: a ballad verse.
    Lyrical,
    /// Long held notes and big leaps (fourths, fifths, octaves): a whistled
    /// spaghetti-western theme.
    Western,
    /// Steady quarters and eighths on a pentatonic scale: a folk song.
    Folk,
    /// A short repeated figure, low and punchy: a guitar or synth riff.
    Riff,
}

pub const MELODY_STYLES: [MelodyStyle; 5] = [
    MelodyStyle::PopHook,
    MelodyStyle::Lyrical,
    MelodyStyle::Western,
    MelodyStyle::Folk,
    MelodyStyle::Riff,
];

impl MelodyStyle {
    pub fn name(self) -> &'static str {
        match self {
            MelodyStyle::PopHook => "Pop hook",
            MelodyStyle::Lyrical => "Lyrical",
            MelodyStyle::Western => "Western theme",
            MelodyStyle::Folk => "Folk tune",
            MelodyStyle::Riff => "Riff",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            MelodyStyle::PopHook => "Short, catchy, syncopated and repeated: a chorus hook",
            MelodyStyle::Lyrical => "Long notes in smooth arcs: a ballad verse",
            MelodyStyle::Western => "Held notes and big leaps: a whistled western theme",
            MelodyStyle::Folk => "Steady, singable, pentatonic: a folk song",
            MelodyStyle::Riff => "A short repeated figure, lower down: guitar or synth riff",
        }
    }

    fn feel(self) -> Feel {
        use Part::*;
        match self {
            MelodyStyle::PopHook => Feel {
                weights: [0.75, 0.55, 0.5, 0.85, 0.7, 0.5, 0.55, 0.45],
                sixteenths: 0.35,
                pentatonic: true,
                leap: 0.1,
                leap_size: (3, 7),
                repeat: 0.3,
                form: [A, A, B, Cadence],
                register: 0,
                span: (7, 9),
                legato: 0.85,
                max_hold: 2.0,
            },
            MelodyStyle::Lyrical => Feel {
                weights: [1.0, 0.2, 0.7, 0.35, 0.85, 0.2, 0.6, 0.35],
                sixteenths: 0.0,
                pentatonic: false,
                leap: 0.12,
                leap_size: (3, 8),
                repeat: 0.12,
                form: [A, B, A, Cadence],
                register: 0,
                span: (8, 10),
                legato: 0.97,
                max_hold: 3.0,
            },
            MelodyStyle::Western => Feel {
                weights: [1.0, 0.1, 0.3, 0.2, 0.55, 0.1, 0.65, 0.55],
                sixteenths: 0.0,
                pentatonic: false,
                leap: 0.35,
                leap_size: (5, 12),
                repeat: 0.1,
                form: [A, B, A, Cadence],
                register: 0,
                span: (9, 12),
                legato: 0.95,
                max_hold: 4.0,
            },
            MelodyStyle::Folk => Feel {
                weights: [1.0, 0.45, 0.85, 0.45, 0.95, 0.45, 0.85, 0.5],
                sixteenths: 0.0,
                pentatonic: true,
                leap: 0.12,
                leap_size: (3, 7),
                repeat: 0.18,
                form: [A, B, A, Cadence],
                register: 0,
                span: (7, 9),
                legato: 0.9,
                max_hold: 2.0,
            },
            MelodyStyle::Riff => Feel {
                weights: [1.0, 0.6, 0.45, 0.8, 0.5, 0.7, 0.6, 0.5],
                sixteenths: 0.4,
                pentatonic: true,
                leap: 0.15,
                leap_size: (3, 7),
                repeat: 0.3,
                form: [A, A, A, Variation],
                register: -10,
                span: (5, 8),
                legato: 0.6,
                max_hold: 1.0,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct MelodySettings {
    pub style: MelodyStyle,
    /// 0 = few, long notes; 1 = busy.
    pub density: f32,
    /// 0 = smooth steps; 1 = many wide leaps.
    pub leaps: f32,
    /// The middle of the melody's range (MIDI; 72 = C5).
    pub center: u8,
    /// Another take makes different choices with the same settings.
    pub take: u32,
}

impl Default for MelodySettings {
    fn default() -> Self {
        Self {
            style: MelodyStyle::PopHook,
            density: 0.5,
            leaps: 0.3,
            center: 72,
            take: 0,
        }
    }
}

/// What a bar of a phrase does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    /// The main idea (repeats keep its rhythm and shape).
    A,
    /// An answering idea (repeats likewise).
    B,
    /// A with its last notes made up afresh.
    Variation,
    /// The phrase end: a few notes, then a long one.
    Cadence,
}

/// How a style plays.
struct Feel {
    /// How likely a note starts on each eighth of the bar.
    weights: [f32; 8],
    /// How likely busy bars also use sixteenths (scaled by density).
    sixteenths: f32,
    pentatonic: bool,
    /// Chance of a leap at Leaps = 0 (Leaps adds to it).
    leap: f32,
    /// Leap size in semitones.
    leap_size: (i32, i32),
    /// Chance a weak note repeats the one before.
    repeat: f32,
    form: [Part; 4],
    /// Semitones from the settings' centre.
    register: i32,
    /// Range below and above the centre.
    span: (i32, i32),
    /// How much of the gap to the next note a note fills.
    legato: f64,
    /// Longest note outside a cadence, in beats.
    max_hold: f64,
}

/// Pitch classes (absolute, 0 = C) a melody may use.
type Mask = [bool; 12];

fn pc(n: i32) -> usize {
    n.rem_euclid(12) as usize
}

/// The chord's notes as absolute pitch classes.
fn chord_tones(key: Key, chord: Chord) -> Mask {
    let mut m = [false; 12];
    let root = (key.tonic + chord.root) as i32;
    let intervals: &[u8] = match chord.quality {
        Quality::Power => &[0, 7],
        q => q.intervals(),
    };
    for &i in intervals {
        m[pc(root + i as i32)] = true;
    }
    m
}

/// The scale to move along over `chord`: the key's scale (pentatonic if asked),
/// bent to fit a chord with notes outside it (scale notes a semitone from such a
/// note make way for it).
fn local_scale(key: Key, chord: Chord, pentatonic: bool) -> Mask {
    let steps = key.scale.steps();
    let mut m = [false; 12];
    for (i, &s) in steps.iter().enumerate() {
        // Pentatonic: leave out the two notes a semitone from others (4 and 7 in
        // major, 2 and 6 in minor). Only for scales with a whole-tone 2nd.
        let skip = pentatonic
            && steps[1] == 2
            && if key.scale.is_minor() {
                i == 1 || i == 5
            } else {
                i == 3 || i == 6
            };
        if !skip {
            m[pc((key.tonic + s) as i32)] = true;
        }
    }
    let tones = chord_tones(key, chord);
    let in_key = |p: usize| {
        key.scale
            .contains(((p + 12 - key.tonic as usize) % 12) as u8)
    };
    for p in (0..12).filter(|&p| tones[p] && !in_key(p)) {
        for q in [(p + 1) % 12, (p + 11) % 12] {
            if !tones[q] {
                m[q] = false;
            }
        }
    }
    for (slot, tone) in m.iter_mut().zip(tones) {
        *slot |= tone;
    }
    m
}

/// The note `k` steps of `mask` above (or below, k < 0) `from`.
fn move_steps(from: i32, k: i32, mask: &Mask) -> i32 {
    let dir = k.signum();
    let mut n = from;
    let mut left = k.abs();
    while left > 0 {
        n += dir;
        if mask[pc(n)] {
            left -= 1;
        }
    }
    n
}

/// How many steps of `mask` it is from `a` to `b` (negative = down).
fn steps_between(a: i32, b: i32, mask: &Mask) -> i32 {
    if b >= a {
        (a + 1..=b).filter(|&n| mask[pc(n)]).count() as i32
    } else {
        -((b..a).filter(|&n| mask[pc(n)]).count() as i32)
    }
}

/// The note of `mask` within `lo..=hi` nearest `target` (ties go toward `dir`).
fn nearest(target: i32, mask: &Mask, lo: i32, hi: i32, dir: i32) -> i32 {
    (lo..=hi)
        .filter(|&n| mask[pc(n)])
        .min_by_key(|&n| {
            (
                (n - target).abs() * 2,
                if (n - target) * dir >= 0 { 0 } else { 1 },
            )
        })
        .unwrap_or(target.clamp(lo, hi))
}

/// One note before it has a pitch.
#[derive(Clone, Copy)]
struct Slot {
    start: f64,
    length: f64,
    velocity: f32,
    /// Index in its bar.
    index: usize,
    bar: usize,
    /// The long last note of a cadence.
    ending: bool,
}

/// A bar's rhythm: note starts (beats into the bar) and velocities. Dice salted by
/// `seed` so a part's repeats get the same rhythm.
fn bar_rhythm(feel: &Feel, s: &MelodySettings, seed: usize, cadence: bool) -> Vec<(f64, f32)> {
    let d = s.density.clamp(0.0, 1.0);
    let busy = 0.35 + 1.1 * d;
    let mut on: Vec<(f64, f32)> = Vec::new();
    for (i, &w) in feel.weights.iter().enumerate() {
        let at = i as f64 * 0.5;
        if dice(s.take, seed, i, 11) < w * busy {
            let velocity = match i {
                0 => 0.86,
                4 => 0.8,
                2 | 6 => 0.76,
                _ => 0.7,
            };
            on.push((at, velocity));
        }
        // A sixteenth after this eighth, in busy bars of busy styles.
        if feel.sixteenths > 0.0
            && d > 0.55
            && dice(s.take, seed, i, 12) < feel.sixteenths * (d - 0.55) * 2.0
            && on.last().is_some_and(|&(t, _)| t == at)
        {
            on.push((at + 0.25, 0.64));
        }
    }
    if cadence {
        // A few notes in the first half, then the long one.
        on.retain(|&(t, _)| t < 2.0);
        if on.len() > 3 {
            on.drain(..on.len() - 3);
        }
    }
    if on.is_empty() {
        on.push((0.0, 0.84));
    }
    on
}

/// The chord sounding at `t` and whether it starts exactly there.
fn chord_at(progression: &[ProgChord], t: f64) -> (Chord, bool) {
    let mut start = 0.0;
    for p in progression {
        if t < start + p.beats - 1e-9 {
            return (p.chord, (t - start).abs() < 1e-9);
        }
        start += p.beats;
    }
    (progression[progression.len() - 1].chord, false)
}

/// The melody for `progression` as a clip, named "Melody C-G-Am-F".
pub fn make_clip(key: Key, progression: &[ProgChord], s: &MelodySettings) -> MidiClip {
    let total: f64 = progression.iter().map(|p| p.beats.max(0.0)).sum();
    let name = clip_name(key, progression);
    if progression.is_empty() || total <= 0.0 {
        return MidiClip::new(name, 1.0, Vec::new());
    }
    let feel = s.style.feel();
    let bars = (total / 4.0).ceil() as usize;

    // 1. Rhythm: which part each bar plays, its note starts.
    let part_of = |bar: usize| -> Part {
        let last = bar + 1 == bars;
        if last && bars > 1 {
            // The clip loops: end on a cadence (a riff just varies).
            return feel.form[3];
        }
        feel.form[bar % 4]
    };
    let mut slots: Vec<Slot> = Vec::new();
    for bar in 0..bars {
        let part = part_of(bar);
        let seed = match part {
            Part::A | Part::Variation => 1000,
            Part::B => 1001,
            Part::Cadence => bar,
        };
        let rhythm = bar_rhythm(&feel, s, seed, part == Part::Cadence);
        let count = rhythm.len();
        for (index, (at, velocity)) in rhythm.into_iter().enumerate() {
            let start = bar as f64 * 4.0 + at;
            if start >= total - 1e-9 {
                break;
            }
            slots.push(Slot {
                start,
                length: 0.0,
                velocity: (velocity + 0.06 * (dice(s.take, bar, index, 13) - 0.5)).clamp(0.05, 1.0),
                index,
                bar,
                ending: part == Part::Cadence && index + 1 == count,
            });
        }
    }
    // Lengths: up to the next note (a breath after a cadence's long note).
    for i in 0..slots.len() {
        let next = slots.get(i + 1).map_or(total, |n| n.start);
        let gap = next - slots[i].start;
        let sl = &mut slots[i];
        sl.length = if sl.ending {
            let bar_end = ((sl.bar + 1) as f64 * 4.0).min(total);
            let rest = if dice(s.take, sl.bar, 0, 14) < 0.5 {
                0.5
            } else {
                1.0
            };
            (bar_end - rest - sl.start).max(1.0).min(gap)
        } else {
            (gap.min(feel.max_hold) * feel.legato).max(0.1)
        };
    }

    // 2. Pitches.
    let center = s.center as i32 + feel.register;
    let (lo, hi) = (center - feel.span.0, center + feel.span.1);
    let leap_chance = (feel.leap + 0.45 * s.leaps.clamp(0.0, 1.0)).min(0.8);
    // Shapes of parts already written: (first note, scale steps between notes).
    let mut shapes: [Option<(i32, Vec<i32>)>; 2] = [None, None];
    let mut notes: Vec<ClipNote> = Vec::with_capacity(slots.len() + 8);
    let mut prev = center;
    let mut dir: i32 = 1;
    let mut leapt = false;
    // The part whose shape this bar is recording.
    let mut recording: Option<usize> = None;
    for (i, sl) in slots.iter().enumerate() {
        let part = part_of(sl.bar);
        let (chord, change) = chord_at(progression, sl.start);
        let tones = chord_tones(key, chord);
        let scale = local_scale(key, chord, feel.pentatonic);
        let beat = sl.start - sl.bar as f64 * 4.0;
        let strong = change
            || sl.ending
            || sl.length >= 0.95
            || (beat.fract() == 0.0 && beat as i32 % 2 == 0);
        let allowed = if strong { &tones } else { &scale };
        let r = |salt| dice(s.take, sl.bar, sl.index, salt);
        let bar_len = slots[i..].iter().take_while(|o| o.bar == sl.bar).count() + sl.index;

        // Replay a part's shape, unless this is a variation's last notes.
        let shape = match part {
            Part::A => shapes[0].as_ref(),
            Part::Variation => shapes[0]
                .as_ref()
                .filter(|_| sl.index + 2 < bar_len || bar_len < 3),
            Part::B => shapes[1].as_ref(),
            Part::Cadence => None,
        };
        let note = if let Some((first, steps)) = shape
            && (sl.index == 0 || steps.len() >= sl.index)
        {
            let target = if sl.index == 0 {
                *first
            } else {
                move_steps(prev, steps[sl.index - 1], &scale)
            };
            nearest(target, allowed, lo, hi, dir)
        } else if notes.is_empty() {
            // Start on the third or fifth near the middle.
            let target = center + if r(15) < 0.5 { 0 } else { 3 };
            nearest(target, &tones, lo, hi, 1)
        } else if sl.ending && sl.bar + 1 == bars {
            // Home: the key note if the chord has it, else its root.
            let home = if tones[key.tonic as usize] {
                key.tonic as i32
            } else {
                (key.tonic + chord.root) as i32
            };
            let mut m = [false; 12];
            m[pc(home)] = true;
            nearest(prev, &m, lo, hi, -1)
        } else {
            // Which way: back toward the middle, onward, down into a cadence.
            let pull = (center - prev) as f32 / feel.span.1 as f32;
            let lean = match part {
                Part::Cadence => -0.15,
                _ if sl.index == 0 => 0.1,
                _ => 0.0,
            };
            let up = 0.5 + 0.45 * pull + lean + 0.15 * dir as f32;
            let new_dir = if r(16) < up { 1 } else { -1 };
            let target = if leapt {
                // After a leap, step back the other way.
                move_steps(prev, -dir, &scale)
            } else if r(17) < leap_chance {
                let (a, b) = feel.leap_size;
                let size = a + ((b - a + 1) as f32 * r(18)) as i32;
                prev + new_dir * size.min(b)
            } else if !strong && r(19) < feel.repeat {
                prev
            } else {
                let k = if r(20) < 0.75 { 1 } else { 2 };
                move_steps(prev, new_dir * k, &scale)
            };
            nearest(target, allowed, lo, hi, new_dir)
        };
        let moved = note - prev;
        leapt = !notes.is_empty() && moved.abs() >= 5 && !leapt;
        if moved != 0 {
            dir = moved.signum();
        }

        // Remember a part's shape the first time it is written.
        if sl.index == 0 {
            recording = match part {
                Part::A if shapes[0].is_none() => Some(0),
                Part::B if shapes[1].is_none() => Some(1),
                _ => None,
            };
            if let Some(w) = recording {
                shapes[w] = Some((note, Vec::new()));
            }
        } else if let Some(w) = recording
            && let Some((_, steps)) = &mut shapes[w]
        {
            steps.push(steps_between(prev, note, &scale));
        }

        notes.push(ClipNote {
            start: sl.start,
            length: sl.length,
            note: note.clamp(0, 127) as u8,
            velocity: sl.velocity,
        });
        prev = note;
    }

    // 3. A note held into a chord it doesn't belong to moves to the nearest note
    //    of that chord where it changes (like a suspension resolving).
    let mut extra: Vec<ClipNote> = Vec::new();
    for n in &mut notes {
        let mut t = 0.0;
        for p in progression {
            let change = t;
            t += p.beats;
            if change > n.start + 1e-9 && change < n.end() - 0.2 {
                let tones = chord_tones(key, p.chord);
                if !tones[pc(n.note as i32)] {
                    let end = n.end();
                    n.length = change - n.start;
                    let to = nearest(n.note as i32, &tones, lo, hi, -1);
                    extra.push(ClipNote {
                        start: change,
                        length: end - change,
                        note: to as u8,
                        velocity: (n.velocity - 0.1).max(0.3),
                    });
                }
                break;
            }
        }
    }
    notes.extend(extra);
    MidiClip::new(name, total.max(1.0), notes)
}

fn clip_name(key: Key, progression: &[ProgChord]) -> String {
    let names: Vec<String> = progression
        .iter()
        .map(|p| key.chord_name(p.chord))
        .collect();
    let name = format!("Melody {}", names.join("-"));
    if name.len() > 40 {
        format!("Melody in {}", key.name())
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chords::PRESETS;
    use crate::theory::Scale;

    fn settings(style: MelodyStyle) -> MelodySettings {
        MelodySettings {
            style,
            ..Default::default()
        }
    }

    #[test]
    fn melodies_are_one_line_in_range_and_in_the_clip() {
        let key = Key::new(2, Scale::Major);
        for preset in PRESETS {
            let prog = preset.progression();
            let key = Key::new(key.tonic, preset.scale);
            for style in MELODY_STYLES {
                for density in [0.0, 0.5, 1.0] {
                    for take in 0..3 {
                        let s = MelodySettings {
                            density,
                            leaps: density,
                            take,
                            ..settings(style)
                        };
                        let feel = style.feel();
                        let c = s.center as i32 + feel.register;
                        let clip = make_clip(key, &prog, &s);
                        let notes = clip.notes();
                        assert!(notes.len() >= 2, "{} {style:?}", preset.name);
                        for w in notes.windows(2) {
                            assert!(w[0].end() <= w[1].start + 1e-9, "{style:?} {w:?}");
                        }
                        for n in notes {
                            let note = n.note as i32;
                            assert!((c - feel.span.0..=c + feel.span.1).contains(&note));
                            assert!(n.end() <= clip.length + 1e-9);
                        }
                    }
                }
            }
        }
    }

    /// Every note belongs to the key or to the chord under it, and notes on the
    /// strong beats are chord tones.
    #[test]
    fn notes_fit_the_chords() {
        for preset in PRESETS {
            let key = Key::new(9, preset.scale);
            let prog = preset.progression();
            for style in MELODY_STYLES {
                let clip = make_clip(key, &prog, &settings(style));
                for n in clip.notes() {
                    let (chord, _) = chord_at(&prog, n.start);
                    let tones = chord_tones(key, chord);
                    let p = pc(n.note as i32);
                    let in_key = key.scale.contains(((p + 12 - 9) % 12) as u8);
                    assert!(tones[p] || in_key, "{} {style:?} {n:?}", preset.name);
                    let beat = n.start % 4.0;
                    if beat == 0.0 || beat == 2.0 || n.length >= 1.0 {
                        assert!(tones[p], "{} {style:?}: {n:?} not in chord", preset.name);
                    }
                }
            }
        }
    }

    #[test]
    fn a_repeated_part_repeats_its_rhythm() {
        let key = Key::new(0, Scale::Major);
        let prog = PRESETS[0].progression(); // 4 bars: A B A cadence
        for take in 0..5 {
            let s = MelodySettings {
                take,
                ..settings(MelodyStyle::Lyrical)
            };
            let clip = make_clip(key, &prog, &s);
            let starts = |bar: f64| -> Vec<f64> {
                clip.notes()
                    .iter()
                    .filter(|n| n.start >= bar * 4.0 && n.start < bar * 4.0 + 4.0)
                    .map(|n| n.start - bar * 4.0)
                    .collect()
            };
            // (A chord change can add a note: compare where bar 0's notes start.)
            let a = starts(0.0);
            let again = starts(2.0);
            assert!(a.iter().all(|t| again.contains(t)), "{a:?} vs {again:?}");
        }
    }

    #[test]
    fn the_tune_ends_at_home() {
        let key = Key::new(7, Scale::Major);
        // I–IV–V–I: the last chord is the tonic.
        let prog = [0u8, 5, 7, 0].map(|r| ProgChord {
            chord: Chord::new(r, Quality::Major),
            beats: 4.0,
        });
        for style in MELODY_STYLES {
            for take in 0..4 {
                let s = MelodySettings {
                    take,
                    ..settings(style)
                };
                let clip = make_clip(key, &prog, &s);
                let last = clip.notes().last().unwrap();
                if style != MelodyStyle::Riff {
                    assert_eq!(pc(last.note as i32), 7, "{style:?} {last:?}");
                }
            }
        }
    }

    #[test]
    fn density_adds_notes_and_takes_repeat() {
        let key = Key::new(4, Scale::Minor);
        let prog = PRESETS[6].progression();
        for style in MELODY_STYLES {
            let count = |density| {
                let s = MelodySettings {
                    density,
                    ..settings(style)
                };
                make_clip(key, &prog, &s).notes().len()
            };
            assert!(count(0.0) < count(1.0), "{style:?}");
            let s = MelodySettings {
                take: 3,
                ..settings(style)
            };
            assert_eq!(make_clip(key, &prog, &s), make_clip(key, &prog, &s));
            let t = MelodySettings { take: 4, ..s };
            assert_ne!(
                make_clip(key, &prog, &s).notes(),
                make_clip(key, &prog, &t).notes()
            );
        }
    }

    #[test]
    fn scale_steps_round_trip() {
        let key = Key::new(0, Scale::Major);
        let m = local_scale(key, Chord::new(0, Quality::Major), false);
        assert_eq!(move_steps(60, 2, &m), 64);
        assert_eq!(move_steps(60, -1, &m), 59);
        assert_eq!(steps_between(60, 64, &m), 2);
        assert_eq!(steps_between(64, 59, &m), -3);
        // bVII (Bb) in C major: B gives way to Bb.
        let bent = local_scale(key, Chord::new(10, Quality::Major), false);
        assert!(bent[10] && !bent[11]);
        // Pentatonic C major: no F or B.
        let p = local_scale(key, Chord::new(9, Quality::Minor), true);
        assert!(!p[5] && !p[11] && p[9]);
    }
}
