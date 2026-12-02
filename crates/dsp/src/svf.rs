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

    /// High-pass: the opposite of low-pass. Removes frequencies below `cutoff`
    /// (thinning out a sound, taking the boom out of it) and keeps those above.
    #[inline]
    pub fn highpass(&mut self, input: f32, cutoff: f32, resonance: f32, sample_rate: f32) -> f32 {
        let (low, band, k) = self.step(input, cutoff, resonance, sample_rate);
        input - k * band - low
    }

    /// Process one sample with precomputed coefficients, returning all three outputs.
    /// (A state variable filter computes them all at once: the input splits into
    /// low + band + high parts, so high-pass is what's left after the other two.)
    #[inline]
    pub fn tick_all(&mut self, input: f32, c: &SvfCoeffs) -> SvfOut {
        let (low, band) = self.tick(input, c);
        SvfOut {
            low,
            band: band * c.k,
            high: input - c.k * band - low,
        }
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
        let k = SvfCoeffs::k_for_resonance(resonance); // damping; lower = more resonance
        let c = SvfCoeffs::new(cutoff, k, sample_rate);
        let (low, band) = self.tick(input, &c);
        (low, band, k)
    }

    /// Process one sample with precomputed coefficients (for fixed filters, e.g. a
    /// vocoder's filter bank: skips the `tan` per sample). Returns (low-pass, band-pass).
    #[inline]
    pub fn tick(&mut self, input: f32, c: &SvfCoeffs) -> (f32, f32) {
        let v3 = input - self.ic2eq;
        let v1 = c.a1 * self.ic1eq + c.a2 * v3;
        let v2 = self.ic2eq + c.a2 * self.ic1eq + c.a3 * v3;
        self.ic1eq = flush(2.0 * v1 - self.ic1eq);
        self.ic2eq = flush(2.0 * v2 - self.ic2eq);
        (v2, v1)
    }
}

/// Replace vanishingly small values with exact zero. When a filter is fed silence its
/// state decays towards zero forever, eventually into "denormal" floats (below ~1e-38),
/// which many CPUs process up to 100x slower. A filter bank that runs all the time,
/// like a vocoder's, would then crawl in every quiet moment.
#[inline]
fn flush(x: f32) -> f32 {
    if x.abs() < 1e-15 { 0.0 } else { x }
}

/// The three outputs of one [`Svf::tick_all`] step. `band` is scaled to 0 dB at its
/// centre, like [`Svf::bandpass`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SvfOut {
    pub low: f32,
    pub band: f32,
    pub high: f32,
}

/// Precomputed [`Svf`] coefficients for a fixed frequency and damping.
#[derive(Debug, Clone, Copy, Default)]
pub struct SvfCoeffs {
    a1: f32,
    a2: f32,
    a3: f32,
    /// Damping (1/Q). Multiply the band-pass output by this for 0 dB at the centre.
    pub k: f32,
}

impl SvfCoeffs {
    /// `k` is the damping: 1/Q, where Q is how narrow the band is (higher Q = narrower).
    pub fn new(freq: f32, k: f32, sample_rate: f32) -> Self {
        let fc = freq.clamp(10.0, sample_rate * 0.45);
        let g = (PI * fc / sample_rate).tan();
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        Self {
            a1,
            a2,
            a3: g * a2,
            k,
        }
    }

    /// Damping for a resonance of 0.0 (none) ..= 1.0 (near self-oscillation), the
    /// same scale as [`Svf::lowpass`]'s.
    pub fn k_for_resonance(resonance: f32) -> f32 {
        2.0 - 1.95 * resonance.clamp(0.0, 1.0)
    }

    /// Damping for a band-pass `octaves` wide (between its -3 dB points).
    pub fn k_for_bandwidth(octaves: f32) -> f32 {
        2.0 * (std::f32::consts::LN_2 / 2.0 * octaves).sinh()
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
    fn settles_to_exact_zero_in_silence() {
        let mut f = Svf::new();
        let c = SvfCoeffs::new(1000.0, 0.2, 48_000.0);
        f.tick(1.0, &c);
        for _ in 0..480_000 {
            f.tick(0.0, &c);
        }
        assert_eq!(f.tick(0.0, &c), (0.0, 0.0));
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
    fn highpass_cuts_low_and_passes_high() {
        let sr = 48_000.0;
        let gain = |freq: f32| {
            let (mut osc, mut f, mut peak) = (SineOsc::new(sr), Svf::new(), 0.0f32);
            for i in 0..48_000 {
                let y = f.highpass(osc.tick(freq), 1000.0, 0.0, sr);
                if i > 24_000 {
                    peak = peak.max(y.abs());
                }
            }
            20.0 * peak.log10()
        };
        assert!(gain(8000.0).abs() < 1.0, "passband {}", gain(8000.0));
        let g = gain(250.0);
        assert!((-28.0..-20.0).contains(&g), "got {g} dB");
        // tick_all's three outputs add back up to the input (with k = 1).
        let c = SvfCoeffs::new(500.0, 1.0, sr);
        let mut f = Svf::new();
        for x in [1.0, -0.3, 0.7, 0.0] {
            let o = f.tick_all(x, &c);
            assert!((o.low + o.band + o.high - x).abs() < 1e-6);
        }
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
