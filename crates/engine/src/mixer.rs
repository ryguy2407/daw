//! The mixer: each track's volume, pan, mute and solo, plus the master channel.
//!
//! Tracks are mixed in stereo. A [`Strip`] turns its settings into two gains, one per
//! side, that glide to new values (so moving a fader or pan knob never clicks).

use dsp::Smoother;

/// How quickly volume, pan, mute and solo changes take effect (ms).
const SMOOTH_MS: f32 = 5.0;

/// Left and right gains for a pan position (-1 = hard left, 0 = centre, 1 = hard
/// right), using the *equal-power* pan law.
///
/// Turning one side down linearly while turning the other up would make a sound
/// quieter in the middle (two half-loud speakers sound quieter than one full one).
/// Following a quarter circle (cos/sin) keeps the total *power* the same at every
/// position instead. It's scaled so the centre is exactly 1 on both sides (so
/// existing mixes don't change level); hard left is then +3 dB on the left only.
pub fn pan_gains(pan: f32) -> (f32, f32) {
    if pan == 0.0 {
        return (1.0, 1.0); // exactly, rather than 0.99999994
    }
    let angle = (pan.clamp(-1.0, 1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
    let s = std::f32::consts::SQRT_2;
    (angle.cos() * s, angle.sin() * s)
}

/// One mixer channel's settings and the smoothed gains they give.
#[derive(Debug, Clone)]
pub struct Strip {
    /// Linear gain (1.0 = unchanged).
    pub volume: f32,
    /// -1..=1, see [`pan_gains`].
    pub pan: f32,
    pub muted: bool,
    pub solo: bool,
    left: Smoother,
    right: Smoother,
}

impl Strip {
    pub fn new(sample_rate: f32) -> Self {
        Self {
            volume: 1.0,
            pan: 0.0,
            muted: false,
            solo: false,
            left: Smoother::new(1.0, SMOOTH_MS, sample_rate),
            right: Smoother::new(1.0, SMOOTH_MS, sample_rate),
        }
    }

    /// The gains the settings ask for. `any_solo`: some track is soloed, so this one
    /// is silent unless it is too.
    fn target(&self, any_solo: bool) -> (f32, f32) {
        if self.muted || (any_solo && !self.solo) {
            return (0.0, 0.0);
        }
        let (l, r) = pan_gains(self.pan);
        (l * self.volume, r * self.volume)
    }

    /// Start gliding to the current settings.
    pub fn update(&mut self, any_solo: bool) {
        let (l, r) = self.target(any_solo);
        self.left.set_target(l);
        self.right.set_target(r);
    }

    /// Jump straight to the current settings (before playback starts).
    pub fn snap(&mut self, any_solo: bool) {
        let (l, r) = self.target(any_solo);
        self.left.snap(l);
        self.right.snap(r);
    }

    /// Next sample's (left, right) gains.
    #[inline]
    pub fn tick(&mut self) -> (f32, f32) {
        (self.left.tick(), self.right.tick())
    }

    /// Silent, and staying that way (nothing to mix in).
    pub fn is_silent(&self) -> bool {
        self.left.current() == 0.0
            && self.right.current() == 0.0
            && self.target(false) == (0.0, 0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centre_is_unity_and_power_stays_the_same() {
        let (l, r) = pan_gains(0.0);
        assert!((l - 1.0).abs() < 1e-6 && (r - 1.0).abs() < 1e-6);
        for p in [-1.0, -0.5, 0.0, 0.3, 1.0] {
            let (l, r) = pan_gains(p);
            assert!((l * l + r * r - 2.0).abs() < 1e-5, "power at {p}");
        }
        let (l, r) = pan_gains(-1.0);
        assert!(r.abs() < 1e-6 && (l - std::f32::consts::SQRT_2).abs() < 1e-6);
    }

    #[test]
    fn solo_silences_the_others_and_mute_wins() {
        let mut a = Strip::new(48_000.0);
        a.solo = true;
        a.snap(true);
        assert_eq!(a.tick(), (1.0, 1.0));
        let mut b = Strip::new(48_000.0);
        b.snap(true);
        assert_eq!(b.tick(), (0.0, 0.0));
        a.muted = true;
        a.snap(true);
        assert_eq!(a.tick(), (0.0, 0.0));
    }

    #[test]
    fn changes_glide_instead_of_jumping() {
        let mut s = Strip::new(48_000.0);
        s.snap(false);
        s.pan = 1.0;
        s.update(false);
        let (l, _) = s.tick();
        assert!(l > 0.99, "first sample barely moves: {l}");
        for _ in 0..48_000 {
            s.tick();
        }
        let (l, r) = s.tick();
        assert!(l < 1e-5 && (r - std::f32::consts::SQRT_2).abs() < 1e-4);
    }
}
