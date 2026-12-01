//! Audio engine: everything that makes sound, with no UI code and no audio-device code.
//! The `Instrument` trait lives here so the engine can host any instrument without
//! knowing about specific ones. Clips and the mixer come later.

pub mod host;
pub mod input;
pub mod instrument;
pub mod params;
pub mod preset_file;
pub mod tone;
pub mod transport;
pub mod wav;

pub use host::{Command, Garbage, Host, HostShared, MAX_TRACKS};
pub use input::InputSource;
pub use instrument::{Curve, Instrument, ParamDef, Preset, Unit, apply_preset, param_index};
pub use params::{AtomicF32, AtomicF64};
pub use preset_file::PresetFile;
pub use tone::{TestTone, ToneParams};
pub use transport::{Metronome, Transport};
