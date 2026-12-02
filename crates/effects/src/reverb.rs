//! Reverb: the sound of a room, hall or cathedral, made from delays.
//!
//! In a real room you hear the sound, then thousands of reflections off the walls
//! arriving closer and closer together and fading away. This imitates that in three
//! stages:
//!
//! 1. **Pre-delay**: a short gap before the reverb starts (a bigger space takes longer
//!    for the first reflections to come back, and the gap keeps vocals clear).
//! 2. **Diffusion**: a few *all-pass filters* in a row. Each one smears a sound out
//!    in time without changing its tone, turning a sharp click into a dense burst.
//! 3. A **feedback delay network** (FDN): 8 delay lines of different lengths whose
//!    outputs are mixed together and fed back into all of them, so every echo turns
//!    into 8 more. The mixing (a "Householder matrix") keeps the energy the same, so
//!    how fast the sound fades is set only by a gain in each line, worked out from the
//!    **Decay** time. A low-pass in each line makes high frequencies die away faster,
//!    as they do in real rooms (**Damping**). The line lengths also wobble very
//!    slightly, which stops the tail ringing metallically.
//!
//! **Size** scales the line lengths: longer lines = reflections further apart = a
//! bigger-sounding space.

use std::f32::consts::TAU;

use dsp::{Smoother, Svf, SvfCoeffs};
use engine::{Curve, Effect, ParamDef, Preset, Unit};

use crate::EffectInfo;

pub const INFO: EffectInfo = EffectInfo {
    id: "reverb",
    name: "Reverb",
    description: "Rooms, halls, plates and huge ambient spaces",
    create: |sr| Box::new(Reverb::new(sr)),
    params: PARAMS,
    presets: PRESETS,
};

const SIZE: usize = 0;
const DECAY: usize = 1;
const PREDELAY: usize = 2;
const DAMPING: usize = 3;
const LOW_CUT: usize = 4;
const WIDTH: usize = 5;
const MIX: usize = 6;

const PARAMS: &[ParamDef] = &[
    ParamDef::new("size", "Size", 0.0, 1.0, 0.5, Unit::Percent, Curve::Linear),
    ParamDef::new(
        "decay",
        "Decay",
        200.0,
        20_000.0,
        2000.0,
        Unit::Ms,
        Curve::Log,
    ),
    ParamDef::new(
        "predelay",
        "Pre-delay",
        0.0,
        200.0,
        10.0,
        Unit::Ms,
        Curve::Linear,
    ),
    ParamDef::new(
        "damping",
        "Damping",
        1000.0,
        20_000.0,
        6000.0,
        Unit::Hz,
        Curve::Log,
    ),
    ParamDef::new(
        "low_cut",
        "Low Cut",
        20.0,
        1000.0,
        100.0,
        Unit::Hz,
        Curve::Log,
    ),
    ParamDef::new(
        "width",
        "Width",
        0.0,
        1.0,
        1.0,
        Unit::Percent,
        Curve::Linear,
    ),
    ParamDef::new("mix", "Mix", 0.0, 1.0, 0.3, Unit::Percent, Curve::Linear),
];

const PRESETS: &[Preset] = &[
    Preset {
        name: "Small Room",
        values: &[
            ("size", 0.2),
            ("decay", 600.0),
            ("predelay", 3.0),
            ("damping", 7000.0),
            ("mix", 0.25),
        ],
    },
    Preset {
        name: "Plate",
        values: &[
            ("size", 0.45),
            ("decay", 1800.0),
            ("predelay", 10.0),
            ("damping", 11_000.0),
            ("low_cut", 200.0),
            ("mix", 0.3),
        ],
    },
    Preset {
        name: "Hall",
        values: &[
            ("size", 0.75),
            ("decay", 2800.0),
            ("predelay", 25.0),
            ("damping", 5500.0),
            ("mix", 0.3),
        ],
    },
    // The mission bell in a stone church.
    Preset {
        name: "Cathedral",
        values: &[
            ("size", 1.0),
            ("decay", 7000.0),
            ("predelay", 45.0),
            ("damping", 4000.0),
            ("mix", 0.35),
        ],
    },
    Preset {
        name: "Ambient Wash",
        values: &[
            ("size", 0.9),
            ("decay", 15_000.0),
            ("predelay", 60.0),
            ("damping", 3500.0),
            ("low_cut", 300.0),
            ("mix", 0.5),
        ],
    },
];

const LINES: usize = 8;
/// FDN line lengths at Size 50 % (ms). Not multiples of each other, so their echoes
/// don't pile up on the same moments (which would sound like a pitched ring).
const LINE_MS: [f32; LINES] = [29.7, 37.1, 41.1, 43.7, 53.0, 59.9, 67.7, 73.1];
/// Size 0 % .. 100 % scales the lengths by this range.
const SCALE_MIN: f32 = 0.4;
const SCALE_MAX: f32 = 2.0;
/// The lengths wobble by up to this much (ms), each at its own slow rate.
const MOD_MS: f32 = 0.25;
/// Diffusers per side (ms), and how strongly they smear.
const DIFFUSER_MS: [[f32; 4]; 2] = [[4.77, 3.59, 12.73, 9.31], [4.53, 3.81, 12.17, 9.87]];
const DIFFUSION: f32 = 0.65;
const MAX_PREDELAY_MS: f32 = 200.0;
/// Line gains, lengths and wobble are recalculated every this many samples.
const UPDATE: usize = 32;

/// A plain delay line (circular buffer) with interpolated reads.
struct Line {
    buf: Vec<f32>,
    write: usize,
}

impl Line {
    fn new(len: usize) -> Self {
        Self {
            buf: vec![0.0; len.max(4)],
            write: 0,
        }
    }

    #[inline]
    fn push(&mut self, x: f32) {
        self.buf[self.write] = x;
        self.write += 1;
        if self.write == self.buf.len() {
            self.write = 0;
        }
    }

    /// The sample `delay` samples ago (at least 1), interpolated. (Wraps around with
    /// comparisons rather than `%`, which is a slow division.)
    #[inline]
    fn read(&self, delay: f32) -> f32 {
        let len = self.buf.len();
        let delay = delay.clamp(1.0, (len - 2) as f32);
        let mut pos = self.write as f32 - delay;
        if pos < 0.0 {
            pos += len as f32;
        }
        let i = (pos as usize).min(len - 1);
        let frac = pos - i as f32;
        let j = if i + 1 == len { 0 } else { i + 1 };
        let (a, b) = (self.buf[i], self.buf[j]);
        a + (b - a) * frac
    }

    fn clear(&mut self) {
        self.buf.fill(0.0);
    }
}

/// Schroeder all-pass: smears a sound in time without changing its tone. Its delay
/// is a whole number of samples: the buffer is exactly that long, so the oldest
/// sample is the one to read (no interpolation needed).
struct AllPass {
    buf: Vec<f32>,
    pos: usize,
}

impl AllPass {
    fn new(samples: usize) -> Self {
        Self {
            buf: vec![0.0; samples.max(1)],
            pos: 0,
        }
    }

    #[inline]
    fn tick(&mut self, x: f32) -> f32 {
        let delayed = self.buf[self.pos];
        let v = x + DIFFUSION * delayed;
        self.buf[self.pos] = v;
        self.pos += 1;
        if self.pos == self.buf.len() {
            self.pos = 0;
        }
        delayed - DIFFUSION * v
    }
}

pub struct Reverb {
    sample_rate: f32,
    decay_s: f32,
    damping_hz: f32,
    low_cut: f32,
    size: Smoother,
    predelay: Smoother,
    width: Smoother,
    mix: Smoother,
    predelays: [Line; 2],
    diffusers: [[AllPass; 4]; 2],
    lines: [Line; LINES],
    /// Each line's current loop gain (from the decay time and its length).
    gains: [f32; LINES],
    /// One-pole low-pass state in each line (damping), and its coefficient.
    damp_state: [f32; LINES],
    damp_coeff: f32,
    low_cuts: [Svf; 2],
    low_coeffs: SvfCoeffs,
    lfo_phase: [f32; LINES],
    /// Each line's current length in samples, wobble included (updated every
    /// `UPDATE` samples: the wobble is far too slow to need more).
    lengths: [f32; LINES],
    /// Samples until the gains are recalculated (they depend on the gliding size).
    countdown: usize,
}

impl Reverb {
    pub fn new(sample_rate: f32) -> Self {
        let ms = |ms: f32| (ms * 0.001 * sample_rate) as usize + 4;
        let max_line = LINE_MS[LINES - 1] * SCALE_MAX + MOD_MS * 2.0;
        let mut r = Self {
            sample_rate,
            decay_s: 2.0,
            damping_hz: 6000.0,
            low_cut: 100.0,
            size: Smoother::new(0.5, 200.0, sample_rate),
            predelay: Smoother::new(0.0, 100.0, sample_rate),
            width: Smoother::new(1.0, 20.0, sample_rate),
            mix: Smoother::new(0.3, 20.0, sample_rate),
            predelays: [
                Line::new(ms(MAX_PREDELAY_MS)),
                Line::new(ms(MAX_PREDELAY_MS)),
            ],
            diffusers: std::array::from_fn(|side| {
                std::array::from_fn(|i| {
                    AllPass::new((DIFFUSER_MS[side][i] * 0.001 * sample_rate) as usize)
                })
            }),
            lines: std::array::from_fn(|_| Line::new(ms(max_line))),
            gains: [0.0; LINES],
            damp_state: [0.0; LINES],
            damp_coeff: 1.0,
            low_cuts: Default::default(),
            low_coeffs: SvfCoeffs::default(),
            // Start the wobbles at different points so they never line up.
            lfo_phase: std::array::from_fn(|i| i as f32 / LINES as f32),
            lengths: [1.0; LINES],
            countdown: 0,
        };
        for (i, p) in PARAMS.iter().enumerate() {
            r.set_param(i, p.default);
        }
        for s in [&mut r.size, &mut r.predelay, &mut r.width, &mut r.mix] {
            s.snap(s.target());
        }
        r
    }

    /// Length of line `i` in samples at the current size.
    #[inline]
    fn line_samples(&self, i: usize) -> f32 {
        let scale = SCALE_MIN + (SCALE_MAX - SCALE_MIN) * self.size.current();
        LINE_MS[i] * scale * 0.001 * self.sample_rate
    }

    /// Each line's gain so the sound falls by 60 dB in the decay time: a line `n`
    /// samples long is passed through `decay / n` times in that time, so each pass
    /// must lose 60 dB divided by that.
    /// Also moves the wobble on by `UPDATE` samples and sets each line's length.
    fn update_gains(&mut self) {
        let decay_samples = self.decay_s * self.sample_rate;
        let wobble_depth = MOD_MS * 0.001 * self.sample_rate;
        for i in 0..LINES {
            let length = self.line_samples(i);
            let passes = decay_samples / length;
            self.gains[i] = 10f32.powf(-3.0 / passes);
            // Each line wobbles at its own rate, between about 0.3 and 0.9 Hz.
            let hz = 0.3 + 0.083 * i as f32;
            let phase = &mut self.lfo_phase[i];
            *phase = (*phase + hz * UPDATE as f32 / self.sample_rate).fract();
            self.lengths[i] = length + (TAU * *phase).sin() * wobble_depth;
        }
    }

    fn update_filters(&mut self) {
        self.damp_coeff = 1.0 - (-TAU * self.damping_hz / self.sample_rate).exp();
        self.low_coeffs = SvfCoeffs::new(self.low_cut, std::f32::consts::SQRT_2, self.sample_rate);
    }
}

impl Effect for Reverb {
    fn name(&self) -> &str {
        INFO.name
    }

    fn params(&self) -> &'static [ParamDef] {
        PARAMS
    }

    fn set_sample_rate(&mut self, sr: f32) {
        // Buffers stay as they were made (no allocating here); at a much higher rate
        // the longest settings are cut a little short by `Line::read`'s clamp.
        self.sample_rate = sr;
        for s in [
            &mut self.size,
            &mut self.predelay,
            &mut self.width,
            &mut self.mix,
        ] {
            s.set_sample_rate(sr);
        }
        // (The diffusers keep their lengths in samples: at another rate they're a
        // little shorter or longer in ms, which doesn't matter for smearing.)
        self.update_filters();
        self.countdown = 0;
    }

    fn set_param(&mut self, id: usize, value: f32) {
        match id {
            SIZE => self.size.set_target(value),
            DECAY => self.decay_s = value * 0.001,
            PREDELAY => self.predelay.set_target(value),
            DAMPING => self.damping_hz = value,
            LOW_CUT => self.low_cut = value,
            WIDTH => self.width.set_target(value),
            MIX => self.mix.set_target(value),
            _ => {}
        }
        match id {
            DECAY => self.countdown = 0,
            DAMPING | LOW_CUT => self.update_filters(),
            _ => {}
        }
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let ms = 0.001 * self.sample_rate;
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            self.size.tick();
            if self.countdown == 0 {
                self.update_gains();
                self.countdown = UPDATE;
            }
            self.countdown -= 1;
            let predelay = self.predelay.tick() * ms;
            let width = self.width.tick();
            let mix = self.mix.tick();

            // 1-2: low cut, pre-delay, diffusion.
            let mut input = [*l, *r];
            for side in 0..2 {
                let x = self.low_cuts[side]
                    .tick_all(input[side], &self.low_coeffs)
                    .high;
                self.predelays[side].push(x);
                let mut x = self.predelays[side].read(predelay.max(1.0));
                for d in &mut self.diffusers[side] {
                    x = d.tick(x);
                }
                input[side] = x;
            }

            // 3: the network. Read every line...
            let mut out = [0.0f32; LINES];
            for (i, o) in out.iter_mut().enumerate() {
                let x = self.lines[i].read(self.lengths[i]);
                // Damping: high frequencies lose a little more each pass.
                let s = &mut self.damp_state[i];
                *s += (x - *s) * self.damp_coeff;
                if s.abs() < 1e-20 {
                    *s = 0.0; // never let it decay into slow denormals
                }
                *o = *s * self.gains[i];
            }
            // ...mix them (Householder: each gets minus 2/N of the sum added), add the
            // input (left into the even lines, right into the odd), write them back.
            let sum: f32 = out.iter().sum::<f32>() * (2.0 / LINES as f32);
            for (i, &o) in out.iter().enumerate() {
                self.lines[i].push(o - sum + input[i % 2]);
            }

            // Two different mixes of the lines for left and right: they're similar but
            // not the same, which sounds wide. Width blends them towards mono.
            let wet_l = (out[0] - out[2] + out[4] - out[6] + out[1] + out[5]) * 0.4;
            let wet_r = (out[1] - out[3] + out[5] - out[7] + out[2] + out[6]) * 0.4;
            let mid = 0.5 * (wet_l + wet_r);
            let (wet_l, wet_r) = (mid + (wet_l - mid) * width, mid + (wet_r - mid) * width);
            *l += (wet_l - *l) * mix;
            *r += (wet_r - *r) * mix;
        }
    }

    fn reset(&mut self) {
        for line in self.predelays.iter_mut().chain(self.lines.iter_mut()) {
            line.clear();
        }
        for d in self.diffusers.iter_mut().flatten() {
            d.buf.fill(0.0);
        }
        self.damp_state = [0.0; LINES];
        self.low_cuts = Default::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Energy (dB) of the wet tail in each 100 ms after a click.
    fn tail_db(decay_ms: f32, seconds: usize) -> Vec<f32> {
        let sr = 48_000.0;
        let mut rv = Reverb::new(sr);
        rv.set_param(DECAY, decay_ms);
        rv.set_param(MIX, 1.0);
        rv.set_param(DAMPING, 20_000.0);
        rv.mix.snap(1.0);
        let n = seconds * 48_000;
        let (mut l, mut r) = (vec![0.0f32; n], vec![0.0f32; n]);
        l[0] = 1.0;
        r[0] = 1.0;
        for (cl, cr) in l.chunks_mut(480).zip(r.chunks_mut(480)) {
            rv.process(cl, cr);
        }
        l.chunks(4800)
            .zip(r.chunks(4800))
            .map(|(a, b)| {
                let e: f32 = a.iter().chain(b).map(|s| s * s).sum();
                10.0 * (e / 9600.0).max(1e-30).log10()
            })
            .collect()
    }

    #[test]
    fn decays_by_60_db_in_the_decay_time() {
        // From 0.5 s in (once it's dense) to 1.5 s in, a 1 s decay should fall ~60 dB.
        let t = tail_db(1000.0, 2);
        let drop = t[5] - t[15];
        assert!(
            (50.0..72.0).contains(&drop),
            "fell {drop:.1} dB in 1 s: {t:?}"
        );
        // A 4 s decay falls about a quarter as fast.
        let t = tail_db(4000.0, 2);
        let drop = t[5] - t[15];
        assert!((10.0..20.0).contains(&drop), "fell {drop:.1} dB in 1 s");
    }

    #[test]
    fn tail_is_dense_not_a_few_echoes() {
        // In the middle of the tail, nearly every 1 ms window should have sound.
        let sr = 48_000.0;
        let mut rv = Reverb::new(sr);
        rv.set_param(MIX, 1.0);
        rv.mix.snap(1.0);
        let (mut l, mut r) = (vec![0.0f32; 24_000], vec![0.0f32; 24_000]);
        l[0] = 1.0;
        for (cl, cr) in l.chunks_mut(480).zip(r.chunks_mut(480)) {
            rv.process(cl, cr);
        }
        let windows: Vec<f32> = l[9600..19_200]
            .chunks(48)
            .map(|w| w.iter().map(|s| s * s).sum())
            .collect();
        let avg = windows.iter().sum::<f32>() / windows.len() as f32;
        let quiet = windows.iter().filter(|&&e| e < avg * 0.01).count();
        assert!(
            quiet * 20 < windows.len(),
            "{quiet} of {} windows nearly silent",
            windows.len()
        );
    }

    #[test]
    fn mono_in_gives_stereo_out_unless_width_is_zero() {
        let run = |width: f32| {
            let mut rv = Reverb::new(48_000.0);
            rv.set_param(MIX, 1.0);
            rv.set_param(WIDTH, width);
            rv.mix.snap(1.0);
            rv.width.snap(width);
            let (mut l, mut r) = (vec![0.0f32; 24_000], vec![0.0f32; 24_000]);
            l[0] = 1.0;
            r[0] = 1.0;
            rv.process(&mut l, &mut r);
            l.iter()
                .zip(&r)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0f32, f32::max)
        };
        assert!(run(1.0) > 0.01, "wide");
        assert!(run(0.0) < 1e-6, "mono");
    }
}
