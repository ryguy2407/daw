//! `render groove`: the beat generator played on the Drums kit, plus the same beat as
//! a MIDI file. `--grid` renders sparse/medium/dense × simple/medium/complex.

use std::path::Path;

use instruments::groove::{self, Bar, Groove, notes::*};

use crate::pattern::Note;
use crate::song::Song;

pub struct Options<'a> {
    pub groove: Groove,
    pub bars: u32,
    pub tempo: f64,
    pub preset: Option<&'a str>,
    pub sample_rate: u32,
}

/// Render one beat to `out` (and `out` with .mid), or with `grid` nine into the
/// `out` directory. Returns whether every check passed.
pub fn render(opts: &Options, grid: bool, out: &Path) -> Result<bool, String> {
    if !grid {
        return render_one(opts, out);
    }
    std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let mut ok = true;
    for (dn, density) in [("sparse", 0.15), ("medium", 0.5), ("dense", 0.9)] {
        for (cn, complexity) in [("simple", 0.1), ("medium", 0.5), ("complex", 0.9)] {
            let o = Options {
                groove: Groove {
                    density,
                    complexity,
                    ..opts.groove
                },
                ..*opts
            };
            println!("\n=== {dn} (density {density}) / {cn} (complexity {complexity}) ===");
            ok &= render_one(&o, &out.join(format!("{dn}-{cn}.wav")))?;
        }
    }
    Ok(ok)
}

fn render_one(opts: &Options, out: &Path) -> Result<bool, String> {
    // The instrument will generate bars on the audio thread: prove it never
    // allocates (in debug builds, `assert_no_alloc` aborts if it does).
    let mut bar = Bar::new();
    let mut hits = 0;
    assert_no_alloc::assert_no_alloc(|| {
        for b in 0..opts.bars {
            groove::generate(&opts.groove, b, &mut bar);
            hits += bar.hits().len();
        }
    });
    let notes = beat(&opts.groove, opts.bars);
    debug_assert_eq!(hits, notes.len());
    print_bars(&opts.groove, opts.bars);
    let midi = out.with_extension("mid");
    std::fs::write(&midi, crate::song::pattern_to_midi(&notes, opts.tempo))
        .map_err(|e| format!("{}: {e}", midi.display()))?;
    println!("Wrote {} ({} hits)", midi.display(), notes.len());
    let song = Song::from_pattern(&notes, opts.tempo);
    let render = crate::RenderOptions {
        song: &song,
        input: &[],
        kit: None,
        tail: 3.0,
        sample_rate: opts.sample_rate,
        play: None,
    };
    crate::render_instrument("drums", opts.preset, &render, out)
}

/// `bars` bars of the beat as notes.
fn beat(g: &Groove, bars: u32) -> Vec<Note> {
    let mut bar = Bar::new();
    let mut notes = Vec::new();
    for b in 0..bars {
        groove::generate(g, b, &mut bar);
        notes.extend(bar.hits().iter().map(|h| Note {
            start: b as f64 * groove::BEATS + h.beat,
            length: 0.25,
            note: h.note,
            velocity: h.velocity,
        }));
    }
    notes
}

/// Print the first bar and the first fill bar (if any) as drum notation: one row per
/// drum, one column per 16th; X = accent, x = normal, g = ghost, o = open hi-hat.
fn print_bars(g: &Groove, bars: u32) {
    let mut bar = Bar::new();
    let mut fill_shown = false;
    for b in 0..bars {
        groove::generate(g, b, &mut bar);
        let has_fill = bar
            .hits()
            .iter()
            .any(|h| [HIGH_TOM, MID_TOM, FLOOR_TOM].contains(&h.note));
        if b != 0 && !(has_fill && !fill_shown) {
            continue;
        }
        fill_shown |= has_fill;
        println!("  bar {}:     1 . + . 2 . + . 3 . + . 4 . + .", b + 1);
        for (label, drums) in [
            ("crash/ride", &[CRASH, RIDE][..]),
            ("hi-hat    ", &[CLOSED_HAT, OPEN_HAT][..]),
            ("snare     ", &[SNARE][..]),
            ("toms      ", &[HIGH_TOM, MID_TOM, FLOOR_TOM][..]),
            ("kick      ", &[KICK][..]),
        ] {
            let mut row = ['.'; 16];
            let mut any = false;
            for h in bar.hits().iter().filter(|h| drums.contains(&h.note)) {
                let step = ((h.beat / 0.25).round() as usize).min(15);
                any = true;
                row[step] = match h.note {
                    OPEN_HAT => 'o',
                    HIGH_TOM => 'h',
                    MID_TOM => 'm',
                    FLOOR_TOM => 'f',
                    RIDE => 'r',
                    _ if h.velocity < 0.3 => 'g',
                    _ if h.velocity >= 0.8 => 'X',
                    _ => 'x',
                };
            }
            if any {
                let cells: Vec<String> = row.iter().map(|c| c.to_string()).collect();
                println!("  {label} {}", cells.join(" "));
            }
        }
    }
}
