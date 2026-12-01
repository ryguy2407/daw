//! Saving and loading presets as JSON files. (File I/O: never call from the audio thread.)
//!
//! Example file:
//! ```json
//! {
//!   "format": 1,
//!   "instrument": "subtractive",
//!   "name": "Big Bass",
//!   "params": { "cutoff": 180.0, "resonance": 0.35 }
//! }
//! ```

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::ParamDef;

pub const FORMAT_VERSION: u32 = 1;

/// The on-disk shape of a preset. `#[derive(Serialize, Deserialize)]` makes serde
/// generate the JSON conversion code for us.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PresetFile {
    pub format: u32,
    /// Instrument id from the registry, e.g. "subtractive".
    pub instrument: String,
    pub name: String,
    /// Parameter key -> value. A `BTreeMap` keeps keys sorted, so saved files have a
    /// stable order and diff nicely in git.
    pub params: BTreeMap<String, f32>,
}

/// Result of turning a preset file into a full set of parameter values.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedValues {
    /// One value per parameter, in `ParamDef` order.
    pub values: Vec<f32>,
    /// Keys in the file the instrument doesn't have (renamed or removed params).
    pub unknown: Vec<String>,
}

impl PresetFile {
    /// Capture the current values of every parameter.
    pub fn from_values(instrument: &str, name: &str, defs: &[ParamDef], values: &[f32]) -> Self {
        Self {
            format: FORMAT_VERSION,
            instrument: instrument.to_string(),
            name: name.to_string(),
            params: defs
                .iter()
                .zip(values)
                .map(|(d, &v)| (d.key.to_string(), v))
                .collect(),
        }
    }

    /// Full set of values: defaults for anything missing, everything clamped to range.
    pub fn to_values(&self, defs: &[ParamDef]) -> LoadedValues {
        let values = defs
            .iter()
            .map(|d| match self.params.get(d.key) {
                Some(&v) if v.is_finite() => v.clamp(d.min, d.max),
                _ => d.default,
            })
            .collect();
        let unknown = self
            .params
            .keys()
            .filter(|k| !defs.iter().any(|d| d.key == k.as_str()))
            .cloned()
            .collect();
        LoadedValues { values, unknown }
    }

    pub fn to_json(&self) -> String {
        // Can't fail: only strings and numbers. Non-finite floats become null.
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        let p: Self = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if p.format > FORMAT_VERSION {
            return Err(format!(
                "made by a newer version (format {}, we read up to {FORMAT_VERSION})",
                p.format
            ));
        }
        Ok(p)
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::from_json(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::write(path, self.to_json() + "\n").map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// Make a preset name safe to use as a file name on every OS (Windows is strictest).
/// Returns None if nothing usable is left.
pub fn file_name_for(name: &str) -> Option<String> {
    let cleaned: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_matches('_').to_string();
    (!cleaned.is_empty()).then(|| format!("{cleaned}.json"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Curve, Unit};

    const DEFS: &[ParamDef] = &[
        ParamDef {
            key: "cutoff",
            name: "Cutoff",
            min: 20.0,
            max: 18_000.0,
            default: 2000.0,
            unit: Unit::Hz,
            curve: Curve::Log,
        },
        ParamDef {
            key: "res",
            name: "Res",
            min: 0.0,
            max: 1.0,
            default: 0.2,
            unit: Unit::Percent,
            curve: Curve::Linear,
        },
    ];

    #[test]
    fn round_trips_through_json() {
        let p = PresetFile::from_values("synth", "My Sound", DEFS, &[440.0, 0.5]);
        let back = PresetFile::from_json(&p.to_json()).unwrap();
        assert_eq!(p, back);
        assert_eq!(back.to_values(DEFS).values, vec![440.0, 0.5]);
    }

    #[test]
    fn missing_unknown_and_out_of_range_values() {
        let json = r#"{"format":1,"instrument":"synth","name":"x",
                       "params":{"cutoff":99999,"old_param":3}}"#;
        let loaded = PresetFile::from_json(json).unwrap().to_values(DEFS);
        assert_eq!(loaded.values, vec![18_000.0, 0.2]); // clamped; missing -> default
        assert_eq!(loaded.unknown, vec!["old_param".to_string()]);
    }

    #[test]
    fn rejects_garbage_and_newer_formats() {
        assert!(PresetFile::from_json("not json").is_err());
        assert!(
            PresetFile::from_json(r#"{"format":99,"instrument":"s","name":"n","params":{}}"#)
                .is_err()
        );
    }

    #[test]
    fn safe_file_names() {
        assert_eq!(file_name_for("Big Bass").as_deref(), Some("Big Bass.json"));
        assert_eq!(file_name_for("a/b:c?").as_deref(), Some("a_b_c.json"));
        assert_eq!(file_name_for("  ///  "), None);
    }

    #[test]
    fn saves_and_loads_a_file() {
        let dir = std::env::temp_dir().join(format!("daw-preset-test-{}", std::process::id()));
        let path = dir.join("sub").join("t.json");
        let p = PresetFile::from_values("synth", "T", DEFS, &[100.0, 0.9]);
        p.save(&path).unwrap();
        assert_eq!(PresetFile::load(&path).unwrap(), p);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
