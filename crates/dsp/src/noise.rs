/// White noise: every frequency at equal strength, like "shhh". Used for breath, air,
/// and percussion. A tiny "xorshift" random generator: fast, no allocation, and the
/// same seed always gives the same noise, so renders are repeatable.
#[derive(Debug, Clone)]
pub struct Noise {
    state: u32,
}

impl Noise {
    pub fn new(seed: u32) -> Self {
        Self { state: seed.max(1) } // xorshift gets stuck at 0
    }

    /// Next sample, -1.0..1.0.
    #[inline]
    pub fn tick(&mut self) -> f32 {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 17;
        self.state ^= self.state << 5;
        (self.state >> 8) as f32 / (1u32 << 23) as f32 - 1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_range_centred_and_repeatable() {
        let mut n = Noise::new(42);
        let x: Vec<f32> = (0..100_000).map(|_| n.tick()).collect();
        assert!(x.iter().all(|s| (-1.0..1.0).contains(s)));
        let mean = x.iter().sum::<f32>() / x.len() as f32;
        assert!(mean.abs() < 0.01, "mean {mean}");
        let mut again = Noise::new(42);
        assert_eq!(again.tick(), x[0]);
    }
}
