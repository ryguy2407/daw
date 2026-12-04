//! Audio engine: everything that makes sound, with no UI code and no audio-device code.
//! The `Instrument` trait lives here so the engine can host any instrument without
//! knowing about specific ones.

pub mod arrangement;
pub mod audio_clip;
pub mod clip;
pub mod effect;
pub mod host;
pub mod input;
pub mod instrument;
pub mod mixer;
pub mod params;
pub mod preset_file;
pub mod record;
pub mod session;
pub mod tone;
pub mod transport;
pub mod wav;

pub use arrangement::{Lane, Placement};
pub use audio_clip::{AudioClip, AudioData};
pub use clip::{Clip, ClipNote, MidiClip};
pub use effect::{Effect, EffectChain, MAX_EFFECTS, apply_effect_preset};
pub use host::{
    Command, Garbage, Host, HostShared, MAX_CHANNELS, MAX_RETURNS, MAX_TRACKS, return_channel,
};
pub use input::InputSource;
pub use instrument::{
    Curve, Instrument, ParamDef, Preset, SongPosition, Unit, apply_preset, param_index,
    preset_values,
};
pub use params::{AtomicF32, AtomicF64};
pub use preset_file::PresetFile;
pub use record::{RecordEvent, RecordState};
pub use session::{ClipState, Launch, MAX_SCENES, Quantize};
pub use tone::{TestTone, ToneParams};
pub use transport::{Metronome, Transport};
