/// Waveshaping distortion: every sample is bent through a curve that squashes loud
/// parts, which adds overtones (harmonics). Turning the signal up into the curve
/// ("drive") squashes it harder: warm at first, then fuzzy.
///
/// Squashing creates harmonics far above the original note, and any above half the
/// sample rate can't exist digitally: they fold back down as out-of-tune whistles
/// ("aliasing"). This uses *antiderivative anti-aliasing* (ADAA) to cut most of that
/// cheaply. Instead of the curve's value at each sample, it takes the curve's
/// *average* between this sample and the last, worked out from the curve's integral:
/// (F(x) - F(x_prev)) / (x - x_prev). Averaging smooths over the sharp corners that
/// cause aliasing. The cost is a half-sample delay, which nobody can hear.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// Smooth tanh curve: tube-like, warm.
    Soft,
    /// Flat-topped clipping: harsher, buzzier.
    Hard,
    /// Sine wavefolder: loud parts fold back down instead of flattening, giving
    /// metallic, vocal-ish tones that change a lot with drive.
    Fold,
    /// Lopsided tanh: squashes one side more than the other, adding even
    /// harmonics like an overdriven transistor fuzz. (Makes DC: block it after.)
    Fuzz,
}

/// How lopsided [`Shape::Fuzz`] is.
const FUZZ_BIAS: f64 = 0.4;

impl Shape {
    /// The curve.
    pub fn apply(self, x: f64) -> f64 {
        match self {
            Shape::Soft => x.tanh(),
            Shape::Hard => x.clamp(-1.0, 1.0),
            Shape::Fold => x.sin(),
            Shape::Fuzz => (x + FUZZ_BIAS).tanh() - FUZZ_BIAS.tanh(),
        }
    }

    /// The curve's integral (antiderivative), for ADAA.
    fn integral(self, x: f64) -> f64 {
        match self {
            Shape::Soft => ln_cosh(x),
            Shape::Hard if x.abs() <= 1.0 => 0.5 * x * x,
            Shape::Hard => x.abs() - 0.5,
            Shape::Fold => 1.0 - x.cos(),
            Shape::Fuzz => ln_cosh(x + FUZZ_BIAS) - FUZZ_BIAS.tanh() * x,
        }
    }
}

/// ln(cosh x), written so it doesn't overflow for large x.
fn ln_cosh(x: f64) -> f64 {
    let a = x.abs();
    a + (-2.0 * a).exp().ln_1p() - std::f64::consts::LN_2
}

/// A waveshaper with anti-aliasing (see [`Shape`]). One per channel.
#[derive(Debug, Clone)]
pub struct Shaper {
    prev: f64,
    prev_integral: f64,
    shape: Shape,
}

impl Default for Shaper {
    fn default() -> Self {
        Self::new()
    }
}

impl Shaper {
    pub fn new() -> Self {
        Self {
            prev: 0.0,
            prev_integral: 0.0,
            shape: Shape::Soft,
        }
    }

    pub fn reset(&mut self) {
        *self = Self {
            shape: self.shape,
            ..Self::new()
        };
        self.prev_integral = self.shape.integral(0.0);
    }

    #[inline]
    pub fn tick(&mut self, x: f32, shape: Shape) -> f32 {
        if shape != self.shape {
            self.shape = shape;
            self.prev_integral = shape.integral(self.prev);
        }
        // f64: the formula subtracts two nearly equal numbers, which loses too much
        // precision in f32.
        let x = x as f64;
        let integral = shape.integral(x);
        let dx = x - self.prev;
        let y = if dx.abs() < 1e-6 {
            // Too close to divide: the average is just the curve at the midpoint.
            shape.apply(0.5 * (x + self.prev))
        } else {
            (integral - self.prev_integral) / dx
        };
        self.prev = x;
        self.prev_integral = integral;
        y as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHAPES: [Shape; 4] = [Shape::Soft, Shape::Hard, Shape::Fold, Shape::Fuzz];

    #[test]
    fn integrals_match_the_curves() {
        // The slope of each integral is the curve itself.
        for shape in SHAPES {
            for x in [-3.0, -1.2, -0.5, 0.0, 0.3, 0.99, 2.5] {
                let h = 1e-5;
                let slope = (shape.integral(x + h) - shape.integral(x - h)) / (2.0 * h);
                assert!((slope - shape.apply(x)).abs() < 1e-5, "{shape:?} at {x}");
            }
        }
    }

    #[test]
    fn slow_signals_follow_the_curve() {
        for shape in SHAPES {
            let mut s = Shaper::new();
            let mut prev = 0.0f64;
            for i in 0..2000 {
                let x = (i as f64 * 0.003).sin() * 3.0;
                let y = s.tick(x as f32, shape) as f64;
                let want = shape.apply(0.5 * (x + prev));
                assert!((y - want).abs() < 1e-3, "{shape:?} {i}: {y} vs {want}");
                prev = x;
            }
        }
    }

    /// Strength of `freq` in `x` (a single-frequency DFT).
    fn level(x: &[f32], freq: f64, sr: f64) -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        for (n, &s) in x.iter().enumerate() {
            let ph = 2.0 * std::f64::consts::PI * freq * n as f64 / sr;
            re += s as f64 * ph.cos();
            im += s as f64 * ph.sin();
        }
        2.0 * (re * re + im * im).sqrt() / x.len() as f64
    }

    #[test]
    fn adaa_cuts_aliasing() {
        // A 7 kHz sine clipped hard: its 7th harmonic (49 kHz) can't exist at 48 kHz
        // and folds down to 1 kHz. ADAA should make that much quieter.
        let sr = 48_000.0;
        let x: Vec<f32> = (0..48_000)
            .map(|n| (8.0 * (2.0 * std::f64::consts::PI * 7000.0 * n as f64 / sr).sin()) as f32)
            .collect();
        let naive: Vec<f32> = x
            .iter()
            .map(|&s| Shape::Hard.apply(s as f64) as f32)
            .collect();
        let mut sh = Shaper::new();
        let adaa: Vec<f32> = x.iter().map(|&s| sh.tick(s, Shape::Hard)).collect();
        let db = |v: f64| 20.0 * v.max(1e-12).log10();
        let (alias_naive, alias_adaa) =
            (db(level(&naive, 1000.0, sr)), db(level(&adaa, 1000.0, sr)));
        assert!(
            alias_adaa < alias_naive - 10.0,
            "alias at 1 kHz: naive {alias_naive:.1} dB, ADAA {alias_adaa:.1} dB"
        );
        // ...while the note itself stays about as loud.
        let (f_naive, f_adaa) = (db(level(&naive, 7000.0, sr)), db(level(&adaa, 7000.0, sr)));
        assert!((f_naive - f_adaa).abs() < 3.0, "{f_naive} vs {f_adaa}");
    }

    #[test]
    fn switching_shape_stays_finite_and_bounded() {
        let mut s = Shaper::new();
        for i in 0..10_000 {
            let shape = SHAPES[(i / 100) % 4];
            let y = s.tick(((i as f32) * 0.37).sin() * 20.0, shape);
            assert!(y.is_finite() && y.abs() <= 1.5, "{y}");
        }
    }
}
