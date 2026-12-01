use std::f32::consts::TAU;

/// Largest feedback phase shift in radians. Beyond ~1.5 the tone turns to noise.
const FEEDBACK_MAX: f32 = 1.5;

/// An FM "operator": a sine oscillator whose phase can be pushed around by another
/// signal, plus optional feedback (the operator modulating itself).
///
/// FM synthesis in one sentence: when one sine (the *modulator*) wobbles another's
/// phase (the *carrier*) at an audio rate, you don't hear vibrato any more, you hear new
/// overtones. How loud they are depends on the *modulation index* (how far the phase
/// is pushed, in radians); which ones appear depends on the ratio of the two
/// frequencies. Whole-number ratios give harmonic tones (strings, brass); others give
/// inharmonic, bell-like ones. (Technically this is "phase modulation", which is what
/// the Yamaha DX7 really did; it sounds the same and stays in tune.)
///
/// Feedback feeds the operator's own output back into its phase. A little turns the
/// sine progressively into a saw-like, buzzier wave.
#[derive(Debug, Clone)]
pub struct FmOperator {
    phase: f32,
    sample_rate: f32,
    /// Last two outputs. Averaging them for feedback stops the "hunting" oscillation
    /// that single-sample feedback produces (the DX7 trick).
    prev: [f32; 2],
}

impl FmOperator {
    pub fn new(sample_rate: f32) -> Self {
        Self {
            phase: 0.0,
            sample_rate,
            prev: [0.0; 2],
        }
    }

    pub fn set_sample_rate(&mut self, sr: f32) {
        self.sample_rate = sr;
    }

    /// Restart the waveform from phase 0 (start of a note) and clear the feedback.
    pub fn reset(&mut self) {
        self.phase = 0.0;
        self.prev = [0.0; 2];
    }

    /// Next sample (-1.0..=1.0). `phase_mod` is the modulator signal times the index,
    /// in radians; `feedback` is 0.0..=1.0.
    #[inline]
    pub fn tick(&mut self, freq: f32, phase_mod: f32, feedback: f32) -> f32 {
        let fb = feedback * FEEDBACK_MAX * 0.5 * (self.prev[0] + self.prev[1]);
        let out = (self.phase * TAU + phase_mod + fb).sin();
        self.prev = [out, self.prev[0]];
        self.phase = (self.phase + freq / self.sample_rate).fract();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Magnitude of the `freq` component in `x` (a single-bin Fourier transform).
    fn level_at(x: &[f32], freq: f32, sr: f32) -> f32 {
        let (mut re, mut im) = (0.0f64, 0.0f64);
        for (i, &s) in x.iter().enumerate() {
            let w = (TAU * freq * i as f32 / sr) as f64;
            re += s as f64 * w.cos();
            im += s as f64 * w.sin();
        }
        (2.0 * (re * re + im * im).sqrt() / x.len() as f64) as f32
    }

    fn render(ratio: f32, index: f32, feedback: f32) -> Vec<f32> {
        let sr = 48_000.0;
        let (mut car, mut m) = (FmOperator::new(sr), FmOperator::new(sr));
        (0..48_000)
            .map(|_| {
                let md = m.tick(200.0 * ratio, 0.0, feedback);
                car.tick(200.0, index * md, 0.0)
            })
            .collect()
    }

    #[test]
    fn no_modulation_is_a_pure_sine() {
        let x = render(1.0, 0.0, 0.0);
        assert!((level_at(&x, 200.0, 48_000.0) - 1.0).abs() < 0.01);
        assert!(level_at(&x, 400.0, 48_000.0) < 0.01);
    }

    #[test]
    fn modulation_adds_sidebands_at_the_ratio() {
        // Ratio 2 on a 200 Hz carrier: new partials at 200 ± 400·k Hz, i.e. 600, 1000…
        let x = render(2.0, 1.5, 0.0);
        assert!(level_at(&x, 600.0, 48_000.0) > 0.2);
        assert!(level_at(&x, 1000.0, 48_000.0) > 0.05);
        // Nothing at 400 Hz: odd harmonics only, like a clarinet.
        assert!(level_at(&x, 400.0, 48_000.0) < 0.01);
    }

    #[test]
    fn feedback_adds_harmonics_and_stays_bounded() {
        let sr = 48_000.0;
        let mut op = FmOperator::new(sr);
        let x: Vec<f32> = (0..48_000).map(|_| op.tick(200.0, 0.0, 1.0)).collect();
        assert!(
            level_at(&x, 400.0, sr) > 0.1,
            "feedback should add a 2nd harmonic"
        );
        assert!(x.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
    }
}
