//! Projects from the command line (named `set` so it doesn't clash with the `project`
//! crate):
//!
//! - `render demo-project --out dir`: write the `render session` demo (4 tracks of
//!   example clips, panned, with a reverb and a delay on the returns) as a real set,
//!   to open in the app.
//! - `render project song.dawset [--scene N] [--bars B]`: export scenes of a set to a
//!   WAV, exactly as the app's Export does, and run the usual checks.

use std::path::Path;
use std::time::Instant;

use project::{ClipData, Device, Project, Return, Slot, Track};

use crate::session::{RETURNS, TRACKS};

/// A device with one of its factory presets (by name).
fn device(
    id: &str,
    params: &'static [engine::ParamDef],
    presets: &[engine::Preset],
    preset: &str,
) -> Result<Device, String> {
    let p = presets
        .iter()
        .find(|p| p.name == preset)
        .ok_or_else(|| format!("{id} has no preset '{preset}'"))?;
    let mut values: Vec<f32> = params.iter().map(|d| d.default).collect();
    engine::preset_values(params, p, |i, v| values[i] = v);
    Ok(Device::new(id, params, &values, Some(preset)))
}

pub fn write_demo(out_dir: &Path) -> Result<bool, String> {
    let examples = engine::clip::examples();
    let mut tracks = Vec::new();
    for &(id, preset, clip, scenes, pan, sends) in &TRACKS {
        let info = instruments::find(id).ok_or_else(|| format!("no instrument {id}"))?;
        let params = (info.create)(48_000.0).params();
        let clip = examples
            .iter()
            .find(|c| c.name == clip)
            .ok_or_else(|| format!("no example clip {clip}"))?;
        tracks.push(Track {
            instrument: Some(device(id, params, info.presets, preset)?),
            volume_db: -6.0,
            pan,
            sends_db: sends
                .iter()
                .map(|&g| {
                    if g > 0.0 {
                        20.0 * g.log10()
                    } else {
                        project::render::MIN_DB
                    }
                })
                .collect(),
            clips: scenes
                .iter()
                .map(|&scene| Slot {
                    scene,
                    clip: ClipData::Midi {
                        name: clip.name.clone(),
                        length: clip.length,
                        notes: clip.notes().to_vec(),
                    },
                })
                .collect(),
            ..Track::default()
        });
    }
    let mut returns = Vec::new();
    for &(id, preset) in &RETURNS {
        let info = effects::find(id).ok_or_else(|| format!("no effect {id}"))?;
        let mut fx = device(id, info.params, info.presets, preset)?;
        fx.params.insert("mix".into(), 1.0); // fully wet on a return
        returns.push(Return {
            effects: vec![fx],
            ..Return::default()
        });
    }
    let mut p = Project {
        tracks,
        returns,
        ..Project::default()
    };
    let path = out_dir
        .join("Demo")
        .join(format!("Demo.{}", project::EXTENSION));
    p.save(&path)?;
    println!(
        "Wrote {} (4 tracks, scenes 1-3, reverb on A, delay on B): open it in the app \
         (drop it on the window, or copy the Demo folder into Documents/DAW Projects)",
        path.display()
    );
    Ok(true)
}

/// Export scenes of a set (`scene` 1-based; None = every scene with clips, in order;
/// `bars` None = each scene's own length).
pub fn export(
    file: &Path,
    scene: Option<usize>,
    bars: Option<u32>,
    sample_rate: u32,
    out: &Path,
) -> Result<bool, String> {
    let (p, mut warnings) = Project::load(file)?;
    let scenes = match scene {
        Some(s) if s >= 1 => vec![s - 1],
        Some(_) => return Err("scenes are numbered from 1".into()),
        None => project::used_scenes(&p),
    };
    if scenes.is_empty() {
        return Err(format!("{} has no clips to play", file.display()));
    }
    let plan: Vec<(usize, u32)> = scenes
        .iter()
        .map(|&s| (s, bars.unwrap_or_else(|| project::scene_bars(&p, s))))
        .collect();
    let start = Instant::now();
    let r = project::render(&p, &plan, sample_rate);
    let elapsed = start.elapsed().as_secs_f64();
    warnings.extend(r.warnings);
    for w in &warnings {
        eprintln!("warning: {w}");
    }
    super::write_wav(out, &r.audio, 2, sample_rate)?;
    let seconds = r.audio.len() as f64 / 2.0 / sample_rate as f64;
    let described: Vec<String> = plan
        .iter()
        .map(|(s, b)| {
            format!(
                "scene {} x {b} bar{}",
                s + 1,
                if *b == 1 { "" } else { "s" }
            )
        })
        .collect();
    println!(
        "Wrote {} ({seconds:.1} s at {} BPM: {}, then {:.1} s ringing out)",
        out.display(),
        p.tempo,
        described.join(", "),
        r.tail_seconds
    );
    println!(
        "CPU: {:.0} ms for {seconds:.1} s = {:.0}x real time{}",
        elapsed * 1000.0,
        seconds / elapsed.max(1e-9),
        if cfg!(debug_assertions) {
            " (debug build)"
        } else {
            ""
        }
    );
    super::check_file(out, true)
}
