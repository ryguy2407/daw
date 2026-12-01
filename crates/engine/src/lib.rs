//! Audio engine: everything that makes sound, with no UI code and no audio-device code.
//! Right now that is just the test tone. Transport, clips and the mixer come later.

pub mod params;
pub mod tone;

pub use params::AtomicF32;
pub use tone::{TestTone, ToneParams};
