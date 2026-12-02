//! `render audio-loop --input voice.wav`: records two bars of the input into an audio
//! clip while a bass clip plays, then lets the recording loop three times. Exercises the
//! whole audio-clip path (record, monitor, loop, stop) through the real engine.

use std::path::Path;
use std::time::Instant;

use engine::{AudioClip, Command, Host, HostShared, apply_preset};
use instruments::INSTRUMENTS;

/// The audio track.
const AUDIO: usize = 1;
const BARS: u32 = 2;

pub fn render(input: &[f32], bpm: f64, sample_rate: u32, out: &Path) -> Result<(), String> {
    let sr = sample_rate as f32;
    let shared = HostShared::new();
    let mut host = Host::new(None, shared.clone(), sr);
    // Track 1: the example bass line, for something to sing along to.
    let info = INSTRUMENTS
        .iter()
        .find(|i| i.id == "subtractive")
        .ok_or("no subtractive synth")?;
    let mut bass = (info.create)(sr);
    if let Some(p) = info.presets.iter().find(|p| p.name == "Fat Bass") {
        apply_preset(bass.as_mut(), p);
    }
    host.set_instrument(0, Some(bass));
    host.set_track_volume(0, 0.5);
    let examples = engine::clip::examples();
    let clip = examples
        .iter()
        .find(|c| c.name == "Bass")
        .ok_or("no Bass example")?;
    host.set_clip(0, 0, Some(Box::new(clip.clone().into())));
    // Track 2: an audio track (no instrument), monitoring the input while recording.
    host.set_track_volume(AUDIO, 0.8);
    host.snap_volumes();

    let samples_per_beat = 60.0 / bpm * sample_rate as f64;
    let beats = (BARS * 4) as f64;
    let seconds = beats * 60.0 / bpm;
    let take = AudioClip::for_recording("Voice", seconds + 1.0, sr);
    let data = take.data.clone();
    shared.send(Command::SetTempo(bpm));
    shared.send(Command::SetMetronome(false));
    shared.send(Command::SetCountIn(0));
    shared.send(Command::SetTrackMonitor {
        track: AUDIO,
        on: true,
    });
    shared.send(Command::Record {
        track: AUDIO,
        slot: 0,
        clip: Box::new(take.into()),
        overdub: false,
        bars: Some(BARS),
    });
    shared.send(Command::LaunchClip { track: 0, slot: 0 });

    let at = |beat: f64| (beat * samples_per_beat).round() as usize;
    // (sample, command): monitoring off once recorded; stop after three loops.
    let mut script = [
        (
            at(beats),
            Command::SetTrackMonitor {
                track: AUDIO,
                on: false,
            },
        ),
        (at(beats * 4.0 - 2.0), Command::StopAllClips),
    ];
    let total = at(beats * 4.0) + 3 * sample_rate as usize;
    let mut padded = vec![0.0f32; total];
    let n = input.len().min(total);
    padded[..n].copy_from_slice(&input[..n]);
    let mut audio = vec![0.0f32; total];
    let start = Instant::now();
    assert_no_alloc::assert_no_alloc(|| {
        let mut pos = 0;
        let mut next = 0;
        while pos < total {
            while next < script.len() && script[next].0 <= pos {
                let cmd = std::mem::replace(&mut script[next].1, Command::StopAllClips);
                shared.send(cmd);
                next += 1;
            }
            let until = script.get(next).map_or(total, |s| s.0.min(total));
            let end = (pos + super::BLOCK).min(until).max(pos + 1).min(total);
            host.process_with_input(&padded[pos..end], &mut audio[pos..end], 1);
            pos = end;
        }
    });
    let elapsed = start.elapsed().as_secs_f64();

    // The take must be exactly the input over those two bars, sample for sample.
    let want = at(beats);
    if data.len() != want {
        return Err(format!("recorded {} samples, expected {want}", data.len()));
    }
    if let Some(i) = (0..want).find(|&i| data.get(i) != padded[i]) {
        return Err(format!("recorded sample {i} doesn't match the input"));
    }
    println!("Recording check: {want} samples match the input exactly");

    super::write_wav(out, &audio, 1, sample_rate)?;
    let secs = total as f64 / sample_rate as f64;
    println!(
        "Wrote {} ({secs:.1} s at {bpm} BPM: bars 1-2 record the input (heard live), \
         bars 3-8 loop it three times over the bass, stop at bar 9)",
        out.display()
    );
    println!(
        "CPU: {:.1} ms for {secs:.1} s = {:.0}x real time{}",
        elapsed * 1000.0,
        secs / elapsed.max(1e-9),
        if cfg!(debug_assertions) {
            " (debug build)"
        } else {
            ""
        }
    );
    Ok(())
}
