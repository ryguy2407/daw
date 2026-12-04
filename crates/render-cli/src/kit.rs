//! `render demo-kit`: a small sampled kit in SFZ format, made by recording the
//! modelled Drums. Not meant to sound better than the modelled kit: it exercises
//! the whole sample-kit path (SFZ reading with groups, #define, default_path,
//! velocity layers, round robins, hi-hat choke; 24-bit stereo WAVs at 44.1 kHz
//! played at 48 kHz) without downloading anything.

use std::fmt::Write as _;
use std::path::Path;

/// Recorded at a different rate from the usual 48 kHz, so playback resamples.
const RATE: u32 = 44_100;
const LAYERS: [(f32, u8, u8); 3] = [(0.35, 1, 59), (0.65, 60, 99), (1.0, 100, 127)];
const ROUND_ROBINS: u32 = 2;

/// One drum to record.
struct Piece {
    file: &'static str,
    note: u8,
    /// Longest it rings, in seconds.
    seconds: f32,
    /// Choke group, and the group that chokes it (closed hats end the open one).
    group: Option<u32>,
    off_by: Option<u32>,
}

const fn piece(
    file: &'static str,
    note: u8,
    seconds: f32,
    group: Option<u32>,
    off_by: Option<u32>,
) -> Piece {
    Piece {
        file,
        note,
        seconds,
        group,
        off_by,
    }
}

const PIECES: &[Piece] = &[
    piece("kick", 36, 1.5, None, None),
    piece("side_stick", 37, 0.6, None, None),
    piece("snare", 38, 1.2, None, None),
    piece("floor_tom", 41, 2.0, None, None),
    piece("mid_tom", 45, 2.0, None, None),
    piece("high_tom", 48, 2.0, None, None),
    piece("hat_closed", 42, 0.6, Some(1), None),
    piece("hat_pedal", 44, 0.6, Some(1), None),
    piece("hat_open", 46, 2.0, Some(2), Some(1)),
    piece("crash", 49, 4.0, None, None),
    piece("ride", 51, 4.0, None, None),
    piece("ride_bell", 53, 3.0, None, None),
];

pub fn write(out: &Path) -> Result<bool, String> {
    let samples_dir = out.join("samples");
    std::fs::create_dir_all(&samples_dir).map_err(|e| format!("{}: {e}", samples_dir.display()))?;
    let mut sfz = String::from(
        "// Demo Kit: the modelled Drums, sampled (made by `render demo-kit`).\n\
         /* Three velocity layers, two round robins, closed hat chokes the open one. */\n\
         <control> default_path=samples/\n\
         #define $VELTRACK 30\n\
         <global> amp_veltrack=$VELTRACK\n",
    );
    let mut files = 0;
    for &Piece {
        file: name,
        note,
        seconds,
        group,
        off_by,
    } in PIECES
    {
        // Every layer of a piece is normalised by the same amount, so the layers
        // keep their real level differences.
        let mut takes = Vec::new();
        for (layer, &(velocity, _, _)) in LAYERS.iter().enumerate() {
            for rr in 0..ROUND_ROBINS {
                takes.push((layer, rr, hit(note, velocity, seconds, rr)));
            }
        }
        let peak = takes
            .iter()
            .flat_map(|t| t.2.iter())
            .fold(0.0f32, |m, s| m.max(s.abs()));
        let scale = if peak > 0.0 { 0.9 / peak } else { 1.0 };
        let _ = write!(sfz, "\n<group> key={note}");
        if let Some(g) = group {
            let _ = write!(sfz, " group={g}");
        }
        if let Some(o) = off_by {
            let _ = write!(sfz, " off_by={o}");
        }
        let _ = writeln!(sfz, " seq_length={ROUND_ROBINS}");
        for (layer, rr, data) in takes {
            let file = format!("{name}_v{}_rr{}.wav", layer + 1, rr + 1);
            write_24bit_stereo(&samples_dir.join(&file), &data, scale)?;
            files += 1;
            let (_, lo, hi) = LAYERS[layer];
            let _ = writeln!(
                sfz,
                "<region> sample={file} lovel={lo} hivel={hi} seq_position={}",
                rr + 1
            );
        }
    }
    let path = out.join("Demo Kit.sfz");
    std::fs::write(&path, sfz).map_err(|e| format!("{}: {e}", path.display()))?;
    println!(
        "Wrote {} ({files} samples in {})",
        path.display(),
        samples_dir.display()
    );
    Ok(true)
}

/// One hit of the modelled kit, trimmed once it has rung out.
fn hit(note: u8, velocity: f32, seconds: f32, take: u32) -> Vec<f32> {
    let mut drums = (instruments::find("drums").expect("drums").create)(RATE as f32);
    // Different takes: run the random variation on a little first.
    for _ in 0..take {
        drums.note_on(note, 0.01);
        drums.reset();
    }
    drums.note_on(note, velocity);
    let mut out = vec![0.0; (seconds * RATE as f32) as usize];
    drums.process(&[], &mut out);
    // Trim the silent end (below -80 dB), with a 5 ms fade so it ends cleanly.
    let end = out
        .iter()
        .rposition(|s| s.abs() > 1e-4)
        .map_or(0, |i| i + 1)
        .max(RATE as usize / 100);
    out.truncate(end);
    let fade = (RATE as usize / 200).min(out.len());
    let n = out.len();
    for (i, s) in out[n - fade..].iter_mut().enumerate() {
        *s *= 1.0 - (i + 1) as f32 / fade as f32;
    }
    out
}

fn write_24bit_stereo(path: &Path, data: &[f32], scale: f32) -> Result<(), String> {
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: RATE,
        bits_per_sample: 24,
        sample_format: hound::SampleFormat::Int,
    };
    let err = |e: hound::Error| format!("{}: {e}", path.display());
    let mut w = hound::WavWriter::create(path, spec).map_err(err)?;
    let full = (1 << 23) as f32 - 1.0;
    for &s in data {
        let v = ((s * scale).clamp(-1.0, 1.0) * full).round() as i32;
        w.write_sample(v).map_err(err)?;
        w.write_sample(v).map_err(err)?;
    }
    w.finalize().map_err(err)
}
