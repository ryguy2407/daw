/// ADSR envelope: Attack, Decay, Sustain, Release.
///
/// Shapes a note's level over time. On note-on it rises to full over the *attack*
/// time, falls to the *sustain* level over the *decay* time and stays there while
/// the key is held. On note-off it fades to silence over the *release* time.
///
/// Attack follows an S-curve ("smoothstep"): it eases in and eases out, reaching full
/// level exactly at the attack time. A straight-line attack stops rising abruptly at
/// the top, and with short attacks that corner is an audible tick. Decay and release
/// are exponential curves, like real acoustic decays; their times are how long it
/// takes to drop by 60 dB (to 1/1000), i.e. to effectively silent.
///
/// Every stage starts from the *current* level, never jumping, so retriggering a
/// note that's still sounding doesn't click.
#[derive(Debug, Clone)]
pub struct Adsr {
    stage: Stage,
    level: f32,
    /// Attack progress 0..1, and the level the attack started from.
    attack_pos: f32,
    attack_from: f32,
    sample_rate: f32,
    attack_step: f32,
    decay_coeff: f32,
    sustain: f32,
    release_coeff: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Idle,
    Attack,
    Decay,
    Sustain,
    Release,
}

/// Below this (-80 dB) a releasing note is treated as finished.
const SILENT: f32 = 1e-4;

impl Adsr {
    pub fn new(sample_rate: f32) -> Self {
        let mut env = Self {
            stage: Stage::Idle,
            level: 0.0,
            attack_pos: 0.0,
            attack_from: 0.0,
            sample_rate,
            attack_step: 0.0,
            decay_coeff: 0.0,
            sustain: 1.0,
            release_coeff: 0.0,
        };
        env.set(5.0, 200.0, 0.7, 300.0);
        env
    }

    pub fn set_sample_rate(&mut self, sr: f32) {
        self.sample_rate = sr;
    }

    /// Times in milliseconds, sustain 0.0..=1.0.
    pub fn set(&mut self, attack_ms: f32, decay_ms: f32, sustain: f32, release_ms: f32) {
        let samples = |ms: f32| (ms * 0.001 * self.sample_rate).max(1.0);
        self.attack_step = 1.0 / samples(attack_ms);
        // Per-sample multiplier that shrinks the distance by 1000x over `ms`.
        let coeff = |ms: f32| (-(1000f32).ln() / samples(ms)).exp();
        self.decay_coeff = coeff(decay_ms);
        self.release_coeff = coeff(release_ms);
        self.sustain = sustain.clamp(0.0, 1.0);
    }

    pub fn note_on(&mut self) {
        self.stage = Stage::Attack;
        self.attack_pos = 0.0;
        self.attack_from = self.level;
    }

    pub fn note_off(&mut self) {
        if self.stage != Stage::Idle {
            self.stage = Stage::Release;
        }
    }

    pub fn reset(&mut self) {
        self.stage = Stage::Idle;
        self.level = 0.0;
    }

    pub fn stage(&self) -> Stage {
        self.stage
    }

    pub fn level(&self) -> f32 {
        self.level
    }

    pub fn is_active(&self) -> bool {
        self.stage != Stage::Idle
    }

    #[inline]
    pub fn tick(&mut self) -> f32 {
        match self.stage {
            Stage::Idle => {}
            Stage::Attack => {
                self.attack_pos += self.attack_step;
                let t = self.attack_pos.min(1.0);
                let curve = t * t * (3.0 - 2.0 * t); // smoothstep: 0 -> 1, flat at both ends
                self.level = self.attack_from + (1.0 - self.attack_from) * curve;
                if self.attack_pos >= 1.0 {
                    self.level = 1.0;
                    self.stage = Stage::Decay;
                }
            }
            Stage::Decay => {
                self.level = self.sustain + (self.level - self.sustain) * self.decay_coeff;
                if self.level - self.sustain < SILENT {
                    self.level = self.sustain;
                    self.stage = Stage::Sustain;
                }
            }
            Stage::Sustain => {
                // Follow sustain-knob changes smoothly rather than jumping.
                self.level = self.sustain + (self.level - self.sustain) * self.decay_coeff;
                if self.sustain < SILENT && self.level < SILENT {
                    self.level = 0.0;
                    self.stage = Stage::Idle;
                }
            }
            Stage::Release => {
                self.level *= self.release_coeff;
                if self.level < SILENT {
                    self.level = 0.0;
                    self.stage = Stage::Idle;
                }
            }
        }
        self.level
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;

    fn ms(n: f32) -> usize {
        (n * 0.001 * SR) as usize
    }

    #[test]
    fn attack_reaches_peak_on_time() {
        let mut env = Adsr::new(SR);
        env.set(10.0, 100.0, 0.5, 100.0);
        env.note_on();
        for _ in 0..ms(10.0) - 1 {
            env.tick();
        }
        assert!(env.level() > 0.99 && env.level() <= 1.0, "{}", env.level());
    }

    /// The attack must not stop rising abruptly: the last steps before the peak are
    /// tiny, which is what removes the tick at the end of short attacks.
    #[test]
    fn attack_eases_into_the_peak() {
        let mut env = Adsr::new(SR);
        env.set(10.0, 1000.0, 1.0, 100.0);
        env.note_on();
        let levels: Vec<f32> = (0..ms(10.0)).map(|_| env.tick()).collect();
        let n = levels.len();
        let mid_step = levels[n / 2] - levels[n / 2 - 1];
        let last_step = levels[n - 1] - levels[n - 2];
        assert!(
            last_step < mid_step / 50.0,
            "mid {mid_step}, last {last_step}"
        );
    }

    #[test]
    fn decays_to_sustain_and_releases_to_idle() {
        let mut env = Adsr::new(SR);
        env.set(1.0, 50.0, 0.5, 100.0);
        env.note_on();
        for _ in 0..ms(200.0) {
            env.tick();
        }
        assert_eq!(env.stage(), Stage::Sustain);
        assert!((env.level() - 0.5).abs() < 1e-3);

        env.note_off();
        // After the release time the level has dropped 60 dB (x1000).
        for _ in 0..ms(100.0) {
            env.tick();
        }
        assert!(env.level() < 0.5 / 900.0, "{}", env.level());
        for _ in 0..ms(100.0) {
            env.tick();
        }
        assert_eq!(env.stage(), Stage::Idle);
    }

    /// No step between samples may be bigger than a fast attack's steepest step (the
    /// S-curve is 1.5x steeper than a straight line at its middle): that's what
    /// guarantees no clicks, including retriggering mid-release.
    #[test]
    fn continuous_through_retrigger_and_release() {
        let mut env = Adsr::new(SR);
        env.set(2.0, 30.0, 0.6, 20.0);
        let max_step = 1.5 / ms(2.0) as f32 + 1e-6;
        let mut prev = 0.0;
        let mut check = |env: &mut Adsr, n: usize| {
            for _ in 0..n {
                let v = env.tick();
                assert!((v - prev).abs() <= max_step, "jump {prev} -> {v}");
                prev = v;
            }
        };
        env.note_on();
        check(&mut env, ms(50.0));
        env.note_off();
        check(&mut env, ms(5.0));
        env.note_on(); // retrigger while still releasing
        check(&mut env, ms(50.0));
        env.note_off();
        check(&mut env, ms(200.0));
        assert!(!env.is_active());
    }
}
