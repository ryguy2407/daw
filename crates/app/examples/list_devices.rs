//! Diagnostic: list output devices as cpal sees them, then play 1 second of silence
//! on the default device and report whether the audio callback actually ran.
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
}
