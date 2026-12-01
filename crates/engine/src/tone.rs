use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use dsp::{SineOsc, Smoother};

use crate::AtomicF32;

pub const MIN_FREQ: f32 = 20.0;
pub const MAX_FREQ: f32 = 2_000.0;

/// Controls for the test tone, shared between the UI and the audio thread.
///
/// Wrapped in an `Arc` (a reference-counted shared pointer) so both threads can hold
/// it. All fields are atomics, so no `Mutex` is needed.
#[derive(Debug)]
pub struct ToneParams {
    pub freq: AtomicF32,
    /// Linear gain, 0.0..=1.0.
    pub volume: AtomicF32,
    pub playing: AtomicBool,
}

impl Default for ToneParams {
    fn default() -> Self {
        Self {
            freq: AtomicF32::new(440.0),
            volume: AtomicF32::new(0.2),
            playing: AtomicBool::new(false),
        }
    }
}

/// The audio-thread side of the test tone.
///
/// Start/stop doesn't cut the sound off abruptly: "playing" just sets the gain target
/// to 0 or to the volume, and the smoother fades it, so there's no click.
pub struct TestTone {
    params: Arc<ToneParams>,
    osc: SineOsc,
    freq: Smoother,
    gain: Smoother,
}

impl TestTone {
    pub fn new(params: Arc<ToneParams>, sample_rate: f32) -> Self {
        let f = params.freq.get();
        Self {
            params,
            osc: SineOsc::new(sample_rate),
            freq: Smoother::new(f, 20.0, sample_rate),
            // Gain always starts at 0 and fades in.
            gain: Smoother::new(0.0, 10.0, sample_rate),
        }
    }

    /// Fill `out` with interleaved audio (`channels` samples per frame, same signal on
    /// every channel). Real-time safe: no allocation, no locks.
    pub fn process(&mut self, out: &mut [f32], channels: usize) {
        // Read the shared params once per buffer, not once per sample.
        let freq = self.params.freq.get().clamp(MIN_FREQ, MAX_FREQ);
        let volume = self.params.volume.get().clamp(0.0, 1.0);
        let playing = self.params.playing.load(Ordering::Relaxed);
        self.freq.set_target(freq);
        self.gain.set_target(if playing { volume } else { 0.0 });

        for frame in out.chunks_exact_mut(channels.max(1)) {
            let sample = self.osc.tick(self.freq.tick()) * self.gain.tick();
            frame.fill(sample);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silent_when_stopped_and_fades_in_when_started() {
        let params = Arc::new(ToneParams::default());
        let mut tone = TestTone::new(params.clone(), 48_000.0);
        let mut buf = vec![0.0; 2 * 512];

        tone.process(&mut buf, 2);
        assert!(buf.iter().all(|&s| s == 0.0));

        params.playing.store(true, Ordering::Relaxed);
        tone.process(&mut buf, 2);
        // The very first samples are tiny (fade-in), but there is sound.
        assert!(buf[0].abs() < 0.01);
        assert!(buf.iter().any(|&s| s.abs() > 0.01));
        // Stereo channels carry the same signal.
        assert!(buf.chunks(2).all(|f| f[0] == f[1]));
    }
}
