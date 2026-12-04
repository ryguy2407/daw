//! Built-in test patterns, so instruments can be rendered without a MIDI file.

#[derive(Debug, Clone, Copy)]
pub struct Note {
    /// Start time in beats.
    pub start: f64,
    /// Length in beats.
    pub length: f64,
    pub note: u8,
    pub velocity: f32,
}

/// A demo covering the usual problem areas: a scale (pitch range, alternating loud and
/// soft notes to show velocity), chords (polyphony), a fast run with overlapping notes
/// (more than 8 at once, so voices get stolen) and a long low note (sustain and release).
pub fn demo(transpose: i32) -> Vec<Note> {
    let mut notes = Vec::new();
    let mut t = 0.0;
    let mut add = |start: f64, length: f64, note: i32, velocity: f32| {
        notes.push(Note {
            start,
            length,
            note: (note + transpose).clamp(0, 127) as u8,
            velocity,
        });
    };

    // Two octaves of C major from C3, in 8th notes.
    let scale: [i32; 7] = [0, 2, 4, 5, 7, 9, 11];
    for i in 0..15 {
        let note = 48 + 12 * (i / 7) as i32 + scale[i % 7];
        add(t, 0.45, note, if i % 2 == 0 { 0.9 } else { 0.5 });
        t += 0.5;
    }
    t += 1.0;

    // C, Am, F, G7: two beats each.
    for chord in [
        [48, 52, 55, 60],
        [45, 48, 52, 57],
        [41, 45, 48, 53],
        [43, 47, 50, 53],
    ] {
        for n in chord {
            add(t, 1.9, n, 0.7);
        }
        t += 2.0;
    }
    t += 1.0;

    // Fast run, each note held for a beat: up to 16 overlap, forcing voice stealing.
    for i in 0..16 {
        add(t, 1.0, 60 + 12 * (i / 7) as i32 + scale[i % 7], 0.75);
        t += 0.25;
    }
    t += 1.5;

    // Long low note.
    add(t, 4.0, 36, 0.8);
    notes
}

/// A demo beat for drum instruments (General MIDI drum notes), at 4/4:
/// 4 bars of a rock beat ending in a tom fill, 2 bars on the ride with snare ghost
/// notes and an open hi-hat, a bar of side-stick, then every drum on its own, soft
/// and then hard, so each can be judged.
pub fn drum_demo() -> Vec<Note> {
    const KICK: u8 = 36;
    const SIDE: u8 = 37;
    const SNARE: u8 = 38;
    const FLOOR: u8 = 41;
    const HAT: u8 = 42;
    const PEDAL: u8 = 44;
    const MID: u8 = 45;
    const OPEN: u8 = 46;
    const HIGH: u8 = 48;
    const CRASH: u8 = 49;
    const RIDE: u8 = 51;
    const BELL: u8 = 53;
    let mut notes = Vec::new();
    let mut add = |start: f64, note: u8, velocity: f32| {
        notes.push(Note {
            start,
            length: 0.25,
            note,
            velocity,
        });
    };

    // Bars 1-4: rock beat. Crash on the first downbeat.
    add(0.0, CRASH, 0.9);
    for bar in 0..4 {
        let t = bar as f64 * 4.0;
        let last = bar == 3;
        for e in 0..8 {
            if last && e >= 4 {
                break; // the fill takes the second half of bar 4
            }
            add(t + e as f64 * 0.5, HAT, if e % 2 == 0 { 0.8 } else { 0.5 });
        }
        add(t, KICK, 0.95);
        add(t + 2.0, KICK, 0.9);
        add(t + 2.5, KICK, 0.75);
        add(t + 1.0, SNARE, 0.9);
        if !last {
            add(t + 3.0, SNARE, 0.9);
        } else {
            // Fill: snare 16ths, then down the toms.
            for (i, (note, vel)) in [
                (SNARE, 0.7),
                (SNARE, 0.75),
                (SNARE, 0.8),
                (SNARE, 0.85),
                (HIGH, 0.85),
                (HIGH, 0.8),
                (MID, 0.85),
                (FLOOR, 0.95),
            ]
            .into_iter()
            .enumerate()
            {
                add(t + 2.0 + i as f64 * 0.25, note, vel);
            }
        }
    }

    // Bars 5-6: ride, snare ghost notes, an open hi-hat closed by the pedal.
    let t = 16.0;
    add(t, CRASH, 0.85);
    for bar in 0..2 {
        let t = t + bar as f64 * 4.0;
        for e in 0..8 {
            add(
                t + e as f64 * 0.5,
                RIDE,
                if e % 2 == 0 { 0.75 } else { 0.55 },
            );
        }
        add(t, KICK, 0.9);
        add(t + 2.5, KICK, 0.8);
        add(t + 1.0, SNARE, 0.9);
        add(t + 3.0, SNARE, 0.9);
        for ghost in [0.75, 1.75, 2.25, 3.75] {
            add(t + ghost, SNARE, 0.2);
        }
        add(t + 3.5, OPEN, 0.7);
    }
    add(24.0, PEDAL, 0.6);

    // Bar 7: side-stick on 2 and 4, soft 16th hats, bell on 1.
    let t = 24.0;
    for s in 0..16 {
        add(
            t + s as f64 * 0.25,
            HAT,
            if s % 4 == 0 { 0.6 } else { 0.35 },
        );
    }
    add(t, BELL, 0.8);
    add(t, KICK, 0.85);
    add(t + 2.5, KICK, 0.75);
    add(t + 1.0, SIDE, 0.8);
    add(t + 3.0, SIDE, 0.8);

    // Then each drum on its own: soft, then hard, a beat apart.
    let mut t = 30.0;
    for (note, gap) in [
        (KICK, 2.0),
        (SNARE, 2.0),
        (SIDE, 2.0),
        (HIGH, 2.0),
        (MID, 2.0),
        (FLOOR, 3.0),
        (HAT, 2.0),
        (PEDAL, 2.0),
        (OPEN, 3.0),
        (RIDE, 4.0),
        (BELL, 4.0),
        (CRASH, 6.0),
    ] {
        add(t, note, 0.35);
        add(t + 1.0, note, 1.0);
        t += 1.0 + gap;
    }
    notes
}
