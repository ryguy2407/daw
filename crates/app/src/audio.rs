//! Audio device handling (cpal). Kept apart from the UI so it can be swapped or
//! extended (input devices, buffer sizes) without touching UI code.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};
use engine::Host;

/// An output device the user can pick.
#[derive(Clone)]
pub struct OutputDevice {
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
pub fn list_output_devices() -> Vec<OutputDevice> {
    let host = cpal::default_host();
    let mut list: Vec<OutputDevice> = Vec::new();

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
        list.push(OutputDevice { label, id, device });
    };

    if let Some(d) = host.default_output_device() {
        push(d, true);
    }
    if let Ok(devices) = host.output_devices() {
        for d in devices {
            push(d, false);
        }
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
    // cpal calls this when something goes wrong. No printing here: just update the
    // status atomics. Only errors that really stop the stream count as failures;
    // anything else (e.g. a dropout when the stream starts) is counted as a glitch.
    let err_fn = move |err: cpal::Error| {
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
    };

    device
        .build_output_stream(*config, data_fn, err_fn, None)
        .map_err(|e| e.to_string())
}
