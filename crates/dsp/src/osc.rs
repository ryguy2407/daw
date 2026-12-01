use std::f32::consts::TAU;

/// A sine oscillator driven by a phase accumulator.
///
/// `phase` runs from 0.0 to 1.0 (one full cycle) and wraps around. Each sample we
/// add `freq / sample_rate` to it. Because the phase is continuous, changing the
/// frequency mid-note never causes a jump (click) in the waveform.
#[derive(Debug, Clone)]
pub struct SineOsc {
    phase: f32,
    sample_rate: f32,
}

impl SineOsc {
    pub fn new(sample_rate: f32) -> Self {
        Self {
            phase: 0.0,
            sample_rate,
        }
    }

    pub fn set_sample_rate(&mut self, sr: f32) {
        self.sample_rate = sr;
    }

    pub fn reset(&mut self) {
        self.phase = 0.0;
    }

    /// Produce the next sample (range -1.0..=1.0) at the given frequency in Hz.
    #[inline]
    pub fn tick(&mut self, freq: f32) -> f32 {
        let out = (self.phase * TAU).sin();
        self.phase += freq / self.sample_rate;
        // Wrap with `fract` rather than `-= 1.0` so very high frequencies still stay in range.
        self.phase = self.phase.fract();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Count upward zero crossings over one second: that equals the frequency.
    #[test]
    fn frequency_is_correct() {
        let sr = 48_000.0;
        for freq in [110.0, 440.0, 1000.0] {
            let mut osc = SineOsc::new(sr);
            let mut prev = osc.tick(freq);
            let mut crossings = 0;
            for _ in 1..sr as usize {
                let s = osc.tick(freq);
                if prev < 0.0 && s >= 0.0 {
                    crossings += 1;
                }
                prev = s;
            }
            assert!(
                (crossings as f32 - freq).abs() <= 1.0,
                "{freq} Hz gave {crossings} crossings"
            );
        }
    }

    #[test]
    fn stays_in_range() {
        let mut osc = SineOsc::new(44_100.0);
        for _ in 0..100_000 {
            let s = osc.tick(15_000.0);
            assert!((-1.0..=1.0).contains(&s));
        }
    }
}
