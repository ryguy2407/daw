//! Play notes from the computer keyboard, Ableton-style:
//!
//!  W E   T Y U   O        (black keys)
//! A S D F G H J K L       (white keys, A = C)
//! Z / X = octave down / up

use eframe::egui::Key;

/// Semitones above the current octave's C for a key, if it's a note key.
pub fn semitone(key: Key) -> Option<u8> {
    Some(match key {
        Key::A => 0,
        Key::W => 1,
        Key::S => 2,
        Key::E => 3,
        Key::D => 4,
        Key::F => 5,
        Key::T => 6,
        Key::G => 7,
        Key::Y => 8,
        Key::H => 9,
        Key::U => 10,
        Key::J => 11,
        Key::K => 12,
        Key::O => 13,
        Key::L => 14,
        _ => return None,
    })
}

/// "C3" style name for a MIDI note (middle C = 60 = C3, as in Ableton).
pub fn note_name(note: u8) -> String {
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    format!("{}{}", NAMES[note as usize % 12], note as i32 / 12 - 2)
}
