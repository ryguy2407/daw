//! Distortion: drive the sound into a waveshaper (see `dsp::Shaper`), then tame the
//! fizz with a tone control (a low-pass filter).
//!
//! The result is *level-matched*: it measures how loud the sound is going in and
//! coming out (averaged over ~200 ms) and turns the distorted sound up or down to
//! match. So the drive knob changes the character, not the loudness (louder always
//! sounds "better", which makes settings hard to judge). "Output" trims it after that.
//! "Mix" blends in the clean sound ("parallel distortion"), which keeps a sound's
//! punch while adding grit.

use dsp::{DcBlocker, Shape, Shaper, Smoother, Svf, SvfCoeffs};
use engine::{Curve, Effect, ParamDef, Preset, Unit};

use crate::{EffectInfo, db_to_gain};

pub const INFO: EffectInfo = EffectInfo {
    id: "distortion",
    name: "Distortion",
    description: "Drive into soft, hard, folding or fuzz distortion, with tone and dry/wet mix",
    create: |sr| Box::new(Distortion::new(sr)),
    params: PARAMS,
    presets: PRESETS,
};

const TYPE: usize = 0;
const DRIVE: usize = 1;
const TONE: usize = 2;
const MIX: usize = 3;
const OUTPUT: usize = 4;

const SHAPES: [Shape; 4] = [Shape::Soft, Shape::Hard, Shape::Fold, Shape::Fuzz];

const PARAMS: &[ParamDef] = &[
    ParamDef::new(
        "type",
        "Type",
        0.0,
        3.0,
        0.0,
        Unit::Choice(&["Soft", "Hard", "Fold", "Fuzz"]),
        Curve::Linear,
    ),
    ParamDef::new("drive", "Drive", 0.0, 40.0, 12.0, Unit::Db, Curve::Linear),
    ParamDef::new(
        "tone",
        "Tone",
        500.0,
        20_000.0,
        8000.0,
        Unit::Hz,
        Curve::Log,
    ),
    ParamDef::new("mix", "Mix", 0.0, 1.0, 1.0, Unit::Percent, Curve::Linear),
    ParamDef::new(
        "output",
        "Output",
        -24.0,
        12.0,
        0.0,
        Unit::Db,
        Curve::Linear,
    ),
];

const PRESETS: &[Preset] = &[
    Preset {
        name: "Warm Drive",
        values: &[("drive", 9.0), ("tone", 9000.0)],
    },
    Preset {
        name: "Fuzz Box",
        values: &[
            ("type", 3.0),
            ("drive", 30.0),
            ("tone", 4000.0),
            ("output", -3.0),
        ],
    },
    Preset {
        name: "Hard Clip",
        values: &[("type", 1.0), ("drive", 20.0), ("tone", 6000.0)],
    },
    Preset {
        name: "Wavefolder",
        values: &[
            ("type", 2.0),
            ("drive", 16.0),
            ("tone", 12_000.0),
            ("output", -2.0),
        ],
    },
    Preset {
        name: "Parallel Crunch",
        values: &[
            ("type", 1.0),
            ("drive", 26.0),
            ("tone", 5000.0),
            ("mix", 0.4),
        ],
    },
];

/// Recalculate the tone filter every this many samples.
const UPDATE: usize = 32;
/// Butterworth damping: the flattest low-pass, no bump at the cutoff.
const TONE_K: f32 = std::f32::consts::SQRT_2;

pub struct Distortion {
    sample_rate: f32,
    shape: Shape,
    /// Linear drive gain, smoothed (so turning the knob doesn't crackle).
    drive: Smoother,
    tone: Smoother,
    mix: Smoother,
    output: Smoother,
    shapers: [Shaper; 2],
    dc: [DcBlocker; 2],
    tone_filters: [Svf; 2],
    tone_coeffs: SvfCoeffs,
    countdown: usize,
    /// Average power (squared level) going in and coming out, for level matching.
    power_in: f32,
    power_out: f32,
    /// How far the averages move each sample.
    power_coeff: f32,
}

/// Level matching averages over about this long (ms).
const MATCH_MS: f32 = 200.0;
/// Added to both powers so that near silence the ratio is 1 (no adjustment) and it
/// never divides by zero. About -100 dB.
const POWER_FLOOR: f32 = 1e-10;

fn flush(x: f32) -> f32 {
    if x < 1e-20 { 0.0 } else { x }
}

fn power_coeff(sample_rate: f32) -> f32 {
    1.0 - (-1.0 / (MATCH_MS * 0.001 * sample_rate)).exp()
}

impl Distortion {
    pub fn new(sample_rate: f32) -> Self {
        let smoother = |v| Smoother::new(v, 20.0, sample_rate);
        let mut d = Self {
            sample_rate,
            shape: Shape::Soft,
            drive: smoother(1.0),
            tone: smoother(8000.0),
            mix: smoother(1.0),
            output: smoother(1.0),
            shapers: [Shaper::new(), Shaper::new()],
            dc: [DcBlocker::new(sample_rate), DcBlocker::new(sample_rate)],
            tone_filters: Default::default(),
            tone_coeffs: SvfCoeffs::default(),
            countdown: 0,
            power_in: 0.0,
            power_out: 0.0,
            power_coeff: power_coeff(sample_rate),
        };
        for (i, p) in PARAMS.iter().enumerate() {
            d.set_param(i, p.default);
        }
        for s in [&mut d.drive, &mut d.tone, &mut d.mix, &mut d.output] {
            s.snap(s.target());
        }
        d
    }
}

impl Effect for Distortion {
    fn name(&self) -> &str {
        INFO.name
    }

    fn params(&self) -> &'static [ParamDef] {
        PARAMS
    }

    fn set_sample_rate(&mut self, sr: f32) {
        self.sample_rate = sr;
        for s in [
            &mut self.drive,
            &mut self.tone,
            &mut self.mix,
            &mut self.output,
        ] {
            s.set_sample_rate(sr);
        }
        self.dc = [DcBlocker::new(sr), DcBlocker::new(sr)];
        self.power_coeff = power_coeff(sr);
        self.countdown = 0;
    }

    fn set_param(&mut self, id: usize, value: f32) {
        match id {
            TYPE => self.shape = SHAPES[(value.round().max(0.0) as usize).min(3)],
            DRIVE => self.drive.set_target(db_to_gain(value)),
            TONE => self.tone.set_target(value),
            MIX => self.mix.set_target(value),
            OUTPUT => self.output.set_target(db_to_gain(value)),
            _ => {}
        }
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let drive = self.drive.tick();
            let tone = self.tone.tick();
            let mix = self.mix.tick();
            let output = self.output.tick();
            if self.countdown == 0 {
                self.tone_coeffs = SvfCoeffs::new(tone, TONE_K, self.sample_rate);
                self.countdown = UPDATE;
            }
            self.countdown -= 1;
            let dry = [*l, *r];
            let mut wet = [0.0f32; 2];
            for side in 0..2 {
                let shaped = self.shapers[side].tick(dry[side] * drive, self.shape);
                let shaped = self.dc[side].tick(shaped);
                wet[side] = self.tone_filters[side].tick(shaped, &self.tone_coeffs).0;
            }
            // Level matching: follow both powers; scale by the ratio of their levels.
            let c = self.power_coeff;
            let p_in = 0.5 * (dry[0] * dry[0] + dry[1] * dry[1]);
            let p_out = 0.5 * (wet[0] * wet[0] + wet[1] * wet[1]);
            // (Flushed to zero when tiny, so they never become slow denormals.)
            self.power_in = flush(self.power_in + (p_in - self.power_in) * c);
            self.power_out = flush(self.power_out + (p_out - self.power_out) * c);
            let matched = ((self.power_in + POWER_FLOOR) / (self.power_out + POWER_FLOOR))
                .sqrt()
                .clamp(0.01, 4.0);
            let gain = matched * output;
            *l = dry[0] + (wet[0] * gain - dry[0]) * mix;
            *r = dry[1] + (wet[1] * gain - dry[1]) * mix;
        }
    }

    fn reset(&mut self) {
        for s in &mut self.shapers {
            s.reset();
        }
        for d in &mut self.dc {
            d.reset();
        }
        self.tone_filters = Default::default();
        self.power_in = 0.0;
        self.power_out = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn more_drive_adds_harmonics_and_zero_mix_is_clean() {
        let sr = 48_000.0;
        // A 200 Hz sine; measure how far the output is from a pure sine (harmonics).
        let run = |drive: f32, mix: f32| {
            let mut d = Distortion::new(sr);
            d.set_param(DRIVE, drive);
            d.set_param(MIX, mix);
            d.set_param(TONE, 20_000.0);
            for s in [&mut d.drive, &mut d.mix, &mut d.tone] {
                s.snap(s.target());
            }
            let x: Vec<f32> = (0..48_000)
                .map(|i| 0.5 * (std::f32::consts::TAU * 200.0 * i as f32 / sr).sin())
                .collect();
            let (mut l, mut r) = (x.clone(), x.clone());
            d.process(&mut l, &mut r);
            // Peak / RMS ("crest factor"): a sine is 1.414; squashed waves get flatter.
            let tail = &l[24_000..];
            let peak = tail.iter().fold(0.0f32, |m, s| m.max(s.abs()));
            let rms = (tail.iter().map(|s| s * s).sum::<f32>() / tail.len() as f32).sqrt();
            let diff = l
                .iter()
                .zip(&x)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0, f32::max);
            (peak / rms, diff)
        };
        let (crest_low, _) = run(0.0, 1.0);
        let (crest_high, _) = run(30.0, 1.0);
        assert!(crest_low > 1.3, "light drive still sine-like: {crest_low}");
        assert!(
            crest_high < 1.15,
            "heavy drive squares it off: {crest_high}"
        );
        let (_, diff) = run(30.0, 0.0);
        assert!(diff < 1e-6, "mix 0 = untouched: {diff}");
    }

    #[test]
    fn a_note_starting_after_silence_doesnt_burst() {
        // Quiet note into heavy drive: the distorted sound is far louder than the
        // input until level matching catches up; it must catch up straight away.
        let sr = 48_000.0;
        let mut d = Distortion::new(sr);
        d.set_param(DRIVE, 40.0);
        d.drive.snap(d.drive.target());
        let mut l: Vec<f32> = (0..9600)
            .map(|i| {
                if i < 4800 {
                    0.0
                } else {
                    0.05 * (i as f32 * 0.03).sin()
                }
            })
            .collect();
        let mut r = l.clone();
        d.process(&mut l, &mut r);
        let peak = l.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!(peak < 0.2, "peak {peak}");
    }

    #[test]
    fn output_is_level_matched() {
        let sr = 48_000.0;
        for drive in [0.0, 12.0, 40.0] {
            for amp in [0.05, 0.8] {
                let mut d = Distortion::new(sr);
                d.set_param(DRIVE, drive);
                d.drive.snap(d.drive.target());
                let x: Vec<f32> = (0..48_000)
                    .map(|i| amp * (std::f32::consts::TAU * 110.0 * i as f32 / sr).sin())
                    .collect();
                let (mut l, mut r) = (x.clone(), x.clone());
                d.process(&mut l, &mut r);
                let rms =
                    |v: &[f32]| (v.iter().map(|s| s * s).sum::<f32>() / v.len() as f32).sqrt();
                let change = 20.0 * (rms(&l[24_000..]) / rms(&x[24_000..])).log10();
                assert!(
                    change.abs() < 1.0,
                    "drive {drive}, amp {amp}: {change:+.1} dB"
                );
            }
        }
    }
}
