//! Preparing an input WAV (`--input voice.wav`) to feed into an instrument's audio input.

/// Average interleaved channels down to mono.
pub fn to_mono(samples: &[f32], channels: usize) -> Vec<f32> {
    let channels = channels.max(1);
    samples
        .chunks(channels)
        .map(|frame| frame.iter().sum::<f32>() / channels as f32)
        .collect()
}

/// Change sample rate by linear interpolation: each output sample is a weighted blend of
/// the two nearest input samples. Simple and good enough for test input (it slightly
/// dulls the very top end; a production resampler would use a proper filter).
pub fn resample(x: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || x.is_empty() {
        return x.to_vec();
    }
    let step = from as f64 / to as f64;
    let len = ((x.len() as f64) / step).floor() as usize;
    (0..len)
        .map(|n| {
            let pos = n as f64 * step;
            let i = pos as usize;
            let frac = (pos - i as f64) as f32;
            let a = x[i];
            let b = x.get(i + 1).copied().unwrap_or(a);
            a + (b - a) * frac
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stereo_is_averaged() {
        assert_eq!(to_mono(&[1.0, 0.0, 0.5, 0.5], 2), [0.5, 0.5]);
        assert_eq!(to_mono(&[0.1, 0.2], 1), [0.1, 0.2]);
    }

    #[test]
    fn resampling_keeps_duration_and_pitch() {
        // One second of 440 Hz at 44.1 kHz -> 48 kHz.
        let x: Vec<f32> = (0..44_100)
            .map(|i| (i as f32 * 440.0 / 44_100.0 * std::f32::consts::TAU).sin())
            .collect();
        let y = resample(&x, 44_100, 48_000);
        assert!((y.len() as i64 - 48_000).abs() <= 1, "{}", y.len());
        // Compare with an ideal 440 Hz sine at 48 kHz.
        let worst = y
            .iter()
            .enumerate()
            .map(|(i, v)| (v - (i as f32 * 440.0 / 48_000.0 * std::f32::consts::TAU).sin()).abs())
            .fold(0.0, f32::max);
        assert!(worst < 0.01, "max error {worst}");
    }

    #[test]
    fn same_rate_is_unchanged() {
        assert_eq!(resample(&[0.1, 0.2, 0.3], 48_000, 48_000), [0.1, 0.2, 0.3]);
    }
}
