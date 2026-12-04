//! Building blocks for struck sounds (drums, cymbals): a decay envelope and the push
//! of a stick or beater.

use std::f32::consts::TAU;

/// An envelope that only dies away: hit it and it falls exponentially (a straight
/// line in dB), like a struck drum's ringing. Hitting it again while it rings keeps
/// the louder of the two, so a soft hit can't cut off a loud one.
#[derive(Debug, Clone)]
pub struct Decay {
    level: f32,
    /// Multiplier per sample.
    coef: f32,
}

impl Default for Decay {
    fn default() -> Self {
        Self {
            level: 0.0,
            coef: 0.0,
        }
    }
}

impl Decay {
    pub fn new() -> Self {
        Self::default()
    }

    /// Fall by 60 dB (to a thousandth) in `t60_ms`. Takes effect at once, from the
    /// current level: no jump, so it can also cut a ringing sound short (a choke).
    pub fn set_time(&mut self, t60_ms: f32, sample_rate: f32) {
        let samples = (t60_ms.max(0.01) * 0.001 * sample_rate).max(1.0);
        self.coef = 0.001f32.powf(1.0 / samples);
    }

    /// Start (or top up) at `level`.
    pub fn hit(&mut self, level: f32) {
        self.level = self.level.max(level);
    }

    pub fn level(&self) -> f32 {
        self.level
    }

    pub fn reset(&mut self) {
        self.level = 0.0;
    }

    /// The current level, then one sample's fall. Exactly 0 once inaudible.
    #[inline]
    pub fn tick(&mut self) -> f32 {
        let out = self.level;
        self.level *= self.coef;
        if self.level < 1e-6 {
            self.level = 0.0;
        }
        out
    }
}

/// The push of a stick, mallet or beater against a drum head: a short, smooth bump
/// of force (a raised cosine). Feed it into [`Resonator`](crate::Resonator)s.
///
/// The bump always has the same total push for the same level, however long it
/// lasts, so a low mode (much slower than the bump) rings at that level. A shorter
/// contact (a harder stick, a harder hit) has more high frequencies, so it sets off
/// the higher modes more: brighter. Like a real felt beater against a plastic one.
#[derive(Debug, Clone, Default)]
pub struct Mallet {
    pos: usize,
    len: usize,
    /// Peak of the bump.
    peak: f32,
    /// cos/sin of the angle per sample, and the running angle (for the raised
    /// cosine without calling `cos` every sample).
    step: (f32, f32),
    angle: (f32, f32),
}

impl Mallet {
    pub fn new() -> Self {
        Self::default()
    }

    /// Strike with total push `level`, in contact for `contact_ms`.
    pub fn strike(&mut self, level: f32, contact_ms: f32, sample_rate: f32) {
        let len = ((contact_ms * 0.001 * sample_rate).round() as usize).max(1);
        // A raised cosine 0.5·(1 - cos) over `len` samples adds up to len / 2.
        self.peak = 2.0 * level / len as f32;
        self.len = len;
        self.pos = 0;
        let w = TAU / len as f32;
        self.step = (w.cos(), w.sin());
        // Start half a step in, so the samples are symmetric and add up exactly.
        let half = 0.5 * w;
        self.angle = (half.cos(), half.sin());
    }

    pub fn is_active(&self) -> bool {
        self.pos < self.len
    }

    pub fn reset(&mut self) {
        self.pos = self.len;
    }

    #[inline]
    pub fn tick(&mut self) -> f32 {
        if self.pos >= self.len {
            return 0.0;
        }
        let out = self.peak * 0.5 * (1.0 - self.angle.0);
        let (c, s) = self.angle;
        self.angle = (
            c * self.step.0 - s * self.step.1,
            c * self.step.1 + s * self.step.0,
        );
        self.pos += 1;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Resonator;

    #[test]
    fn decay_falls_60_db_on_time_and_keeps_the_louder_hit() {
        let sr = 48_000.0;
        let mut d = Decay::new();
        d.set_time(100.0, sr);
        d.hit(1.0);
        for _ in 0..4800 {
            d.tick();
        }
        assert!((d.level() - 0.001).abs() < 1e-4, "{}", d.level());
        d.hit(0.0005);
        assert!(
            (d.level() - 0.001).abs() < 1e-4,
            "a softer hit doesn't cut it"
        );
        d.hit(0.5);
        assert_eq!(d.level(), 0.5);
        for _ in 0..48_000 {
            d.tick();
        }
        assert_eq!(d.level(), 0.0, "flushed to silence");
    }

    #[test]
    fn mallet_push_is_the_same_however_long() {
        let sr = 48_000.0;
        for ms in [0.1, 0.5, 2.0, 6.0] {
            let mut m = Mallet::new();
            m.strike(0.8, ms, sr);
            let mut sum = 0.0;
            let mut n = 0;
            while m.is_active() {
                let x = m.tick();
                assert!(x >= 0.0);
                sum += x;
                n += 1;
            }
            assert!((sum - 0.8).abs() < 1e-3, "{ms} ms: {sum}");
            assert_eq!(n, ((ms * 48.0f32).round() as usize).max(1));
        }
    }

    #[test]
    fn a_shorter_contact_is_brighter() {
        // The same push into a low and a high mode: a short contact rings the high
        // mode much more than a long one does; the low mode rings about the same.
        let sr = 48_000.0;
        let ring = |ms: f32, freq: f32| {
            let mut m = Mallet::new();
            let mut r = Resonator::new();
            r.set(freq, 1000.0, sr);
            m.strike(1.0, ms, sr);
            for _ in 0..2000 {
                r.tick(m.tick());
            }
            r.amplitude()
        };
        assert!((ring(0.5, 60.0) - ring(4.0, 60.0)).abs() < 0.05);
        assert!(ring(0.5, 2000.0) > 4.0 * ring(4.0, 2000.0));
    }
}
