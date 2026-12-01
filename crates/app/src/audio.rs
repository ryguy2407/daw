//! Audio device handling (cpal): the output stream (where the sound goes) and an
//! optional input stream (a mic, for the vocoder). Kept apart from the UI.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};
use dsp::StreamResampler;
use engine::Host;

/// An audio device the user can pick (output or input).
#[derive(Clone)]
pub struct AudioDevice {
    /// Human-readable name for the picker.
    pub label: String,
    /// Stable identifier (e.g. "alsa:default"); used to remember the selection.
    pub id: String,
    pub device: cpal::Device,
}

/// All output devices on the default host, with the system default first.
///
/// The default device is added explicitly because some backends don't include it in
/// their device list. On ALSA in WSL, for example, "default" (which routes to WSLg's
/// PulseAudio) is missing and only a "discard everything" null device is listed.
pub fn list_output_devices() -> Vec<AudioDevice> {
    let host = cpal::default_host();
    let devices = host
        .output_devices()
        .map(|d| d.collect())
        .unwrap_or_default();
    device_list(host.default_output_device(), devices)
}

/// All input devices (mics, audio interfaces), with the system default first.
pub fn list_input_devices() -> Vec<AudioDevice> {
    let host = cpal::default_host();
    let devices = host
        .input_devices()
        .map(|d| d.collect())
        .unwrap_or_default();
    device_list(host.default_input_device(), devices)
}

fn device_list(default: Option<cpal::Device>, all: Vec<cpal::Device>) -> Vec<AudioDevice> {
    let mut list: Vec<AudioDevice> = Vec::new();

    let mut push = |device: cpal::Device, is_default: bool| {
        let id = device
            .id()
            .map(|i| i.to_string())
            .unwrap_or_else(|_| device.to_string());
        if list.iter().any(|d| d.id == id) {
            return; // the default device often also appears in the full list
        }
        let name = device.to_string();
        let label = if is_default {
            format!("{name} (default)")
        } else {
            name
        };
        list.push(AudioDevice { label, id, device });
    };

    if let Some(d) = default {
        push(d, true);
    }
    for d in all {
        push(d, false);
    }
    list
}

/// A running output stream. Dropping this value stops the audio.
pub struct AudioOutput {
    _stream: cpal::Stream,
    pub description: String,
    pub sample_rate: f32,
    pub status: Arc<StreamStatus>,
}

/// Written by the stream's error callback, read by the UI.
#[derive(Default)]
pub struct StreamStatus {
    /// The stream has stopped for good (device unplugged, etc.).
    pub failed: AtomicBool,
    /// Count of recoverable problems (dropouts and the like); audio keeps playing.
    pub glitches: AtomicU32,
}

impl AudioOutput {
    /// Open `device` and start playing. `make_host` is called once the sample rate is
    /// known, to build the audio-thread side (it runs here, not on the audio thread).
    pub fn start(
        device: &cpal::Device,
        make_host: impl FnOnce(f32) -> Host,
    ) -> Result<Self, String> {
        let config = device
            .default_output_config()
            .map_err(|e| format!("{device}: {e}"))?;
        let status = Arc::new(StreamStatus::default());

        let description = format!(
            "{} Hz, {} ch, {:?}",
            config.sample_rate(),
            config.channels(),
            config.sample_format()
        );
        let format = config.sample_format();
        let config: cpal::StreamConfig = config.into();
        let sample_rate = config.sample_rate as f32;
        let host = make_host(sample_rate);

        // cpal devices can want different sample types; we always generate f32 and
        // convert. `build::<T>` is one generic function compiled once per type.
        let stream = match format {
            cpal::SampleFormat::F32 => build::<f32>(device, &config, host, status.clone()),
            cpal::SampleFormat::I16 => build::<i16>(device, &config, host, status.clone()),
            cpal::SampleFormat::U16 => build::<u16>(device, &config, host, status.clone()),
            cpal::SampleFormat::I32 => build::<i32>(device, &config, host, status.clone()),
            other => return Err(format!("Unsupported sample format {other:?}")),
        }?;
        stream.play().map_err(|e| e.to_string())?;

        Ok(Self {
            _stream: stream,
            description,
            sample_rate,
            status,
        })
    }
}

/// Largest number of f32 samples we convert in one go; bigger callback buffers are
/// handled in several chunks so this scratch buffer never needs to grow.
const SCRATCH_LEN: usize = 16_384;

fn build<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    mut host: Host,
    status: Arc<StreamStatus>,
) -> Result<cpal::Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels as usize;

    // Allocated once here, on the UI thread, *before* audio starts.
    let mut scratch = vec![0.0f32; SCRATCH_LEN - SCRATCH_LEN % channels];

    // `move` hands ownership of `host` and `scratch` to the closure, which cpal then
    // runs on its audio thread. Only that thread can touch them from now on.
    let data_fn = move |out: &mut [T], _: &cpal::OutputCallbackInfo| {
        assert_no_alloc::assert_no_alloc(|| {
            for chunk in out.chunks_mut(scratch.len()) {
                let buf = &mut scratch[..chunk.len()];
                host.process(buf, channels);
                for (dst, &src) in chunk.iter_mut().zip(buf.iter()) {
                    *dst = T::from_sample(src);
                }
            }
        });
    };
    device
        .build_output_stream(*config, data_fn, error_handler(status), None)
        .map_err(|e| e.to_string())
}

/// cpal calls this when something goes wrong. No printing here: just update the status
/// atomics. Only errors that really stop the stream count as failures; anything else
/// (e.g. a dropout when the stream starts) is counted as a glitch.
fn error_handler(status: Arc<StreamStatus>) -> impl FnMut(cpal::Error) + Send + 'static {
    move |err: cpal::Error| {
        use cpal::ErrorKind::*;
        match err.kind() {
            DeviceNotAvailable | HostUnavailable | StreamInvalidated | PermissionDenied => {
                status.failed.store(true, Ordering::Relaxed);
            }
            // The OS moved us to a new default device by itself: nothing to report.
            DeviceChanged => {}
            _ => {
                status.glitches.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

/// Room in the mic -> audio thread ring buffer (about a third of a second at 48 kHz).
const INPUT_RING: usize = 16_384;

/// A running input stream (a mic). Dropping it stops recording.
pub struct AudioInput {
    _stream: cpal::Stream,
    pub description: String,
    pub status: Arc<StreamStatus>,
}

impl AudioInput {
    /// Open `device` and start streaming it, mixed to mono and converted to
    /// `out_rate`, into a ring buffer. Returns the reading end for the audio thread.
    pub fn start(
        device: &cpal::Device,
        out_rate: f32,
    ) -> Result<(Self, rtrb::Consumer<f32>), String> {
        // Prefer running the mic at the output's rate (no conversion needed), in f32
        // if offered; otherwise use the device's default and convert.
        let wanted = out_rate as cpal::SampleRate;
        let matching = device.supported_input_configs().ok().and_then(|ranges| {
            let mut ok: Vec<_> = ranges
                .filter_map(|r| r.try_with_sample_rate(wanted))
                .collect();
            ok.sort_by_key(|c| c.sample_format() != cpal::SampleFormat::F32);
            ok.into_iter().next()
        });
        let config = match matching {
            Some(c) => c,
            None => device
                .default_input_config()
                .map_err(|e| format!("{device}: {e}"))?,
        };
        let format = config.sample_format();
        let config: cpal::StreamConfig = config.into();
        let resampler = StreamResampler::new(config.sample_rate as f32, out_rate);
        let description = format!(
            "{} Hz{}, {} ch",
            config.sample_rate,
            if resampler.is_passthrough() {
                String::new()
            } else {
                format!(" -> {out_rate} Hz")
            },
            config.channels
        );
        let status = Arc::new(StreamStatus::default());
        let (tx, rx) = rtrb::RingBuffer::new(INPUT_RING);
        let st = status.clone();
        let stream = match format {
            cpal::SampleFormat::F32 => build_input::<f32>(device, &config, tx, resampler, st),
            cpal::SampleFormat::I16 => build_input::<i16>(device, &config, tx, resampler, st),
            cpal::SampleFormat::U16 => build_input::<u16>(device, &config, tx, resampler, st),
            cpal::SampleFormat::I32 => build_input::<i32>(device, &config, tx, resampler, st),
            other => return Err(format!("Unsupported input sample format {other:?}")),
        }?;
        stream.play().map_err(|e| e.to_string())?;
        Ok((
            Self {
                _stream: stream,
                description,
                status,
            },
            rx,
        ))
    }
}

fn build_input<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    mut tx: rtrb::Producer<f32>,
    mut resampler: StreamResampler,
    status: Arc<StreamStatus>,
) -> Result<cpal::Stream, String>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = (config.channels as usize).max(1);
    let overflow = status.clone();
    // Runs on cpal's input thread: the same real-time rules apply.
    let data_fn = move |data: &[T], _: &cpal::InputCallbackInfo| {
        assert_no_alloc::assert_no_alloc(|| {
            let mut dropped = false;
            for frame in data.chunks(channels) {
                let mono = frame
                    .iter()
                    .map(|&s| <f32 as FromSample<T>>::from_sample_(s))
                    .sum::<f32>()
                    / channels as f32;
                resampler.process(&[mono], |s| dropped |= tx.push(s).is_err());
            }
            if dropped {
                // Audio thread not reading (stalled or no output): count, don't wait.
                overflow.glitches.fetch_add(1, Ordering::Relaxed);
            }
        });
    };
    device
        .build_input_stream(*config, data_fn, error_handler(status), None)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::{Command, HostShared, InputSource};

    /// Needs a real mic, so it's skipped unless asked for:
    ///     cargo test -p app -- --ignored --nocapture
    /// Pulls audio from the default mic through the ring buffer into a Host, at the
    /// pace a sound card would, and checks it arrives steadily.
    #[test]
    #[ignore]
    fn live_mic_reaches_the_host() {
        let host = cpal::default_host();
        let mic = host
            .default_input_device()
            .expect("no default input device");
        let (stream, from) = AudioInput::start(&mic, 48_000.0).expect("open mic");
        println!("mic: {mic} ({})", stream.description);
        let shared = HostShared::new();
        let mut engine_host = Host::new(None, shared.clone(), 48_000.0);
        shared.send(Command::SetInput(Some(InputSource::live(from))));
        let mut out = vec![0.0f32; 480];
        let mut loudest = 0.0f32;
        // Keep pace with the clock (sleep alone runs slow): pull whatever is due.
        let start = std::time::Instant::now();
        let mut pulled = 0;
        let mut hiccup_times = Vec::new();
        while pulled < 10 * 48_000 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            let due = (start.elapsed().as_secs_f64() * 48_000.0) as usize;
            while pulled + out.len() <= due {
                let before = shared.input_glitches.load(Ordering::Relaxed);
                engine_host.process(&mut out, 1);
                pulled += out.len();
                if shared.input_glitches.load(Ordering::Relaxed) > before {
                    hiccup_times.push(format!("{:.2}s", pulled as f32 / 48_000.0));
                }
                loudest = loudest.max(shared.input_peak.get());
            }
        }
        let hiccups = shared.input_glitches.load(Ordering::Relaxed);
        println!(
            "10 s: peak {:.1} dBFS, {hiccups} hiccup(s) {hiccup_times:?}, {} stream glitch(es)",
            20.0 * loudest.max(1e-9).log10(),
            stream.status.glitches.load(Ordering::Relaxed)
        );
        assert!(loudest > 0.0, "no signal from the mic at all");
    }
}
