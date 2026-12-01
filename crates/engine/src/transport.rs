//! The transport: the song clock (play/stop, tempo, where we are in bars and beats),
//! and the metronome that clicks along with it.

use dsp::Click;

pub const MIN_BPM: f64 = 20.0;
pub const MAX_BPM: f64 = 999.0;
pub const DEFAULT_BPM: f64 = 120.0;

/// Counts beats while playing. Positions are in beats (quarter notes).
///
/// Rather than adding a little to the position every block (where tiny rounding errors
/// would pile up into drift), it counts whole samples since the last tempo change, and
/// works out each beat's sample from that.
#[derive(Debug, Clone)]
pub struct Transport {
    bpm: f64,
    beats_per_bar: u32,
    playing: bool,
    /// Position (in beats) when the tempo last changed or play was pressed...
    anchor_beat: f64,
    /// ...and samples played since then.
    samples: u64,
    /// The next beat number to announce. Beats are announced strictly in order, so
    /// none is ever skipped or repeated. Negative during a count-in.
    next_beat: i64,
    sample_rate: f64,
}

impl Transport {
    pub fn new(sample_rate: f32) -> Self {
        Self {
            bpm: DEFAULT_BPM,
            beats_per_bar: 4,
            playing: false,
            anchor_beat: 0.0,
            samples: 0,
            next_beat: 0,
            sample_rate: sample_rate as f64,
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        self.reanchor();
        self.sample_rate = sample_rate as f64;
    }

    /// Restart the sample count from the current position (before changing tempo).
    fn reanchor(&mut self) {
        self.anchor_beat = self.beat();
        self.samples = 0;
    }

    pub fn bpm(&self) -> f64 {
        self.bpm
    }

    pub fn set_bpm(&mut self, bpm: f64) {
        if bpm.is_finite() {
            self.reanchor();
            self.bpm = bpm.clamp(MIN_BPM, MAX_BPM);
        }
    }

    pub fn beats_per_bar(&self) -> u32 {
        self.beats_per_bar
    }

    pub fn set_beats_per_bar(&mut self, n: u32) {
        self.beats_per_bar = n.clamp(1, 16);
    }

    pub fn playing(&self) -> bool {
        self.playing
    }

    /// Current position in beats.
    pub fn beat(&self) -> f64 {
        self.anchor_beat + self.samples as f64 * self.beats_per_sample()
    }

    /// Start from the top (bar 1, beat 1).
    pub fn play(&mut self) {
        self.play_from(0.0);
    }

    /// Start from `beat`. A negative start gives a count-in: e.g. -4 plays one bar of
    /// 4/4 before bar 1.
    pub fn play_from(&mut self, beat: f64) {
        self.playing = true;
        self.anchor_beat = beat;
        self.samples = 0;
        self.next_beat = beat.ceil() as i64;
    }

    pub fn stop(&mut self) {
        self.playing = false;
    }

    pub fn beats_per_sample(&self) -> f64 {
        self.bpm / 60.0 / self.sample_rate
    }

    /// Move the clock on by `frames` samples. For every beat that starts inside this
    /// stretch, calls `on_beat(offset, beat_number)`, where `offset` is the sample
    /// within the block where the beat lands. That's what makes things *sample
    /// accurate*: the click lands on the exact sample, not at the next block start.
    pub fn advance(&mut self, frames: usize, mut on_beat: impl FnMut(usize, i64)) {
        if !self.playing || frames == 0 {
            return;
        }
        let per_sample = self.beats_per_sample();
        let start = self.samples;
        let end = start + frames as u64;
        loop {
            // The sample (counted from the anchor) nearest to where this beat falls.
            let at = ((self.next_beat as f64 - self.anchor_beat) / per_sample).round();
            let at = at.max(0.0) as u64;
            if at >= end {
                break;
            }
            on_beat((at.max(start) - start) as usize, self.next_beat);
            self.next_beat += 1;
        }
        self.samples = end;
    }
}

/// Clicks on every beat: higher and louder on the first beat of each bar.
#[derive(Debug, Clone)]
pub struct Metronome {
    pub enabled: bool,
    click: Click,
}

const ACCENT_HZ: f32 = 1_760.0; // A6
const BEAT_HZ: f32 = 1_320.0; // E6
const ACCENT_LEVEL: f32 = 0.5;
const BEAT_LEVEL: f32 = 0.3;

impl Metronome {
    pub fn new(sample_rate: f32) -> Self {
        Self {
            enabled: false,
            click: Click::new(sample_rate),
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        self.click.set_sample_rate(sample_rate);
    }

    pub fn trigger(&mut self, downbeat: bool) {
        if !self.enabled {
            return;
        }
        if downbeat {
            self.click.trigger(ACCENT_HZ, ACCENT_LEVEL);
        } else {
            self.click.trigger(BEAT_HZ, BEAT_LEVEL);
        }
    }

    #[inline]
    pub fn tick(&mut self) -> f32 {
        self.click.tick()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Beat sample positions over `seconds`, rendering in blocks of `block`.
    fn beats(bpm: f64, sr: f32, block: usize, seconds: usize) -> Vec<(usize, i64)> {
        let mut t = Transport::new(sr);
        t.set_bpm(bpm);
        t.play();
        let mut found = Vec::new();
        let mut pos = 0;
        while pos < seconds * sr as usize {
            t.advance(block, |off, n| found.push((pos + off, n)));
            pos += block;
        }
        // The last block may run past the end: keep only beats inside the time asked for.
        found.retain(|&(p, _)| p < seconds * sr as usize);
        found
    }

    #[test]
    fn beats_land_on_the_exact_sample_whatever_the_block_size() {
        // 120 BPM at 48 kHz: a beat every 24 000 samples exactly.
        for block in [1, 64, 333, 480, 1024] {
            let found = beats(120.0, 48_000.0, block, 10);
            assert_eq!(found.len(), 20, "block {block}");
            for (i, &(pos, n)) in found.iter().enumerate() {
                assert_eq!(n, i as i64);
                assert_eq!(pos, i * 24_000, "block {block} beat {i}");
            }
        }
    }

    #[test]
    fn awkward_tempos_dont_drift() {
        // 97.3 BPM at 44.1 kHz: beats are a fractional number of samples apart. After
        // 10 minutes each beat must still be within a sample of its ideal time.
        let (bpm, sr) = (97.3, 44_100.0);
        let found = beats(bpm, sr as f32, 512, 600);
        assert!(found.len() >= 973, "{}", found.len());
        for (i, &(pos, n)) in found.iter().enumerate() {
            assert_eq!(n, i as i64);
            let ideal = n as f64 * 60.0 / bpm * sr;
            assert!(
                (pos as f64 - ideal).abs() <= 0.5,
                "beat {n}: {pos} vs {ideal}"
            );
        }
    }

    #[test]
    fn stopped_transport_stays_put() {
        let mut t = Transport::new(48_000.0);
        t.advance(48_000, |_, _| panic!("no beats while stopped"));
        assert_eq!(t.beat(), 0.0);
        t.play();
        t.advance(48_000, |_, _| {});
        assert!((t.beat() - 2.0).abs() < 1e-9);
        t.stop();
        t.advance(48_000, |_, _| panic!("no beats while stopped"));
        t.play();
        assert_eq!(t.beat(), 0.0, "play starts from the top");
    }

    #[test]
    fn tempo_changes_keep_counting_from_where_we_are() {
        let mut t = Transport::new(48_000.0);
        t.play();
        let mut found = Vec::new();
        t.advance(36_000, |off, n| found.push((off, n))); // 1.5 beats at 120
        t.set_bpm(60.0); // now a beat per second
        t.advance(48_000, |off, n| found.push((off, n)));
        // Beat 2 was half a beat away = half a second at the new tempo.
        assert_eq!(found, [(0, 0), (24_000, 1), (24_000, 2)]);
        assert!((t.beat() - 2.5).abs() < 1e-9);
    }

    #[test]
    fn count_in_counts_up_from_negative_beats() {
        let mut t = Transport::new(48_000.0);
        t.play_from(-4.0);
        let mut found = Vec::new();
        t.advance(6 * 24_000, |off, n| found.push((off, n)));
        let want: Vec<(usize, i64)> = (0..6).map(|i| (i * 24_000, i as i64 - 4)).collect();
        assert_eq!(found, want);
        assert!((t.beat() - 2.0).abs() < 1e-9);
    }

    #[test]
    fn tempo_is_clamped() {
        let mut t = Transport::new(48_000.0);
        t.set_bpm(5.0);
        assert_eq!(t.bpm(), MIN_BPM);
        t.set_bpm(f64::NAN);
        assert_eq!(t.bpm(), MIN_BPM);
        t.set_bpm(5000.0);
        assert_eq!(t.bpm(), MAX_BPM);
    }
}
