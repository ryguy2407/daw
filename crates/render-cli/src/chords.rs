//! `render chords`: a Songwriter progression (preset, key, rhythm, voicing) played
//! on an instrument, plus the same clip as a MIDI file. `--preset all` renders
//! every preset progression into a directory.

use std::path::Path;

use songwriter::chords::{self, PRESETS, RHYTHMS, Rhythm};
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
    let mut notes = Vec::new();
    for r in 0..opts.repeats.max(1) {
        let offset = r as f64 * clip.length;
        notes.extend(clip.notes().iter().map(|n| Note {
            start: n.start + offset,
            length: n.length,
            note: n.note,
            velocity: n.velocity,
        }));
    }
    let midi = out.with_extension("mid");
    if let Some(dir) = midi.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(&midi, crate::song::pattern_to_midi(&notes, opts.tempo))
        .map_err(|e| format!("{}: {e}", midi.display()))?;
    println!("Wrote {}", midi.display());
    let song = Song::from_pattern(&notes, opts.tempo);
    let render = crate::RenderOptions {
        song: &song,
        input: &[],
        kit: None,
        tail: 3.0,
        sample_rate: opts.sample_rate,
        play: None,
    };
    crate::render_instrument(opts.instrument, opts.sound, &render, out)
}
