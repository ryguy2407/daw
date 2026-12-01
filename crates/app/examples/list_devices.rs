//! Diagnostic: list output devices as cpal sees them, then play 1 second of silence
//! on the default device and report whether the audio callback actually ran. Then the
//! same for input: list mics and record 1 second from the default one, reporting how
//! loud it was (so you can tell "no mic access" from "mic works but is silent").
//!
//!     cargo run -p app --example list_devices

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

fn main() {
    let host = cpal::default_host();
    println!("host: {:?}", host.id());
    let Some(default) = host.default_output_device() else {
        println!("no default output device");
        return;
    };
    println!(
        "default: {default} [{:?}]",
        default.id().map(|i| i.to_string())
    );
    if let Ok(devices) = host.output_devices() {
        for d in devices {
            println!("listed:  {d} [{:?}]", d.id().map(|i| i.to_string()));
        }
    }

    let config = match default.default_output_config() {
        Ok(c) => c,
        Err(e) => return println!("default config error: {e}"),
    };
    println!("default config: {config:?}");
    let calls = Arc::new(AtomicUsize::new(0));
    let c = calls.clone();
    let stream = default.build_output_stream(
        config.config(),
        move |out: &mut [f32], _: &cpal::OutputCallbackInfo| {
            out.fill(0.0);
            c.fetch_add(1, Ordering::Relaxed);
        },
        |e| eprintln!("stream error: {e}"),
        None,
    );
    match stream {
        Ok(s) => {
            s.play().expect("play");
            std::thread::sleep(std::time::Duration::from_secs(1));
            println!("callbacks in 1 s: {}", calls.load(Ordering::Relaxed));
        }
        Err(e) => println!("build stream error: {e}"),
    }
    check_input(&host);
}

fn check_input(host: &cpal::Host) {
    println!();
    let Some(mic) = host.default_input_device() else {
        println!("no default input device");
        return;
    };
    println!(
        "default input: {mic} [{:?}]",
        mic.id().map(|i| i.to_string())
    );
    if let Ok(devices) = host.input_devices() {
        for d in devices {
            println!("listed input:  {d} [{:?}]", d.id().map(|i| i.to_string()));
        }
    }
    let config = match mic.default_input_config() {
        Ok(c) => c,
        Err(e) => return println!("default input config error: {e}"),
    };
    println!("default input config: {config:?}");
    if config.sample_format() != cpal::SampleFormat::F32 {
        return println!("(not f32: skipping the recording test)");
    }
    let calls = Arc::new(AtomicUsize::new(0));
    // Peak level, stored as f32 bits.
    let peak = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let (c, p) = (calls.clone(), peak.clone());
    let stream = mic.build_input_stream(
        config.config(),
        move |data: &[f32], _: &cpal::InputCallbackInfo| {
            let block = data.iter().fold(0.0f32, |m, s| m.max(s.abs()));
            let old = f32::from_bits(p.load(Ordering::Relaxed));
            p.store(old.max(block).to_bits(), Ordering::Relaxed);
            c.fetch_add(1, Ordering::Relaxed);
        },
        |e| eprintln!("input stream error: {e}"),
        None,
    );
    match stream {
        Ok(s) => {
            s.play().expect("play");
            println!("recording 1 s: say something...");
            std::thread::sleep(std::time::Duration::from_secs(1));
            let level = f32::from_bits(peak.load(Ordering::Relaxed));
            println!(
                "input callbacks in 1 s: {}, peak {:.1} dBFS",
                calls.load(Ordering::Relaxed),
                20.0 * level.max(1e-9).log10()
            );
        }
        Err(e) => println!("build input stream error: {e}"),
    }
}
