//! Reusable DSP building blocks: oscillators, envelopes, filters, smoothers.
//!
//! Everything here is real-time safe: no allocation, no locks, no I/O.

pub mod adsr;
pub mod blep;
pub mod click;
pub mod crush;
pub mod dc;
pub mod fm;
pub mod follower;
pub mod glide;
pub mod hit;
pub mod noise;
pub mod osc;
pub mod pitch;
pub mod resample;
pub mod resonator;
pub mod scale;
pub mod shaper;
pub mod smooth;
pub mod svf;

pub use adsr::Adsr;
pub use blep::{BlepOsc, Waveform};
pub use click::Click;
pub use crush::Bitcrusher;
pub use dc::DcBlocker;
pub use fm::FmOperator;
pub use follower::EnvFollower;
pub use glide::Glide;
pub use hit::{Decay, Mallet};
pub use noise::Noise;
pub use osc::SineOsc;
pub use pitch::PitchDetector;
pub use resample::StreamResampler;
pub use resonator::Resonator;
pub use scale::{Quantizer, Scale};
pub use shaper::{Shape, Shaper};
pub use smooth::Smoother;
pub use svf::{Svf, SvfCoeffs, SvfOut};

/// MIDI note number to frequency in Hz (A4 = note 69 = 440 Hz; 12 notes per octave).
#[inline]
pub fn midi_to_hz(note: f32) -> f32 {
    440.0 * 2f32.powf((note - 69.0) / 12.0)
}

/// Frequency in Hz to (fractional) MIDI note number: the inverse of [`midi_to_hz`].
#[inline]
pub fn hz_to_midi(hz: f32) -> f32 {
    69.0 + 12.0 * (hz / 440.0).log2()
}

#[cfg(test)]
mod tests {
    #[test]
    fn midi_to_hz_reference_notes() {
        assert!((super::midi_to_hz(69.0) - 440.0).abs() < 1e-3);
        assert!((super::midi_to_hz(60.0) - 261.626).abs() < 1e-2);
        assert!((super::midi_to_hz(57.0) - 220.0).abs() < 1e-3);
        assert!((super::hz_to_midi(super::midi_to_hz(52.3)) - 52.3).abs() < 1e-4);
    }
}
