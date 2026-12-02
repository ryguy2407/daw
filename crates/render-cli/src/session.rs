//! `render session`: a little Session View performance, scripted. Four tracks play the
//! example clips; scenes are launched a beat or two before the bar line, so you can
//! hear the launch quantise make them switch exactly on the bar. It's stereo: the
//! tracks are panned to different places, and send to two return tracks (A: a hall
//! reverb, B: a dotted-eighth delay).

use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Instant;

use engine::{Command, Host, HostShared, MidiClip, apply_preset};
use instruments::INSTRUMENTS;

/// (instrument id, preset, example clip name, scenes it's in, pan, sends to A and B).
pub type TrackSpec = (
    &'static str,
    &'static str,
    &'static str,
    &'static [usize],
    f32,
    [f32; 2],
);
pub const TRACKS: [TrackSpec; 4] = [
    (
        "subtractive",
        "Fat Bass",
        "Bass",
        &[0, 1, 2],
        0.0,
        [0.0, 0.0],
    ),
    (
        "subtractive",
        "Warm Pad",
        "Chords",
        &[0, 1, 2],
        -0.5,
        [0.3, 0.0],
    ),
    ("fm", "Mission Bell", "Arpeggio", &[1, 2], 0.7, [0.5, 0.0]),
    ("fm", "Whistle", "Melody", &[2], -0.2, [0.25, 0.35]),
];

/// The return tracks: (effect id, preset), fully wet.
pub const RETURNS: [(&str, &str); 2] = [("reverb", "Hall"), ("delay", "Dotted Eighth")];

/// (beat, what to press). Each launch lands on the next bar (every 4 beats).
fn script() -> Vec<(f64, Command)> {
    vec![
        (0.0, Command::LaunchScene(0)),
        (14.0, Command::LaunchScene(1)), // starts at beat 16
        (30.5, Command::LaunchScene(2)), // starts at beat 32
        (46.0, Command::StopAllClips),   // stops at beat 48
    ]
}

pub fn render(bpm: f64, metronome: bool, sample_rate: u32, out: &Path) -> Result<(), String> {
    let sr = sample_rate as f32;
    let shared = HostShared::new();
    let mut host = Host::new(None, shared.clone(), sr);
    let examples = engine::clip::examples();
    for (i, &(id, preset)) in RETURNS.iter().enumerate() {
        let info = effects::find(id).ok_or_else(|| format!("no effect {id}"))?;
        let mut fx = (info.create)(sr);
        let p = info
            .presets
            .iter()
            .find(|p| p.name == preset)
            .ok_or_else(|| format!("no preset {preset}"))?;
        engine::apply_effect_preset(fx.as_mut(), p);
        if let Some(mix) = engine::param_index(info.params, "mix") {
            fx.set_param(mix, 1.0);
        }
        host.insert_effect(engine::return_channel(i), 0, fx)
            .map_err(|_| "couldn't add the return effect")?;
    }
    for (track, &(id, preset, clip, scenes, pan, sends)) in TRACKS.iter().enumerate() {
        let info = INSTRUMENTS
            .iter()
            .find(|i| i.id == id)
            .ok_or_else(|| format!("no instrument {id}"))?;
        let mut inst = (info.create)(sr);
        let p = info
            .presets
            .iter()
            .find(|p| p.name == preset)
            .ok_or_else(|| format!("no preset {preset}"))?;
        apply_preset(inst.as_mut(), p);
        host.set_instrument(track, Some(inst));
        // Turn the tracks down a little: four instruments add up.
        host.set_track_volume(track, 0.5);
        host.set_track_pan(track, pan);
        for (send, gain) in sends.into_iter().enumerate() {
            host.set_send(track, send, gain);
        }
        let clip: &MidiClip = examples
            .iter()
            .find(|c| c.name == clip)
            .ok_or_else(|| format!("no example clip {clip}"))?;
        for &scene in scenes {
            host.set_clip(track, scene, Some(Box::new(clip.clone().into())));
        }
    }
    host.snap_volumes();
    shared.send(Command::SetTempo(bpm));
    shared.send(Command::SetMetronome(metronome));

    let samples_per_beat = 60.0 / bpm * sample_rate as f64;
    let mut script: Vec<(usize, Command)> = script()
        .into_iter()
        .map(|(beat, cmd)| ((beat * samples_per_beat).round() as usize, cmd))
        .collect();
    // Everything stops at beat 48; then 6 s for the last notes (the bell!) to ring out.
    let total = (48.0 * samples_per_beat) as usize + 6 * sample_rate as usize;
    // Interleaved stereo: [left, right, left, right, ...].
    let mut audio = vec![0.0f32; 2 * total];
    let mut peak_voices = 0;
    let start = Instant::now();
    assert_no_alloc::assert_no_alloc(|| {
        let mut pos = 0;
        let mut next = 0;
        while pos < total {
            while next < script.len() && script[next].0 <= pos {
                // Swap the command out (leaving a harmless placeholder) so it can be
                // moved into the queue without cloning.
                let cmd = std::mem::replace(&mut script[next].1, Command::StopAllClips);
                shared.send(cmd);
                next += 1;
            }
            let until = script.get(next).map_or(total, |s| s.0.min(total));
            let end = (pos + super::BLOCK).min(until).max(pos + 1).min(total);
            host.process(&mut audio[2 * pos..2 * end], 2);
            peak_voices = peak_voices.max(shared.active_voices.load(Ordering::Relaxed));
            pos = end;
        }
    });
    let elapsed = start.elapsed().as_secs_f64();
    super::write_wav(out, &audio, 2, sample_rate)?;
    // Each track should come out where it's panned: compare the two sides.
    let side = |ch: usize| audio.iter().skip(ch).step_by(2).map(|s| s * s).sum::<f32>();
    let balance = 10.0 * (side(0) / side(1).max(1e-12)).log10();
    println!("Stereo: left is {balance:+.1} dB against right (pads left, bell right)");
    let seconds = total as f64 / sample_rate as f64;
    println!(
        "Wrote {} ({seconds:.1} s at {bpm} BPM: scene 1 at bar 1, scene 2 at bar 5, \
         scene 3 at bar 9, stop at bar 13; bass centre, pad left, bell right, whistle a \
         little left; pad, bell and whistle in the hall reverb, whistle echoing)",
        out.display()
    );
    println!(
        "CPU: {:.1} ms for {seconds:.1} s = {:.0}x real time, 4 tracks, peak {peak_voices} voices{}",
        elapsed * 1000.0,
        seconds / elapsed.max(1e-9),
        if cfg!(debug_assertions) {
            " (debug build)"
        } else {
            ""
        }
    );
    Ok(())
}
