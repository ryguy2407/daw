/// Slides a value to a new target in a straight line, arriving after a fixed time
/// (portamento: pitch sliding between notes). Unlike [`crate::Smoother`], which slows
/// down as it approaches and creeps in at the end, this arrives exactly on time, so a
/// slide between notes lands in tune.
#[derive(Debug, Clone)]
pub struct Glide {
    current: f32,
    target: f32,
    step: f32,
    time_samples: f32,
}

impl Glide {
    pub fn new(initial: f32) -> Self {
        Self {
            current: initial,
            target: initial,
            step: 0.0,
            time_samples: 0.0,
        }
    }

    /// How long each slide takes. 0 = jump straight to new targets.
    pub fn set_time(&mut self, time_ms: f32, sample_rate: f32) {
        self.time_samples = (time_ms * 0.001 * sample_rate).max(0.0);
    }

    /// Start sliding from wherever we are now to `target`.
    pub fn set_target(&mut self, target: f32) {
        self.target = target;
        if self.time_samples < 1.0 {
            self.current = target;
        }
        self.step = (target - self.current).abs() / self.time_samples.max(1.0);
    }

    /// Jump straight to a value.
    pub fn snap(&mut self, value: f32) {
        self.current = value;
        self.target = value;
    }

    pub fn current(&self) -> f32 {
        self.current
    }

    #[inline]
    pub fn tick(&mut self) -> f32 {
        let diff = self.target - self.current;
        if diff.abs() <= self.step {
            self.current = self.target;
        } else {
            self.current += self.step.copysign(diff);
        }
        self.current
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrives_exactly_on_time_in_a_straight_line() {
        let mut g = Glide::new(57.0);
        g.set_time(100.0, 48_000.0); // 4800 samples
        g.set_target(69.0);
        let halfway = (0..2400).map(|_| g.tick()).last().unwrap();
        assert!((halfway - 63.0).abs() < 0.01, "{halfway}");
        let end = (0..2400).map(|_| g.tick()).last().unwrap();
        assert_eq!(end, 69.0);
        assert_eq!(g.tick(), 69.0);
    }

    #[test]
    fn zero_time_jumps() {
        let mut g = Glide::new(0.0);
        g.set_time(0.0, 48_000.0);
        g.set_target(5.0);
        assert_eq!(g.tick(), 5.0);
    }

    #[test]
    fn retarget_mid_slide_continues_from_current_value() {
        let mut g = Glide::new(0.0);
        g.set_time(10.0, 1000.0); // 10 samples
        g.set_target(10.0);
        for _ in 0..5 {
            g.tick();
        }
        g.set_target(0.0); // back down, from 5, over 10 samples
        let first = g.tick();
        assert!((first - 4.5).abs() < 1e-5, "{first}");
    }
}
