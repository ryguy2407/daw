//! A short percussive "blip": the metronome's click.

use std::f32::consts::TAU;

/// A sine burst with a very fast fade-in and a quick exponential fade-out.
///
/// The 1 ms fade-in matters: starting a sine at full volume instantly is a hard step,
/// which sounds like a harsh tick rather than a "tock".
#[derive(Debug, Clone)]
pub struct Click {
    sample_rate: f32,
    phase: f32,
    freq: f32,
    level: f32,
    /// Samples since the trigger (u32::MAX = silent).
    age: u32,
    attack: u32,
    env: f32,
    /// Per-sample multiplier for the fade-out.
    decay: f32,
}

/// Fade-in time and the time to fade to -60 dB.
const ATTACK_SECS: f32 = 0.001;
const DECAY_SECS: f32 = 0.06;

impl Click {
    pub fn new(sample_rate: f32) -> Self {
        let mut c = Self {
            sample_rate,
            phase: 0.0,
            freq: 1_000.0,
            level: 0.0,
            age: u32::MAX,
            attack: 1,
            env: 0.0,
            decay: 0.0,
        };
        c.set_sample_rate(sample_rate);
        c
    }

    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        self.sample_rate = sample_rate;
        self.attack = ((ATTACK_SECS * sample_rate) as u32).max(1);
        // Reach 1/1000 (-60 dB) after DECAY_SECS.
        self.decay = (1e-3f32).powf(1.0 / (DECAY_SECS * sample_rate));
        self.age = u32::MAX;
    }

    /// Start a click now at `freq` Hz and `level` (peak, linear).
    pub fn trigger(&mut self, freq: f32, level: f32) {
        self.freq = freq;
        self.level = level;
        self.phase = 0.0;
        self.age = 0;
        self.env = 0.0;
    }

    #[inline]
    pub fn tick(&mut self) -> f32 {
        if self.age == u32::MAX {
            return 0.0;
        }
        if self.age < self.attack {
            self.env = (self.age + 1) as f32 / self.attack as f32;
        } else {
            self.env *= self.decay;
            if self.env < 1e-4 {
                self.age = u32::MAX;
                return 0.0;
            }
        }
        self.age = self.age.saturating_add(1).min(u32::MAX - 1);
        // Step the phase first so the very first sample isn't sin(0) = 0: the click is
        // heard from the exact sample it was triggered on.
        self.phase = (self.phase + self.freq / self.sample_rate).fract();
        (self.phase * TAU).sin() * self.env * self.level
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_is_short_and_bounded() {
        let mut c = Click::new(48_000.0);
        assert_eq!(c.tick(), 0.0, "silent until triggered");
        c.trigger(1_000.0, 0.5);
        let out: Vec<f32> = (0..48_000).map(|_| c.tick()).collect();
        let peak = out.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!(peak > 0.4 && peak <= 0.5, "peak {peak}");
        // Gone within 100 ms.
        assert!(out[(0.1 * 48_000.0) as usize..].iter().all(|&s| s == 0.0));
        // Starts smoothly: first sample is tiny, but not zero.
        assert!(out[0] != 0.0 && out[0].abs() < 0.01);
    }
}
