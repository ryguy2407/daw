use std::f32::consts::TAU;

/// Removes DC offset: a constant push that moves the whole waveform off-centre.
/// It's inaudible itself but wastes headroom and thumps when sounds start and stop.
/// FM, feedback and waveshaping can all create it.
///
/// A one-pole high-pass filter at ~10 Hz: lets everything audible through, removes
/// the 0 Hz part.
#[derive(Debug, Clone)]
pub struct DcBlocker {
    x1: f32,
    y1: f32,
    r: f32,
}

/// Cutoff of the high-pass, below the lowest note anyone plays (E0 ≈ 20.6 Hz).
const CUTOFF_HZ: f32 = 10.0;

impl DcBlocker {
    pub fn new(sample_rate: f32) -> Self {
        let mut d = Self {
            x1: 0.0,
            y1: 0.0,
            r: 0.0,
        };
        d.set_sample_rate(sample_rate);
        d
    }

    pub fn set_sample_rate(&mut self, sr: f32) {
        self.r = 1.0 - TAU * CUTOFF_HZ / sr;
    }

    pub fn reset(&mut self) {
        self.x1 = 0.0;
        self.y1 = 0.0;
    }

    #[inline]
    pub fn tick(&mut self, x: f32) -> f32 {
        let y = x - self.x1 + self.r * self.y1;
        self.x1 = x;
        // Flush to zero once tiny, so silence doesn't decay into slow "denormal" floats.
        self.y1 = if y.abs() < 1e-20 { 0.0 } else { y };
        self.y1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SineOsc;

    #[test]
    fn removes_offset_keeps_tone() {
        let sr = 48_000.0;
        let (mut dc, mut osc) = (DcBlocker::new(sr), SineOsc::new(sr));
        let y: Vec<f32> = (0..96_000)
            .map(|_| dc.tick(0.5 + 0.5 * osc.tick(55.0)))
            .collect();
        let last = &y[48_000..];
        let mean = last.iter().sum::<f32>() / last.len() as f32;
        let peak = last.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!(mean.abs() < 0.001, "mean {mean}");
        assert!(
            (peak - 0.5).abs() < 0.03,
            "55 Hz should pass almost untouched, peak {peak}"
        );
    }
}
