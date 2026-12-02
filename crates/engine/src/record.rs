//! Recording live MIDI into a clip slot, on the audio thread.
//!
//! The UI hands over a [`MidiClip`](crate::MidiClip) with room reserved for notes
//! (`MidiClip::for_recording`), so adding notes never allocates. The clip sits in its
//! slot and plays while it's being recorded, so when recording ends it carries on
//! looping with no gap. Each recorded note is also sent back to the UI as a
//! [`RecordEvent`], so the UI's copy of the clip stays the same as the engine's.
//!
//! Audio works the same way, except that the UI's clip shares its samples with the
//! engine's (see [`AudioData`]), and an [`AudioTake`] writes the input into them.

use crate::audio_clip::AudioData;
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

/// Writes the audio input into an audio clip being recorded.
///
/// The input arrives a little late: sound takes time to get through the audio
/// interface and its buffers (the input *latency*). So what was played on the beat
/// arrives `latency` samples after it; the take skips that many samples at the start
/// and carries on that much past the end, so the recording lines up with the beat.
#[derive(Debug, Clone)]
pub struct AudioTake {
    pub track: usize,
    pub slot: usize,
    /// Song position recording starts at (beats).
    pub start: f64,
    /// Song position it ends at, once known.
    pub end: Option<f64>,
    latency: usize,
    /// Input samples taken since `start` (including the `latency` skipped ones).
    taken: usize,
}

impl AudioTake {
    pub fn new(track: usize, slot: usize, start: f64, end: Option<f64>, latency: usize) -> Self {
        Self {
            track,
            slot,
            start,
            end,
            latency,
            taken: 0,
        }
    }

    /// Samples the finished clip needs (once the end is known).
    fn needed(&self, data: &AudioData) -> Option<usize> {
        self.end
            .map(|end| ((end - self.start) * data.samples_per_beat()).round() as usize)
    }

    /// Record one block of input (`&[]` = silence), whose first sample is at song
    /// position `b0`, each `per_sample` beats long. Returns true once the take is
    /// complete. Real-time safe.
    pub fn write(
        &mut self,
        data: &AudioData,
        input: &[f32],
        b0: f64,
        per_sample: f64,
        frames: usize,
    ) -> bool {
        // The first sample at or after the start (rounded the same way clip launches
        // are, so recording and playback line up).
        let first = if b0 >= self.start {
            0
        } else {
            (((self.start - b0) / per_sample).round() as usize).min(frames)
        };
        let needed = self.needed(data);
        let mut len = self.taken.saturating_sub(self.latency);
        for i in first..frames {
            if self.taken >= self.latency {
                if needed.is_some_and(|n| len >= n) || len >= data.capacity() {
                    break;
                }
                data.write(len, input.get(i).copied().unwrap_or(0.0));
                len += 1;
            }
            self.taken += 1;
        }
        data.set_len(len);
        needed.is_some_and(|n| len >= n) || len >= data.capacity()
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

    #[test]
    fn audio_take_skips_the_latency_and_stops_at_the_end() {
        // 10 samples per beat (60 BPM at 10 Hz) to keep the numbers small.
        let data = AudioData::with_capacity(100, 10.0, 60.0);
        let mut take = AudioTake::new(0, 0, 1.0, Some(3.0), 2);
        let input: Vec<f32> = (0..50).map(|i| i as f32).collect();
        let mut done = false;
        for block in input.chunks(7).enumerate() {
            let (n, chunk) = block;
            let b0 = (n * 7) as f64 * 0.1;
            done = take.write(&data, chunk, b0, 0.1, chunk.len());
            if done {
                break;
            }
        }
        assert!(done);
        // Beat 1 = input sample 10; 2 samples of latency: the clip starts at 12.
        assert_eq!(data.len(), 20);
        assert_eq!(data.get(0), 12.0);
        assert_eq!(data.get(19), 31.0);
    }

    #[test]
    fn audio_take_without_an_end_fills_up_and_stops() {
        let data = AudioData::with_capacity(5, 10.0, 60.0);
        let mut take = AudioTake::new(0, 0, 0.0, None, 0);
        assert!(!take.write(&data, &[1.0; 3], 0.0, 0.1, 3));
        assert!(take.write(&data, &[1.0; 3], 0.3, 0.1, 3));
        assert_eq!(data.len(), 5);
    }
}
