//! The interface every instrument implements, plus parameter and preset descriptions.

/// How a parameter's value is shown and how a knob should map onto its range.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Unit {
    None,
    Hz,
    Ms,
    Db,
    /// Value is 0.0..=1.0, shown as 0–100 %.
    Percent,
    Cents,
    /// Value is an index into these labels (e.g. waveform: Saw, Square).
    Choice(&'static [&'static str]),
}

/// How a knob's travel maps to the value range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Curve {
    Linear,
    /// Equal knob travel = equal *ratio* (right for frequencies and times).
    Log,
}

/// Describes one parameter. The app builds knobs from these; presets refer to `key`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParamDef {
    /// Stable identifier used in preset files. Never rename once presets exist.
    pub key: &'static str,
    /// Label shown in the UI.
    pub name: &'static str,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    pub unit: Unit,
    pub curve: Curve,
}

/// A named set of parameter values. Parameters not listed keep their defaults.
#[derive(Debug, Clone, Copy)]
pub struct Preset {
    pub name: &'static str,
    pub values: &'static [(&'static str, f32)],
}

/// A sound source played by notes.
///
/// `Send` means a value can be moved to another thread. Instruments are created on
/// the UI thread and then handed to the audio thread, so they must be `Send`.
///
/// Everything except `new`-style construction runs on the audio thread and must
/// follow the real-time rules: no allocation, locks, I/O or printing.
pub trait Instrument: Send {
    fn name(&self) -> &str;
    /// Parameter `id`s used by `set_param` are indices into this slice.
    fn params(&self) -> &'static [ParamDef];
    fn set_sample_rate(&mut self, sr: f32);
    /// `velocity` is 0.0..=1.0.
    fn note_on(&mut self, note: u8, velocity: f32);
    fn note_off(&mut self, note: u8);
    /// `value` is in the parameter's own units (Hz, ms, ...), clamped to its range.
    fn set_param(&mut self, id: usize, value: f32);
    /// Overwrite `out` with mono audio. `audio_in` is live input for vocoders etc.;
    /// most instruments ignore it.
    fn process(&mut self, audio_in: &[f32], out: &mut [f32]);
    /// Silence everything immediately (stop button, panic).
    fn reset(&mut self);
    /// Most notes this instrument plays at once.
    fn max_voices(&self) -> usize;
    /// Notes currently sounding (for CPU reports and meters).
    fn active_voices(&self) -> usize;
}

/// Find a parameter's index by key.
pub fn param_index(params: &[ParamDef], key: &str) -> Option<usize> {
    params.iter().position(|p| p.key == key)
}

/// Set every parameter: defaults first, then the preset's values.
/// Returns any keys in the preset that the instrument doesn't have (likely typos).
pub fn apply_preset(inst: &mut dyn Instrument, preset: &Preset) -> Vec<&'static str> {
    let params = inst.params();
    for (i, p) in params.iter().enumerate() {
        inst.set_param(i, p.default);
    }
    let mut unknown = Vec::new();
    for &(key, value) in preset.values {
        match param_index(params, key) {
            Some(i) => inst.set_param(i, value),
            None => unknown.push(key),
        }
    }
    unknown
}
