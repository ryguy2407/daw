//! `render chords`: a Songwriter progression (preset, key, rhythm, voicing) played
//! on an instrument, plus the same clip as a MIDI file. `--preset all` renders
//! every preset progression into a directory. `--bassline` and `--melody` add those
//! parts (each its own WAV) and a mix of everything.

use std::path::{Path, PathBuf};

use songwriter::bass::{self, BASS_STYLES, BassSettings, BassStyle};
use songwriter::chords::{self, PRESETS, RHYTHMS, Rhythm};
use songwriter::melody::{self, MELODY_STYLES, MelodySettings, MelodyStyle};
use songwriter::theory::{Inversion, KEY_NAMES, Key, SCALES, Scale, Voicing};

use crate::pattern::Note;
use crate::song::Song;

pub struct Options<'a> {
    pub preset: &'a str,
    pub key: &'a str,
    pub scale: Option<&'a str>,
    pub rhythm: &'a str,
    pub instrument: &'a str,
    pub sound: Option<&'a str>,
    pub center: u8,
    pub open: bool,
    pub bass: bool,
    pub repeats: u32,
    pub tempo: f64,
    pub sample_rate: u32,
    /// Also a bassline in this style (`<out>-bass.wav` and `<out>-mix.wav`).
    pub bassline: Option<&'a str>,
    pub movement: f32,
    pub take: u32,
    pub bass_instrument: &'a str,
    pub bass_sound: Option<&'a str>,
    /// Also a melody in this style (`<out>-melody.wav` and `<out>-mix.wav`).
    pub melody: Option<&'a str>,
    pub density: f32,
    pub leaps: f32,
    pub melody_center: u8,
    pub melody_instrument: &'a str,
    pub melody_sound: Option<&'a str>,
}

fn slug(s: &str) -> String {
    crate::slug(s)
}

fn find_scale(name: &str) -> Result<Scale, String> {
    SCALES
        .iter()
        .copied()
        .find(|s| slug(s.name()) == slug(name))
        .ok_or_else(|| {
            let names: Vec<_> = SCALES.iter().map(|s| s.name()).collect();
            format!("unknown scale '{name}'. Available: {}", names.join(", "))
        })
}

fn find_rhythm(name: &str) -> Result<Rhythm, String> {
    RHYTHMS
        .iter()
        .copied()
        .find(|r| slug(r.name()).contains(&slug(name)))
        .ok_or_else(|| {
            let names: Vec<_> = RHYTHMS.iter().map(|r| r.name()).collect();
            format!("unknown rhythm '{name}'. Available: {}", names.join(", "))
        })
}

fn find_bass_style(name: &str) -> Result<BassStyle, String> {
    BASS_STYLES
        .iter()
        .copied()
        .find(|b| slug(b.name()).contains(&slug(name)))
        .ok_or_else(|| {
            let names: Vec<_> = BASS_STYLES.iter().map(|b| b.name()).collect();
            format!(
                "unknown bass style '{name}'. Available: {}",
                names.join(", ")
            )
        })
}

fn find_melody_style(name: &str) -> Result<MelodyStyle, String> {
    MELODY_STYLES
        .iter()
        .copied()
        .find(|m| slug(m.name()).contains(&slug(name)))
        .ok_or_else(|| {
            let names: Vec<_> = MELODY_STYLES.iter().map(|m| m.name()).collect();
            format!(
                "unknown melody style '{name}'. Available: {}",
                names.join(", ")
            )
        })
}

/// "C4 E4 G4" for a clip's notes.
fn note_names(key: Key, clip: &engine::MidiClip) -> String {
    let names: Vec<_> = clip
        .notes()
        .iter()
        .map(|n| format!("{}{}", key.note_name(n.note % 12), n.note as i32 / 12 - 1))
        .collect();
    names.join(" ")
}

/// The clip's notes repeated `repeats` times.
fn repeated(clip: &engine::MidiClip, repeats: u32) -> Vec<Note> {
    let mut notes = Vec::new();
    for r in 0..repeats.max(1) {
        let offset = r as f64 * clip.length;
        notes.extend(clip.notes().iter().map(|n| Note {
            start: n.start + offset,
            length: n.length,
            note: n.note,
            velocity: n.velocity,
        }));
    }
    notes
}

/// Write `notes` as a .mid next to `out` and render them on an instrument.
fn render_part(
    notes: &[Note],
    instrument: &str,
    sound: Option<&str>,
    opts: &Options,
    out: &Path,
) -> Result<bool, String> {
    let midi = out.with_extension("mid");
    if let Some(dir) = midi.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(&midi, crate::song::pattern_to_midi(notes, opts.tempo))
        .map_err(|e| format!("{}: {e}", midi.display()))?;
    println!("Wrote {}", midi.display());
    let song = Song::from_pattern(notes, opts.tempo);
    let render = crate::RenderOptions {
        song: &song,
        input: &[],
        kit: None,
        tail: 3.0,
        sample_rate: opts.sample_rate,
        play: None,
    };
    crate::render_instrument(instrument, sound, &render, out)
}

/// Sum mono WAVs into `out` and check it.
fn mix(parts: &[PathBuf], out: &Path, sample_rate: u32) -> Result<bool, String> {
    let mut sum: Vec<f32> = Vec::new();
    for part in parts {
        let (x, _, _) = engine::wav::read(part)?;
        if sum.len() < x.len() {
            sum.resize(x.len(), 0.0);
        }
        for (s, v) in sum.iter_mut().zip(x) {
            *s += v;
        }
    }
    crate::write_wav(out, &sum, 1, sample_rate)?;
    println!("Wrote {} (all parts)", out.display());
    crate::check_file(out, true)
}

fn find_key(name: &str) -> Result<u8, String> {
    let name = name.trim();
    let wanted = match name {
        "C#" => "Db",
        "D#" => "Eb",
        "Gb" => "F#",
        "G#" => "Ab",
        "A#" => "Bb",
        other => other,
    };
    KEY_NAMES
        .iter()
        .position(|k| k.eq_ignore_ascii_case(wanted))
        .map(|p| p as u8)
        .ok_or_else(|| format!("unknown key '{name}'. Available: {}", KEY_NAMES.join(", ")))
}

pub fn render(opts: &Options, out: &Path) -> Result<bool, String> {
    if opts.preset.eq_ignore_ascii_case("all") {
        std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
        let mut ok = true;
        for p in PRESETS {
            println!("\n=== {} ({}) ===", p.name, p.style.name());
            let o = Options {
                preset: p.name,
                ..*opts
            };
            ok &= render_one(&o, &out.join(format!("{}.wav", slug(p.name))))?;
        }
        return Ok(ok);
    }
    render_one(opts, out)
}

fn render_one(opts: &Options, out: &Path) -> Result<bool, String> {
    let wanted = slug(opts.preset);
    let preset = PRESETS
        .iter()
        .find(|p| slug(p.name) == wanted)
        .or_else(|| PRESETS.iter().find(|p| slug(p.name).starts_with(&wanted)))
        .ok_or_else(|| {
            let names: Vec<_> = PRESETS.iter().map(|p| p.name).collect();
            format!(
                "unknown progression '{}'. Available: {}",
                opts.preset,
                names.join(", ")
            )
        })?;
    let scale = match opts.scale {
        Some(s) => find_scale(s)?,
        None => preset.scale,
    };
    let key = Key::new(find_key(opts.key)?, scale);
    let rhythm = find_rhythm(opts.rhythm)?;
    let voicing = Voicing {
        center: opts.center,
        open: opts.open,
        bass: opts.bass,
        inversion: Inversion::Auto,
    };
    let progression = preset.progression();
    let clip = chords::make_clip(key, &progression, &voicing, rhythm);
    let numerals: Vec<_> = progression.iter().map(|c| key.numeral(c.chord)).collect();
    println!(
        "{} in {}: {} ({}), {}",
        preset.name,
        key.name(),
        clip.name,
        numerals.join(" "),
        rhythm.name()
    );
    for (p, notes) in progression
        .iter()
        .zip(chords::voiced(key, &progression, &voicing))
    {
        let names: Vec<_> = notes
            .iter()
            .map(|&n| format!("{}{}", key.note_name(n % 12), n as i32 / 12 - 1))
            .collect();
        println!("  {:<8} {}", key.chord_name(p.chord), names.join(" "));
    }
    let notes = repeated(&clip, opts.repeats);
    let mut ok = render_part(&notes, opts.instrument, opts.sound, opts, out)?;
    let stem = out
        .file_stem()
        .map_or("chords".into(), |s| s.to_string_lossy().into_owned());
    let mut parts = vec![out.to_path_buf()];
    if let Some(style) = opts.bassline {
        let settings = BassSettings {
            style: find_bass_style(style)?,
            movement: opts.movement.clamp(0.0, 1.0),
            take: opts.take,
            ..BassSettings::default()
        };
        let line = bass::make_clip(key, &progression, &settings);
        println!(
            "{} ({}): {}",
            line.name,
            settings.style.name(),
            note_names(key, &line)
        );
        let bass_out = out.with_file_name(format!("{stem}-bass.wav"));
        ok &= render_part(
            &repeated(&line, opts.repeats),
            opts.bass_instrument,
            opts.bass_sound,
            opts,
            &bass_out,
        )?;
        parts.push(bass_out);
    }
    if let Some(style) = opts.melody {
        let settings = MelodySettings {
            style: find_melody_style(style)?,
            density: opts.density.clamp(0.0, 1.0),
            leaps: opts.leaps.clamp(0.0, 1.0),
            center: opts.melody_center,
            take: opts.take,
        };
        let tune = melody::make_clip(key, &progression, &settings);
        println!(
            "{} ({}): {}",
            tune.name,
            settings.style.name(),
            note_names(key, &tune)
        );
        let melody_out = out.with_file_name(format!("{stem}-melody.wav"));
        ok &= render_part(
            &repeated(&tune, opts.repeats),
            opts.melody_instrument,
            opts.melody_sound,
            opts,
            &melody_out,
        )?;
        parts.push(melody_out);
    }
    if parts.len() > 1 {
        ok &= mix(
            &parts,
            &out.with_file_name(format!("{stem}-mix.wav")),
            opts.sample_rate,
        )?;
    }
    Ok(ok)
}
