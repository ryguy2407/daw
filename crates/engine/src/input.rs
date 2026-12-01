//! Where an instrument's audio input comes from, on the audio thread.

/// Live input starts by keeping this many spare samples queued, so small differences
/// in when the mic and speaker callbacks run don't cause gaps. It adapts to how bursty
/// the mic is (see [`LiveInput`]). 512 samples is about 10 ms at 48 kHz.
pub const START_SAFETY: usize = 512;
const MAX_SAFETY: usize = 8_192;
/// Smallest skip worth making when trimming extra delay.
const MIN_TRIM: usize = 128;
/// How often (in samples read) to check whether there's extra delay to trim.
const TRIM_WINDOW: usize = 24_000;
/// After this many trouble-free windows (~10 s), relax the safety level a little.
const RELAX_AFTER: usize = 20;

/// An audio input source. Built off the audio thread, handed over with
/// [`Command::SetInput`](crate::Command::SetInput).
pub enum InputSource {
    /// Live audio (a mic) pushed by another thread.
    Live(LiveInput),
    /// A recording, played round and round.
    Loop { samples: Box<[f32]>, pos: usize },
}

/// Reads live audio from a ring buffer, smoothing out the uneven way it arrives.
///
/// The mic and the speakers each run on their own clock and in their own chunk sizes,
/// so the number of samples waiting goes up and down. This is a small *jitter buffer*
/// with a learned *safety level* (spare samples to keep queued):
/// - If it runs dry, the safety level doubles and refills (one short gap, then
///   steady). So it learns how bursty this mic is.
/// - If, over half a second, the queue never dipped below the safety level, the extra
///   is pure delay (e.g. the mic's clock is slightly fast): skip it, crossfading
///   across one block so the skip doesn't click.
/// - After ~10 s with no trouble the safety level relaxes a little, so a one-off spike
///   doesn't leave extra delay forever.
pub struct LiveInput {
    /// Reading end of a lock-free ring buffer: mono, already at the output's rate.
    from: rtrb::Consumer<f32>,
    /// False until the safety level has filled (and again after running dry).
    primed: bool,
    safety: usize,
    /// Fewest spare samples seen (left after a read) in the current window.
    lowest_spare: usize,
    window: usize,
    clean_windows: usize,
    /// Samples to skip at the next read.
    pending_trim: usize,
}

impl InputSource {
    pub fn live(from: rtrb::Consumer<f32>) -> Self {
        Self::Live(LiveInput {
            from,
            primed: false,
            safety: START_SAFETY,
            lowest_spare: usize::MAX,
            window: 0,
            clean_windows: 0,
            pending_trim: 0,
        })
    }

    /// A looping recording. Silence (an empty recording) is allowed.
    pub fn looped(samples: Vec<f32>) -> Self {
        Self::Loop {
            samples: samples.into_boxed_slice(),
            pos: 0,
        }
    }

    /// Fill `buf` with the next input samples. Returns true if live input had a hiccup
    /// (ran dry, leaving a gap). Real-time safe.
    pub fn fill(&mut self, buf: &mut [f32]) -> bool {
        match self {
            Self::Loop { samples, pos } => {
                if samples.is_empty() {
                    buf.fill(0.0);
                    return false;
                }
                for s in buf.iter_mut() {
                    *s = samples[*pos];
                    *pos = (*pos + 1) % samples.len();
                }
                false
            }
            Self::Live(live) => live.fill(buf),
        }
    }
}

impl LiveInput {
    fn fill(&mut self, buf: &mut [f32]) -> bool {
        let want = buf.len();
        let available = self.from.slots();
        if !self.primed {
            if available < want + self.safety {
                buf.fill(0.0); // still filling up
                return false;
            }
            self.primed = true;
            self.lowest_spare = usize::MAX;
            self.window = 0;
        }

        if available < want {
            // Ran dry: play what there is, pad with silence, and keep more spare
            // from now on.
            self.read(&mut buf[..available]);
            buf[available..].fill(0.0);
            self.primed = false;
            self.safety = (self.safety * 2).min(MAX_SAFETY);
            self.clean_windows = 0;
            return true;
        }

        let skip = if self.pending_trim > 0 && available >= want + self.pending_trim {
            std::mem::take(&mut self.pending_trim)
        } else {
            0
        };
        if skip > 0 {
            self.read_skipping(buf, skip);
        } else {
            self.read(buf);
        }
        self.lowest_spare = self.lowest_spare.min(available - want - skip);
        self.window += want;
        if self.window >= TRIM_WINDOW {
            // End of a window: spare that was never needed is just added delay.
            let extra = self.lowest_spare.saturating_sub(self.safety);
            self.lowest_spare = usize::MAX;
            self.window = 0;
            self.clean_windows += 1;
            if self.clean_windows >= RELAX_AFTER {
                self.clean_windows = 0;
                self.safety = (self.safety - self.safety / 8).max(START_SAFETY);
            }
            if extra >= MIN_TRIM {
                self.pending_trim = extra;
            }
        }
        false
    }

    /// Read a block while jumping `skip` samples ahead: fade from where we were to
    /// where we're jumping to over the block, so there's no sudden step (click).
    fn read_skipping(&mut self, buf: &mut [f32], skip: usize) {
        let n = buf.len();
        if let Ok(chunk) = self.from.read_chunk(n + skip) {
            let (a, b) = chunk.as_slices();
            let at = |i: usize| if i < a.len() { a[i] } else { b[i - a.len()] };
            for (i, s) in buf.iter_mut().enumerate() {
                let t = (i as f32 + 0.5) / n as f32;
                *s = at(i) * (1.0 - t) + at(i + skip) * t;
            }
            chunk.commit_all();
        }
    }

    fn read(&mut self, buf: &mut [f32]) {
        if let Ok(chunk) = self.from.read_chunk(buf.len()) {
            let (a, b) = chunk.as_slices();
            buf[..a.len()].copy_from_slice(a);
            buf[a.len()..].copy_from_slice(b);
            chunk.commit_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loop_wraps_around() {
        let mut src = InputSource::looped(vec![1.0, 2.0, 3.0]);
        let mut buf = [0.0; 7];
        src.fill(&mut buf);
        assert_eq!(buf, [1.0, 2.0, 3.0, 1.0, 2.0, 3.0, 1.0]);
        let mut empty = InputSource::looped(Vec::new());
        empty.fill(&mut buf);
        assert_eq!(buf, [0.0; 7]);
    }

    /// Simulates a mic delivering `burst` samples at a time and a sound card pulling
    /// `block` at a time, both at exactly the same average rate (or with `drift` extra
    /// mic samples per second). Returns (hiccups after the first `settle` seconds,
    /// final delay).
    fn simulate(
        burst: usize,
        block: usize,
        seconds: usize,
        drift: f64,
        settle: usize,
    ) -> (usize, usize) {
        let (mut tx, rx) = rtrb::RingBuffer::new(32_768);
        let mut src = InputSource::live(rx);
        let mut buf = vec![0.0f32; block];
        let (mut made, mut hiccups, mut next) = (0.0f64, 0, 0.0f32);
        let mut t = 0;
        while t < seconds * 48_000 {
            t += block;
            // The mic has delivered every whole burst due by now.
            let due = t as f64 * (1.0 + drift / 48_000.0);
            while made + burst as f64 <= due {
                for _ in 0..burst {
                    next += 1.0;
                    tx.push(next).unwrap();
                }
                made += burst as f64;
            }
            if src.fill(&mut buf) && t > settle * 48_000 {
                hiccups += 1;
            }
        }
        let InputSource::Live(live) = &src else {
            unreachable!()
        };
        (hiccups, live.from.slots())
    }

    #[test]
    fn live_waits_for_cushion_then_plays_in_order() {
        let (mut tx, rx) = rtrb::RingBuffer::new(8192);
        let mut src = InputSource::live(rx);
        let mut buf = [0.0f32; 256];
        let mut next = 0.0f32;
        let mut push = |tx: &mut rtrb::Producer<f32>, n: usize| {
            for _ in 0..n {
                next += 1.0;
                tx.push(next).unwrap();
            }
        };
        push(&mut tx, 256);
        assert!(!src.fill(&mut buf));
        assert!(buf.iter().all(|&s| s == 0.0), "waits for the cushion");
        push(&mut tx, START_SAFETY);
        src.fill(&mut buf);
        assert_eq!(buf[0], 1.0);
        assert_eq!(buf[255], 256.0);
        for block in 1..20 {
            push(&mut tx, 256);
            assert!(!src.fill(&mut buf));
            assert_eq!(buf[0], (block * 256 + 1) as f32, "nothing lost or repeated");
        }
    }

    #[test]
    fn settles_with_bursty_mics() {
        // Steady, WSL-like (1024-sample bursts), and very lumpy, with several
        // sound-card block sizes: after settling, no more hiccups, and little delay.
        for burst in [256, 480, 1024, 2048] {
            for block in [64, 256, 480, 1024] {
                let (hiccups, delay) = simulate(burst, block, 30, 0.0, 1);
                assert_eq!(hiccups, 0, "burst {burst} block {block}");
                assert!(
                    delay <= 2 * burst + block + START_SAFETY,
                    "burst {burst} block {block}: delay {delay}"
                );
            }
        }
    }

    #[test]
    fn clock_drift_is_trimmed_rarely() {
        // A mic running 0.01 % fast gains ~5 samples/s: trimmed now and then, with
        // delay staying bounded instead of growing.
        let (hiccups, delay) = simulate(480, 480, 120, 4.8, 1);
        assert!(hiccups <= 3, "{hiccups} trims in 2 minutes");
        assert!(delay < 2 * 480 + 2 * START_SAFETY, "delay {delay}");
        // Running slow: it runs dry now and then and refills; also rare.
        let (hiccups, delay) = simulate(480, 480, 120, -4.8, 1);
        assert!(hiccups <= 3, "{hiccups} gaps in 2 minutes");
        assert!(delay < 2 * 480 + 4 * START_SAFETY, "delay {delay}");
    }

    #[test]
    fn a_backlog_is_trimmed() {
        let (mut tx, rx) = rtrb::RingBuffer::new(32_768);
        let mut src = InputSource::live(rx);
        for i in 0..10_000 {
            tx.push(i as f32).unwrap();
        }
        let mut buf = [0.0f32; 480];
        for _ in 0..60 {
            for _ in 0..480 {
                tx.push(0.0).unwrap();
            }
            assert!(!src.fill(&mut buf), "trimming isn't a hiccup");
        }
        let delay = 32_768 - tx.slots();
        assert!(delay < 480 + START_SAFETY + MIN_TRIM, "{delay}");
    }

    #[test]
    fn trimming_is_smooth() {
        // A 200 Hz sine with a big backlog: the trim mustn't make a jump in the wave.
        let (mut tx, rx) = rtrb::RingBuffer::new(32_768);
        let mut src = InputSource::live(rx);
        let mut phase = 0.0f32;
        let mut sine = move || {
            phase += 200.0 / 48_000.0;
            (phase * std::f32::consts::TAU).sin()
        };
        for _ in 0..8_000 {
            tx.push(sine()).unwrap();
        }
        let mut buf = [0.0f32; 480];
        let mut last: Option<f32> = None;
        let mut biggest_step = 0.0f32;
        for _ in 0..80 {
            for _ in 0..480 {
                tx.push(sine()).unwrap();
            }
            src.fill(&mut buf);
            for &s in &buf {
                if let Some(prev) = last {
                    biggest_step = biggest_step.max((s - prev).abs());
                }
                last = Some(s);
            }
        }
        assert!(32_768 - tx.slots() < 2_000, "backlog should be gone");
        // A 200 Hz sine moves at most ~0.026 per sample; a hard skip could jump ~2.
        assert!(biggest_step < 0.05, "step {biggest_step}");
    }
}
