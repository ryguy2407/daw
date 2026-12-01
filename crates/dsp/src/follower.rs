/// Envelope follower: tracks how loud a signal is right now.
///
/// It takes the size of each sample (ignoring sign) and smooths it, rising quickly
/// when the sound gets louder (*attack*) and falling more slowly when it gets quieter
/// (*release*). Vocoders use one per band to measure the voice; compressors and
/// meters use the same idea.
#[derive(Debug, Clone)]
pub struct EnvFollower {
    level: f32,
    attack: f32,
    release: f32,
}

impl EnvFollower {
    pub fn new(attack_ms: f32, release_ms: f32, sample_rate: f32) -> Self {
        let mut f = Self {
            level: 0.0,
            attack: 0.0,
            release: 0.0,
        };
        f.set(attack_ms, release_ms, sample_rate);
        f
    }

    /// Times are roughly how long it takes to get ~63 % of the way to a new level.
    pub fn set(&mut self, attack_ms: f32, release_ms: f32, sample_rate: f32) {
        let coeff = |ms: f32| 1.0 - (-1.0 / (ms * 0.001 * sample_rate).max(1.0)).exp();
        self.attack = coeff(attack_ms);
        self.release = coeff(release_ms);
    }

    pub fn reset(&mut self) {
        self.level = 0.0;
    }

    pub fn level(&self) -> f32 {
        self.level
    }

    #[inline]
    pub fn tick(&mut self, x: f32) -> f32 {
        let x = x.abs();
        let c = if x > self.level {
            self.attack
        } else {
            self.release
        };
        self.level += (x - self.level) * c;
        if self.level < 1e-9 {
            self.level = 0.0; // no denormals in silence
        }
        self.level
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SineOsc;

    #[test]
    fn follows_level_up_and_down() {
        let sr = 48_000.0;
        let (mut f, mut osc) = (EnvFollower::new(2.0, 50.0, sr), SineOsc::new(sr));
        for _ in 0..4800 {
            f.tick(0.8 * osc.tick(300.0));
        }
        // Fast attack + slow release sits between the average of |sine| (0.51 for a
        // 0.8 peak) and the peak itself.
        let held = f.level();
        assert!((0.51..0.8).contains(&held), "{held}");
        for _ in 0..ms(50.0) {
            f.tick(0.0);
        }
        let left = f.level() / held;
        assert!(
            (left - 0.37).abs() < 0.02,
            "one release time ≈ 37 % left, got {left}"
        );
        for _ in 0..48_000 {
            f.tick(0.0);
        }
        assert_eq!(f.level(), 0.0);
    }

    fn ms(n: f32) -> usize {
        (n * 48.0) as usize
    }
}
