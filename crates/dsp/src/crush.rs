/// Bitcrusher: the lo-fi sound of old consoles and samplers, from two tricks.
///
/// - **Bits:** rounds every sample to one of only 2^bits levels. 16 bits is CD quality;
///   8 bits is gritty and hissy; 4 bits is a fuzzy buzz.
/// - **Rate:** holds each sample for a while instead of updating every sample, as if
///   the sample rate were lower. This adds metallic, out-of-tune overtones ("aliasing").
#[derive(Debug, Clone)]
pub struct Bitcrusher {
    held: f32,
    phase: f32,
}

impl Default for Bitcrusher {
    fn default() -> Self {
        Self::new()
    }
}

impl Bitcrusher {
    pub fn new() -> Self {
        Self {
            held: 0.0,
            phase: 1.0, // take a new sample on the first tick
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// `bits`: 1..=16 (16 ≈ off); `rate_ratio`: target rate / real rate, 0..=1 (1 = off).
    #[inline]
    pub fn tick(&mut self, x: f32, bits: f32, rate_ratio: f32) -> f32 {
        if self.phase >= 1.0 {
            self.phase -= 1.0;
            self.held = x;
        }
        self.phase += rate_ratio.clamp(0.001, 1.0);
        if bits >= 16.0 {
            return self.held;
        }
        let steps = 2f32.powf(bits.max(1.0) - 1.0); // levels on each side of zero
        (self.held * steps).round() / steps
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_settings_pass_through() {
        let mut c = Bitcrusher::new();
        for x in [0.1234, -0.5, 0.9] {
            assert_eq!(c.tick(x, 16.0, 1.0), x);
        }
    }

    #[test]
    fn quantises_to_few_levels() {
        let mut c = Bitcrusher::new();
        // 3 bits: steps of 0.25.
        assert_eq!(c.tick(0.3, 3.0, 1.0), 0.25);
        assert_eq!(c.tick(-0.9, 3.0, 1.0), -1.0);
    }

    #[test]
    fn holds_samples_at_lower_rate() {
        let mut c = Bitcrusher::new();
        let out: Vec<f32> = (0..8).map(|i| c.tick(i as f32 * 0.1, 16.0, 0.25)).collect();
        // A new sample every 4.
        assert_eq!(out[0..4], [0.0; 4]);
        assert_eq!(out[4..8], [0.4; 4]);
    }
}
