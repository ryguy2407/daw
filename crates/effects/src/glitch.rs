//! Glitch: a beat repeater. On beat lines it sometimes grabs the next slice of sound
//! (a 1/16, a 1/8...) and stutters it: "ev-ev-ev-every". Each repeat can play
//! backwards, an octave down or up (like tape slowed or sped up), get quieter, or be
//! thrown into an echo that rings on after the glitch is over.
//!
//! How it works:
//! - Every *Interval* (e.g. each bar) it rolls the dice against *Chance*. If it wins,
//!   a glitch starts on that beat line (or on a random 1/16 or 1/8 inside it).
//! - The first slice passes through as it is, while being recorded. Then the
//!   recording plays again and again until the glitch's *Length* is over, and the
//!   sound carries on as normal. Because slices are note lengths that start on beat
//!   lines, the repeats are in time with the song.
//! - Every repeat rolls its own dice for Reverse, Pitch, Echo and (with Variation) a
//!   shorter slice, so no two glitches are quite the same. The dice come from a fixed
//!   starting number (*Take*), so a render sounds the same every time; another Take
//!   gives a different performance.
//! - Every slice fades in and out over 2 ms, so the cuts don't click.

use dsp::{Noise, Smoother};
use engine::{Curve, Effect, ParamDef, Preset, Unit};

use crate::EffectInfo;
use crate::sync::{DIVISION_LABELS, beats_to_seconds, division_beats};

pub const INFO: EffectInfo = EffectInfo {
    id: "glitch",
    name: "Glitch",
    description: "Beat repeater: tempo-synced stutters with random reverses, octave jumps and echoes",
    create: |sr| Box::new(Glitch::new(sr)),
    params: PARAMS,
    presets: PRESETS,
};

const INTERVAL: usize = 0;
const CHANCE: usize = 1;
const WHERE: usize = 2;
const SLICE: usize = 3;
const LENGTH: usize = 4;
const VARIATION: usize = 5;
const REVERSE: usize = 6;
const PITCH: usize = 7;
const DECAY: usize = 8;
const ECHO: usize = 9;
const ECHO_TIME: usize = 10;
const ECHO_FEEDBACK: usize = 11;
const MODE: usize = 12;
const TAKE: usize = 13;

const INTERVAL_LABELS: &[&str] = &["1/4", "1/2", "1 bar", "2 bars", "4 bars"];
const INTERVAL_BEATS: [f64; 5] = [1.0, 2.0, 4.0, 8.0, 16.0];
const WHERE_LABELS: &[&str] = &["On the line", "Random 1/16", "Random 1/8"];
/// The last choice picks one of the others at random for each glitch.
const SLICE_LABELS: &[&str] = &["1/32", "1/16", "1/8", "1/4", "1/2", "Random"];
const SLICE_BEATS: [f64; 5] = [0.125, 0.25, 0.5, 1.0, 2.0];
const LENGTH_LABELS: &[&str] = &["1/8", "1/4", "1/2", "1 bar", "2 bars"];
const LENGTH_BEATS: [f64; 5] = [0.5, 1.0, 2.0, 4.0, 8.0];
const TAKE_LABELS: &[&str] = &["1", "2", "3", "4", "5", "6", "7", "8"];

const PARAMS: &[ParamDef] = &[
    ParamDef::new(
        "interval",
        "Interval",
        0.0,
        4.0,
        2.0, // 1 bar
        Unit::Choice(INTERVAL_LABELS),
        Curve::Linear,
    ),
    ParamDef::new(
        "chance",
        "Chance",
        0.0,
        1.0,
        0.5,
        Unit::Percent,
        Curve::Linear,
    ),
    ParamDef::new(
        "where",
        "Where",
        0.0,
        2.0,
        0.0,
        Unit::Choice(WHERE_LABELS),
        Curve::Linear,
    ),
    ParamDef::new(
        "slice",
        "Slice",
        0.0,
        5.0,
        1.0, // 1/16
        Unit::Choice(SLICE_LABELS),
        Curve::Linear,
    ),
    ParamDef::new(
        "length",
        "Length",
        0.0,
        4.0,
        2.0, // 1/2
        Unit::Choice(LENGTH_LABELS),
        Curve::Linear,
    ),
    ParamDef::new(
        "variation",
        "Variation",
        0.0,
        1.0,
        0.0,
        Unit::Percent,
        Curve::Linear,
    ),
    ParamDef::new(
        "reverse",
        "Reverse",
        0.0,
        1.0,
        0.25,
        Unit::Percent,
        Curve::Linear,
    ),
    ParamDef::new(
        "pitch",
        "Pitch",
        0.0,
        1.0,
        0.0,
        Unit::Percent,
        Curve::Linear,
    ),
    ParamDef::new(
        "decay",
        "Decay",
        0.0,
        1.0,
        0.1,
        Unit::Percent,
        Curve::Linear,
    ),
    ParamDef::new("echo", "Echo", 0.0, 1.0, 0.2, Unit::Percent, Curve::Linear),
    ParamDef::new(
        "echo_time",
        "Echo Time",
        0.0,
        11.0,
        6.0, // 1/8 dotted
        Unit::Choice(DIVISION_LABELS),
        Curve::Linear,
    ),
    ParamDef::new(
        "echo_feedback",
        "Echo Fdbk",
        0.0,
        0.85,
        0.45,
        Unit::Percent,
        Curve::Linear,
    ),
    ParamDef::new(
        "mode",
        "Mode",
        0.0,
        1.0,
        0.0,
        Unit::Choice(&["Insert", "Mix"]),
        Curve::Linear,
    ),
    ParamDef::new(
        "take",
        "Take",
        0.0,
        7.0,
        0.0,
        Unit::Choice(TAKE_LABELS),
        Curve::Linear,
    ),
];

const PRESETS: &[Preset] = &[
    // A chopped, scattered vocal: frequent short stutters, landing anywhere in the
    // bar, with backwards bits and stray echoes.
    Preset {
        name: "Right Place",
        values: &[
            ("interval", 2.0),
            ("chance", 0.7),
            ("where", 2.0),
            ("slice", 5.0),
            ("length", 2.0),
            ("variation", 0.35),
            ("reverse", 0.35),
            ("pitch", 0.1),
            ("decay", 0.08),
            ("echo", 0.3),
            ("echo_time", 6.0),
            ("echo_feedback", 0.45),
        ],
    },
    // Now and then a quick 1/16 stutter on a downbeat, no tricks.
    Preset {
        name: "Gentle Stutter",
        values: &[
            ("interval", 3.0),
            ("chance", 0.6),
            ("slice", 1.0),
            ("length", 1.0),
            ("reverse", 0.0),
            ("decay", 0.15),
            ("echo", 0.1),
        ],
    },
    // A beat-long slice, then the same beat played backwards into a long echo.
    Preset {
        name: "Tape Reverse",
        values: &[
            ("interval", 2.0),
            ("chance", 0.6),
            ("slice", 3.0),
            ("length", 2.0),
            ("reverse", 1.0),
            ("decay", 0.0),
            ("echo", 0.5),
            ("echo_time", 8.0),
            ("echo_feedback", 0.5),
        ],
    },
    // Repeats that slow down (octave below) or speed up (octave above), like a
    // hand on a tape reel.
    Preset {
        name: "Tape Warp",
        values: &[
            ("interval", 2.0),
            ("chance", 0.6),
            ("slice", 2.0),
            ("length", 3.0),
            ("variation", 0.2),
            ("reverse", 0.15),
            ("pitch", 0.7),
            ("decay", 0.1),
            ("echo", 0.15),
        ],
    },
    // Rolls that speed up: 1/8 slices that halve or quarter as they go.
    Preset {
        name: "Roll",
        values: &[
            ("interval", 2.0),
            ("chance", 0.5),
            ("slice", 2.0),
            ("length", 2.0),
            ("variation", 0.8),
            ("reverse", 0.0),
            ("decay", 0.05),
            ("echo", 0.0),
        ],
    },
    // Everything, often.
    Preset {
        name: "Chaos",
        values: &[
            ("interval", 1.0),
            ("chance", 0.8),
            ("where", 1.0),
            ("slice", 5.0),
            ("length", 2.0),
            ("variation", 0.7),
            ("reverse", 0.5),
            ("pitch", 0.4),
            ("decay", 0.05),
            ("echo", 0.4),
            ("echo_time", 5.0),
            ("echo_feedback", 0.6),
        ],
    },
];

/// The longest slice that can be recorded (seconds, at the rate the effect was
/// created at): a 1/2 note at 40 BPM.
const CAPTURE_SECONDS: f32 = 3.0;
/// Longest echo time (seconds).
const ECHO_SECONDS: f32 = 4.0;
/// Every slice fades in and out over this long, so cuts don't click.
const FADE_MS: f32 = 2.0;
/// Shortest slice that Variation makes (beats): a 1/32 note.
const MIN_SLICE_BEATS: f64 = 0.125;
/// How loud the echoes are against the glitch that made them.
const ECHO_LEVEL: f32 = 0.7;
/// Echoes get darker each time round (one-pole low-pass, Hz).
const ECHO_DAMPING_HZ: f32 = 4500.0;

/// One glitch in progress.
struct Run {
    /// Samples recorded on the first pass (the longest any repeat plays).
    slice: usize,
    /// Samples left in the whole glitch.
    remaining: usize,
    /// Repeat number: 0 = the first pass (live, being recorded).
    n: u32,
    /// This repeat: how long it lasts, where it is, and how much of the recording it
    /// plays (less than `slice` when Variation shortened it).
    len: usize,
    pos: usize,
    source: usize,
    speed: f32,
    reverse: bool,
    gain: f32,
    echo: bool,
}

pub struct Glitch {
    sample_rate: f32,
    bpm: f64,

    interval: f32,
    chance: f32,
    place: f32,
    slice: f32,
    length: f32,
    variation: f32,
    reverse: f32,
    pitch: f32,
    decay: f32,
    echo_chance: f32,
    echo_time: f32,
    echo_feedback: Smoother,
    insert: bool,
    take: f32,

    dice: Noise,
    /// Position the host gave for the next block (beat, beats per sample), when the
    /// song is playing.
    host: Option<(f64, f64)>,
    /// Our own beat count, used while the song isn't playing (so it still glitches
    /// in time, e.g. on a monitored mic).
    beat: f64,
    /// The interval the last sample was in (a change = a new interval: roll).
    last_interval: Option<i64>,
    /// When the next glitch starts (beat), if the dice said so.
    pending: Option<f64>,
    run: Option<Run>,
    /// [left, right] recording of the slice.
    capture: [Vec<f32>; 2],
    /// How much of the sound itself is heard (0 while repeats replace it).
    dry_gain: f32,
    fade: usize,

    /// Ping-pong echo of the slices that won the Echo roll.
    lines: [Vec<f32>; 2],
    write: usize,
    echo_delay: Smoother,
    damp: [f32; 2],
    damp_coeff: f32,
}

impl Glitch {
    pub fn new(sample_rate: f32) -> Self {
        let cap = (CAPTURE_SECONDS * sample_rate) as usize + 2;
        let line = (ECHO_SECONDS * sample_rate) as usize + 4;
        let mut g = Self {
            sample_rate,
            bpm: 120.0,
            interval: 2.0,
            chance: 0.5,
            place: 0.0,
            slice: 1.0,
            length: 2.0,
            variation: 0.0,
            reverse: 0.25,
            pitch: 0.0,
            decay: 0.1,
            echo_chance: 0.2,
            echo_time: 6.0,
            echo_feedback: Smoother::new(0.45, 20.0, sample_rate),
            insert: true,
            take: 0.0,
            dice: Noise::new(1),
            host: None,
            beat: 0.0,
            last_interval: None,
            pending: None,
            run: None,
            capture: [vec![0.0; cap], vec![0.0; cap]],
            dry_gain: 1.0,
            fade: 1,
            lines: [vec![0.0; line], vec![0.0; line]],
            write: 0,
            echo_delay: Smoother::new(1.0, 80.0, sample_rate),
            damp: [0.0; 2],
            damp_coeff: 0.0,
        };
        for (i, p) in PARAMS.iter().enumerate() {
            g.set_param(i, p.default);
        }
        g.set_sample_rate(sample_rate);
        g.echo_feedback.snap(g.echo_feedback.target());
        g
    }

    /// The dice: a number from 0 up to (not including) 1.
    fn roll(&mut self) -> f32 {
        (self.dice.tick() + 1.0) * 0.5
    }

    /// True with probability `p`.
    fn chance(&mut self, p: f32) -> bool {
        p > 0.0 && self.roll() < p
    }

    fn reseed(&mut self) {
        // Different, fixed starting numbers per take.
        let take = self.take.round().max(0.0) as u32;
        self.dice = Noise::new(0x9E37_79B9 ^ (take + 1).wrapping_mul(0x85EB_CA6B));
    }

    fn update_echo_time(&mut self) {
        let seconds = beats_to_seconds(division_beats(self.echo_time), self.bpm) as f32;
        let max = (self.lines[0].len() - 3) as f32;
        self.echo_delay
            .set_target((seconds * self.sample_rate).clamp(1.0, max));
    }

    /// A new interval has begun at `start` (beat): maybe plan a glitch in it.
    fn new_interval(&mut self, start: f64, interval: f64) {
        self.pending = None;
        if !self.chance(self.chance) {
            return;
        }
        let step = match self.place.round() as i32 {
            1 => 0.25,
            2 => 0.5,
            _ => return self.pending = Some(start),
        };
        let spots = (interval / step).round().max(1.0);
        let k = (self.roll() as f64 * spots).floor().min(spots - 1.0);
        self.pending = Some(start + k * step);
    }

    /// Start a glitch now, `per` = beats per sample.
    fn start(&mut self, per: f64) {
        let choice = self.slice.round().max(0.0) as usize;
        let beats = if choice >= SLICE_BEATS.len() {
            // Random: 1/32 to 1/4.
            SLICE_BEATS[(self.roll() * 4.0) as usize % 4]
        } else {
            SLICE_BEATS[choice]
        };
        let samples = |beats: f64| (beats / per.max(1e-12)).round() as usize;
        let slice = samples(beats).clamp(4 * self.fade, self.capture[0].len());
        let length = LENGTH_BEATS[(self.length.round().max(0.0) as usize).min(4)];
        // At least one repeat after the first pass.
        let total = samples(length).max(2 * slice);
        let echo = self.chance(self.echo_chance);
        self.run = Some(Run {
            slice,
            remaining: total,
            n: 0,
            len: slice,
            pos: 0,
            source: slice,
            speed: 1.0,
            reverse: false,
            gain: 1.0,
            echo,
        });
    }

    /// Set up the next repeat of the glitch (`per` = beats per sample).
    fn next_repeat(&mut self, per: f64) {
        let variation = self.chance(self.variation);
        let halvings = if self.roll() < 0.5 { 1 } else { 2 };
        let reverse = self.chance(self.reverse);
        let speed = if self.chance(self.pitch) {
            if self.roll() < 0.5 { 0.5 } else { 2.0 }
        } else {
            1.0
        };
        let echo = self.chance(self.echo_chance);
        let shortest = ((MIN_SLICE_BEATS / per.max(1e-12)).round() as usize).max(4 * self.fade);
        let decay = 1.0 - self.decay;
        let Some(run) = self.run.as_mut() else {
            return;
        };
        run.n += 1;
        run.source = run.slice;
        if variation {
            run.source = (run.slice >> halvings).max(shortest).min(run.slice);
        }
        run.len = run.source.min(run.remaining);
        run.pos = 0;
        run.reverse = reverse;
        run.speed = speed;
        run.gain = decay.powi(run.n as i32);
        run.echo = echo;
    }

    /// The echo line `delay` samples ago on `side` (straight-line interpolation).
    #[inline]
    fn read_echo(&self, side: usize, delay: f32) -> f32 {
        let line = &self.lines[side];
        let len = line.len();
        let mut pos = self.write as f32 - delay;
        if pos < 0.0 {
            pos += len as f32;
        }
        let i = (pos as usize).min(len - 1);
        let frac = pos - i as f32;
        let j = if i + 1 == len { 0 } else { i + 1 };
        line[i] + (line[j] - line[i]) * frac
    }
}

/// 0 at the edges of a stretch `len` long, rising to 1 over `fade`: so a slice
/// fades in and out.
#[inline]
fn edge(pos: f32, len: f32, fade: f32) -> f32 {
    (pos / fade).min((len - pos) / fade).clamp(0.0, 1.0)
}

impl Effect for Glitch {
    fn name(&self) -> &str {
        INFO.name
    }

    fn params(&self) -> &'static [ParamDef] {
        PARAMS
    }

    fn set_sample_rate(&mut self, sr: f32) {
        // No reallocating (this may be the audio thread): at a higher rate than the
        // one it was created at, the longest slice and echo are a bit shorter.
        self.sample_rate = sr;
        self.fade = ((FADE_MS * 0.001 * sr) as usize).max(1);
        self.echo_feedback.set_sample_rate(sr);
        self.echo_delay.set_sample_rate(sr);
        self.damp_coeff = 1.0 - (-std::f32::consts::TAU * ECHO_DAMPING_HZ / sr).exp();
        self.update_echo_time();
        self.echo_delay.snap(self.echo_delay.target());
        self.run = None;
    }

    fn set_tempo(&mut self, bpm: f64) {
        self.bpm = bpm.max(1.0);
        self.update_echo_time();
    }

    fn set_position(&mut self, beat: f64, beats_per_sample: f64, playing: bool) {
        self.host = playing.then_some((beat, beats_per_sample));
    }

    fn set_param(&mut self, id: usize, value: f32) {
        match id {
            INTERVAL => self.interval = value,
            CHANCE => self.chance = value,
            WHERE => self.place = value,
            SLICE => self.slice = value,
            LENGTH => self.length = value,
            VARIATION => self.variation = value,
            REVERSE => self.reverse = value,
            PITCH => self.pitch = value,
            DECAY => self.decay = value,
            ECHO => self.echo_chance = value,
            ECHO_TIME => {
                self.echo_time = value;
                self.update_echo_time();
            }
            ECHO_FEEDBACK => self.echo_feedback.set_target(value),
            MODE => self.insert = value < 0.5,
            TAKE => {
                self.take = value;
                self.reseed();
            }
            _ => {}
        }
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let (beat0, per) = match self.host.take() {
            Some(p) => p,
            None => (self.beat, self.bpm / 60.0 / self.sample_rate as f64),
        };
        let interval = INTERVAL_BEATS[(self.interval.round().max(0.0) as usize).min(4)];
        let fade = self.fade as f32;
        let fade_step = 1.0 / fade;
        let line_len = self.lines[0].len();
        let mut beat = beat0;
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            // A new interval (also after a jump in the song): roll the dice.
            let index = (beat / interval).floor() as i64;
            if self.last_interval != Some(index) {
                self.last_interval = Some(index);
                self.new_interval(index as f64 * interval, interval);
            }
            // The planned glitch starts on the sample nearest its beat (unless one is
            // still going, or the spot was already behind us after a jump).
            if let Some(at) = self.pending
                && beat + 0.5 * per >= at
            {
                self.pending = None;
                if self.run.is_none() && beat - at < per {
                    self.start(per);
                }
            }

            let (x_l, x_r) = (*l, *r);
            let (mut wet_l, mut wet_r) = (0.0, 0.0);
            let mut to_echo = 0.0;
            let mut dry_target = 1.0;
            let mut finished = false;
            let mut repeat_over = false;
            if let Some(run) = self.run.as_mut() {
                let pos = run.pos as f32;
                let window = edge(pos + 0.5, run.len as f32, fade);
                if run.n == 0 {
                    // First pass: heard as it is, and recorded.
                    self.capture[0][run.pos] = x_l;
                    self.capture[1][run.pos] = x_r;
                    if run.echo {
                        to_echo = 0.5 * (x_l + x_r) * window;
                    }
                } else {
                    // A repeat: play (part of) the recording, maybe faster, slower or
                    // backwards, wrapping round when it reaches the end.
                    let source = run.source as f32;
                    let t = pos * run.speed;
                    let offset = t - (t / source).floor() * source;
                    let at = if run.reverse {
                        (source - 1.0 - offset).max(0.0)
                    } else {
                        offset
                    };
                    let i = at as usize;
                    let j = (i + 1).min(run.slice - 1);
                    let frac = at - i as f32;
                    let gain = run.gain * window * edge(offset + 0.5, source, fade);
                    let [cap_l, cap_r] = &self.capture;
                    wet_l = (cap_l[i] + (cap_l[j] - cap_l[i]) * frac) * gain;
                    wet_r = (cap_r[i] + (cap_r[j] - cap_r[i]) * frac) * gain;
                    if run.echo {
                        to_echo = 0.5 * (wet_l + wet_r);
                    }
                    // In Insert mode the repeats replace the sound, which comes back
                    // as the last one fades out.
                    if self.insert && run.remaining > self.fade {
                        dry_target = 0.0;
                    }
                }
                run.pos += 1;
                run.remaining -= 1;
                if run.remaining == 0 {
                    finished = true;
                } else if run.pos >= run.len {
                    repeat_over = true;
                }
            }
            if finished {
                self.run = None;
            } else if repeat_over {
                self.next_repeat(per);
            }
            self.dry_gain = if dry_target > self.dry_gain {
                (self.dry_gain + fade_step).min(dry_target)
            } else {
                (self.dry_gain - fade_step).max(dry_target)
            };

            // The echo: what goes in comes out on the left, then bounces to the right,
            // and so on, a bit darker each time.
            let feedback = self.echo_feedback.tick();
            let delay = self.echo_delay.tick();
            let mut echo = [0.0f32; 2];
            for (side, e) in echo.iter_mut().enumerate() {
                let x = self.read_echo(side, delay);
                let d = &mut self.damp[side];
                *d += (x - *d) * self.damp_coeff;
                if d.abs() < 1e-15 {
                    *d = 0.0;
                }
                *e = *d;
            }
            self.lines[0][self.write] = (to_echo + feedback * echo[1]).tanh();
            self.lines[1][self.write] = (feedback * echo[0]).tanh();
            self.write += 1;
            if self.write == line_len {
                self.write = 0;
            }

            *l = x_l * self.dry_gain + wet_l + echo[0] * ECHO_LEVEL;
            *r = x_r * self.dry_gain + wet_r + echo[1] * ECHO_LEVEL;
            beat += per;
        }
        self.beat = beat;
    }

    fn reset(&mut self) {
        self.run = None;
        self.pending = None;
        self.last_interval = None;
        self.dry_gain = 1.0;
        for line in &mut self.lines {
            line.fill(0.0);
        }
        self.damp = [0.0; 2];
        self.reseed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;
    /// At 120 BPM a beat is 24 000 samples; a 1/16 is 6 000.
    const BEAT: usize = 24_000;

    fn glitch(settings: &[(usize, f32)]) -> Glitch {
        let mut g = Glitch::new(SR);
        g.set_tempo(120.0);
        // Defaults for the tests: every beat, always, plain repeats, no echo.
        for (id, v) in [
            (INTERVAL, 0.0),
            (CHANCE, 1.0),
            (SLICE, 1.0),
            (LENGTH, 1.0),
            (REVERSE, 0.0),
            (DECAY, 0.0),
            (ECHO, 0.0),
        ] {
            g.set_param(id, v);
        }
        for &(id, v) in settings {
            g.set_param(id, v);
        }
        g
    }

    fn noise(n: usize) -> Vec<f32> {
        let mut rng = Noise::new(7);
        (0..n).map(|_| rng.tick() * 0.5).collect()
    }

    /// Run `input` (same on both sides) through, in blocks, with the song playing
    /// from beat `start`. Returns the left side.
    fn run(g: &mut Glitch, input: &[f32], start: f64, block: usize) -> Vec<f32> {
        let per = 120.0 / 60.0 / SR as f64;
        let (mut l, mut r) = (input.to_vec(), input.to_vec());
        let mut done = 0;
        for (cl, cr) in l.chunks_mut(block).zip(r.chunks_mut(block)) {
            g.set_position(start + done as f64 * per, per, true);
            g.process(cl, cr);
            done += cl.len();
        }
        l
    }

    fn close(a: &[f32], b: &[f32]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5)
    }

    #[test]
    fn nothing_happens_without_the_dice() {
        let mut g = glitch(&[(CHANCE, 0.0)]);
        let x = noise(4 * BEAT);
        assert_eq!(run(&mut g, &x, 0.0, 512), x);
    }

    #[test]
    fn the_slice_after_the_beat_line_repeats_in_time() {
        // Starting half-way through a beat: the first glitch is on the next one.
        let mut g = glitch(&[]);
        let x = noise(3 * BEAT);
        let out = run(&mut g, &x, 0.5, 300);
        let line = BEAT / 2; // beat 1
        let slice = BEAT / 4;
        let fade = g.fade + 2;
        // Before the line and during the first pass: untouched.
        assert!(close(
            &out[..line + slice - fade],
            &x[..line + slice - fade]
        ));
        // Each repeat (away from its fades) is that first slice again.
        for k in 1..4 {
            let at = line + k * slice;
            assert!(
                close(
                    &out[at + fade..at + slice - fade],
                    &x[line + fade..line + slice - fade]
                ),
                "repeat {k}"
            );
        }
        // A beat later the sound is back (until the next glitch's repeats).
        let next = line + BEAT;
        assert!(close(
            &out[next..next + slice - fade],
            &x[next..next + slice - fade]
        ));
    }

    #[test]
    fn reverse_plays_the_slice_backwards() {
        let mut g = glitch(&[(REVERSE, 1.0)]);
        let x = noise(BEAT);
        let out = run(&mut g, &x, 0.0, 512);
        let slice = BEAT / 4;
        let fade = g.fade + 2;
        for j in fade..slice - fade {
            assert!((out[slice + j] - x[slice - 1 - j]).abs() < 1e-5, "at {j}");
        }
    }

    #[test]
    fn same_take_same_glitches_other_take_others() {
        let settings = [
            (CHANCE, 0.5),
            (WHERE, 1.0),
            (SLICE, 5.0),
            (VARIATION, 0.5),
            (REVERSE, 0.5),
            (PITCH, 0.5),
            (ECHO, 0.5),
        ];
        let x = noise(16 * BEAT);
        let a = run(&mut glitch(&settings), &x, 0.0, 512);
        let b = run(&mut glitch(&settings), &x, 0.0, 333);
        assert!(close(&a, &b), "block size or a second run changed it");
        let mut other = settings.to_vec();
        other.push((TAKE, 3.0));
        let c = run(&mut glitch(&other), &x, 0.0, 512);
        assert!(!close(&a, &c));
    }

    #[test]
    fn echoes_only_when_a_slice_wins_the_roll() {
        // A burst, then silence: whatever comes after the glitch is echo.
        let mut x = noise(BEAT);
        x.resize(4 * BEAT, 0.0);
        let tail = |echo: f32| {
            let out = run(&mut glitch(&[(ECHO, echo), (CHANCE, 1.0)]), &x, 0.0, 512);
            out[BEAT..].iter().fold(0.0f32, |m, s| m.max(s.abs()))
        };
        assert_eq!(tail(0.0), 0.0);
        assert!(tail(1.0) > 0.05);
    }

    #[test]
    fn stopped_it_keeps_its_own_beat() {
        // No position from the host: a 1/4 interval at 120 BPM still glitches every
        // 24 000 samples, starting at the first.
        let mut g = glitch(&[]);
        let x = noise(2 * BEAT);
        let (mut l, mut r) = (x.clone(), x.clone());
        for (cl, cr) in l.chunks_mut(512).zip(r.chunks_mut(512)) {
            g.process(cl, cr);
        }
        let slice = BEAT / 4;
        let fade = g.fade + 2;
        let at = BEAT + slice;
        assert!(close(
            &l[at + fade..at + slice - fade],
            &x[BEAT + fade..BEAT + slice - fade]
        ));
    }

    #[test]
    fn no_clicks_on_a_sine() {
        // A steady 220 Hz sine through the busiest preset: the biggest step between
        // samples stays near the sine's own (doubled for octave-up repeats).
        for preset in PRESETS {
            let mut g = Glitch::new(SR);
            g.set_tempo(120.0);
            engine::apply_effect_preset(&mut g, preset);
            let x: Vec<f32> = (0..16 * BEAT)
                .map(|i| 0.5 * (std::f32::consts::TAU * 220.0 * i as f32 / SR).sin())
                .collect();
            let out = run(&mut g, &x, 0.0, 512);
            let sine_step = 0.5 * std::f32::consts::TAU * 220.0 / SR;
            let step = out
                .windows(2)
                .map(|w| (w[1] - w[0]).abs())
                .fold(0.0, f32::max);
            assert!(step < 3.0 * sine_step, "{}: step {step}", preset.name);
        }
    }
}
