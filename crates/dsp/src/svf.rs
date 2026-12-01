use std::f32::consts::PI;

/// Resonant low-pass filter (a "state variable filter", topology-preserving version
/// by Andrew Simper / Cytomic).
///
/// A low-pass filter lets frequencies below the *cutoff* through and progressively
/// removes those above it, which turns a bright, buzzy saw into something darker and
/// rounder. *Resonance* boosts frequencies right at the cutoff, giving the classic
/// "wah"/squelchy synth sound when the cutoff moves. This design stays stable and
/// smooth even when the cutoff changes every sample, which envelopes do.
/// Slope: 12 dB per octave.
#[derive(Debug, Clone, Default)]
pub struct Svf {
    ic1eq: f32,
    ic2eq: f32,
}

impl Svf {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.ic1eq = 0.0;
        self.ic2eq = 0.0;
    }

    /// Process one sample. `resonance` is 0.0 (none) ..= 1.0 (near self-oscillation).
    #[inline]
    pub fn lowpass(&mut self, input: f32, cutoff: f32, resonance: f32, sample_rate: f32) -> f32 {
        self.step(input, cutoff, resonance, sample_rate).0
    }

    /// Band-pass: keeps a band of frequencies around `cutoff` and removes the rest
    /// (higher resonance = narrower band). Peak gain is 1 (0 dB) at the centre.
    #[inline]
    pub fn bandpass(&mut self, input: f32, center: f32, resonance: f32, sample_rate: f32) -> f32 {
        let (_, band, k) = self.step(input, center, resonance, sample_rate);
        band * k
    }

    /// One filter step; returns (low-pass, band-pass, damping k).
    #[inline]
    fn step(
        &mut self,
        input: f32,
        cutoff: f32,
        resonance: f32,
        sample_rate: f32,
    ) -> (f32, f32, f32) {
        let fc = cutoff.clamp(10.0, sample_rate * 0.45);
        let g = (PI * fc / sample_rate).tan();
        let k = 2.0 - 1.95 * resonance.clamp(0.0, 1.0); // damping; lower = more resonance
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;

        let v3 = input - self.ic2eq;
        let v1 = a1 * self.ic1eq + a2 * v3;
        let v2 = self.ic2eq + a2 * self.ic1eq + a3 * v3;
        self.ic1eq = 2.0 * v1 - self.ic1eq;
        self.ic2eq = 2.0 * v2 - self.ic2eq;
        (v2, v1, k)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SineOsc;

    /// Gain in dB of a sine at `freq` through a filter at `cutoff`.
    fn gain_db(freq: f32, cutoff: f32) -> f32 {
        let sr = 48_000.0;
        let mut osc = SineOsc::new(sr);
        let mut f = Svf::new();
        let mut peak = 0.0f32;
        for i in 0..48_000 {
            let y = f.lowpass(osc.tick(freq), cutoff, 0.0, sr);
            if i > 24_000 {
                peak = peak.max(y.abs()); // measure after it settles
            }
        }
        20.0 * peak.log10()
    }

    #[test]
    fn bandpass_peaks_at_centre() {
        let sr = 48_000.0;
        let gain = |freq: f32| {
            let (mut osc, mut f, mut peak) = (SineOsc::new(sr), Svf::new(), 0.0f32);
            for i in 0..48_000 {
                let y = f.bandpass(osc.tick(freq), 1000.0, 0.5, sr);
                if i > 24_000 {
                    peak = peak.max(y.abs());
                }
            }
            20.0 * peak.log10()
        };
        assert!(gain(1000.0).abs() < 0.5, "centre {}", gain(1000.0));
        assert!(gain(250.0) < -9.0 && gain(4000.0) < -9.0);
    }

    #[test]
    fn passes_low_and_cuts_high() {
        assert!(
            gain_db(100.0, 1000.0).abs() < 0.5,
            "passband should be ~0 dB"
        );
        // Two octaves above cutoff, 12 dB/oct => roughly -24 dB.
        let g = gain_db(4000.0, 1000.0);
        assert!((-28.0..-20.0).contains(&g), "got {g} dB");
    }

    #[test]
    fn stays_finite_with_extreme_settings() {
        let mut f = Svf::new();
        for i in 0..100_000 {
            let x = if i % 100 < 50 { 1.0 } else { -1.0 };
            let cutoff = if i % 2 == 0 { 20.0 } else { 20_000.0 };
            assert!(f.lowpass(x, cutoff, 1.0, 44_100.0).is_finite());
        }
    }
}
