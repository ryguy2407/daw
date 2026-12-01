/// Waveforms for [`BlepOsc`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Waveform {
    Saw,
    Square,
    /// Pulse with the given width (fraction of the cycle spent "up", 0.01..0.99).
    /// 0.5 = square; 0.125 and 0.25 are the thin, nasal NES/Game Boy sounds.
    Pulse(f32),
}

/// Band-limited saw/square oscillator using PolyBLEP.
///
/// A "naive" sawtooth jumps instantly from +1 to -1. That jump contains harmonics
/// above half the sample rate, which can't be represented digitally and fold back
/// down as harsh, out-of-tune "aliasing" tones (very obvious on high notes).
/// PolyBLEP rounds off each jump over a couple of samples, removing most of that
/// aliasing for almost no CPU cost.
#[derive(Debug, Clone)]
pub struct BlepOsc {
    phase: f32,
    sample_rate: f32,
}

impl BlepOsc {
    pub fn new(sample_rate: f32) -> Self {
        Self {
            phase: 0.0,
            sample_rate,
        }
    }

    pub fn set_sample_rate(&mut self, sr: f32) {
        self.sample_rate = sr;
    }

    /// Start the cycle at a given point (0.0..1.0). Randomising this per voice avoids
    /// every note sounding identical when detuned oscillators start in phase.
    pub fn set_phase(&mut self, phase: f32) {
        self.phase = phase.fract();
    }

    #[inline]
    pub fn tick(&mut self, freq: f32, wave: Waveform) -> f32 {
        let dt = (freq / self.sample_rate).clamp(0.0, 0.5);
        let t = self.phase;
        let out = match wave {
            Waveform::Saw => (2.0 * t - 1.0) - poly_blep(t, dt),
            Waveform::Square => pulse(t, dt, 0.5),
            Waveform::Pulse(width) => pulse(t, dt, width.clamp(0.01, 0.99)),
        };
        self.phase = (self.phase + dt).fract();
        out
    }
}

/// Pulse wave: +1 for the first `w` of the cycle, -1 for the rest, with both edges
/// smoothed. A thin pulse spends most of its time at -1, so its average isn't 0 (DC
/// offset); subtracting that average (2w - 1) centres it.
#[inline]
fn pulse(t: f32, dt: f32, w: f32) -> f32 {
    let naive = if t < w { 1.0 } else { -1.0 };
    let falling = if t >= w { t - w } else { t - w + 1.0 }; // phase since the falling edge
    naive + poly_blep(t, dt) - poly_blep(falling, dt) - (2.0 * w - 1.0)
}

/// The PolyBLEP correction: a small polynomial applied to the samples just before
/// and just after a discontinuity at phase 0.
#[inline]
fn poly_blep(t: f32, dt: f32) -> f32 {
    if dt <= 0.0 {
        0.0
    } else if t < dt {
        let x = t / dt;
        x + x - x * x - 1.0
    } else if t > 1.0 - dt {
        let x = (t - 1.0) / dt;
        x * x + x + x + 1.0
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pulse_is_centred_and_matches_square_at_half() {
        let sr = 48_000.0;
        for w in [0.125, 0.25, 0.5] {
            let mut osc = BlepOsc::new(sr);
            let x: Vec<f32> = (0..48_000)
                .map(|_| osc.tick(200.0, Waveform::Pulse(w)))
                .collect();
            let mean = x.iter().sum::<f32>() / x.len() as f32;
            assert!(mean.abs() < 0.01, "width {w}: mean {mean}");
        }
        let (mut a, mut b) = (BlepOsc::new(sr), BlepOsc::new(sr));
        for _ in 0..1000 {
            let (x, y) = (
                a.tick(330.0, Waveform::Square),
                b.tick(330.0, Waveform::Pulse(0.5)),
            );
            assert!((x - y).abs() < 1e-5);
        }
    }

    fn upward_crossings(wave: Waveform, freq: f32, sr: f32) -> usize {
        let mut osc = BlepOsc::new(sr);
        osc.set_phase(0.25);
        let mut prev = osc.tick(freq, wave);
        let mut n = 0;
        for _ in 1..sr as usize {
            let s = osc.tick(freq, wave);
            if prev < 0.0 && s >= 0.0 {
                n += 1;
            }
            prev = s;
        }
        n
    }

    #[test]
    fn frequency_is_correct() {
        for wave in [Waveform::Saw, Waveform::Square] {
            for f in [55.0, 440.0, 1760.0] {
                let n = upward_crossings(wave, f, 48_000.0);
                assert!((n as f32 - f).abs() <= 1.0, "{wave:?} {f} Hz -> {n}");
            }
        }
    }

    #[test]
    fn bounded_and_centred() {
        for wave in [Waveform::Saw, Waveform::Square] {
            let mut osc = BlepOsc::new(48_000.0);
            let (mut sum, n) = (0.0f64, 48_000);
            for _ in 0..n {
                let s = osc.tick(1000.0, wave);
                assert!(s.abs() <= 1.1, "{wave:?} out of range: {s}");
                sum += s as f64;
            }
            assert!((sum / n as f64).abs() < 0.01, "{wave:?} has DC offset");
        }
    }
}
