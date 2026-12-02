//! Reading and writing WAV files: audio input (the render CLI's `--input`, the app's
//! "loop a WAV file" input), renders, and audio clips saved with a project. Not
//! real-time code: call it off the audio thread.

use std::path::Path;

/// Read any WAV (float or integer) as f32 samples in -1.0..1.0, interleaved.
/// Returns (samples, sample rate, channels).
pub fn read(path: &Path) -> Result<(Vec<f32>, u32, u16), String> {
    let err = |e: hound::Error| format!("{}: {e}", path.display());
    let mut reader = hound::WavReader::open(path).map_err(err)?;
    let spec = reader.spec();
    let samples: Result<Vec<f32>, _> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect(),
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1i64 << (spec.bits_per_sample - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.map(|v| v as f32 * scale))
                .collect()
        }
    };
    Ok((samples.map_err(err)?, spec.sample_rate, spec.channels))
}

/// Write a 32-bit float WAV (`samples` interleaved if `channels` > 1), creating its
/// folder if needed. Float keeps values above 1.0 instead of silently clamping them,
/// so nothing is lost and the render checks see exactly what the engine produced.
pub fn write(path: &Path, samples: &[f32], channels: u16, sample_rate: u32) -> Result<(), String> {
    let spec = hound::WavSpec {
        channels,
        sample_rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let err = |e: hound::Error| format!("{}: {e}", path.display());
    let mut writer = hound::WavWriter::create(path, spec).map_err(err)?;
    for &s in samples {
        writer.write_sample(s).map_err(err)?;
    }
    writer.finalize().map_err(err)
}

/// A WAV file prepared as mono input at a chosen sample rate.
pub struct MonoInput {
    pub samples: Vec<f32>,
    /// What the file was, for messages.
    pub file_rate: u32,
    pub channels: u16,
}

/// Read a WAV, mix it to mono and convert it to `sample_rate`. Rejects NaN/inf.
pub fn read_mono(path: &Path, sample_rate: u32) -> Result<MonoInput, String> {
    let (samples, file_rate, channels) = read(path)?;
    let mut mono = to_mono(&samples, channels as usize);
    if file_rate != sample_rate {
        mono = resample(&mono, file_rate, sample_rate);
    }
    if mono.iter().any(|s| !s.is_finite()) {
        return Err(format!("{} contains NaN/inf samples", path.display()));
    }
    Ok(MonoInput {
        samples: mono,
        file_rate,
        channels,
    })
}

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
