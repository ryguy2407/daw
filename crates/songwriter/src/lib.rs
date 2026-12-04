//! Songwriting helpers for the app's Songwriter panel: music theory, and generators
//! that turn a key and a chord progression into MIDI clips (chords, basslines and
//! melodies). Pure logic: no sound, no UI, nothing real-time.

pub mod bass;
pub mod chords;
pub mod melody;
pub mod theory;
