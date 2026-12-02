//! Audio clips: recorded (or loaded) audio that loops in a clip slot.
//!
//! The samples live in an [`AudioData`] shared (through an `Arc`) by the UI and the
//! audio thread. The UI allocates it up front with room for the whole take; the audio
//! thread writes into it while recording, and the UI reads it to draw the waveform.
//! Each sample is stored as an atomic (`AtomicF32`), which is what makes sharing it
//! safe without locks: on every platform we support, a relaxed atomic load or store of
//! 32 bits is an ordinary memory access, so this costs nothing over a plain `Vec<f32>`.
//!
//! Playback follows the song position, not the clock: an audio clip recorded at 120 BPM
//! played at 132 BPM plays 10% faster and higher (like a turntable, or Ableton's
//! "Re-Pitch" warp mode), so it always stays in time with everything else.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::{AtomicF32, AtomicF64};

/// Fade at each end of a loop and when a clip stops or switches (seconds), so the
/// audio never jumps (a jump is a click).
pub const FADE_SECONDS: f64 = 0.002;

/// Room for a free-length recording (seconds). A fixed-length one gets just what it
/// needs.
pub const FREE_RECORD_SECONDS: f64 = 120.0;

/// Mono audio, shared between threads. See the module docs.
pub struct AudioData {
    samples: Box<[AtomicF32]>,
    /// How many samples are valid (written so far).
    len: AtomicUsize,
    sample_rate: f32,
    /// Tempo the audio was recorded at: at this tempo it plays at its original speed.
    bpm: AtomicF64,
}

impl AudioData {
    /// Empty, with room for `capacity` samples. Allocates: call off the audio thread.
    pub fn with_capacity(capacity: usize, sample_rate: f32, bpm: f64) -> Arc<Self> {
        Arc::new(Self {
            samples: (0..capacity).map(|_| AtomicF32::new(0.0)).collect(),
            len: AtomicUsize::new(0),
            sample_rate,
            bpm: AtomicF64::new(bpm),
        })
    }

    /// Holding a copy of `samples`.
    pub fn from_samples(samples: &[f32], sample_rate: f32, bpm: f64) -> Arc<Self> {
        Arc::new(Self {
            samples: samples.iter().map(|&s| AtomicF32::new(s)).collect(),
            len: AtomicUsize::new(samples.len()),
            sample_rate,
            bpm: AtomicF64::new(bpm),
        })
    }

    /// Samples written so far.
    pub fn len(&self) -> usize {
        // `Acquire` pairs with the `Release` in `set_len`: anyone who sees the new
        // length also sees the samples written before it was set.
        self.len.load(Ordering::Acquire)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn capacity(&self) -> usize {
        self.samples.len()
    }

    pub fn sample_rate(&self) -> f32 {
        self.sample_rate
    }

    pub fn bpm(&self) -> f64 {
        self.bpm.get()
    }

    pub fn set_bpm(&self, bpm: f64) {
        self.bpm.set(bpm);
    }

    /// Sample `i`, or silence past the end.
    #[inline]
    pub fn get(&self, i: usize) -> f32 {
        if i < self.len() {
            self.samples[i].get()
        } else {
            0.0
        }
    }

    /// Write sample `i` (ignored past the capacity). Real-time safe. Follow with
    /// [`set_len`](Self::set_len) to make it visible.
    #[inline]
    pub fn write(&self, i: usize, value: f32) {
        if let Some(s) = self.samples.get(i) {
            s.set(value);
        }
    }

    pub fn set_len(&self, len: usize) {
        self.len.store(len.min(self.capacity()), Ordering::Release);
    }

    /// How many samples one beat lasts, at the tempo the audio was recorded at.
    pub fn samples_per_beat(&self) -> f64 {
        60.0 / self.bpm().max(1.0) * self.sample_rate as f64
    }

    /// Loudest sample in each of `buckets` equal parts of the first `len` samples
    /// (silence past what's been written). Looks at no more than ~64 samples per part,
    /// so it's quick enough to call every frame for drawing.
    pub fn peaks(&self, len: usize, buckets: usize) -> Vec<f32> {
        let have = self.len();
        (0..buckets)
            .map(|b| {
                let from = b * len / buckets;
                let to = ((b + 1) * len / buckets).max(from + 1).min(have);
                let step = ((to.saturating_sub(from)) / 64).max(1);
                (from..to)
                    .step_by(step)
                    .map(|i| self.samples[i].get().abs())
                    .fold(0.0, f32::max)
            })
            .collect()
    }
}

impl fmt::Debug for AudioData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AudioData")
            .field("len", &self.len())
            .field("capacity", &self.capacity())
            .field("sample_rate", &self.sample_rate)
            .field("bpm", &self.bpm())
            .finish()
    }
}

/// A loop of audio in a clip slot.
#[derive(Debug, Clone)]
pub struct AudioClip {
    pub name: String,
    pub data: Arc<AudioData>,
    /// Loop length in beats.
    pub length: f64,
    /// Volume as a linear gain (1.0 = as recorded).
    pub gain: f32,
    /// The tempo the audio plays at its original speed, if set on this clip (None =
    /// the tempo it was recorded at, [`AudioData::bpm`]). Kept here rather than in the
    /// shared data so each version of the clip (for undo) has its own.
    pub tempo: Option<f64>,
}

impl AudioClip {
    /// A clip to record into: room for `seconds` of audio at `sample_rate`. The engine
    /// sets the tempo and length when recording starts.
    pub fn for_recording(name: impl Into<String>, seconds: f64, sample_rate: f32) -> Self {
        let capacity = (seconds.max(0.1) * sample_rate as f64).ceil() as usize;
        Self::new(
            name,
            AudioData::with_capacity(capacity, sample_rate, 120.0),
            crate::clip::OPEN_LENGTH,
        )
    }

    /// Audio (e.g. from a WAV file) taken to be at tempo `bpm`, looping over whole
    /// bars: its length rounded up to the next bar.
    pub fn from_samples(
        name: impl Into<String>,
        samples: &[f32],
        sample_rate: f32,
        bpm: f64,
        beats_per_bar: u32,
    ) -> Self {
        let data = AudioData::from_samples(samples, sample_rate, bpm);
        let beats = samples.len() as f64 / data.samples_per_beat();
        let bar = beats_per_bar.max(1) as f64;
        Self::new(name, data, ((beats / bar).ceil().max(1.0)) * bar)
    }

    /// A clip of `data`, `length` beats long, at its recorded tempo and full volume.
    pub fn new(name: impl Into<String>, data: Arc<AudioData>, length: f64) -> Self {
        Self {
            name: name.into(),
            data,
            length,
            gain: 1.0,
            tempo: None,
        }
    }

    /// The tempo at which the audio plays at its original speed.
    pub fn tempo(&self) -> f64 {
        self.tempo.unwrap_or_else(|| self.data.bpm()).max(1.0)
    }

    /// Samples of the audio per beat (at [`tempo`](Self::tempo)).
    pub fn samples_per_beat(&self) -> f64 {
        60.0 / self.tempo() * self.data.sample_rate() as f64
    }

    /// The tempo that makes all the audio last exactly the loop: e.g. a 2-bar drum loop
    /// in a 2-bar clip plays exactly in time, whatever tempo it was played at.
    pub fn tempo_to_fit(&self) -> f64 {
        let seconds = self.data.len() as f64 / self.data.sample_rate() as f64;
        if seconds <= 0.0 {
            return self.tempo();
        }
        (self.length * 60.0 / seconds).clamp(20.0, 999.0)
    }

    pub fn is_open(&self) -> bool {
        self.length >= crate::clip::OPEN_LENGTH
    }

    /// The sample at `pos` beats into the loop, faded in/out at the loop's ends.
    /// Between samples it interpolates (straight line between the two neighbours), so
    /// playing at another tempo sounds smooth.
    #[inline]
    pub fn sample_at(&self, pos: f64) -> f32 {
        let per_beat = self.samples_per_beat();
        let x = pos * per_beat;
        let end = self.length * per_beat;
        if x < 0.0 || x >= end {
            return 0.0;
        }
        let fade = FADE_SECONDS * self.data.sample_rate() as f64;
        let gain = (x / fade).min((end - x) / fade).min(1.0) as f32;
        let i = x as usize;
        let frac = (x - i as f64) as f32;
        let (a, b) = (self.data.get(i), self.data.get(i + 1));
        (a + (b - a) * frac) * gain * self.gain
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plays_back_exactly_at_the_recorded_tempo() {
        let samples: Vec<f32> = (0..48_000).map(|i| (i as f32 * 0.01).sin()).collect();
        // 48 000 samples at 48 kHz and 120 BPM = 1 s = 2 beats.
        let clip = AudioClip::from_samples("t", &samples, 48_000.0, 120.0, 4);
        assert_eq!(clip.length, 4.0, "rounded up to a bar");
        let per_beat = 24_000.0;
        for i in [200, 1000, 30_000, 47_000] {
            let got = clip.sample_at(i as f64 / per_beat);
            assert!((got - samples[i]).abs() < 1e-5, "sample {i}");
        }
        // Past the audio (but inside the loop): silence.
        assert_eq!(clip.sample_at(3.0), 0.0);
    }

    #[test]
    fn loop_ends_fade_instead_of_jumping() {
        let clip = AudioClip::from_samples("t", &[1.0; 96_000], 48_000.0, 120.0, 4);
        assert_eq!(clip.sample_at(0.0), 0.0);
        let one_ms = 0.001 * 2.0; // beats at 120 BPM
        assert!((clip.sample_at(one_ms) - 0.5).abs() < 0.01);
        assert_eq!(clip.sample_at(1.0), 1.0);
        assert!(clip.sample_at(4.0 - one_ms) < 0.51);
    }

    #[test]
    fn gain_and_tempo_are_per_clip() {
        let samples: Vec<f32> = (0..48_000).map(|i| i as f32 / 48_000.0).collect();
        let a = AudioClip::from_samples("t", &samples, 48_000.0, 120.0, 4);
        let mut b = a.clone();
        b.gain = 0.5;
        b.tempo = Some(60.0); // as if recorded at 60 BPM: plays at half speed at 120
        assert_eq!(a.data.bpm(), 120.0, "the shared data is untouched");
        let at = |c: &AudioClip, beat: f64| c.sample_at(beat);
        assert!((at(&a, 1.0) - samples[24_000]).abs() < 1e-5);
        // At 60 BPM a beat is a whole second: past the audio.
        assert_eq!(at(&b, 1.0), 0.0);
        assert!((at(&b, 0.5) - 0.5 * samples[24_000]).abs() < 1e-5);
    }

    #[test]
    fn fit_makes_the_audio_fill_the_loop() {
        // 3 s of audio in a 2-bar (8-beat) loop: 8 beats in 3 s = 160 BPM.
        let mut c = AudioClip::from_samples("t", &[0.1; 144_000], 48_000.0, 120.0, 4);
        c.length = 8.0;
        assert!((c.tempo_to_fit() - 160.0).abs() < 1e-9);
        c.tempo = Some(c.tempo_to_fit());
        assert!((c.samples_per_beat() * 8.0 - 144_000.0).abs() < 1e-6);
    }

    #[test]
    fn writes_become_visible_with_the_length() {
        let data = AudioData::with_capacity(10, 48_000.0, 120.0);
        data.write(0, 0.5);
        assert_eq!(data.get(0), 0.0, "not yet published");
        data.set_len(1);
        assert_eq!(data.get(0), 0.5);
        data.write(99, 1.0); // past the end: ignored, no panic
        data.set_len(99);
        assert_eq!(data.len(), 10);
        assert_eq!(data.peaks(10, 2), vec![0.5, 0.0]);
    }
}
