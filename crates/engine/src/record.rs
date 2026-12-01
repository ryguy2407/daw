//! Recording live MIDI into a clip slot, on the audio thread.
//!
//! The UI hands over a [`MidiClip`](crate::MidiClip) with room reserved for notes
//! (`MidiClip::for_recording`), so adding notes never allocates. The clip sits in its
//! slot and plays while it's being recorded, so when recording ends it carries on
//! looping with no gap. Each recorded note is also sent back to the UI as a
//! [`RecordEvent`], so the UI's copy of the clip stays the same as the engine's.

use crate::clip::ClipNote;

/// News from the recorder for the UI.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RecordEvent {
    /// A note was added to the clip in (track, slot).
    Note {
        track: usize,
        slot: usize,
        note: ClipNote,
    },
    /// Recording finished. `length` is the clip's final loop length; None means it was
    /// cancelled before it started and the slot was emptied again.
    Ended {
        track: usize,
        slot: usize,
        length: Option<f64>,
    },
}

/// What the recorder is doing, for the UI (packed into an atomic `u32`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordState {
    pub track: usize,
    pub slot: usize,
    /// False while counting in / waiting for the bar.
    pub started: bool,
}

impl RecordState {
    pub fn pack(state: Option<Self>) -> u32 {
        match state {
            None => 0,
            Some(s) => {
                1 << 31
                    | (s.started as u32) << 30
                    | (s.track as u32 & 0xFF) << 8
                    | (s.slot as u32 & 0xFF)
            }
        }
    }

    pub fn unpack(v: u32) -> Option<Self> {
        (v & 1 << 31 != 0).then_some(Self {
            track: (v >> 8 & 0xFF) as usize,
            slot: (v & 0xFF) as usize,
            started: v & 1 << 30 != 0,
        })
    }
}

/// An ongoing recording. Times are song positions in beats.
#[derive(Debug, Clone)]
pub struct Recorder {
    pub track: usize,
    pub slot: usize,
    /// When recording starts (after the count-in / at the next bar).
    pub start: f64,
    /// When it stops, once known (a fixed length, or Record pressed again).
    pub end: Option<f64>,
    /// Adding to an existing clip rather than recording a new one.
    pub overdub: bool,
    /// Keys currently down: (song beat pressed, velocity).
    open: [Option<(f64, f32)>; 128],
}

impl Recorder {
    pub fn new(track: usize, slot: usize, start: f64, end: Option<f64>, overdub: bool) -> Self {
        Self {
            track,
            slot,
            start,
            end,
            overdub,
            open: [None; 128],
        }
    }

    pub fn state(&self, beat: f64) -> RecordState {
        RecordState {
            track: self.track,
            slot: self.slot,
            started: beat >= self.start,
        }
    }

    /// A key went down at song position `beat`. Ignored before recording starts.
    pub fn note_on(&mut self, note: u8, velocity: f32, beat: f64) {
        let running = beat >= self.start && self.end.is_none_or(|e| beat < e);
        if running {
            self.open[note as usize & 127] = Some((beat, velocity));
        }
    }

    /// A key came up: returns (pressed at, released at, velocity) if it was being
    /// recorded.
    pub fn note_off(&mut self, note: u8, beat: f64) -> Option<(f64, f64, f32)> {
        let (on, velocity) = self.open[note as usize & 127].take()?;
        Some((on, beat.max(on), velocity))
    }

    /// Release every key still down (recording is ending at `beat`), calling `f` for
    /// each with (note, pressed at, released at, velocity).
    pub fn close_all(&mut self, beat: f64, mut f: impl FnMut(u8, f64, f64, f32)) {
        for (n, open) in self.open.iter_mut().enumerate() {
            if let Some((on, velocity)) = open.take() {
                f(n as u8, on, beat.max(on), velocity);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_packs_and_unpacks() {
        assert_eq!(RecordState::unpack(RecordState::pack(None)), None);
        for s in [
            RecordState {
                track: 0,
                slot: 0,
                started: false,
            },
            RecordState {
                track: 15,
                slot: 7,
                started: true,
            },
        ] {
            assert_eq!(RecordState::unpack(RecordState::pack(Some(s))), Some(s));
        }
    }

    #[test]
    fn only_notes_inside_the_recording_are_kept() {
        let mut r = Recorder::new(0, 0, 4.0, Some(8.0), false);
        r.note_on(60, 1.0, 3.5); // during the count-in
        assert_eq!(r.note_off(60, 4.5), None);
        r.note_on(62, 0.5, 5.0);
        assert_eq!(r.note_off(62, 5.5), Some((5.0, 5.5, 0.5)));
        r.note_on(64, 1.0, 9.0); // after the end
        assert_eq!(r.note_off(64, 9.5), None);
        r.note_on(65, 1.0, 7.0);
        let mut closed = Vec::new();
        r.close_all(8.0, |n, on, off, _| closed.push((n, on, off)));
        assert_eq!(closed, [(65, 7.0, 8.0)]);
    }
}
