/// Waveforms for [`BlepOsc`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Waveform {
    Saw,
    Square,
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
            Waveform::Square => {
                let naive = if t < 0.5 { 1.0 } else { -1.0 };
                naive + poly_blep(t, dt) - poly_blep((t + 0.5).fract(), dt)
            }
        };
        self.phase = (self.phase + dt).fract();
        out
    }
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
