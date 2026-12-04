//! Built-in instruments and the registry that lists them.
//!
//! To add an instrument: write `src/my_synth.rs` exposing a `pub const INFO`, then add
//! `mod my_synth;` and `my_synth::INFO` below. No UI or engine changes needed.

use std::sync::Arc;

use engine::{Instrument, Preset};

mod common;
mod drums;
mod epiano;
mod fm;
pub mod groove;
pub mod kit;
pub mod sfz;
mod subtractive;
mod vocoder;

/// Everything the app and render CLI need to know to offer an instrument.
pub struct InstrumentInfo {
    /// Stable id used on the command line and in project files.
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    /// Builds a new instance at the given sample rate. `Box<dyn Instrument>` is a
    /// heap-allocated value of *some* type implementing `Instrument`; callers don't
    /// need to know which. Call this off the audio thread (it allocates).
    pub create: fn(sample_rate: f32) -> Box<dyn Instrument>,
    pub presets: &'static [Preset],
    /// Needs audio input (mic, or `render --input`) to make sound, e.g. a vocoder.
    pub uses_input: bool,
    /// Plays drum sounds on the General MIDI drum notes (36 kick, 38 snare, 42 hi-hat
    /// ...) rather than pitched notes: demos play it a beat.
    pub drums: bool,
    /// For instruments that play by themselves (the Drummer): a clip of what they
    /// would play with these parameter values. The app shows a "Make clip" button.
    pub make_clip: Option<fn(values: &[f32]) -> engine::MidiClip>,
    /// Two parameters to play together on an X/Y pad (dragging moves both), shown
    /// first in the app with a few related knobs beside it.
    pub xy_pad: Option<XyPad>,
    /// Can play a sampled kit ([`kit::SampleKit`], loaded from an SFZ file): builds
    /// an instance that plays it (the app shows a Kit picker). Call off the audio
    /// thread.
    pub create_with_kit: Option<CreateWithKit>,
}

/// Builds an instrument playing a sampled kit (see [`InstrumentInfo::create_with_kit`]).
pub type CreateWithKit = fn(sample_rate: f32, kit: Arc<kit::SampleKit>) -> Box<dyn Instrument>;

/// An X/Y pad: two parameters as one square, like a performance control.
pub struct XyPad {
    /// Parameter keys: across (left to right) and up (bottom to top).
    pub x: &'static str,
    pub y: &'static str,
    /// What each end means, e.g. ("Sparse", "Dense").
    pub x_ends: (&'static str, &'static str),
    pub y_ends: (&'static str, &'static str),
    /// Keys of knobs shown beside the pad (the instrument's others go below).
    pub beside: &'static [&'static str],
}

impl InstrumentInfo {
    /// Plays by itself while the song plays (needs the transport running to sound).
    pub fn plays_itself(&self) -> bool {
        self.make_clip.is_some()
    }

    /// Can play sampled kits.
    pub fn uses_kits(&self) -> bool {
        self.create_with_kit.is_some()
    }

    /// A new instance, playing `kit` if it has one and the instrument can.
    pub fn build(
        &self,
        sample_rate: f32,
        kit: Option<&Arc<kit::SampleKit>>,
    ) -> Box<dyn Instrument> {
        match (self.create_with_kit, kit) {
            (Some(create), Some(kit)) => create(sample_rate, kit.clone()),
            _ => (self.create)(sample_rate),
        }
    }
}

/// The registry: every built-in instrument.
pub static INSTRUMENTS: &[InstrumentInfo] = &[
    subtractive::INFO,
    fm::INFO,
    vocoder::INFO,
    epiano::INFO,
    drums::INFO,
    drums::DRUMMER_INFO,
];

pub fn find(id: &str) -> Option<&'static InstrumentInfo> {
    INSTRUMENTS.iter().find(|i| i.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::apply_preset;

    /// Every preset of every instrument must only use real parameter keys and values
    /// inside each parameter's range.
    #[test]
    fn presets_are_valid() {
        for info in INSTRUMENTS {
            let mut inst = (info.create)(48_000.0);
            let params = inst.params();
            for preset in info.presets {
                let unknown = apply_preset(inst.as_mut(), preset);
                assert!(
                    unknown.is_empty(),
                    "{}/{}: unknown {unknown:?}",
                    info.id,
                    preset.name
                );
                for &(key, v) in preset.values {
                    let p = params.iter().find(|p| p.key == key).unwrap();
                    assert!(
                        (p.min..=p.max).contains(&v),
                        "{}/{}: {key}={v} outside {}..={}",
                        info.id,
                        preset.name,
                        p.min,
                        p.max
                    );
                }
            }
        }
    }

    /// An X/Y pad must name real parameters (and not the same one twice).
    #[test]
    fn xy_pads_name_real_params() {
        for info in INSTRUMENTS {
            let Some(pad) = &info.xy_pad else { continue };
            let inst = (info.create)(48_000.0);
            let params = inst.params();
            let mut keys = vec![pad.x, pad.y];
            keys.extend(pad.beside);
            for (i, key) in keys.iter().enumerate() {
                assert!(
                    params.iter().any(|p| p.key == *key),
                    "{}: no param {key}",
                    info.id
                );
                assert!(!keys[..i].contains(key), "{}: {key} twice", info.id);
            }
        }
    }

    #[test]
    fn ids_are_unique() {
        for (i, a) in INSTRUMENTS.iter().enumerate() {
            assert!(
                INSTRUMENTS[i + 1..].iter().all(|b| b.id != a.id),
                "duplicate {}",
                a.id
            );
        }
    }
}
