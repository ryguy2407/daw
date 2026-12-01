//! Offline renderer: produces WAV files so sounds can be checked without live audio.
//!
//!     cargo run -p render-cli -- tone --freq 440 --out tone.wav
//!     cargo run -p render-cli -- check some.wav

mod analysis;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use analysis::Report;
use clap::{Parser, Subcommand};
use engine::{TestTone, ToneParams};

// Same allocation checker as the app: rendering runs the exact code the audio thread
// runs, so if it allocates, debug renders abort here too and we catch it in WSL/CI.
#[cfg(debug_assertions)]
#[global_allocator]
static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;

/// Same block size a sound card typically asks for, so we exercise the same code path.
const BLOCK: usize = 512;

#[derive(Parser)]
#[command(name = "render", about = "Render instruments and effects to WAV files")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Render the sine test tone (fades in, holds, fades out).
    Tone {
        /// Frequency in Hz.
        #[arg(long, default_value_t = 440.0)]
        freq: f32,
        /// Volume in dB (0 = full scale).
        #[arg(long, default_value_t = -12.0, allow_negative_numbers = true)]
        volume: f32,
        /// Length in seconds.
        #[arg(long, default_value_t = 2.0)]
        seconds: f32,
        #[arg(long, default_value_t = 48_000)]
        sample_rate: u32,
        /// Output WAV file.
        #[arg(long, short)]
        out: PathBuf,
    },
    /// Analyse an existing WAV file with the same automatic checks.
    Check { file: PathBuf },
}

fn main() -> ExitCode {
    let result = match Cli::parse().command {
        Command::Tone {
            freq,
            volume,
            seconds,
            sample_rate,
            out,
        } => render_tone(freq, volume, seconds, sample_rate, &out),
        Command::Check { file } => check_file(&file),
    };
    // `ExitCode` lets scripts and CI tell pass (0) from fail (1).
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Render, write, read back and check. Returns Ok(passed).
fn render_tone(
    freq: f32,
    volume_db: f32,
    seconds: f32,
    sample_rate: u32,
    out: &Path,
) -> Result<bool, String> {
    let params = Arc::new(ToneParams::default());
    params.freq.set(freq);
    params.volume.set(10f32.powf(volume_db / 20.0));
    params.playing.store(true, Ordering::Relaxed);
    let mut tone = TestTone::new(params.clone(), sample_rate as f32);

    let total = (seconds * sample_rate as f32) as usize;
    // Release "Stop" 100 ms before the end so the fade-out is part of the file.
    let stop_at = total.saturating_sub(sample_rate as usize / 10);
    // Allocate the whole output up front; the render loop below must not allocate.
    let mut audio = vec![0.0f32; total];

    let start = Instant::now();
    assert_no_alloc::assert_no_alloc(|| {
        for (i, block) in audio.chunks_mut(BLOCK).enumerate() {
            if i * BLOCK >= stop_at {
                params.playing.store(false, Ordering::Relaxed);
            }
            tone.process(block, 1);
        }
    });
    let elapsed = start.elapsed().as_secs_f64();

    write_wav(out, &audio, sample_rate)?;
    println!(
        "Wrote {} ({seconds} s, {sample_rate} Hz, mono, 32-bit float)",
        out.display()
    );
    println!(
        "CPU: rendered {seconds} s in {:.2} ms = {:.0}x faster than real time{}",
        elapsed * 1000.0,
        seconds as f64 / elapsed.max(1e-9),
        if cfg!(debug_assertions) {
            " (debug build; use --release for real numbers)"
        } else {
            ""
        }
    );
    // Check what's actually on disk, not just what's in memory.
    check_file(out)
}

fn check_file(path: &Path) -> Result<bool, String> {
    let (samples, sample_rate, channels) = read_wav(path)?;
    let report = Report::analyse(&samples);
    println!(
        "Checks for {} ({:.2} s, {sample_rate} Hz, {channels} ch):",
        path.display(),
        samples.len() as f32 / (sample_rate as f32 * channels as f32)
    );
    print!("{report}");
    let passed = report.passed();
    println!(
        "{}",
        if passed {
            "All checks passed."
        } else {
            "SOME CHECKS FAILED."
        }
    );
    Ok(passed)
}

fn write_wav(path: &Path, samples: &[f32], sample_rate: u32) -> Result<(), String> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate,
        bits_per_sample: 32,
        // Float WAVs keep values above 1.0 instead of silently clamping them, so the
        // clipping check sees exactly what the engine produced.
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

/// Read any WAV (float or integer) as f32 samples in -1.0..1.0, interleaved.
fn read_wav(path: &Path) -> Result<(Vec<f32>, u32, u16), String> {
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
