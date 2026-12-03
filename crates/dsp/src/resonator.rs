use std::f32::consts::TAU;

/// A *resonator*: something that rings at one frequency and dies away when struck,
/// like a tuning fork, a bell or a piano's tine. Feed it a short "hit" and it answers
/// with a decaying sine wave. Several of these at different frequencies make a
/// *modal* model of a real object: each one is one way (mode) the object vibrates.
///
/// Inside, it's a point spinning around a circle: each sample it turns by the note's
/// angle and shrinks a little (the decay). The output is its height. The input pushes
/// it sideways. Because the size of the circle *is* the loudness, changing the decay
/// (e.g. a damper landing on a ringing tine) never makes the sound jump, so it can't
/// click, and [`Resonator::amplitude`] is exact and cheap.
#[derive(Debug, Clone, Default)]
pub struct Resonator {
    re: f32,
    im: f32,
    /// cos/sin of the angle turned per sample.
    cos: f32,
    sin: f32,
    /// Shrink per sample (0..1).
    r: f32,
    /// `r` times cos/sin, the per-sample rotation.
    c: f32,
    s: f32,
}

impl Resonator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Ring at `freq` Hz, dying away by 60 dB (to a thousandth) in `t60_ms`.
    pub fn set(&mut self, freq: f32, t60_ms: f32, sample_rate: f32) {
        let w = TAU * freq.clamp(0.0, sample_rate * 0.49) / sample_rate;
        self.cos = w.cos();
        self.sin = w.sin();
        self.set_decay(t60_ms, sample_rate);
    }

    /// Change only how fast it dies away; whatever is ringing carries on smoothly.
    pub fn set_decay(&mut self, t60_ms: f32, sample_rate: f32) {
        let samples = (t60_ms.max(0.01) * 0.001 * sample_rate).max(1.0);
        // -60 dB = ×0.001 after `samples` steps.
        self.r = 0.001f32.powf(1.0 / samples);
        self.c = self.r * self.cos;
        self.s = self.r * self.sin;
    }

    pub fn reset(&mut self) {
        self.re = 0.0;
        self.im = 0.0;
    }

    /// Current loudness (peak of the sine it's ringing with).
    pub fn amplitude(&self) -> f32 {
        (self.re * self.re + self.im * self.im).sqrt()
    }

    /// One sample. A single input of 1.0 makes it ring with amplitude 1.
    #[inline]
    pub fn tick(&mut self, input: f32) -> f32 {
        let re = self.re * self.c - self.im * self.s + input;
        let im = self.re * self.s + self.im * self.c;
        // Flush to exact zero once inaudible, so it can't decay into slow denormals.
        if re * re + im * im < 1e-24 {
            self.re = 0.0;
            self.im = 0.0;
        } else {
            self.re = re;
            self.im = im;
        }
        self.im
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rings_at_its_frequency_and_decays_on_time() {
        let sr = 48_000.0;
        let mut r = Resonator::new();
        r.set(440.0, 1000.0, sr);
        let out: Vec<f32> = (0..48_000)
            .map(|i| r.tick(if i == 0 { 1.0 } else { 0.0 }))
            .collect();
        let ups = out[..24_000]
            .windows(2)
            .filter(|w| w[0] < 0.0 && w[1] >= 0.0)
            .count();
        assert!((ups as i32 - 220).abs() <= 1, "{ups} cycles in 0.5 s");
        let peak = |a: usize| out[a..a + 200].iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!((peak(0) - 1.0).abs() < 0.01);
        // 1 s = -60 dB, so 0.5 s = -30 dB.
        let half = peak(24_000);
        assert!((half - 0.0316).abs() < 0.002, "{half}");
    }

    #[test]
    fn changing_the_decay_keeps_the_level() {
        let sr = 48_000.0;
        let mut r = Resonator::new();
        r.set(200.0, 5000.0, sr);
        r.tick(1.0);
        for _ in 0..1000 {
            r.tick(0.0);
        }
        let before = r.amplitude();
        r.set_decay(50.0, sr);
        r.tick(0.0);
        assert!((r.amplitude() - before).abs() < 0.01);
        for _ in 0..48_000 {
            r.tick(0.0);
        }
        assert_eq!(r.amplitude(), 0.0, "flushed to silence");
    }
}
