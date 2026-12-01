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
