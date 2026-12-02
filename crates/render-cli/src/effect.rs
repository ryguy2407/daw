//! `render effect <id>`: play something through an effect on a track (the demo pattern
//! on the subtractive synth, or `--input` audio), and write the result next to the
//! same thing without the effect, so they can be compared.

use std::path::{Path, PathBuf};
use std::time::Instant;

use effects::{EFFECTS, EffectInfo};
use engine::{Command, Host, HostShared, apply_effect_preset};

use crate::song::{Event, Song};

pub struct Source<'a> {
    pub song: &'a Song,
    /// Mono input audio (played on an audio track); empty = use the synth.
    pub input: &'a [f32],
    pub tail: f64,
    pub sample_rate: u32,
}

/// Render `id` with `preset` (a name, or "all" for each into the `out` directory).
/// Returns whether every check passed.
pub fn render(id: &str, preset: Option<&str>, src: &Source, out: &Path) -> Result<bool, String> {
    let info = effects::find(id).ok_or_else(|| {
        let ids: Vec<_> = EFFECTS.iter().map(|e| e.id).collect();
        format!("unknown effect '{id}'. Available: {}", ids.join(", "))
    })?;
    let all = preset.is_some_and(|p| p.eq_ignore_ascii_case("all"));
    let dry_path = if all {
        out.join("dry.wav")
    } else {
        with_suffix(out, "-dry")
    };
    // The same thing without the effect, for comparison.
    let dry = run(None, src)?;
    super::write_wav(&dry_path, &dry, 2, src.sample_rate)?;
    println!(
        "Wrote {} (without the effect, to compare)",
        dry_path.display()
    );

    if all {
        let mut ok = true;
        for p in info.presets {
            println!("\n=== {} / {} ===", info.name, p.name);
            ok &= render_one(
                info,
                Some(p.name),
                src,
                &dry,
                &out.join(format!("{}.wav", super::slug(p.name))),
            )?;
        }
        return Ok(ok);
    }
    render_one(info, preset, src, &dry, out)
}

fn render_one(
    info: &EffectInfo,
    preset: Option<&str>,
    src: &Source,
    dry: &[f32],
    out: &Path,
) -> Result<bool, String> {
    let preset = match preset {
        None => None,
        Some(name) => Some(
            info.presets
                .iter()
                .find(|p| {
                    p.name.eq_ignore_ascii_case(name) || super::slug(p.name) == super::slug(name)
                })
                .ok_or_else(|| {
                    let names: Vec<_> = info.presets.iter().map(|p| p.name).collect();
                    format!("unknown preset '{name}'. Available: {}", names.join(", "))
                })?,
        ),
    };
    let make = || {
        let mut fx = (info.create)(src.sample_rate as f32);
        if let Some(p) = preset {
            apply_effect_preset(fx.as_mut(), p);
        }
        fx
    };
    let wet = run(Some(make()), src)?;
    super::write_wav(out, &wet, 2, src.sample_rate)?;

    // CPU: the effect alone, on the dry sound, in the usual block size.
    let (mut l, mut r): (Vec<f32>, Vec<f32>) = dry.chunks(2).map(|f| (f[0], f[1])).unzip();
    let mut fx = make();
    let start = Instant::now();
    assert_no_alloc::assert_no_alloc(|| {
        for (l, r) in l.chunks_mut(super::BLOCK).zip(r.chunks_mut(super::BLOCK)) {
            fx.process(l, r);
        }
    });
    let elapsed = start.elapsed().as_secs_f64();
    let seconds = l.len() as f64 / src.sample_rate as f64;

    let rms = |x: &[f32]| (x.iter().map(|s| s * s).sum::<f32>() / x.len().max(1) as f32).sqrt();
    // Compared over the dry render's length (the wet one may ring on after it).
    let wet_part = &wet[..dry.len().min(wet.len())];
    let diff: Vec<f32> = wet_part.iter().zip(dry).map(|(w, d)| w - d).collect();
    let db = |v: f32| 20.0 * v.max(1e-9).log10();
    let wet_seconds = wet.len() as f64 / 2.0 / src.sample_rate as f64;
    println!(
        "Wrote {} ({wet_seconds:.1} s: rings on {:.1} s after the dry sound ends; preset: {})",
        out.display(),
        wet_seconds - seconds,
        preset.map_or("(defaults)", |p| p.name)
    );
    println!(
        "Level: {:+.1} dB against the dry sound; the change itself is {:.1} dB below it",
        db(rms(wet_part)) - db(rms(dry)),
        db(rms(dry)) - db(rms(&diff)),
    );
    println!(
        "CPU: {:.2} ms for {seconds:.1} s of stereo = {:.0}x real time ({:.3}% of one core){}",
        elapsed * 1000.0,
        seconds / elapsed.max(1e-9),
        100.0 * elapsed / seconds,
        if cfg!(debug_assertions) {
            " (debug build)"
        } else {
            ""
        }
    );
    super::check_file(out, true)
}

/// Play the source through the engine (with `effect` on its track, if any) and
/// return interleaved stereo.
fn run(effect: Option<Box<dyn engine::Effect>>, src: &Source) -> Result<Vec<f32>, String> {
    let sr = src.sample_rate as f32;
    let shared = HostShared::new();
    let mut host = Host::new(None, shared.clone(), sr);
    if src.input.is_empty() {
        let synth = instruments::find("subtractive").ok_or("no subtractive synth")?;
        host.set_instrument(0, Some((synth.create)(sr)));
        host.set_track_volume(0, 0.5);
    } else {
        // An audio track, hearing the input.
        shared.send(Command::SetTrackMonitor { track: 0, on: true });
    }
    let has_effect = effect.is_some();
    if let Some(fx) = effect {
        host.insert_effect(0, 0, fx)
            .map_err(|_| "couldn't add the effect")?;
    }
    host.snap_volumes();

    let rate = src.sample_rate as f64;
    let events: Vec<(usize, Event)> = src
        .song
        .events
        .iter()
        .map(|&(t, e)| ((t * rate).round() as usize, e))
        .collect();
    let length = if src.input.is_empty() {
        events.last().map_or(0, |e| e.0)
    } else {
        src.input.len()
    };
    // At least `tail` after the end; with an effect, carry on (up to 30 s more) until
    // it has rung out: a whole second below -80 dB.
    let at_least = length + (src.tail * rate) as usize;
    let most = at_least
        + if has_effect {
            30 * src.sample_rate as usize
        } else {
            0
        };
    let ring_out = src.sample_rate as usize;
    let mut input = src.input.to_vec();
    if !input.is_empty() {
        input.resize(most, 0.0);
    }
    let mut audio = vec![0.0f32; 2 * most];
    let mut total = most;
    assert_no_alloc::assert_no_alloc(|| {
        let (mut pos, mut next) = (0, 0);
        let mut quiet_since = 0;
        while pos < total {
            while src.input.is_empty() && next < events.len() && events[next].0 <= pos {
                shared.send(match events[next].1 {
                    Event::NoteOn { note, velocity } => Command::NoteOn { note, velocity },
                    Event::NoteOff { note } => Command::NoteOff { note },
                    Event::Sustain(down) => Command::Sustain(down),
                });
                next += 1;
            }
            let until = match events.get(next) {
                Some(e) if src.input.is_empty() => e.0.min(total),
                _ => total,
            };
            let end = (pos + super::BLOCK).min(until).max(pos + 1).min(total);
            let block_in = if input.is_empty() {
                &[][..]
            } else {
                &input[pos..end]
            };
            let block = &mut audio[2 * pos..2 * end];
            host.process_with_input(block_in, block, 2);
            if block.iter().any(|s| s.abs() >= 1e-4) {
                quiet_since = end;
            }
            pos = end;
            if pos >= at_least && pos - quiet_since >= ring_out {
                total = pos;
            }
        }
    });
    audio.truncate(2 * total);
    Ok(audio)
}

/// "out/x.wav" + "-dry" -> "out/x-dry.wav".
fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    path.with_file_name(format!("{stem}{suffix}.wav"))
}
