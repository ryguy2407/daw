//! Turning a project into sound: build an engine from it, and render scenes offline
//! ("export"). Used by the app's Export and by `render project`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use engine::{
    AudioClip, Clip, Command, Host, HostShared, Lane, MAX_RETURNS, MAX_SCENES, MAX_TRACKS,
    MidiClip, Placement, Quantize, return_channel,
};

use instruments::kit::SampleKit;

use crate::{ClipData, Device, Placed, Project};

/// Volume of a track at the bottom of its range is silence.
pub const MIN_DB: f32 = -60.0;

/// dB to a gain multiplier ([`MIN_DB`] and below = silent).
pub fn db_to_gain(db: f32) -> f32 {
    if db <= MIN_DB {
        0.0
    } else {
        10f32.powf(db / 20.0)
    }
}

impl ClipData {
    /// The engine clip (None for audio whose samples weren't loaded).
    pub fn to_clip(&self) -> Option<Clip> {
        match self {
            ClipData::Midi {
                name,
                length,
                notes,
            } => Some(MidiClip::new(name.clone(), *length, notes.clone()).into()),
            ClipData::Audio {
                name,
                length,
                bpm,
                gain_db,
                data: Some(data),
                ..
            } => Some(
                AudioClip {
                    gain: 10f32.powf(gain_db / 20.0),
                    tempo: Some(*bpm),
                    ..AudioClip::new(name.clone(), data.clone(), *length)
                }
                .into(),
            ),
            ClipData::Audio { data: None, .. } => None,
        }
    }

    /// For saving an engine clip.
    pub fn from_clip(clip: &Clip) -> Self {
        match clip {
            Clip::Midi(m) => ClipData::Midi {
                name: m.name.clone(),
                length: m.length,
                notes: m.notes().to_vec(),
            },
            Clip::Audio(a) => ClipData::Audio {
                name: a.name.clone(),
                length: a.length,
                bpm: a.tempo(),
                gain_db: 20.0 * a.gain.max(1e-6).log10(),
                file: String::new(),
                data: Some(a.data.clone()),
            },
        }
    }

    /// Loop length in beats.
    pub fn length(&self) -> f64 {
        match self {
            ClipData::Midi { length, .. } | ClipData::Audio { length, .. } => *length,
        }
    }
}

impl Placed {
    /// The engine placement (None for audio whose samples weren't loaded).
    pub fn to_placement(&self) -> Option<Placement> {
        Some(Placement {
            start: self.start,
            length: self.length,
            offset: self.offset,
            clip: self.clip.to_clip()?,
        })
    }

    pub fn from_placement(p: &Placement) -> Self {
        Self {
            start: p.start,
            length: p.length,
            offset: p.offset,
            clip: ClipData::from_clip(&p.clip),
        }
    }
}

/// The engine timeline for a saved one (None if it's empty).
pub fn lane(placed: &[Placed]) -> Option<Box<Lane>> {
    let lane = Lane::new(placed.iter().filter_map(Placed::to_placement).collect());
    (!lane.is_empty()).then(|| Box::new(lane))
}

/// Sampled kits loaded so far (a kit used on two tracks is loaded once).
type Kits = Vec<(PathBuf, Arc<SampleKit>)>;

/// The device's sampled kit, loaded (or None, with a warning, if it can't be).
pub fn load_kit(
    path: &Path,
    kits: &mut Kits,
    warnings: &mut Vec<String>,
) -> Option<Arc<SampleKit>> {
    if let Some((_, kit)) = kits.iter().find(|(p, _)| p == path) {
        return Some(kit.clone());
    }
    match SampleKit::load(path) {
        Ok(loaded) => {
            let name = &loaded.kit.name;
            warnings.extend(loaded.warnings.iter().map(|w| format!("Kit '{name}': {w}")));
            let kit = Arc::new(loaded.kit);
            kits.push((path.to_path_buf(), kit.clone()));
            Some(kit)
        }
        Err(e) => {
            warnings.push(format!(
                "Kit not loaded, playing the modelled kit instead: {e}"
            ));
            None
        }
    }
}

/// A new instrument with a saved device's settings (None if there's no such one).
fn instrument(
    d: &Device,
    sr: f32,
    kits: &mut Kits,
    warnings: &mut Vec<String>,
) -> Option<Box<dyn engine::Instrument>> {
    let info = instruments::find(&d.id)?;
    let kit = match &d.kit {
        Some(path) if info.uses_kits() => load_kit(path, kits, warnings),
        _ => None,
    };
    let mut inst = info.build(sr, kit.as_ref());
    let (values, _) = d.values(inst.params());
    for (id, v) in values.into_iter().enumerate() {
        inst.set_param(id, v);
    }
    Some(inst)
}

/// A new effect with a saved device's settings.
fn effect(d: &Device, sr: f32) -> Option<Box<dyn engine::Effect>> {
    let info = effects::find(&d.id)?;
    let mut fx = (info.create)(sr);
    let (values, _) = d.values(info.params);
    for (id, v) in values.into_iter().enumerate() {
        fx.set_param(id, v);
    }
    Some(fx)
}

/// Put a chain of saved effects on a mixer channel.
fn add_effects(
    host: &mut Host,
    channel: usize,
    devices: &[Device],
    sr: f32,
    warnings: &mut Vec<String>,
) {
    for (i, d) in devices.iter().enumerate() {
        match effect(d, sr) {
            Some(fx) => {
                if host.insert_effect(channel, i, fx).is_ok() {
                    host.set_effect_enabled(channel, i, d.enabled);
                }
            }
            None => warnings.push(format!("Unknown effect '{}' left out", d.id)),
        }
    }
}

/// A fresh engine playing this project (stopped, at the start). Returns it, its
/// shared state, and warnings about anything that couldn't be set up. The tempo and
/// other transport settings are queued as commands: they apply on the first
/// `process`.
pub fn build_host(p: &Project, sample_rate: f32) -> (Host, Arc<HostShared>, Vec<String>) {
    let sr = sample_rate;
    let shared = HostShared::new();
    let mut host = Host::new(None, shared.clone(), sr);
    let mut warnings = Vec::new();
    let mut kits = Kits::new();
    for (slot, t) in p.tracks.iter().take(MAX_TRACKS).enumerate() {
        if let Some(d) = &t.instrument {
            match instrument(d, sr, &mut kits, &mut warnings) {
                Some(inst) => {
                    host.set_instrument(slot, Some(inst));
                }
                None => warnings.push(format!("Track {}: unknown instrument '{}'", slot + 1, d.id)),
            }
        }
        host.set_track_volume(slot, db_to_gain(t.volume_db));
        host.set_track_pan(slot, t.pan);
        host.set_track_mute(slot, t.mute);
        host.set_track_solo(slot, t.solo);
        for (send, &db) in t.sends_db.iter().take(MAX_RETURNS).enumerate() {
            host.set_send(slot, send, db_to_gain(db));
        }
        add_effects(&mut host, slot, &t.effects, sr, &mut warnings);
        for s in &t.clips {
            if s.scene < MAX_SCENES
                && let Some(clip) = s.clip.to_clip()
            {
                host.set_clip(slot, s.scene, Some(Box::new(clip)));
            }
        }
        host.set_lane(slot, lane(&t.arrangement));
    }
    for (i, r) in p.returns.iter().take(MAX_RETURNS).enumerate() {
        let ch = return_channel(i);
        host.set_track_volume(ch, db_to_gain(r.volume_db));
        host.set_track_pan(ch, r.pan);
        host.set_track_mute(ch, r.mute);
        add_effects(&mut host, ch, &r.effects, sr, &mut warnings);
    }
    host.set_master_volume(db_to_gain(p.master_volume_db));
    host.snap_volumes();
    shared.send(Command::SetTempo(p.tempo));
    shared.send(Command::SetBeatsPerBar(p.beats_per_bar));
    (host, shared, warnings)
}

/// Bars scene `scene` lasts: its longest clip, rounded up to whole bars (at least 1).
pub fn scene_bars(p: &Project, scene: usize) -> u32 {
    let per_bar = p.beats_per_bar.max(1) as f64;
    let longest = p
        .tracks
        .iter()
        .flat_map(|t| &t.clips)
        .filter(|s| s.scene == scene)
        .map(|s| s.clip.length())
        .filter(|l| *l < engine::clip::OPEN_LENGTH)
        .fold(0.0, f64::max);
    ((longest / per_bar).ceil() as u32).max(1)
}

/// Scenes that have at least one clip, in order.
pub fn used_scenes(p: &Project) -> Vec<usize> {
    let mut scenes: Vec<usize> = p
        .tracks
        .iter()
        .flat_map(|t| t.clips.iter().map(|s| s.scene))
        .collect();
    scenes.sort_unstable();
    scenes.dedup();
    scenes
}

/// Where the arrangement ends (beats): the end of its last clip on any track.
pub fn arrangement_end(p: &Project) -> f64 {
    p.tracks
        .iter()
        .flat_map(|t| &t.arrangement)
        .map(|c| c.start + c.length)
        .fold(0.0, f64::max)
}

/// Most extra time a render runs on after the last scene, for tails to ring out.
const MAX_TAIL_SECONDS: f64 = 30.0;
/// Render quantum (frames), like a sound card's.
const BLOCK: usize = 512;

pub struct Rendered {
    /// Interleaved stereo.
    pub audio: Vec<f32>,
    pub sample_rate: u32,
    /// Seconds of tail after the last scene ended.
    pub tail_seconds: f64,
    pub warnings: Vec<String>,
}

/// Sample (at `sample_rate`) where song position `beat` falls.
fn sample_at(p: &Project, sample_rate: u32) -> impl Fn(f64) -> usize {
    let samples_per_beat = 60.0 / p.tempo.clamp(20.0, 999.0) * sample_rate as f64;
    move |beat: f64| (beat * samples_per_beat).round().max(0.0) as usize
}

/// Play the Arrangement View timeline from the start to its end, and return the sound
/// (the metronome off), carrying on until it has rung out.
pub fn render_arrangement(p: &Project, sample_rate: u32) -> Rendered {
    let at = sample_at(p, sample_rate);
    let end = at(arrangement_end(p));
    let script = vec![(0, Command::PlayFrom(0.0)), (end, Command::Stop)];
    run(p, script, end, sample_rate)
}

/// Play `plan` — (scene, bars) pairs, one after another, each starting on a bar line —
/// and return the sound (the metronome off), carrying on until it has rung out.
pub fn render(p: &Project, plan: &[(usize, u32)], sample_rate: u32) -> Rendered {
    let per_bar = p.beats_per_bar.max(1) as f64;
    let at = sample_at(p, sample_rate);
    // Launch each scene just before its bar line (launches wait for the next bar),
    // and stop everything just before the end.
    let early = (per_bar / 2.0).min(1.0);
    let mut script: Vec<(usize, Command)> = Vec::new();
    let mut bar = 0.0;
    for (i, &(scene, bars)) in plan.iter().enumerate() {
        let start = bar * per_bar;
        let when = if i == 0 { 0 } else { at(start - early) };
        script.push((when, Command::LaunchScene(scene)));
        bar += bars.max(1) as f64;
    }
    let end = at(bar * per_bar);
    script.push((at(bar * per_bar - early), Command::StopAllClips));
    run(p, script, end, sample_rate)
}

/// Render `p`, sending each scripted command at its sample, until `end` and then on
/// until the sound has rung out.
fn run(p: &Project, mut script: Vec<(usize, Command)>, end: usize, sample_rate: u32) -> Rendered {
    let (mut host, shared, warnings) = build_host(p, sample_rate as f32);
    shared.send(Command::SetMetronome(false));
    shared.send(Command::SetLaunchQuantize(Quantize::Bars(1)));
    let ring_out = sample_rate as usize; // a whole second of quiet
    let most = end + (MAX_TAIL_SECONDS * sample_rate as f64) as usize;
    let min_tail = end + sample_rate as usize / 2;
    let mut audio = vec![0.0f32; 2 * most];
    let mut total = most;
    // The same real-time code the audio thread runs: in debug builds, check it
    // doesn't allocate.
    assert_no_alloc::assert_no_alloc(|| {
        let (mut pos, mut next, mut loud_until) = (0, 0, 0);
        while pos < total {
            while next < script.len() && script[next].0 <= pos {
                let cmd = std::mem::replace(&mut script[next].1, Command::Play);
                shared.send(cmd);
                next += 1;
            }
            let until = script.get(next).map_or(total, |s| s.0.min(total));
            let stop = (pos + BLOCK).min(until).max(pos + 1).min(total);
            let block = &mut audio[2 * pos..2 * stop];
            host.process(block, 2);
            if block.iter().any(|s| s.abs() >= 1e-4) {
                loud_until = stop;
            }
            pos = stop;
            if pos >= min_tail && pos - loud_until >= ring_out {
                total = pos;
            }
        }
    });
    audio.truncate(2 * total);
    Rendered {
        tail_seconds: total.saturating_sub(end) as f64 / sample_rate as f64,
        audio,
        sample_rate,
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Placed, Slot, Track};
    use engine::ClipNote;

    fn note(start: f64) -> ClipNote {
        ClipNote {
            start,
            length: 0.5,
            note: 60,
            velocity: 1.0,
        }
    }

    fn midi(length: f64, notes: Vec<ClipNote>) -> ClipData {
        ClipData::Midi {
            name: "c".into(),
            length,
            notes,
        }
    }

    fn synth() -> Option<Device> {
        Some(Device {
            id: "subtractive".into(),
            ..Device::default()
        })
    }

    /// Times (seconds) where sound starts after at least 50 ms of silence.
    fn onsets(r: &Rendered) -> Vec<f64> {
        let left: Vec<f32> = r.audio.iter().step_by(2).copied().collect();
        (1..left.len())
            .filter(|&i| {
                left[i].abs() > 1e-3 && left[i - 2400.min(i)..i].iter().all(|s| s.abs() < 1e-3)
            })
            .map(|i| i as f64 / 48_000.0)
            .collect()
    }

    #[test]
    fn the_arrangement_renders_from_the_start_to_its_last_clip() {
        // A 1-bar clip with a note on beat 0, placed at bar 2 for 2 bars (it repeats),
        // on a timeline whose session slot holds something else entirely.
        let project = Project {
            tracks: vec![Track {
                instrument: synth(),
                clips: vec![Slot {
                    scene: 0,
                    clip: midi(4.0, vec![note(1.0)]),
                }],
                arrangement: vec![Placed {
                    start: 4.0,
                    length: 8.0,
                    offset: 0.0,
                    clip: midi(4.0, vec![note(0.0)]),
                }],
                ..Track::default()
            }],
            ..Project::default()
        };
        assert_eq!(arrangement_end(&project), 12.0);
        let r = render_arrangement(&project, 48_000);
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        // 120 BPM: bar 2 starts at 2 s, its repeat at 4 s; the song ends at 6 s.
        let got = onsets(&r);
        assert_eq!(got.len(), 2, "{got:?}");
        for (got, want) in got.iter().zip([2.0, 4.0]) {
            assert!((got - want).abs() < 0.002, "{got}");
        }
        let seconds = r.audio.len() as f64 / 2.0 / 48_000.0;
        assert!((6.5..9.0).contains(&seconds), "{seconds}");
    }

    #[test]
    fn scenes_play_in_order_for_their_bars_then_ring_out() {
        // Scene 0: one note on beat 0 of a 1-bar clip. Scene 2: a note on beat 2.
        // At 120 BPM a beat is 0.5 s; 2 bars of scene 0 then 1 of scene 2.
        let project = Project {
            tracks: vec![Track {
                instrument: synth(),
                clips: vec![
                    Slot {
                        scene: 0,
                        clip: midi(4.0, vec![note(0.0)]),
                    },
                    Slot {
                        scene: 2,
                        clip: midi(4.0, vec![note(2.0)]),
                    },
                ],
                ..Track::default()
            }],
            ..Project::default()
        };
        assert_eq!(used_scenes(&project), vec![0, 2]);
        assert_eq!(scene_bars(&project, 0), 1);
        let r = render(&project, &[(0, 2), (2, 1)], 48_000);
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        // Where notes start: the first sound after silence.
        let onsets = onsets(&r);
        // Scene 0 at 0 s and again at 2 s (its second loop); scene 2's note on beat 2
        // of bar 3 = 4 s + 1 s.
        assert_eq!(onsets.len(), 3, "{onsets:?}");
        for (got, want) in onsets.iter().zip([0.0, 2.0, 5.0]) {
            assert!((got - want).abs() < 0.002, "{onsets:?}");
        }
        assert!(
            r.tail_seconds >= 0.5 && r.tail_seconds < 3.0,
            "{}",
            r.tail_seconds
        );
    }
}
