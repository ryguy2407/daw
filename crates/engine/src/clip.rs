//! MIDI clips: a loop of notes, timed in beats.
//!
//! Times in beats (not seconds) mean a clip follows the tempo: change the BPM and it
//! plays faster or slower, like any DAW.

use midly::{MidiMessage, Smf, Timing, TrackEventKind};

/// Shortest note kept, in beats (shorter ones are lengthened to this).
const MIN_NOTE: f64 = 1.0 / 64.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClipNote {
    /// Start, in beats from the start of the clip.
    pub start: f64,
    /// Length in beats.
    pub length: f64,
    pub note: u8,
    /// 0.0..=1.0
    pub velocity: f32,
}

impl ClipNote {
    pub fn end(&self) -> f64 {
        self.start + self.length
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MidiClip {
    pub name: String,
    /// Loop length in beats.
    pub length: f64,
    /// Sorted by start time; every note fits inside `0..length`.
    notes: Vec<ClipNote>,
}

impl MidiClip {
    /// Builds a clip, tidying the notes: sorted, notes starting outside the clip
    /// dropped, and notes cut off at the loop end (a note can't hang over the loop
    /// point, or it would overlap its own next repeat).
    pub fn new(name: impl Into<String>, length: f64, mut notes: Vec<ClipNote>) -> Self {
        let length = if length.is_finite() {
            length.max(MIN_NOTE)
        } else {
            4.0
        };
        notes.retain(|n| n.start.is_finite() && n.length.is_finite());
        notes.retain(|n| n.start >= 0.0 && n.start < length - MIN_NOTE / 2.0);
        for n in &mut notes {
            n.length = n.length.max(MIN_NOTE).min(length - n.start);
            n.note = n.note.min(127);
            n.velocity = n.velocity.clamp(0.0, 1.0);
        }
        notes.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.note.cmp(&b.note)));
        Self {
            name: name.into(),
            length,
            notes,
        }
    }

    pub fn notes(&self) -> &[ClipNote] {
        &self.notes
    }

    /// The same notes with a different loop length (notes past the end are dropped or
    /// shortened).
    pub fn with_length(&self, length: f64) -> Self {
        Self::new(self.name.clone(), length, self.notes.clone())
    }

    /// Read a standard MIDI file. All tracks and channels are merged. The clip's length
    /// is the notes' length rounded up to whole bars of `beats_per_bar`.
    pub fn from_midi_file(name: &str, bytes: &[u8], beats_per_bar: u32) -> Result<Self, String> {
        let smf = Smf::parse(bytes).map_err(|e| format!("not a valid MIDI file: {e}"))?;
        let Timing::Metrical(tpb) = smf.header.timing else {
            return Err("this MIDI file is timed in seconds (SMPTE), not beats".into());
        };
        let ticks_per_beat = tpb.as_int().max(1) as f64;

        // Notes are stored as separate "on" and "off" messages: pair them up. `open`
        // holds (start tick, velocity) for each key that's currently down.
        let mut notes = Vec::new();
        for track in &smf.tracks {
            let mut open: [Vec<(u64, f32)>; 128] = std::array::from_fn(|_| Vec::new());
            let mut tick = 0u64;
            for ev in track {
                tick += ev.delta.as_int() as u64;
                let TrackEventKind::Midi { message, .. } = ev.kind else {
                    continue;
                };
                match message {
                    MidiMessage::NoteOn { key, vel } if vel > 0 => {
                        open[key.as_int() as usize].push((tick, vel.as_int() as f32 / 127.0));
                    }
                    // Note-on with velocity 0 means note-off.
                    MidiMessage::NoteOn { key, .. } | MidiMessage::NoteOff { key, .. } => {
                        let k = key.as_int() as usize;
                        if !open[k].is_empty() {
                            let (start, velocity) = open[k].remove(0);
                            notes.push(ClipNote {
                                start: start as f64 / ticks_per_beat,
                                length: (tick - start) as f64 / ticks_per_beat,
                                note: k as u8,
                                velocity,
                            });
                        }
                    }
                    _ => {}
                }
            }
            // Notes never released: end them at the track's end.
            for (k, starts) in open.iter().enumerate() {
                for &(start, velocity) in starts {
                    notes.push(ClipNote {
                        start: start as f64 / ticks_per_beat,
                        length: (tick.saturating_sub(start)) as f64 / ticks_per_beat,
                        note: k as u8,
                        velocity,
                    });
                }
            }
        }
        if notes.is_empty() {
            return Err("the MIDI file has no notes".into());
        }
        let end = notes.iter().map(ClipNote::end).fold(0.0, f64::max);
        let bar = beats_per_bar.max(1) as f64;
        let length = ((end - 1e-6) / bar).ceil().max(1.0) * bar;
        Ok(Self::new(name, length, notes))
    }
}

/// A few ready-made 4-bar clips in A minor (Am F C G), for trying the session view
/// before recording anything. They fit together: launch them on different tracks.
pub fn examples() -> Vec<MidiClip> {
    let note = |start: f64, length: f64, note: u8, velocity: f32| ClipNote {
        start,
        length,
        note,
        velocity,
    };
    // Chord roots (MIDI note numbers; 45 = A below the bass clef's middle line).
    let roots = [45u8, 41, 48, 43];
    // Triads (root position-ish voicings around middle C) for Am, F, C, G.
    let chords: [[u8; 3]; 4] = [[57, 60, 64], [57, 60, 65], [55, 60, 64], [55, 59, 62]];

    let mut bass = Vec::new();
    for (bar, &root) in roots.iter().enumerate() {
        let pattern = [0, 0, 12, 0, 0, 12, 0, 7];
        for (i, &step) in pattern.iter().enumerate() {
            let v = if i % 2 == 0 { 0.9 } else { 0.6 };
            bass.push(note(bar as f64 * 4.0 + i as f64 * 0.5, 0.4, root + step, v));
        }
    }

    let mut pads = Vec::new();
    for (bar, chord) in chords.iter().enumerate() {
        for &n in chord {
            pads.push(note(bar as f64 * 4.0, 3.9, n, 0.7));
        }
    }

    let mut arp = Vec::new();
    for (bar, chord) in chords.iter().enumerate() {
        let tones = [chord[0], chord[1], chord[2], chord[0] + 12];
        let order = [0, 1, 2, 3, 2, 1, 0, 1, 2, 3, 2, 1, 0, 1, 2, 3];
        for (i, &o) in order.iter().enumerate() {
            let v = if i % 4 == 0 { 0.85 } else { 0.6 };
            arp.push(note(
                bar as f64 * 4.0 + i as f64 * 0.25,
                0.2,
                tones[o] + 12,
                v,
            ));
        }
    }

    // (start beat, length, note): a simple tune over the chords.
    let tune = [
        (0.0, 1.5, 76),
        (1.5, 0.5, 74),
        (2.0, 1.0, 72),
        (3.0, 1.0, 71),
        (4.0, 2.0, 69),
        (6.0, 1.0, 72),
        (7.0, 1.0, 77),
        (8.0, 1.5, 79),
        (9.5, 0.5, 77),
        (10.0, 1.0, 76),
        (11.0, 1.0, 72),
        (12.0, 2.0, 74),
        (14.0, 1.0, 71),
        (15.0, 1.0, 67),
    ];
    let melody = tune
        .iter()
        .map(|&(s, l, n)| note(s, l * 0.95, n, 0.8))
        .collect();

    vec![
        MidiClip::new("Bass", 16.0, bass),
        MidiClip::new("Chords", 16.0, pads),
        MidiClip::new("Arpeggio", 16.0, arp),
        MidiClip::new("Melody", 16.0, melody),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use midly::num::{u4, u7, u15, u28};
    use midly::{Format, Header, TrackEvent};

    #[test]
    fn notes_are_tidied() {
        let n = |start, length, note| ClipNote {
            start,
            length,
            note,
            velocity: 2.0,
        };
        let clip = MidiClip::new(
            "x",
            4.0,
            vec![
                n(3.0, 2.0, 60),
                n(0.0, 1.0, 62),
                n(4.0, 1.0, 64),
                n(1.0, 0.0, 65),
            ],
        );
        let notes = clip.notes();
        assert_eq!(
            notes.len(),
            3,
            "the note starting at the loop end is dropped"
        );
        assert_eq!(notes[0].note, 62, "sorted");
        assert_eq!(notes[1].length, MIN_NOTE, "zero-length note lengthened");
        assert_eq!(notes[2].end(), 4.0, "cut off at the loop end");
        assert!(notes.iter().all(|n| n.velocity == 1.0));
        assert_eq!(clip.with_length(2.0).notes().len(), 2);
    }

    #[test]
    fn reads_a_midi_file_in_beats() {
        // 96 ticks per beat; a note at beat 0 for 1 beat and one at beat 4.5 for half
        // a beat (the second ended by a velocity-0 note-on).
        let ev = |delta: u32, message| TrackEvent {
            delta: u28::new(delta),
            kind: TrackEventKind::Midi {
                channel: u4::new(0),
                message,
            },
        };
        let (k, v) = (u7::new(60), u7::new(100));
        let track = vec![
            ev(0, MidiMessage::NoteOn { key: k, vel: v }),
            ev(96, MidiMessage::NoteOff { key: k, vel: v }),
            ev(
                336,
                MidiMessage::NoteOn {
                    key: u7::new(64),
                    vel: v,
                },
            ),
            ev(
                48,
                MidiMessage::NoteOn {
                    key: u7::new(64),
                    vel: u7::new(0),
                },
            ),
        ];
        let smf = Smf {
            header: Header::new(Format::SingleTrack, Timing::Metrical(u15::new(96))),
            tracks: vec![track],
        };
        let mut bytes = Vec::new();
        smf.write_std(&mut bytes).unwrap();
        let clip = MidiClip::from_midi_file("t", &bytes, 4).unwrap();
        assert_eq!(clip.length, 8.0, "4.5 + 0.5 beats rounds up to 2 bars");
        assert_eq!(clip.notes().len(), 2);
        assert_eq!((clip.notes()[0].start, clip.notes()[0].length), (0.0, 1.0));
        assert_eq!((clip.notes()[1].start, clip.notes()[1].length), (4.5, 0.5));
        assert!(MidiClip::from_midi_file("t", b"nope", 4).is_err());
    }

    #[test]
    fn examples_fit_their_length() {
        for clip in examples() {
            assert_eq!(clip.length, 16.0);
            assert!(!clip.notes().is_empty());
            assert!(
                clip.notes().iter().all(|n| n.end() <= 16.0),
                "{}",
                clip.name
            );
        }
    }
}
