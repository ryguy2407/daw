//! Filter: low-pass, high-pass or band-pass, with an LFO to sweep it.
//!
//! An *LFO* (low-frequency oscillator) is a wave too slow to hear as a pitch, used to
//! move a setting up and down over time: here, the cutoff, for wah-like sweeps and
//! dubstep-style wobbles. "Spread" starts the right side's LFO later in its cycle than
//! the left's, so the sweep moves between the speakers.

use std::f32::consts::TAU;

use dsp::{Smoother, Svf, SvfCoeffs};
use engine::{Curve, Effect, ParamDef, Preset, Unit};

use crate::EffectInfo;

pub const INFO: EffectInfo = EffectInfo {
    id: "filter",
    name: "Filter",
    description: "Low-, high- or band-pass filter with resonance and an LFO for sweeps and wobbles",
    create: |sr| Box::new(Filter::new(sr)),
    params: PARAMS,
    presets: PRESETS,
};

const MODE: usize = 0;
const CUTOFF: usize = 1;
const RESONANCE: usize = 2;
const SLOPE: usize = 3;
const LFO_RATE: usize = 4;
const LFO_DEPTH: usize = 5;
const LFO_SPREAD: usize = 6;
const LFO_SYNC: usize = 7;

/// LFO Sync choices (one sweep per this many beats), "Free" = use LFO Rate in Hz.
const SYNC_LABELS: &[&str] = &[
    "Free", "1/16", "1/8T", "1/8", "1/4T", "1/4", "1/2", "1 bar", "2 bars", "4 bars",
];
const SYNC_BEATS: [f64; 10] = [
    0.0,
    0.25,
    1.0 / 3.0,
    0.5,
    2.0 / 3.0,
    1.0,
    2.0,
    4.0,
    8.0,
    16.0,
];

const PARAMS: &[ParamDef] = &[
    ParamDef::new(
        "mode",
        "Mode",
        0.0,
        2.0,
        0.0,
        Unit::Choice(&["Low-pass", "High-pass", "Band-pass"]),
        Curve::Linear,
    ),
    ParamDef::new(
        "cutoff",
        "Cutoff",
        20.0,
        20_000.0,
        1000.0,
        Unit::Hz,
        Curve::Log,
    ),
    ParamDef::new(
        "resonance",
        "Resonance",
        0.0,
        0.95,
        0.2,
        Unit::Percent,
        Curve::Linear,
    ),
    ParamDef::new(
        "slope",
        "Slope",
        0.0,
        1.0,
        0.0,
        Unit::Choice(&["12 dB", "24 dB"]),
        Curve::Linear,
    ),
    ParamDef::new(
        "lfo_rate",
        "LFO Rate",
        0.05,
        20.0,
        1.0,
        Unit::Hz,
        Curve::Log,
    ),
    ParamDef::new(
        "lfo_depth",
        "LFO Depth",
        0.0,
        1.0,
        0.0,
        Unit::Percent,
        Curve::Linear,
    ),
    ParamDef::new(
        "lfo_spread",
        "LFO Spread",
        0.0,
        1.0,
        0.0,
        Unit::Percent,
        Curve::Linear,
    ),
    ParamDef::new(
        "lfo_sync",
        "LFO Sync",
        0.0,
        9.0,
        0.0,
        Unit::Choice(SYNC_LABELS),
        Curve::Linear,
    ),
];

const PRESETS: &[Preset] = &[
    Preset {
        name: "Dark",
        values: &[("cutoff", 700.0), ("resonance", 0.1)],
    },
    Preset {
        name: "Thin",
        values: &[("mode", 1.0), ("cutoff", 500.0), ("resonance", 0.15)],
    },
    Preset {
        name: "Telephone",
        values: &[
            ("mode", 2.0),
            ("cutoff", 1400.0),
            ("resonance", 0.35),
            ("slope", 1.0),
        ],
    },
    Preset {
        name: "Wobble",
        values: &[
            ("cutoff", 350.0),
            ("resonance", 0.6),
            ("slope", 1.0),
            ("lfo_sync", 3.0), // 1/8: two wobbles a beat
            ("lfo_depth", 0.55),
        ],
    },
    Preset {
        name: "Slow Sweep",
        values: &[
            ("cutoff", 900.0),
            ("resonance", 0.5),
            ("lfo_sync", 9.0), // once every 4 bars
            ("lfo_depth", 0.6),
            ("lfo_spread", 0.5),
        ],
    },
];

/// LFO depth at 100%: the cutoff swings this many octaves either way.
const DEPTH_OCTAVES: f32 = 3.0;
/// Filter coefficients are recalculated every this many samples (a `tan` each time).
const UPDATE: usize = 16;
/// Damping of the first stage of the 24 dB slope (no resonance there).
const FLAT_K: f32 = std::f32::consts::SQRT_2;

pub struct Filter {
    sample_rate: f32,
    mode: usize,
    slope24: bool,
    /// Cutoff as octaves above 20 Hz (smoothing in octaves sounds even across the range).
    octaves: Smoother,
    resonance: Smoother,
    lfo_rate: f32,
    lfo_depth: f32,
    lfo_spread: f32,
    /// Index into SYNC_BEATS (0 = free).
    lfo_sync: usize,
    bpm: f64,
    lfo_phase: f32,
    /// [left, right] x [stage 1, stage 2].
    filters: [[Svf; 2]; 2],
    /// Samples until the coefficients are recalculated.
    countdown: usize,
    coeffs: [[SvfCoeffs; 2]; 2],
}

impl Filter {
    pub fn new(sample_rate: f32) -> Self {
        let mut f = Self {
            sample_rate,
            mode: 0,
            slope24: false,
            octaves: Smoother::new(0.0, 20.0, sample_rate),
            resonance: Smoother::new(0.0, 20.0, sample_rate),
            lfo_rate: 1.0,
            lfo_depth: 0.0,
            lfo_spread: 0.0,
            lfo_sync: 0,
            bpm: 120.0,
            lfo_phase: 0.0,
            filters: Default::default(),
            countdown: 0,
            coeffs: Default::default(),
        };
        for (i, p) in PARAMS.iter().enumerate() {
            f.set_param(i, p.default);
        }
        f.octaves.snap(f.octaves.target());
        f.resonance.snap(f.resonance.target());
        f
    }

    /// Recalculate both sides' coefficients for the current settings and LFO.
    fn update_coeffs(&mut self) {
        let base = self.octaves.current();
        let k = SvfCoeffs::k_for_resonance(self.resonance.current());
        for (side, coeffs) in self.coeffs.iter_mut().enumerate() {
            let phase = self.lfo_phase + side as f32 * 0.5 * self.lfo_spread;
            let lfo = (TAU * phase).sin() * self.lfo_depth * DEPTH_OCTAVES;
            let hz = 20.0 * 2f32.powf(base + lfo);
            coeffs[0] = SvfCoeffs::new(hz, if self.slope24 { FLAT_K } else { k }, self.sample_rate);
            coeffs[1] = SvfCoeffs::new(hz, k, self.sample_rate);
        }
    }
}

impl Effect for Filter {
    fn name(&self) -> &str {
        INFO.name
    }

    fn params(&self) -> &'static [ParamDef] {
        PARAMS
    }

    fn set_sample_rate(&mut self, sr: f32) {
        self.sample_rate = sr;
        self.octaves.set_sample_rate(sr);
        self.resonance.set_sample_rate(sr);
        self.countdown = 0;
    }

    fn set_param(&mut self, id: usize, value: f32) {
        match id {
            MODE => self.mode = value.round() as usize,
            CUTOFF => self.octaves.set_target((value.max(20.0) / 20.0).log2()),
            RESONANCE => self.resonance.set_target(value),
            SLOPE => self.slope24 = value >= 0.5,
            LFO_RATE => self.lfo_rate = value,
            LFO_DEPTH => self.lfo_depth = value,
            LFO_SPREAD => self.lfo_spread = value,
            LFO_SYNC => self.lfo_sync = (value.round().max(0.0) as usize).min(SYNC_BEATS.len() - 1),
            _ => {}
        }
    }

    fn set_tempo(&mut self, bpm: f64) {
        self.bpm = bpm;
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let hz = match self.lfo_sync {
            0 => self.lfo_rate,
            i => (self.bpm / 60.0 / SYNC_BEATS[i]) as f32,
        };
        let lfo_step = hz / self.sample_rate;
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            self.octaves.tick();
            self.resonance.tick();
            if self.countdown == 0 {
                self.update_coeffs();
                self.countdown = UPDATE;
            }
            self.countdown -= 1;
            self.lfo_phase = (self.lfo_phase + lfo_step).fract();
            for (side, x) in [l, r].into_iter().enumerate() {
                let [c1, c2] = &self.coeffs[side];
                let [f1, f2] = &mut self.filters[side];
                let pick = |o: dsp::SvfOut| match self.mode {
                    0 => o.low,
                    1 => o.high,
                    _ => o.band,
                };
                let mut y = *x;
                if self.slope24 {
                    y = pick(f1.tick_all(y, c1));
                }
                *x = pick(f2.tick_all(y, c2));
            }
        }
    }

    fn reset(&mut self) {
        self.filters = Default::default();
        self.lfo_phase = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Level (dB) of a sine at `freq` after the filter with these settings.
    fn gain_db(settings: &[(usize, f32)], freq: f32) -> f32 {
        let sr = 48_000.0;
        let mut f = Filter::new(sr);
        for &(id, v) in settings {
            f.set_param(id, v);
        }
        f.octaves.snap(f.octaves.target());
        f.resonance.snap(f.resonance.target());
        let mut peak = 0.0f32;
        for block in 0..100 {
            let mut l: Vec<f32> = (0..480)
                .map(|i| (TAU * freq * (block * 480 + i) as f32 / sr).sin())
                .collect();
            let mut r = l.clone();
            f.process(&mut l, &mut r);
            if block > 50 {
                peak = l.iter().chain(&r).fold(peak, |m, s| m.max(s.abs()));
            }
        }
        20.0 * peak.log10()
    }

    #[test]
    fn modes_and_slopes_cut_where_they_should() {
        let lp = [(CUTOFF, 1000.0), (RESONANCE, 0.0)];
        assert!(gain_db(&lp, 100.0).abs() < 0.5);
        let g12 = gain_db(&lp, 4000.0);
        let g24 = gain_db(&[(CUTOFF, 1000.0), (RESONANCE, 0.0), (SLOPE, 1.0)], 4000.0);
        assert!((-28.0..-20.0).contains(&g12), "12 dB slope: {g12}");
        assert!(g24 < g12 - 15.0, "24 dB slope: {g24}");
        let hp = [(MODE, 1.0), (CUTOFF, 1000.0), (RESONANCE, 0.0)];
        assert!(gain_db(&hp, 250.0) < -20.0 && gain_db(&hp, 10_000.0).abs() < 1.0);
        let bp = [(MODE, 2.0), (CUTOFF, 1000.0), (RESONANCE, 0.5)];
        assert!(gain_db(&bp, 1000.0).abs() < 1.0 && gain_db(&bp, 8000.0) < -12.0);
    }

    #[test]
    fn synced_lfo_follows_the_tempo() {
        let mut f = Filter::new(48_000.0);
        f.set_param(LFO_SYNC, 5.0); // 1/4: once a beat
        f.set_tempo(120.0);
        let (mut l, mut r) = ([0.0f32; 12_000], [0.0f32; 12_000]);
        f.process(&mut l, &mut r);
        // 12 000 samples at 120 BPM = a quarter of a second = half a beat.
        assert!((f.lfo_phase - 0.5).abs() < 1e-3, "{}", f.lfo_phase);
    }

    #[test]
    fn lfo_moves_the_cutoff() {
        // 1 kHz tone, filter at 1 kHz, swinging 3 octaves: loud at the top of the
        // sweep, much quieter at the bottom.
        let sr = 48_000.0;
        let mut f = Filter::new(sr);
        f.set_param(CUTOFF, 1000.0);
        f.set_param(LFO_RATE, 1.0);
        f.set_param(LFO_DEPTH, 1.0);
        f.octaves.snap(f.octaves.target());
        let mut levels = Vec::new();
        for block in 0..100 {
            let mut l: Vec<f32> = (0..480)
                .map(|i| (TAU * 1000.0 * (block * 480 + i) as f32 / sr).sin())
                .collect();
            let mut r = l.clone();
            f.process(&mut l, &mut r);
            levels.push(l.iter().fold(0.0f32, |m, s| m.max(s.abs())));
        }
        let (lo, hi) = levels
            .iter()
            .fold((1.0f32, 0.0f32), |(a, b), &v| (a.min(v), b.max(v)));
        assert!(hi > 0.9 && lo < 0.1, "range {lo}..{hi}");
    }
}
