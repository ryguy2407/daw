//! Delay (echo): the sound comes back a moment later, and with feedback, again and
//! again, quieter each time.
//!
//! The delay line is a circular buffer: we keep writing the sound in, and read it back
//! from a little further behind. *Feedback* sends what comes out back in, so each echo
//! makes another. Filters in that loop (low cut, high cut) make every echo a bit
//! thinner and darker than the one before, like old tape and analogue delays.
//!
//! The time can follow the song tempo (1/8, dotted 1/8...). When it changes, the read
//! point glides to the new time rather than jumping (a jump would click), which bends
//! the pitch of the echoes briefly, like a tape echo.
//!
//! *Ping-pong* bounces the echoes between left and right.

use dsp::{Smoother, Svf, SvfCoeffs};
use engine::{Curve, Effect, ParamDef, Preset, Unit};

use crate::EffectInfo;
use crate::sync::{DIVISION_LABELS, beats_to_seconds, division_beats};

pub const INFO: EffectInfo = EffectInfo {
    id: "delay",
    name: "Delay",
    description: "Echoes, in time with the song or in ms, with feedback filters and ping-pong",
    create: |sr| Box::new(Delay::new(sr)),
    params: PARAMS,
    presets: PRESETS,
};

const SYNC: usize = 0;
const DIVISION: usize = 1;
const TIME: usize = 2;
const FEEDBACK: usize = 3;
const MODE: usize = 4;
const LOW_CUT: usize = 5;
const HIGH_CUT: usize = 6;
const MIX: usize = 7;

const PARAMS: &[ParamDef] = &[
    ParamDef::new(
        "sync",
        "Sync",
        0.0,
        1.0,
        1.0,
        Unit::Choice(&["Off (ms)", "On"]),
        Curve::Linear,
    ),
    ParamDef::new(
        "division",
        "Note",
        0.0,
        11.0,
        5.0, // 1/8
        Unit::Choice(DIVISION_LABELS),
        Curve::Linear,
    ),
    ParamDef::new("time", "Time", 1.0, 2000.0, 375.0, Unit::Ms, Curve::Log),
    ParamDef::new(
        "feedback",
        "Feedback",
        0.0,
        0.95,
        0.4,
        Unit::Percent,
        Curve::Linear,
    ),
    ParamDef::new(
        "mode",
        "Mode",
        0.0,
        1.0,
        0.0,
        Unit::Choice(&["Stereo", "Ping-pong"]),
        Curve::Linear,
    ),
    ParamDef::new(
        "low_cut",
        "Low Cut",
        20.0,
        2000.0,
        100.0,
        Unit::Hz,
        Curve::Log,
    ),
    ParamDef::new(
        "high_cut",
        "High Cut",
        1000.0,
        20_000.0,
        8000.0,
        Unit::Hz,
        Curve::Log,
    ),
    ParamDef::new("mix", "Mix", 0.0, 1.0, 0.3, Unit::Percent, Curve::Linear),
];

const PRESETS: &[Preset] = &[
    Preset {
        name: "Eighth Echo",
        values: &[("division", 5.0), ("feedback", 0.35)],
    },
    // The U2 "Where the Streets Have No Name" guitar trick.
    Preset {
        name: "Dotted Eighth",
        values: &[("division", 6.0), ("feedback", 0.45), ("high_cut", 6000.0)],
    },
    Preset {
        name: "Ping-Pong",
        values: &[
            ("division", 5.0),
            ("feedback", 0.5),
            ("mode", 1.0),
            ("mix", 0.35),
        ],
    },
    // One quick echo: the 1950s rockabilly vocal sound.
    Preset {
        name: "Slapback",
        values: &[
            ("sync", 0.0),
            ("time", 110.0),
            ("feedback", 0.1),
            ("high_cut", 5000.0),
            ("mix", 0.35),
        ],
    },
    // Long, dark, repeating: echoes off the canyon walls for the twangy baritone.
    Preset {
        name: "Canyon Echo",
        values: &[
            ("division", 8.0),
            ("feedback", 0.55),
            ("low_cut", 250.0),
            ("high_cut", 3500.0),
            ("mix", 0.35),
        ],
    },
    Preset {
        name: "Dub Space",
        values: &[
            ("division", 9.0),
            ("feedback", 0.75),
            ("mode", 1.0),
            ("low_cut", 350.0),
            ("high_cut", 2500.0),
            ("mix", 0.4),
        ],
    },
];

/// Longest delay (seconds) at the sample rate the effect was created at.
const MAX_SECONDS: f32 = 4.0;
/// How long the delay time takes to glide to a new setting (ms).
const GLIDE_MS: f32 = 80.0;
const BUTTERWORTH_K: f32 = std::f32::consts::SQRT_2;

pub struct Delay {
    sample_rate: f32,
    bpm: f64,
    sync: bool,
    division: f32,
    time_ms: f32,
    ping_pong: bool,
    low_cut: f32,
    high_cut: f32,
    feedback: Smoother,
    mix: Smoother,
    /// Current delay in samples (gliding).
    delay: Smoother,
    /// [left, right] circular buffers.
    lines: [Vec<f32>; 2],
    write: usize,
    low_cuts: [Svf; 2],
    high_cuts: [Svf; 2],
    low_coeffs: SvfCoeffs,
    high_coeffs: SvfCoeffs,
}

impl Delay {
    pub fn new(sample_rate: f32) -> Self {
        let len = (MAX_SECONDS * sample_rate) as usize + 4;
        let mut d = Self {
            sample_rate,
            bpm: 120.0,
            sync: true,
            division: 5.0,
            time_ms: 375.0,
            ping_pong: false,
            low_cut: 100.0,
            high_cut: 8000.0,
            feedback: Smoother::new(0.0, 20.0, sample_rate),
            mix: Smoother::new(0.0, 20.0, sample_rate),
            delay: Smoother::new(1.0, GLIDE_MS, sample_rate),
            lines: [vec![0.0; len], vec![0.0; len]],
            write: 0,
            low_cuts: Default::default(),
            high_cuts: Default::default(),
            low_coeffs: SvfCoeffs::default(),
            high_coeffs: SvfCoeffs::default(),
        };
        for (i, p) in PARAMS.iter().enumerate() {
            d.set_param(i, p.default);
        }
        for s in [&mut d.feedback, &mut d.mix, &mut d.delay] {
            s.snap(s.target());
        }
        d
    }

    /// Recompute the delay time (in samples) from the settings.
    fn update_time(&mut self) {
        let seconds = if self.sync {
            beats_to_seconds(division_beats(self.division), self.bpm) as f32
        } else {
            self.time_ms * 0.001
        };
        let max = (self.lines[0].len() - 3) as f32;
        self.delay
            .set_target((seconds * self.sample_rate).clamp(1.0, max));
    }

    fn update_filters(&mut self) {
        self.low_coeffs = SvfCoeffs::new(self.low_cut, BUTTERWORTH_K, self.sample_rate);
        self.high_coeffs = SvfCoeffs::new(self.high_cut, BUTTERWORTH_K, self.sample_rate);
    }

    /// The sample `delay` samples ago on `side`, between samples by straight-line
    /// interpolation.
    #[inline]
    fn read(&self, side: usize, delay: f32) -> f32 {
        let line = &self.lines[side];
        let len = line.len();
        // (Wrapping with comparisons: `%` is a slow division.)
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

impl Effect for Delay {
    fn name(&self) -> &str {
        INFO.name
    }

    fn params(&self) -> &'static [ParamDef] {
        PARAMS
    }

    fn set_sample_rate(&mut self, sr: f32) {
        // No reallocating here (it may be the audio thread): at a higher rate than
        // the one it was created at, the longest delay is just a bit shorter.
        self.sample_rate = sr;
        for s in [&mut self.feedback, &mut self.mix, &mut self.delay] {
            s.set_sample_rate(sr);
        }
        self.update_filters();
        self.update_time();
        self.delay.snap(self.delay.target());
    }

    fn set_tempo(&mut self, bpm: f64) {
        self.bpm = bpm;
        self.update_time();
    }

    fn set_param(&mut self, id: usize, value: f32) {
        match id {
            SYNC => self.sync = value >= 0.5,
            DIVISION => self.division = value,
            TIME => self.time_ms = value,
            FEEDBACK => self.feedback.set_target(value),
            MODE => self.ping_pong = value >= 0.5,
            LOW_CUT => self.low_cut = value,
            HIGH_CUT => self.high_cut = value,
            MIX => self.mix.set_target(value),
            _ => {}
        }
        match id {
            SYNC | DIVISION | TIME => self.update_time(),
            LOW_CUT | HIGH_CUT => self.update_filters(),
            _ => {}
        }
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let len = self.lines[0].len();
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let delay = self.delay.tick();
            let feedback = self.feedback.tick();
            let mix = self.mix.tick();
            // The echoes coming out now, through the low and high cut.
            let mut echo = [0.0f32; 2];
            for (side, e) in echo.iter_mut().enumerate() {
                let x = self.read(side, delay);
                let x = self.low_cuts[side].tick_all(x, &self.low_coeffs).high;
                *e = self.high_cuts[side].tick(x, &self.high_coeffs).0;
            }
            // What goes in: the sound plus the echoes fed back (crossed over for
            // ping-pong, so each echo comes back on the other side).
            let (in_l, in_r) = if self.ping_pong {
                (0.5 * (*l + *r) + feedback * echo[1], feedback * echo[0])
            } else {
                (*l + feedback * echo[0], *r + feedback * echo[1])
            };
            // tanh: gentle saturation, so high feedback can't build up forever.
            self.lines[0][self.write] = in_l.tanh();
            self.lines[1][self.write] = in_r.tanh();
            self.write += 1;
            if self.write == len {
                self.write = 0;
            }
            *l += (echo[0] - *l) * mix;
            *r += (echo[1] - *r) * mix;
        }
    }

    fn reset(&mut self) {
        for line in &mut self.lines {
            line.fill(0.0);
        }
        self.low_cuts = Default::default();
        self.high_cuts = Default::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feed one click and return the wet output (mix 100 %), `seconds` long.
    fn impulse_response(settings: &[(usize, f32)], bpm: f64, seconds: f32) -> (Vec<f32>, Vec<f32>) {
        let sr = 48_000.0;
        let mut d = Delay::new(sr);
        d.set_tempo(bpm);
        d.set_param(MIX, 1.0);
        d.set_param(LOW_CUT, 20.0);
        d.set_param(HIGH_CUT, 20_000.0);
        for &(id, v) in settings {
            d.set_param(id, v);
        }
        for s in [&mut d.feedback, &mut d.mix, &mut d.delay] {
            s.snap(s.target());
        }
        let n = (seconds * sr) as usize;
        let (mut l, mut r) = (vec![0.0f32; n], vec![0.0f32; n]);
        l[0] = 0.5;
        r[0] = 0.5;
        for (cl, cr) in l.chunks_mut(512).zip(r.chunks_mut(512)) {
            d.process(cl, cr);
        }
        (l, r)
    }

    fn loudest(x: &[f32]) -> usize {
        (0..x.len())
            .max_by(|&a, &b| x[a].abs().total_cmp(&x[b].abs()))
            .unwrap()
    }

    #[test]
    fn synced_echoes_land_on_the_beat_and_fade() {
        // 1/4 at 120 BPM = 0.5 s = 24 000 samples.
        let (l, _) = impulse_response(&[(DIVISION, 8.0), (FEEDBACK, 0.5)], 120.0, 1.2);
        let first = loudest(&l[..36_000]);
        let second = 36_000 + loudest(&l[36_000..]);
        assert!((first as i64 - 24_000).abs() <= 2, "first echo at {first}");
        assert!(
            (second as i64 - 48_000).abs() <= 4,
            "second echo at {second}"
        );
        let ratio = l[second].abs() / l[first].abs();
        assert!((0.4..0.6).contains(&ratio), "feedback halves it: {ratio}");
    }

    #[test]
    fn tempo_changes_the_time() {
        // At 60 BPM the same 1/4 is 1 s.
        let (l, _) = impulse_response(&[(DIVISION, 8.0), (FEEDBACK, 0.0)], 60.0, 1.2);
        assert!((loudest(&l) as i64 - 48_000).abs() <= 2);
        let (l, _) = impulse_response(&[(SYNC, 0.0), (TIME, 100.0)], 60.0, 0.5);
        assert!((loudest(&l) as i64 - 4800).abs() <= 2);
    }

    #[test]
    fn ping_pong_alternates_sides() {
        let (l, r) = impulse_response(&[(DIVISION, 8.0), (FEEDBACK, 0.6), (MODE, 1.0)], 120.0, 1.2);
        let at = |x: &[f32], i: usize| x[i - 5..i + 5].iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!(
            at(&l, 24_000) > 0.3 && at(&r, 24_000) < 1e-6,
            "1st echo left"
        );
        assert!(
            at(&r, 48_000) > 0.1 && at(&l, 48_000) < 1e-6,
            "2nd echo right"
        );
    }
}
