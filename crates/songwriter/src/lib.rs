//! Songwriting helpers for the app's Songwriter panel: music theory, and generators
//! that turn a key and a chord progression into MIDI clips (chords now; basslines
//! and melodies next). Pure logic: no sound, no UI, nothing real-time.

pub mod bass;
pub mod chords;
pub mod theory;
