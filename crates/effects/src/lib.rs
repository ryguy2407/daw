//! Built-in effects and the registry that lists them.
//!
//! To add an effect: write `src/my_effect.rs` exposing a `pub const INFO`, then add
//! `mod my_effect;` and `my_effect::INFO` below. No UI or engine changes needed.

use engine::{Effect, ParamDef, Preset};

mod bitcrush;
mod distortion;
mod filter;

/// Everything the app and render CLI need to know to offer an effect.
pub struct EffectInfo {
    /// Stable id used on the command line and in project files.
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    /// Builds a new instance at the given sample rate. Call off the audio thread.
    pub create: fn(sample_rate: f32) -> Box<dyn Effect>,
    /// The same list the effect's `params()` returns (so the UI can show knobs
    /// without building one).
    pub params: &'static [ParamDef],
    pub presets: &'static [Preset],
}

/// The registry: every built-in effect.
pub static EFFECTS: &[EffectInfo] = &[filter::INFO, distortion::INFO, bitcrush::INFO];

pub fn find(id: &str) -> Option<&'static EffectInfo> {
    EFFECTS.iter().find(|e| e.id == id)
}

/// Decibels to a gain multiplier.
fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::apply_effect_preset;

    /// Every preset must only use real parameter keys, with values in range.
    #[test]
    fn presets_are_valid() {
        for info in EFFECTS {
            let mut fx = (info.create)(48_000.0);
            let params = fx.params();
            assert_eq!(params, info.params, "{}: params differ", info.id);
            assert!(!info.presets.is_empty(), "{} has no presets", info.id);
            for preset in info.presets {
                let unknown = apply_effect_preset(fx.as_mut(), preset);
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

    /// Every effect, with every preset, at any block size: finite output, no blow-ups,
    /// and silence in gives (near) silence out.
    #[test]
    fn effects_are_well_behaved() {
        for info in EFFECTS {
            for preset in info.presets {
                let mut fx = (info.create)(48_000.0);
                apply_effect_preset(fx.as_mut(), preset);
                let mut phase = 0.0f32;
                for block in [1usize, 7, 64, 512, 1024] {
                    let mut l: Vec<f32> = (0..block)
                        .map(|_| {
                            phase += 0.05;
                            phase.sin() * 0.8
                        })
                        .collect();
                    let mut r = l.clone();
                    fx.process(&mut l, &mut r);
                    for s in l.iter().chain(&r) {
                        assert!(
                            s.is_finite() && s.abs() < 8.0,
                            "{}/{}: {s}",
                            info.id,
                            preset.name
                        );
                    }
                }
                let mut quiet = 0.0f32;
                for _ in 0..200 {
                    let (mut l, mut r) = ([0.0f32; 480], [0.0f32; 480]);
                    fx.process(&mut l, &mut r);
                    quiet = l.iter().chain(&r).fold(0.0, |m, s| m.max(s.abs()));
                }
                assert!(
                    quiet < 1e-4,
                    "{}/{}: silence gives {quiet}",
                    info.id,
                    preset.name
                );
            }
        }
    }
}
