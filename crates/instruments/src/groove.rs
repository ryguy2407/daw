//! Beat generator: makes drum parts from a style and two dials, like a session
//! drummer you steer rather than program.
//!
//! * **Density** (sparse → dense): how many hits. Sparse is quarter-note hats, kick on
//!   1, maybe a half-time snare; dense is 16th hats and a busy kick.
//! * **Complexity** (simple → complex): how surprising they are. Simple repeats the
//!   same bar and stays on the beat; complex adds syncopated kicks (on 16ths between
//!   the beats), snare ghost notes, open hi-hats, and changes from bar to bar.
//! * **Fills**: how often a phrase ends in a fill (every 8 or every 4 bars), and a
//!   crash marks the start of the next phrase.
//! * **Humanize** and **Swing**: tiny late hits and velocity wobble, and the off-beat
//!   16ths pushed late for a shuffle.
//!
//! How hits are chosen: every 16th of the bar has a *weight* per drum (how natural a
//! hit is there in the style: beat 1 kick 1.0, the 16th before beat 3 low). Density
//! sets the bar a weight has to clear; complexity raises the off-beat weights and adds
//! randomness. The randomness comes from the bar number and the Take, so bar 5 is the
//! same every time it's played (a song plays the same twice), and generating any bar
//! needs nothing from the bars before it. That makes it safe for the audio thread:
//! [`generate`] fills a fixed [`Bar`] and never allocates.

/// General MIDI drum notes used by the generator.
pub mod notes {
    pub const KICK: u8 = 36;
    pub const SNARE: u8 = 38;
    pub const FLOOR_TOM: u8 = 41;
    pub const CLOSED_HAT: u8 = 42;
    pub const MID_TOM: u8 = 45;
    pub const OPEN_HAT: u8 = 46;
    pub const HIGH_TOM: u8 = 48;
    pub const CRASH: u8 = 49;
    pub const RIDE: u8 = 51;
}
use notes::*;

/// Drumming styles. Each has its own weights and feel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    RockPop,
}

/// Labels for a style picker, in [`Style`] order.
pub const STYLE_LABELS: &[&str] = &["Rock / Pop"];

impl Style {
    /// The style at `i` in [`STYLE_LABELS`] (the first one if out of range).
    pub fn from_index(_i: usize) -> Self {
        Style::RockPop
    }
}

/// Everything that decides the beat. All dials are 0..=1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Groove {
    pub style: Style,
    pub density: f32,
    pub complexity: f32,
    pub fills: f32,
    pub humanize: f32,
    pub swing: f32,
    /// Keep time on the ride instead of the hi-hat.
    pub ride: bool,
    /// Which "performance": another take gives different choices with the same dials.
    pub take: u32,
}

impl Default for Groove {
    fn default() -> Self {
        Self {
            style: Style::RockPop,
            density: 0.5,
            complexity: 0.3,
            fills: 0.5,
            humanize: 0.5,
            swing: 0.0,
            ride: false,
            take: 0,
        }
    }
}

/// One drum hit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    /// Beats from the start of the bar, 0.0..4.0.
    pub beat: f64,
    pub note: u8,
    /// 0..=1.
    pub velocity: f32,
}

/// The most hits one bar can hold (16 per drum lane is the most any lane makes).
pub const MAX_HITS: usize = 96;
/// Beats per bar (the generator plays 4/4).
pub const BEATS: f64 = 4.0;
const STEPS: usize = 16;
const STEP: f64 = BEATS / STEPS as f64;

/// A bar of hits in a fixed array, sorted by time once generated.
#[derive(Debug, Clone)]
pub struct Bar {
    hits: [Hit; MAX_HITS],
    len: usize,
}

impl Default for Bar {
    fn default() -> Self {
        Self {
            hits: [Hit {
                beat: 0.0,
                note: 0,
                velocity: 0.0,
            }; MAX_HITS],
            len: 0,
        }
    }
}

impl Bar {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn hits(&self) -> &[Hit] {
        &self.hits[..self.len]
    }

    fn push(&mut self, hit: Hit) {
        if self.len < MAX_HITS {
            self.hits[self.len] = hit;
            self.len += 1;
        }
    }
}

/// A number 0..1 that depends only on its inputs (a hash): the same take, bar, lane
/// and step always roll the same.
fn roll(take: u32, bar: u32, lane: u32, step: u32) -> f32 {
    // splitmix64: scrambles the bits of a counter into a random-looking number.
    let mut z = ((take as u64) << 48 ^ (bar as u64) << 16 ^ (lane as u64) << 8 ^ step as u64)
        .wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 40) as f32 / (1u64 << 24) as f32
}

/// Dice lanes (so each kind of decision has its own random numbers).
const L_TIME: u32 = 1;
const L_KICK: u32 = 2;
const L_GHOST: u32 = 3;
const L_OPEN: u32 = 4;
const L_FILL: u32 = 5;
const L_FEEL: u32 = 6;
const L_VEL: u32 = 7;
const L_BAR: u32 = 8;

/// Rock/pop kick: how natural a kick is on each 16th (1 = always). Off-beat 16ths
/// (odd steps) are syncopation, scaled up by Complexity. Beats 2 and 4 belong to the
/// snare.
const ROCK_KICK: [f32; STEPS] = [
    1.0, 0.05, 0.25, 0.15, 0.0, 0.1, 0.38, 0.2, 0.92, 0.1, 0.62, 0.22, 0.0, 0.18, 0.33, 0.12,
];
/// Where snare ghost notes go (quiet in-between hits), with how likely each is.
const ROCK_GHOST: [f32; STEPS] = [
    0.0, 0.3, 0.5, 0.8, 0.0, 0.2, 0.4, 0.9, 0.0, 0.5, 0.4, 0.8, 0.0, 0.3, 0.5, 0.7,
];

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Fill in `out` with bar number `bar` (0 = the first bar of the song).
pub fn generate(g: &Groove, bar: u32, out: &mut Bar) {
    out.len = 0;
    let density = g.density.clamp(0.0, 1.0);
    let complexity = g.complexity.clamp(0.0, 1.0);
    let take = g.take;
    // Simple grooves repeat: their dice come from the same bar every time. The more
    // complex, the more bars get their own dice (and so their own variations).
    let dice_bar = if roll(take, bar, L_BAR, 0) < complexity * 0.9 {
        bar
    } else {
        0
    };
    let r = |lane: u32, step: usize| roll(take, dice_bar, lane, step as u32);

    // Phrases: 8 bars, or 4 when fills are frequent. The last bar of a phrase ends in
    // a fill, and the next phrase starts with a crash.
    let phrase = if g.fills > 0.5 { 4 } else { 8 };
    let fill_bar = g.fills > 0.0 && (bar + 1).is_multiple_of(phrase);
    let fill_beats = if complexity > 0.5 || g.fills > 0.8 {
        2
    } else {
        1
    };
    let groove_steps = if fill_bar {
        STEPS - fill_beats * 4
    } else {
        STEPS
    };
    let crash = bar.is_multiple_of(phrase) && density > 0.15 && g.fills > 0.0;
    // Very sparse: half time (snare on 3 only, kick on 1).
    let half_time = density < 0.15;

    let mut push = |step: usize, note: u8, velocity: f32, lane_seed: u32| {
        // Feel: swing pushes off-beat 16ths late (all the way = triplet feel);
        // humanize makes hits a little late, by different amounts.
        let swing = if step % 2 == 1 {
            g.swing as f64 * STEP / 3.0
        } else {
            0.0
        };
        let late =
            g.humanize as f64 * 0.012 * roll(take, bar, L_FEEL, step as u32 * 8 + lane_seed) as f64;
        let wobble =
            g.humanize * 0.14 * (roll(take, bar, L_VEL, step as u32 * 8 + lane_seed) - 0.5);
        out.push(Hit {
            beat: step as f64 * STEP + swing + late,
            note,
            velocity: (velocity + wobble).clamp(0.05, 1.0),
        });
    };

    // Time-keeping: hi-hat or ride. Quarter notes weigh most, then 8ths, then 16ths;
    // density lowers the bar they have to clear.
    let keeper = if g.ride { RIDE } else { CLOSED_HAT };
    let time_bar = lerp(0.95, 0.25, density);
    let open_chance = if g.ride {
        0.0
    } else {
        ((complexity - 0.35) * 1.3).max(0.0)
    };
    for step in 0..groove_steps {
        if step == 0 && crash {
            continue; // the crash takes beat 1
        }
        let weight = match step % 4 {
            0 => 1.0,
            2 => 0.75,
            // 16ths: complexity makes some more likely than others.
            _ => 0.45 + (r(L_TIME, step) - 0.5) * 0.4 * complexity,
        };
        if weight < time_bar {
            continue;
        }
        let velocity = match step % 4 {
            0 if step == 0 => 0.85,
            0 => 0.78,
            2 => 0.58,
            _ => 0.42,
        };
        // Open hi-hat on the "and" of 4 (sometimes the "and" of 2): it rings into
        // the next beat, where the next closed hat chokes it.
        let open = (step == 14 && r(L_OPEN, step) < open_chance)
            || (step == 6 && r(L_OPEN, step) < open_chance * 0.4);
        if open {
            push(step, OPEN_HAT, velocity + 0.1, 0);
        } else {
            push(step, keeper, velocity, 0);
        }
    }
    if crash {
        push(0, CRASH, 0.9, 1);
    }

    // Kick.
    let kick_bar = lerp(0.9, 0.3, density);
    // Complexity makes the kicks between beats 1 and 3 more likely, and the ones on
    // off-beat 16ths (syncopation) more again.
    let busier = 0.7 + 0.8 * complexity;
    let syncopation = 0.3 + 1.0 * complexity;
    for (step, &base) in ROCK_KICK.iter().enumerate().take(groove_steps) {
        if half_time && step != 0 {
            continue;
        }
        let mut weight = base;
        // Beats 1 and 3 are the groove's anchor: never moved.
        if base < 0.9 {
            weight *= busier;
            if step % 2 == 1 {
                weight *= syncopation;
            }
            // Complex grooves move things around a little from bar to bar.
            weight += (r(L_KICK, step) - 0.5) * 0.3 * complexity;
        }
        if step == 0 || weight >= kick_bar {
            let velocity = if step == 0 { 0.95 } else { 0.85 };
            push(step, KICK, velocity, 2);
        }
    }

    // Snare: the backbeat on 2 and 4 (3 in half time), plus ghost notes.
    let backbeats: &[usize] = if half_time { &[8] } else { &[4, 12] };
    for &step in backbeats {
        if step < groove_steps {
            push(step, SNARE, if step == 12 { 0.95 } else { 0.92 }, 3);
        }
    }
    let ghost_chance = complexity.powf(1.5) * (0.3 + 0.7 * density) * 0.6;
    for (step, &base) in ROCK_GHOST.iter().enumerate().take(groove_steps) {
        if base > 0.0 && r(L_GHOST, step) < base * ghost_chance {
            push(step, SNARE, 0.16 + 0.08 * r(L_GHOST, step + 16), 4);
        }
    }

    // The fill: around the kit from the snare down to the floor tom, getting
    // louder. 8th notes when simple, 16ths when complex; density decides how many
    // are left out.
    if fill_bar {
        let start = groove_steps;
        let every = if complexity < 0.35 { 2 } else { 1 };
        let kit = [SNARE, HIGH_TOM, MID_TOM, FLOOR_TOM];
        let count = STEPS - start;
        for step in (start..STEPS).step_by(every) {
            let on_beat = step % 4 == 0;
            let keep = 0.55 + 0.45 * density;
            if !on_beat && roll(take, bar, L_FILL, step as u32) > keep {
                continue;
            }
            let progress = (step - start) as f32 / count as f32;
            let mut drum = (progress * kit.len() as f32) as usize;
            // Complex fills don't just walk down the kit.
            if roll(take, bar, L_FILL, step as u32 + 32) < complexity * 0.4 {
                drum = (roll(take, bar, L_FILL, step as u32 + 64) * kit.len() as f32) as usize;
            }
            let velocity = 0.68 + 0.27 * progress;
            push(step, kit[drum.min(kit.len() - 1)], velocity, 5);
            // A busy drummer keeps the kick going under the fill.
            if on_beat && density > 0.5 {
                push(step, KICK, 0.8, 6);
            }
        }
    }

    // In place (a stable sort may allocate, and this can run on the audio thread).
    out.hits[..out.len].sort_unstable_by(|a, b| a.beat.total_cmp(&b.beat));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn groove(density: f32, complexity: f32) -> Groove {
        Groove {
            density,
            complexity,
            fills: 0.0,
            humanize: 0.0,
            ..Groove::default()
        }
    }

    /// All hits of `bars` bars, with their bar's start added.
    fn song(g: &Groove, bars: u32) -> Vec<Hit> {
        let mut bar = Bar::new();
        let mut all = Vec::new();
        for b in 0..bars {
            generate(g, b, &mut bar);
            all.extend(bar.hits().iter().map(|h| Hit {
                beat: h.beat + b as f64 * BEATS,
                ..*h
            }));
        }
        all
    }

    fn count(hits: &[Hit], note: u8) -> usize {
        hits.iter().filter(|h| h.note == note).count()
    }

    /// Share of kicks and snares not on an 8th note.
    fn syncopation(hits: &[Hit]) -> f32 {
        let drums: Vec<_> = hits
            .iter()
            .filter(|h| h.note == KICK || h.note == SNARE)
            .collect();
        let off = drums
            .iter()
            .filter(|h| ((h.beat / STEP).round() as i64) % 2 == 1)
            .count();
        off as f32 / drums.len() as f32
    }

    #[test]
    fn more_density_more_hits() {
        for complexity in [0.0, 0.5, 1.0] {
            let mut last = 0;
            for density in [0.0, 0.25, 0.5, 0.75, 1.0] {
                let n = song(&groove(density, complexity), 8).len();
                assert!(
                    n > last,
                    "density {density}, complexity {complexity}: {n} <= {last}"
                );
                last = n;
            }
        }
    }

    #[test]
    fn sparse_is_quarter_hats_dense_is_sixteenths() {
        let sparse = song(&groove(0.05, 0.0), 1);
        assert_eq!(count(&sparse, CLOSED_HAT), 4);
        let mid = song(&groove(0.35, 0.0), 1);
        assert_eq!(count(&mid, CLOSED_HAT), 8);
        let dense = song(&groove(1.0, 0.0), 1);
        assert_eq!(count(&dense, CLOSED_HAT), 16);
    }

    #[test]
    fn more_complexity_more_syncopation_and_ghosts() {
        let simple = song(&groove(0.6, 0.0), 16);
        let complex = song(&groove(0.6, 1.0), 16);
        assert!(syncopation(&complex) > syncopation(&simple) + 0.1);
        let ghosts = |h: &[Hit]| {
            h.iter()
                .filter(|h| h.note == SNARE && h.velocity < 0.3)
                .count()
        };
        assert_eq!(ghosts(&simple), 0);
        assert!(ghosts(&complex) > 8);
        assert_eq!(count(&simple, OPEN_HAT), 0);
        assert!(count(&complex, OPEN_HAT) > 0);
    }

    #[test]
    fn simple_repeats_complex_varies() {
        let bars = |g: &Groove| {
            (0..8)
                .map(|b| {
                    let mut bar = Bar::new();
                    generate(g, b, &mut bar);
                    bar.hits().to_vec()
                })
                .collect::<Vec<_>>()
        };
        let simple = bars(&groove(0.6, 0.0));
        assert!(simple.windows(2).all(|w| w[0] == w[1]));
        let complex = bars(&groove(0.6, 0.9));
        assert!(complex.windows(2).any(|w| w[0] != w[1]));
    }

    #[test]
    fn backbeat_on_two_and_four() {
        for density in [0.2, 0.5, 1.0] {
            for complexity in [0.0, 1.0] {
                let mut bar = Bar::new();
                generate(&groove(density, complexity), 3, &mut bar);
                for beat in [1.0, 3.0] {
                    assert!(
                        bar.hits()
                            .iter()
                            .any(|h| h.note == SNARE && h.beat == beat && h.velocity > 0.8),
                        "density {density}, complexity {complexity}: no snare on {beat}"
                    );
                }
            }
        }
    }

    #[test]
    fn fills_end_phrases_and_a_crash_starts_the_next() {
        let g = Groove {
            fills: 0.3, // every 8 bars
            ..groove(0.6, 0.6)
        };
        let mut bar = Bar::new();
        generate(&g, 7, &mut bar);
        let toms = |b: &Bar| {
            b.hits()
                .iter()
                .filter(|h| [HIGH_TOM, MID_TOM, FLOOR_TOM].contains(&h.note))
                .count()
        };
        assert!(toms(&bar) >= 2, "bar 8 fills");
        assert!(
            bar.hits()
                .iter()
                .filter(|h| h.beat >= 2.0)
                .all(|h| h.note != CLOSED_HAT)
        );
        generate(&g, 3, &mut bar);
        assert_eq!(toms(&bar), 0, "no fill mid-phrase");
        generate(&g, 8, &mut bar);
        assert!(bar.hits().iter().any(|h| h.note == CRASH && h.beat == 0.0));
        // Frequent fills: every 4 bars.
        let g = Groove { fills: 0.9, ..g };
        generate(&g, 3, &mut bar);
        assert!(toms(&bar) >= 2);
    }

    #[test]
    fn same_take_same_beat_and_hits_stay_in_the_bar() {
        let g = Groove {
            humanize: 1.0,
            swing: 1.0,
            fills: 1.0,
            ..groove(1.0, 1.0)
        };
        assert_eq!(song(&g, 8), song(&g, 8));
        let other = Groove { take: 5, ..g };
        assert_ne!(song(&g, 8), song(&other, 8));
        let mut bar = Bar::new();
        for b in 0..64 {
            generate(&g, b, &mut bar);
            assert!(bar.hits().len() < MAX_HITS);
            assert!(bar.hits().windows(2).all(|w| w[0].beat <= w[1].beat));
            for h in bar.hits() {
                assert!((0.0..BEATS).contains(&h.beat), "{h:?}");
                assert!((0.05..=1.0).contains(&h.velocity));
            }
        }
    }

    #[test]
    fn swing_delays_the_off_sixteenths() {
        let g = Groove {
            swing: 1.0,
            ..groove(1.0, 0.0)
        };
        let mut bar = Bar::new();
        generate(&g, 0, &mut bar);
        let hats: Vec<f64> = bar
            .hits()
            .iter()
            .filter(|h| h.note == CLOSED_HAT)
            .map(|h| h.beat)
            .collect();
        // Full swing: the 2nd 16th of each 8th lands on the triplet (1/3 of a beat).
        assert!((hats[1] - 1.0 / 3.0).abs() < 1e-9, "{}", hats[1]);
        assert_eq!(hats[2], 0.5);
    }
}
