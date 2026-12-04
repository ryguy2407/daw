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

impl ParamDef {
    /// Shorthand for writing parameter tables.
    pub const fn new(
        key: &'static str,
        name: &'static str,
        min: f32,
        max: f32,
        default: f32,
        unit: Unit,
        curve: Curve,
    ) -> Self {
        Self {
            key,
            name,
            min,
            max,
            default,
            unit,
            curve,
        }
    }

    /// Map a value to 0.0..=1.0 knob position, following the curve.
    pub fn to_normalized(&self, value: f32) -> f32 {
        let v = value.clamp(self.min, self.max);
        let n = match self.curve {
            Curve::Log if self.min > 0.0 => (v / self.min).ln() / (self.max / self.min).ln(),
            _ => (v - self.min) / (self.max - self.min),
        };
        if n.is_finite() {
            n.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// Map a 0.0..=1.0 knob position back to a value. Choices snap to whole steps.
    pub fn from_normalized(&self, n: f32) -> f32 {
        let n = n.clamp(0.0, 1.0);
        let v = match self.curve {
            Curve::Log if self.min > 0.0 => self.min * (self.max / self.min).powf(n),
            _ => self.min + n * (self.max - self.min),
        };
        if matches!(self.unit, Unit::Choice(_)) {
            v.round()
        } else {
            v
        }
    }

    /// Human-readable value, e.g. "1.20 kHz", "350 ms", "-6.0 dB", "Saw".
    pub fn format(&self, value: f32) -> String {
        match self.unit {
            Unit::Choice(labels) => {
                let i = (value.round().max(0.0) as usize).min(labels.len().saturating_sub(1));
                labels.get(i).copied().unwrap_or("?").to_string()
            }
            Unit::Hz if value >= 1000.0 => format!("{:.2} kHz", value / 1000.0),
            Unit::Hz => format!("{value:.0} Hz"),
            Unit::Ms if value >= 1000.0 => format!("{:.2} s", value / 1000.0),
            Unit::Ms => format!("{value:.0} ms"),
            Unit::Db if value <= -60.0 => "-inf dB".to_string(),
            Unit::Db => format!("{value:.1} dB"),
            Unit::Percent => format!("{:.0} %", value * 100.0),
            Unit::Cents => format!("{value:.1} ct"),
            Unit::None => format!("{value:.2}"),
        }
    }
}

/// A named set of parameter values. Parameters not listed keep their defaults.
#[derive(Debug, Clone, Copy)]
pub struct Preset {
    pub name: &'static str,
    pub values: &'static [(&'static str, f32)],
}

/// Where the song is, for instruments that play by themselves (a drummer).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SongPosition {
    /// Beat at the start of the next `process` call (negative during a count-in).
    pub beat: f64,
    /// How far one sample moves the beat.
    pub beats_per_sample: f64,
    /// The transport is running.
    pub playing: bool,
    /// The track has clips (in its session slots or on its arrangement timeline):
    /// an instrument that plays by itself leaves the track to them, so launching a
    /// clip plays it and stopping it means silence.
    pub has_clips: bool,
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
    /// Overwrite `out` with mono audio. `audio_in` is mono input audio (mic, or a WAV in
    /// the render CLI) for vocoders etc.: either empty (no input connected) or exactly
    /// `out.len()` samples. Most instruments ignore it.
    fn process(&mut self, audio_in: &[f32], out: &mut [f32]);
    /// Silence everything immediately (stop button, panic).
    fn reset(&mut self);
    /// Called before every `process` call while the instrument is on a track, for
    /// instruments that play in time with the song by themselves. Most ignore it.
    fn set_position(&mut self, _position: SongPosition) {}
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
    preset_values(params, preset, |i, v| inst.set_param(i, v))
}

/// Every parameter's value with a preset applied (defaults for those it doesn't
/// set), passed to `set(index, value)`. Returns the preset's unknown keys.
pub fn preset_values(
    params: &[ParamDef],
    preset: &Preset,
    mut set: impl FnMut(usize, f32),
) -> Vec<&'static str> {
    for (i, p) in params.iter().enumerate() {
        set(i, p.default);
    }
    let mut unknown = Vec::new();
    for &(key, value) in preset.values {
        match param_index(params, key) {
            Some(i) => set(i, value),
            None => unknown.push(key),
        }
    }
    unknown
}

#[cfg(test)]
mod tests {
    use super::*;

    const CUT: ParamDef = ParamDef {
        key: "c",
        name: "C",
        min: 20.0,
        max: 20_000.0,
        default: 1000.0,
        unit: Unit::Hz,
        curve: Curve::Log,
    };
    const WAVE: ParamDef = ParamDef {
        key: "w",
        name: "W",
        min: 0.0,
        max: 2.0,
        default: 0.0,
        unit: Unit::Choice(&["A", "B", "C"]),
        curve: Curve::Linear,
    };

    #[test]
    fn log_mapping_round_trips_and_is_geometric() {
        // 20 Hz..20 kHz is 3 decades, so the middle of the knob is 632 Hz (geometric mean).
        assert!((CUT.from_normalized(0.5) - 632.46).abs() < 0.1);
        for v in [20.0, 100.0, 1234.0, 20_000.0] {
            assert!((CUT.from_normalized(CUT.to_normalized(v)) - v).abs() / v < 1e-4);
        }
    }

    #[test]
    fn choices_snap_and_format() {
        assert_eq!(WAVE.from_normalized(0.4), 1.0);
        assert_eq!(WAVE.format(2.0), "C");
        assert_eq!(CUT.format(1500.0), "1.50 kHz");
    }
}
