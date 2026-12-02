//! Projects from the command line (named `set` so it doesn't clash with the `project`
//! crate):
//!
//! - `render demo-project --out dir`: write the `render session` demo (4 tracks of
//!   example clips, panned, with a reverb and a delay on the returns) as a real set,
//!   to open in the app.
//! - `render project song.dawset [--scene N] [--bars B] [--arrangement]`: export scenes
//!   of a set (or its Arrangement View timeline) to a WAV, exactly as the app's Export
//!   does, and run the usual checks.

use std::path::Path;
use std::time::Instant;

use project::{ClipData, Device, Placed, Project, Return, Slot, Track};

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
        let data = ClipData::Midi {
            name: clip.name.clone(),
            length: clip.length,
            notes: clip.notes().to_vec(),
        };
        // The timeline plays the scenes one after another (each clip once), then
        // the last chords again, cut off after 2 bars.
        let mut arrangement: Vec<Placed> = scenes
            .iter()
            .map(|&scene| Placed {
                start: scene as f64 * clip.length,
                length: clip.length,
                offset: 0.0,
                clip: data.clone(),
            })
            .collect();
        if clip.name == "Chords" {
            arrangement.push(Placed {
                start: 3.0 * clip.length,
                length: 8.0,
                offset: 0.0,
                clip: data.clone(),
            });
        }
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
                    clip: data.clone(),
                })
                .collect(),
            arrangement,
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
        "Wrote {} (4 tracks, scenes 1-3 and an arrangement of them, reverb on A, delay on B): open it in the app \
         (drop it on the window, or copy the Demo folder into Documents/DAW Projects)",
        path.display()
    );
    Ok(true)
}

/// Export scenes of a set (`scene` 1-based; None = every scene with clips, in order;
/// `bars` None = each scene's own length), or its timeline (`arrangement`).
pub fn export(
    file: &Path,
    scene: Option<usize>,
    bars: Option<u32>,
    arrangement: bool,
    sample_rate: u32,
    out: &Path,
) -> Result<bool, String> {
    let (p, mut warnings) = Project::load(file)?;
    if arrangement {
        let end = project::arrangement_end(&p);
        if end <= 0.0 {
            return Err(format!("{} has nothing on its timeline", file.display()));
        }
        let start = Instant::now();
        let r = project::render_arrangement(&p, sample_rate);
        warnings.extend(r.warnings.iter().cloned());
        let what = format!(
            "the arrangement, {:.0} bars",
            end / p.beats_per_bar.max(1) as f64
        );
        return finish(&p, &r, &warnings, &what, start, out);
    }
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
    warnings.extend(r.warnings.iter().cloned());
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
    finish(&p, &r, &warnings, &described.join(", "), start, out)
}

/// Write an export, describe it and check it.
fn finish(
    p: &Project,
    r: &project::render::Rendered,
    warnings: &[String],
    what: &str,
    start: Instant,
    out: &Path,
) -> Result<bool, String> {
    let elapsed = start.elapsed().as_secs_f64();
    for w in warnings {
        eprintln!("warning: {w}");
    }
    let sample_rate = r.sample_rate;
    super::write_wav(out, &r.audio, 2, sample_rate)?;
    let seconds = r.audio.len() as f64 / 2.0 / sample_rate as f64;
    println!(
        "Wrote {} ({seconds:.1} s at {} BPM: {what}, then {:.1} s ringing out)",
        out.display(),
        p.tempo,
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
