//! Click detection: finds sudden jumps in the waveform that the sound around them
//! doesn't explain.
//!
//! How it works, in plain terms:
//! - A smooth wave changes direction gradually. The "second difference"
//!   `x[n] - 2·x[n-1] + x[n-2]` measures how sharply it bends at each sample: tiny for
//!   a sine, large at a sudden jump (a click).
//! - Saw and square waves have sharp edges on purpose, every cycle. So a sharp bend only
//!   counts as a click if it's much sharper than anything within ±50 ms around it. A saw's
//!   edges repeat, so their neighbours are just as sharp; a click stands alone.
//! - Very small bends are ignored (inaudible), and bends within a few ms of each other
//!   are reported as one click.
//!
//! Typical causes it catches: a note cut off mid-wave (release too short / missing),
//! a note starting mid-wave with no attack, a voice being stolen discontinuously, or a
//! parameter jumping without smoothing.

use std::collections::VecDeque;

/// How far either side to look for "normal" sharpness. 50 ms covers one full cycle of
/// notes down to 20 Hz, so even very low saw notes have a neighbouring edge in view.
const WINDOW_MS: f64 = 50.0;
/// Samples right next to the one being checked are skipped: one click bends ~3 samples.
const GUARD: usize = 4;
/// A bend must be this many times sharper than its surroundings to count as a click.
const RATIO: f32 = 4.0;
/// Bends smaller than this (about -46 dBFS) are too small to hear.
const MIN_BEND: f32 = 0.005;
/// Detections closer together than this are the same click.
const MERGE_MS: f64 = 10.0;

/// Times (in seconds) of detected clicks. `samples` may be interleaved with `channels`
/// channels; each channel is checked separately.
pub fn detect(samples: &[f32], channels: usize, sample_rate: u32) -> Vec<f64> {
    let channels = channels.max(1);
    let sr = sample_rate as f64;
    let mut hits: Vec<usize> = Vec::new();
    for ch in 0..channels {
        let x: Vec<f32> = samples.iter().skip(ch).step_by(channels).copied().collect();
        hits.extend(detect_mono(&x, (WINDOW_MS / 1000.0 * sr) as usize));
    }
    hits.sort_unstable();

    let merge = (MERGE_MS / 1000.0 * sr) as usize;
    let mut clicks: Vec<f64> = Vec::new();
    let mut last: Option<usize> = None;
    for n in hits {
        if last.is_none_or(|l| n - l > merge) {
            clicks.push(n as f64 / sr);
        }
        last = Some(n);
    }
    clicks
}

/// Sample indices where a click was detected in one channel.
fn detect_mono(x: &[f32], window: usize) -> Vec<usize> {
    if x.len() < 3 {
        return Vec::new();
    }
    // |second difference| at each sample, treating the audio as silent before the start
    // (so a file that begins mid-wave counts as a click, as it would when played).
    let at = |i: isize| if i < 0 { 0.0 } else { x[i as usize] };
    let bend: Vec<f32> = (0..x.len() as isize)
        .map(|i| (at(i) - 2.0 * at(i - 1) + at(i - 2)).abs())
        .collect();

    // Pad with silence on both sides so every window is full length, then take the
    // maximum of every `window`-long stretch in one pass.
    let pad = window + GUARD;
    let mut padded = vec![0.0f32; pad];
    padded.extend_from_slice(&bend);
    padded.resize(bend.len() + 2 * pad, 0.0);
    let win_max = sliding_max(&padded, window);

    let mut hits = Vec::new();
    for (n, &b) in bend.iter().enumerate() {
        if b < MIN_BEND {
            continue;
        }
        let p = n + pad; // position in `padded`
        let before = win_max[p - GUARD - window]; // padded[p-GUARD-window .. p-GUARD]
        let after = win_max[p + GUARD + 1]; //       padded[p+GUARD+1 .. p+GUARD+1+window]
        if b > RATIO * before.max(after) {
            hits.push(n);
        }
    }
    hits
}

/// `out[i]` = max of `v[i .. i + w]` (shorter at the end). Uses a "monotonic queue": it
/// keeps only indices whose values could still become a window's maximum, so the
/// whole thing is one pass instead of `w` comparisons per sample.
fn sliding_max(v: &[f32], w: usize) -> Vec<f32> {
    let mut out = vec![0.0; v.len()];
    let mut q: VecDeque<usize> = VecDeque::new();
    for i in (0..v.len()).rev() {
        while q.back().is_some_and(|&j| v[j] <= v[i]) {
            q.pop_back();
        }
        q.push_back(i);
        while q.front().is_some_and(|&j| j >= i + w) {
            q.pop_front();
        }
        out[i] = v[q[0]];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: u32 = 48_000;

    fn sine(freq: f32, amp: f32, len: usize) -> Vec<f32> {
        (0..len)
            .map(|i| amp * (i as f32 * freq / SR as f32 * std::f32::consts::TAU).sin())
            .collect()
    }

    /// Sine with 10 ms fade in and out: what a clean note looks like.
    fn clean_note(freq: f32) -> Vec<f32> {
        let mut s = sine(freq, 0.5, SR as usize);
        let fade = SR as usize / 100;
        let len = s.len();
        for i in 0..fade {
            let g = i as f32 / fade as f32;
            s[i] *= g;
            s[len - 1 - i] *= g;
        }
        s
    }

    #[test]
    fn sliding_max_matches_brute_force() {
        let v: Vec<f32> = (0..50).map(|i| ((i * 37) % 11) as f32).collect();
        let fast = sliding_max(&v, 7);
        for i in 0..v.len() {
            let slow = v[i..(i + 7).min(v.len())]
                .iter()
                .cloned()
                .fold(0.0, f32::max);
            assert_eq!(fast[i], slow, "at {i}");
        }
    }

    #[test]
    fn faded_notes_are_clean() {
        for freq in [40.0, 440.0, 4000.0] {
            let mut s = vec![0.0; 4800];
            s.extend(clean_note(freq));
            s.extend(vec![0.0; 4800]);
            assert!(detect(&s, 1, SR).is_empty(), "{freq} Hz");
        }
    }

    #[test]
    fn finds_a_note_cut_off_mid_wave() {
        let mut s = clean_note(220.0);
        s.truncate(s.len() / 2 + 37); // stop abruptly, mid-cycle
        s.extend(vec![0.0; 4800]);
        let clicks = detect(&s, 1, SR);
        assert_eq!(clicks.len(), 1, "{clicks:?}");
        assert!((clicks[0] - 0.5).abs() < 0.01);
    }

    #[test]
    fn finds_a_note_starting_abruptly() {
        let mut s = vec![0.0; 4800];
        s.extend(sine(220.0, 0.5, SR as usize).into_iter().skip(50));
        let clicks = detect(&s, 1, SR);
        assert_eq!(clicks.len(), 1, "{clicks:?}");
        assert!((clicks[0] - 0.1).abs() < 0.01);
    }

    #[test]
    fn finds_a_pop_in_the_middle() {
        let mut s = clean_note(330.0);
        s[20_000] += 0.2;
        let clicks = detect(&s, 1, SR);
        assert_eq!(clicks.len(), 1, "{clicks:?}");
    }

    #[test]
    fn ignores_tiny_glitches() {
        let mut s = clean_note(330.0);
        s[20_000] += 0.001;
        assert!(detect(&s, 1, SR).is_empty());
    }

    #[test]
    fn saw_edges_are_not_clicks() {
        // A naive (very sharp) 55 Hz saw with a short fade-in: an edge every cycle.
        let mut s: Vec<f32> = (0..SR as usize)
            .map(|i| 0.5 * (2.0 * ((i as f32 * 55.0 / SR as f32) % 1.0) - 1.0))
            .collect();
        for (i, x) in s.iter_mut().take(480).enumerate() {
            *x *= i as f32 / 480.0;
        }
        assert!(detect(&s, 1, SR).is_empty());
    }

    #[test]
    fn checks_channels_separately() {
        // Stereo: clean left, right cut off. Interleaved L R L R …
        let left = clean_note(440.0);
        let mut right = clean_note(440.0);
        for x in &mut right[30_000..] {
            *x = 0.0;
        }
        let stereo: Vec<f32> = left
            .iter()
            .zip(&right)
            .flat_map(|(&l, &r)| [l, r])
            .collect();
        assert_eq!(detect(&stereo, 2, SR).len(), 1);
    }
}
