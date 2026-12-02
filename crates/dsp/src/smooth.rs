/// One-pole parameter smoother.
///
/// When a knob jumps from 0.2 to 0.8, applying that jump instantly makes an audible
/// "zipper" or click. Instead, each sample we move a fixed fraction of the remaining
/// distance toward the target, which gives a smooth exponential glide.
/// `time_ms` is roughly how long it takes to get ~63% of the way there.
#[derive(Debug, Clone)]
pub struct Smoother {
    current: f32,
    target: f32,
    coeff: f32,
    time_ms: f32,
}

impl Smoother {
    pub fn new(initial: f32, time_ms: f32, sample_rate: f32) -> Self {
        let mut s = Self {
            current: initial,
            target: initial,
            coeff: 0.0,
            time_ms,
        };
        s.set_sample_rate(sample_rate);
        s
    }

    /// Change the glide time (e.g. a "Glide" knob).
    pub fn set_time(&mut self, time_ms: f32, sample_rate: f32) {
        self.time_ms = time_ms;
        self.set_sample_rate(sample_rate);
    }

    pub fn set_sample_rate(&mut self, sr: f32) {
        let samples = (self.time_ms * 0.001 * sr).max(1.0);
        self.coeff = 1.0 - (-1.0 / samples).exp();
    }

    #[inline]
    pub fn set_target(&mut self, target: f32) {
        self.target = target;
    }

    /// Jump straight to a value (e.g. on reset), skipping the glide.
    pub fn snap(&mut self, value: f32) {
        self.current = value;
        self.target = value;
    }

    pub fn current(&self) -> f32 {
        self.current
    }

    pub fn target(&self) -> f32 {
        self.target
    }

    /// Arrived at the target (nothing left to glide).
    pub fn is_settled(&self) -> bool {
        self.current == self.target
    }

    #[inline]
    pub fn tick(&mut self) -> f32 {
        let next = self.current + (self.target - self.current) * self.coeff;
        // Land exactly on the target once we're extremely close, or once the step is
        // too small for an f32 to represent (otherwise we'd stall just short of it).
        // This also keeps values from decaying into "denormal" floats, which are tiny
        // numbers that are very slow on CPUs.
        if next == self.current || (self.target - next).abs() < 1e-6 {
            self.current = self.target;
        } else {
            self.current = next;
        }
        self.current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reaches_target() {
        let sr = 48_000.0;
        let mut s = Smoother::new(0.0, 10.0, sr);
        s.set_target(1.0);
        // After one time constant (10 ms) we should be ~63% there.
        for _ in 0..480 {
            s.tick();
        }
        assert!((s.current() - 0.632).abs() < 0.01, "got {}", s.current());
        // After plenty of time we should be exactly there.
        for _ in 0..48_000 {
            s.tick();
        }
        assert_eq!(s.current(), 1.0);
    }

    #[test]
    fn no_jump_on_target_change() {
        let mut s = Smoother::new(0.0, 5.0, 48_000.0);
        s.set_target(1.0);
        let mut prev = s.current();
        for _ in 0..10_000 {
            let v = s.tick();
            assert!(v - prev < 0.01, "step too large: {}", v - prev);
            prev = v;
        }
    }
}
