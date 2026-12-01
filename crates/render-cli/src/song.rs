//! What to play: a list of timed events, built from the demo pattern or a MIDI file.
//!
//! Times are in seconds, so tempo changes in MIDI files are already applied; the
//! renderer only has to convert seconds to sample positions.

use midly::num::{u4, u7, u15, u24, u28};
use midly::{Format, Header, MetaMessage, MidiMessage, Smf, Timing, TrackEvent, TrackEventKind};

use crate::pattern::Note;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    NoteOn { note: u8, velocity: f32 },
    NoteOff { note: u8 },
    Sustain(bool),
}

#[derive(Debug, Default)]
pub struct Song {
    /// (time in seconds, event), sorted by time. Events at the same time keep their order.
    pub events: Vec<(f64, Event)>,
    pub notes: usize,
    /// Things worth telling the user about, e.g. notes the file never releases.
    pub warnings: Vec<String>,
}

/// MIDI tempo is stored as microseconds per beat; 500 000 = 120 BPM, the default.
const DEFAULT_TEMPO_US: f64 = 500_000.0;
/// Resolution used when writing MIDI files (a common value; 480 ticks per beat).
const TICKS_PER_BEAT: u16 = 480;
/// MIDI controller 64 is the sustain pedal; values 64 and up mean "down".
const CC_SUSTAIN: u8 = 64;

impl Song {
    /// Events for a built-in pattern played at `tempo` BPM.
    pub fn from_pattern(notes: &[Note], tempo: f64) -> Self {
        let beat = 60.0 / tempo;
        let mut events = Vec::with_capacity(notes.len() * 2);
        for n in notes {
            events.push((
                n.start * beat,
                Event::NoteOn {
                    note: n.note,
                    velocity: n.velocity,
                },
            ));
            events.push(((n.start + n.length) * beat, Event::NoteOff { note: n.note }));
        }
        // At equal times, releases go first so a repeated note retriggers cleanly.
        events.sort_by(|a, b| {
            let off_first = |e: &Event| matches!(e, Event::NoteOn { .. });
            a.0.total_cmp(&b.0)
                .then(off_first(&a.1).cmp(&off_first(&b.1)))
        });
        Self {
            events,
            notes: notes.len(),
            warnings: Vec::new(),
        }
    }

    /// Parse a standard MIDI file (.mid). All tracks and channels are merged, since we
    /// play everything on one instrument. `transpose` is in semitones.
    pub fn from_midi(bytes: &[u8], transpose: i32) -> Result<Self, String> {
        let smf = Smf::parse(bytes).map_err(|e| format!("not a valid MIDI file: {e}"))?;

        // 1. Every event with its absolute position in ticks. MIDI stores the gap
        //    ("delta") since the previous event in the same track, so add them up.
        let mut timed: Vec<(u64, &TrackEventKind)> = Vec::new();
        let mut offset = 0u64;
        for track in &smf.tracks {
            let mut tick = offset;
            for ev in track {
                tick += ev.delta.as_int() as u64;
                timed.push((tick, &ev.kind));
            }
            // Format 2 files hold separate songs; play them one after another.
            if smf.header.format == Format::Sequential {
                offset = tick;
            }
        }
        // Stable sort: events at the same tick keep file order (track by track).
        timed.sort_by_key(|&(tick, _)| tick);

        // 2. Walk through in order, turning ticks into seconds. With "metrical" timing
        //    a tick is a fraction of a beat, so its length depends on the current tempo.
        let mut song = Self::default();
        let mut held = [0u32; 128];
        let mut pedal = false;
        let (mut tempo_us, mut last_tick, mut secs) = (DEFAULT_TEMPO_US, 0u64, 0.0f64);
        for (tick, kind) in timed {
            let tick_secs = match smf.header.timing {
                Timing::Metrical(tpb) => tempo_us / 1e6 / tpb.as_int().max(1) as f64,
                Timing::Timecode(fps, sub) => 1.0 / (fps.as_f32() as f64 * sub.max(1) as f64),
            };
            secs += (tick - last_tick) as f64 * tick_secs;
            last_tick = tick;

            let event = match *kind {
                TrackEventKind::Meta(MetaMessage::Tempo(us)) => {
                    tempo_us = (us.as_int() as f64).max(1.0);
                    continue;
                }
                TrackEventKind::Midi { message, .. } => match message {
                    MidiMessage::NoteOn { key, vel } if vel > 0 => Event::NoteOn {
                        note: shift(key.as_int(), transpose),
                        velocity: vel.as_int() as f32 / 127.0,
                    },
                    // A note-on with velocity 0 means note-off (very common in files).
                    MidiMessage::NoteOn { key, .. } | MidiMessage::NoteOff { key, .. } => {
                        Event::NoteOff {
                            note: shift(key.as_int(), transpose),
                        }
                    }
                    MidiMessage::Controller { controller, value }
                        if controller.as_int() == CC_SUSTAIN =>
                    {
                        Event::Sustain(value.as_int() >= 64)
                    }
                    _ => continue,
                },
                _ => continue,
            };
            match event {
                Event::NoteOn { note, .. } => {
                    song.notes += 1;
                    held[note as usize] += 1;
                }
                Event::NoteOff { note } => {
                    held[note as usize] = held[note as usize].saturating_sub(1)
                }
                Event::Sustain(down) => pedal = down,
            }
            song.events.push((secs, event));
        }

        // 3. Tidy up a file that ends with notes or the pedal still down, so the render
        //    finishes cleanly instead of failing the "ends silent" check.
        let stuck: Vec<u8> = (0..128u8).filter(|&n| held[n as usize] > 0).collect();
        if !stuck.is_empty() {
            song.warnings.push(format!(
                "{} note(s) never released in the file (MIDI notes {stuck:?}); releasing them at the end",
                stuck.len()
            ));
            for note in stuck {
                song.events.push((secs, Event::NoteOff { note }));
            }
        }
        if pedal {
            song.warnings
                .push("sustain pedal is still down at the end; lifting it".into());
            song.events.push((secs, Event::Sustain(false)));
        }
        if song.notes == 0 {
            return Err("the MIDI file has no notes".into());
        }
        Ok(song)
    }

    /// Time of the last event, in seconds.
    pub fn length(&self) -> f64 {
        self.events.last().map_or(0.0, |e| e.0)
    }
}

fn shift(note: u8, transpose: i32) -> u8 {
    (note as i32 + transpose).clamp(0, 127) as u8
}

/// Write notes as a single-track MIDI file, so the demo can be opened in other music
/// software (and so the MIDI reader can be tested against a real file).
pub fn pattern_to_midi(notes: &[Note], tempo: f64) -> Vec<u8> {
    let tpb = TICKS_PER_BEAT as f64;
    let ticks = |beats: f64| (beats * tpb).round() as u64;
    // (tick, is_on, note, velocity); offs sort first at equal ticks, as in `from_pattern`.
    let mut evs: Vec<(u64, bool, u8, u8)> = Vec::new();
    for n in notes {
        let vel = (n.velocity * 127.0).round().clamp(1.0, 127.0) as u8;
        evs.push((ticks(n.start), true, n.note, vel));
        evs.push((ticks(n.start + n.length), false, n.note, 0));
    }
    evs.sort_by_key(|&(t, on, _, _)| (t, on));

    let tempo_us = (60_000_000.0 / tempo).round() as u32;
    let mut track = vec![TrackEvent {
        delta: u28::new(0),
        kind: TrackEventKind::Meta(MetaMessage::Tempo(u24::new(tempo_us))),
    }];
    let mut last = 0;
    for (tick, on, note, vel) in evs {
        let (key, vel) = (u7::new(note), u7::new(vel));
        track.push(TrackEvent {
            delta: u28::new((tick - last) as u32),
            kind: TrackEventKind::Midi {
                channel: u4::new(0),
                message: if on {
                    MidiMessage::NoteOn { key, vel }
                } else {
                    MidiMessage::NoteOff { key, vel }
                },
            },
        });
        last = tick;
    }
    track.push(TrackEvent {
        delta: u28::new(0),
        kind: TrackEventKind::Meta(MetaMessage::EndOfTrack),
    });

    let mut smf = Smf::new(Header::new(
        Format::SingleTrack,
        Timing::Metrical(u15::new(TICKS_PER_BEAT)),
    ));
    smf.tracks.push(track);
    let mut bytes = Vec::new();
    smf.write_std(&mut bytes)
        .expect("writing to a Vec can't fail");
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pattern;

    fn ev(delta: u32, kind: TrackEventKind<'static>) -> TrackEvent<'static> {
        TrackEvent {
            delta: u28::new(delta),
            kind,
        }
    }
    fn midi(message: MidiMessage) -> TrackEventKind<'static> {
        TrackEventKind::Midi {
            channel: u4::new(0),
            message,
        }
    }
    fn on(key: u8, vel: u8) -> TrackEventKind<'static> {
        midi(MidiMessage::NoteOn {
            key: u7::new(key),
            vel: u7::new(vel),
        })
    }
    fn tempo(bpm: f64) -> TrackEventKind<'static> {
        TrackEventKind::Meta(MetaMessage::Tempo(u24::new((60e6 / bpm) as u32)))
    }
    fn file(tracks: Vec<Vec<TrackEvent<'static>>>) -> Vec<u8> {
        let mut smf = Smf::new(Header::new(
            Format::Parallel,
            Timing::Metrical(u15::new(100)),
        ));
        smf.tracks = tracks;
        let mut bytes = Vec::new();
        smf.write_std(&mut bytes).unwrap();
        bytes
    }
    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn demo_round_trips_through_a_midi_file() {
        let notes = pattern::demo(0);
        let direct = Song::from_pattern(&notes, 100.0);
        let via_file = Song::from_midi(&pattern_to_midi(&notes, 100.0), 0).unwrap();
        assert_eq!(direct.notes, via_file.notes);
        assert_eq!(direct.events.len(), via_file.events.len());
        for (a, b) in direct.events.iter().zip(&via_file.events) {
            assert!((a.0 - b.0).abs() < 1e-3, "{a:?} vs {b:?}");
            match (a.1, b.1) {
                (Event::NoteOn { note: x, .. }, Event::NoteOn { note: y, .. }) => {
                    assert_eq!(x, y)
                }
                (x, y) => assert_eq!(x, y),
            }
        }
    }

    #[test]
    fn tempo_changes_and_tracks_are_merged() {
        // Track 1: tempo 120 → 60 after one beat (100 ticks). Track 2: notes.
        let bytes = file(vec![
            vec![ev(0, tempo(120.0)), ev(100, tempo(60.0))],
            vec![
                ev(0, on(60, 100)),
                ev(100, on(60, 0)),   // velocity 0 = note off, at 0.5 s
                ev(100, on(62, 127)), // one beat at 60 BPM later: 1.5 s
                ev(50, on(62, 0)),    // half a beat: 2.0 s
            ],
        ]);
        let song = Song::from_midi(&bytes, 12).unwrap();
        assert_eq!(song.notes, 2);
        let times: Vec<f64> = song.events.iter().map(|e| e.0).collect();
        assert!(close(times[0], 0.0) && close(times[1], 0.5), "{times:?}");
        assert!(close(times[2], 1.5) && close(times[3], 2.0), "{times:?}");
        assert_eq!(song.events[1].1, Event::NoteOff { note: 72 });
        assert_eq!(
            song.events[2].1,
            Event::NoteOn {
                note: 74,
                velocity: 1.0
            }
        );
        assert!(song.warnings.is_empty());
    }

    #[test]
    fn sustain_and_stuck_notes() {
        let cc = |value: u8| {
            midi(MidiMessage::Controller {
                controller: u7::new(64),
                value: u7::new(value),
            })
        };
        let bytes = file(vec![vec![
            ev(0, cc(127)),
            ev(0, on(60, 90)),
            ev(100, on(64, 90)), // never released, pedal never lifted
        ]]);
        let song = Song::from_midi(&bytes, 0).unwrap();
        assert_eq!(song.events[0].1, Event::Sustain(true));
        assert_eq!(song.warnings.len(), 2, "{:?}", song.warnings);
        let tail: Vec<Event> = song.events.iter().rev().take(3).map(|e| e.1).collect();
        assert!(tail.contains(&Event::NoteOff { note: 60 }));
        assert!(tail.contains(&Event::NoteOff { note: 64 }));
        assert_eq!(tail[0], Event::Sustain(false));
    }

    #[test]
    fn rejects_garbage_and_empty_files() {
        assert!(Song::from_midi(b"not midi at all", 0).is_err());
        assert!(Song::from_midi(&file(vec![vec![ev(0, tempo(90.0))]]), 0).is_err());
    }
}
