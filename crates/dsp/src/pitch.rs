//! Pitch detection: what note is someone singing?
//!
//! Uses the YIN algorithm (de Cheveigné & Kawahara, 2002). The idea: a sung note
//! repeats itself every cycle, so if you slide a copy of the signal along by exactly one
//! cycle it lines up with the original. YIN measures how *different* the signal is from
//! itself at every shift ("lag"), and the first lag where the difference dips near zero
//! is one cycle long. Frequency = 1 / cycle length.
//!
//! To keep it cheap, the voice is low-pass filtered and *decimated* (only every 4th
//! sample kept at 48 kHz) down to about 12 kHz first — plenty for finding a voice's
//! fundamental, which is below 1 kHz — and the analysis runs every ~5 ms, not every
//! sample.

use crate::{Svf, SvfCoeffs};

/// Lowest and highest pitch searched for (covers bass to soprano).
const MIN_HZ: f32 = 60.0;
const MAX_HZ: f32 = 1_000.0;
/// Analysis runs at roughly this rate after decimation.
const TARGET_RATE: f32 = 12_000.0;
/// Length of signal compared each time (seconds).
const WINDOW_SECS: f32 = 0.03;
/// Run the analysis every this many decimated samples (~5 ms).
const HOP: usize = 64;
/// YIN's "this is clearly periodic" threshold. Lower = stricter.
const THRESHOLD: f32 = 0.15;
/// Quieter than this (RMS) counts as silence, not a note (about -46 dBFS).
const SILENCE_RMS: f32 = 0.005;
/// Fixed buffer sizes, so nothing is allocated on the audio thread.
const BUF: usize = 1024;
const MAX_LAG: usize = 400;

#[derive(Clone)]
pub struct PitchDetector {
    decimation: usize,
    rate: f32,
    window: usize,
    min_lag: usize,
    max_lag: usize,
    aa: [Svf; 2],
    aa_coeffs: SvfCoeffs,
    count: usize,
    ring: [f32; BUF],
    write: usize,
    hop_count: usize,
    scratch: [f32; BUF],
    diff: [f32; MAX_LAG + 2],
    pitch: Option<f32>,
}

impl PitchDetector {
    pub fn new(sample_rate: f32) -> Self {
        let mut d = Self {
            decimation: 1,
            rate: sample_rate,
            window: 0,
            min_lag: 0,
            max_lag: 0,
            aa: [Svf::new(), Svf::new()],
            aa_coeffs: SvfCoeffs::default(),
            count: 0,
            ring: [0.0; BUF],
            write: 0,
            hop_count: 0,
            scratch: [0.0; BUF],
            diff: [0.0; MAX_LAG + 2],
            pitch: None,
        };
        d.set_sample_rate(sample_rate);
        d
    }

    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        self.decimation = ((sample_rate / TARGET_RATE).round() as usize).max(1);
        self.rate = sample_rate / self.decimation as f32;
        self.max_lag = ((self.rate / MIN_HZ) as usize).min(MAX_LAG);
        self.min_lag = ((self.rate / MAX_HZ) as usize).max(2);
        self.window = ((self.rate * WINDOW_SECS) as usize).min(BUF - self.max_lag - 2);
        // Remove everything above ~1.5 kHz before throwing samples away (otherwise high
        // sounds would fold down and pose as low ones: *aliasing*). Also helps YIN by
        // weakening the vowel resonances relative to the fundamental.
        let cutoff = 1_500.0f32.min(0.4 * self.rate);
        self.aa_coeffs = SvfCoeffs::new(cutoff, std::f32::consts::SQRT_2, sample_rate);
        self.reset();
    }

    pub fn reset(&mut self) {
        self.aa.iter_mut().for_each(Svf::reset);
        self.ring = [0.0; BUF];
        self.write = 0;
        self.count = 0;
        self.hop_count = 0;
        self.pitch = None;
    }

    /// The latest estimate in Hz, or `None` for silence / noise / no clear pitch.
    pub fn pitch(&self) -> Option<f32> {
        self.pitch
    }

    /// Delay between the voice and the estimate, roughly (ms): the analysis looks at
    /// the last 30 ms, so it reflects the middle of that.
    pub fn latency_ms(&self) -> f32 {
        1000.0 * (self.window + self.max_lag) as f32 / self.rate / 2.0
    }

    /// Feed one sample. Returns `true` when a new estimate was just made.
    #[inline]
    pub fn tick(&mut self, x: f32) -> bool {
        let c = &self.aa_coeffs;
        let y = self.aa[0].tick(x, c).0;
        let y = self.aa[1].tick(y, c).0;
        self.count += 1;
        if self.count < self.decimation {
            return false;
        }
        self.count = 0;
        self.ring[self.write] = y;
        self.write = (self.write + 1) % BUF;
        self.hop_count += 1;
        if self.hop_count < HOP {
            return false;
        }
        self.hop_count = 0;
        self.pitch = self.analyse();
        true
    }

    fn analyse(&mut self) -> Option<f32> {
        let (w, max_lag) = (self.window, self.max_lag);
        let len = w + max_lag + 1;
        // Unroll the ring buffer, oldest sample first.
        let start = (self.write + BUF - len) % BUF;
        for (i, s) in self.scratch[..len].iter_mut().enumerate() {
            *s = self.ring[(start + i) % BUF];
        }
        let x = &self.scratch[..len];

        let energy = x[..w].iter().map(|s| s * s).sum::<f32>() / w as f32;
        if energy < SILENCE_RMS * SILENCE_RMS {
            return None;
        }

        // Step 1+2: difference at each lag, normalised by the running average so far
        // ("cumulative mean normalised difference"). This makes 0 = perfect repeat,
        // ~1 = no resemblance, and stops lag 0 from trivially winning.
        self.diff[0] = 1.0;
        let mut running = 0.0;
        for lag in 1..=max_lag + 1 {
            let d: f32 = (0..w).map(|j| (x[j] - x[j + lag]).powi(2)).sum();
            running += d;
            self.diff[lag] = if running > 0.0 {
                d * lag as f32 / running
            } else {
                1.0
            };
        }

        // Step 3: the first dip below the threshold, then down to the bottom of it.
        // Taking the *first* good dip (not the deepest) avoids octave-too-low errors,
        // since two cycles also line up.
        let mut lag = (self.min_lag..=max_lag).find(|&l| self.diff[l] < THRESHOLD)?;
        while lag < max_lag && self.diff[lag + 1] < self.diff[lag] {
            lag += 1;
        }

        // Step 4: the true minimum is usually between two lags; fit a parabola through
        // the three points around it for a fractional lag (finer than one sample).
        let (a, b, c) = (self.diff[lag - 1], self.diff[lag], self.diff[lag + 1]);
        let curve = a - 2.0 * b + c;
        let offset = if curve > 0.0 {
            (0.5 * (a - c) / curve).clamp(-0.5, 0.5)
        } else {
            0.0
        };
        Some(self.rate / (lag as f32 + offset))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BlepOsc, Noise, Waveform};

    fn detect(sr: f32, mut source: impl FnMut() -> f32, seconds: f32) -> Option<f32> {
        let mut d = PitchDetector::new(sr);
        for _ in 0..(seconds * sr) as usize {
            d.tick(source());
        }
        d.pitch()
    }

    #[test]
    fn finds_the_pitch_of_buzzy_tones() {
        for sr in [44_100.0, 48_000.0, 96_000.0] {
            for hz in [82.4, 110.0, 146.8, 220.0, 440.0, 880.0] {
                for wave in [Waveform::Saw, Waveform::Square, Waveform::Pulse(0.2)] {
                    let mut osc = BlepOsc::new(sr);
                    let got = detect(sr, || 0.3 * osc.tick(hz, wave), 0.2)
                        .unwrap_or_else(|| panic!("no pitch for {hz} Hz {wave:?} @ {sr}"));
                    let cents = 1200.0 * (got / hz).log2();
                    assert!(cents.abs() < 10.0, "{hz} Hz {wave:?} @ {sr}: got {got}");
                }
            }
        }
    }

    #[test]
    fn silence_and_noise_have_no_pitch() {
        assert_eq!(detect(48_000.0, || 0.0, 0.2), None);
        let mut n = Noise::new(3);
        assert_eq!(detect(48_000.0, || 0.3 * n.tick(), 0.2), None);
        // Very quiet but pitched: treated as silence.
        let mut osc = BlepOsc::new(48_000.0);
        assert_eq!(
            detect(48_000.0, || 0.001 * osc.tick(220.0, Waveform::Saw), 0.2),
            None
        );
    }

    #[test]
    fn estimates_arrive_every_few_ms() {
        let mut d = PitchDetector::new(48_000.0);
        let ready = (0..48_000).filter(|_| d.tick(0.0)).count();
        assert!((150..250).contains(&ready), "{ready} estimates per second");
        assert!(d.latency_ms() < 30.0, "{}", d.latency_ms());
    }
}
