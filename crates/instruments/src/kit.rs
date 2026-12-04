//! Sampled drum kits: an SFZ file and its WAVs, loaded into memory ([`SampleKit`]),
//! and the real-time player that plays them ([`KitPlayer`]).
//!
//! Loading reads files, so it happens off the audio thread (the app does it in the
//! background). The loaded kit is shared (`Arc`) by every instrument made from it;
//! the player only reads it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use dsp::Noise;

use crate::sfz;

/// One recording, mixed to mono, at the rate it was recorded at.
pub struct KitSample {
    pub data: Box<[f32]>,
    pub rate: f32,
}

/// A region ready to play: which sample, when, and how.
#[derive(Debug, Clone)]
pub struct KitRegion {
    pub sample: usize,
    pub start: usize,
    pub end: usize,
    pub lokey: u8,
    pub hikey: u8,
    pub lovel: u8,
    pub hivel: u8,
    pub seq_length: u32,
    pub seq_position: u32,
    pub lorand: f32,
    pub hirand: f32,
    pub group: i64,
    pub off_by: Option<i64>,
    pub off_fast: bool,
    /// `volume` and `amplitude` as one multiplier.
    pub gain: f32,
    pub veltrack: f32,
    /// Semitones away from the recorded pitch at `keycenter`, and per key.
    pub semitones: f32,
    pub keycenter: u8,
    pub keytrack: f32,
}

/// A loaded kit.
pub struct SampleKit {
    /// The SFZ file's name without extension, for display.
    pub name: String,
    pub path: PathBuf,
    pub samples: Vec<KitSample>,
    pub regions: Vec<KitRegion>,
    /// Which notes have at least one region.
    pub covers: [bool; 128],
}

/// A loaded kit plus what's worth telling the user.
pub struct Loaded {
    pub kit: SampleKit,
    pub warnings: Vec<String>,
}

impl SampleKit {
    /// Read an SFZ file and every WAV it uses. Slow: call off the audio thread.
    pub fn load(path: &Path) -> Result<Loaded, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
        let mut include = |name: &str| {
            let p = dir.join(name.replace('\\', "/"));
            std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))
        };
        let parsed = sfz::parse(&text, &mut include)?;
        let mut warnings = parsed.warnings;
        let mut samples: Vec<KitSample> = Vec::new();
        let mut by_path: HashMap<PathBuf, Option<usize>> = HashMap::new();
        let mut regions = Vec::new();
        let mut skipped = 0;
        for r in parsed.regions {
            let file = dir.join(&r.sample);
            let index = *by_path
                .entry(file.clone())
                .or_insert_with(|| match read_sample(&file) {
                    Ok(s) => {
                        samples.push(s);
                        Some(samples.len() - 1)
                    }
                    Err(e) => {
                        if warnings.len() < 20 {
                            warnings.push(e);
                        }
                        None
                    }
                });
            let Some(index) = index else {
                skipped += 1;
                continue;
            };
            let len = samples[index].data.len();
            let start = (r.offset as usize).min(len);
            let end = r.end.map_or(len, |e| (e as usize + 1).min(len)).max(start);
            regions.push(KitRegion {
                sample: index,
                start,
                end,
                lokey: r.lokey,
                hikey: r.hikey,
                lovel: r.lovel,
                hivel: r.hivel,
                seq_length: r.seq_length,
                seq_position: r.seq_position,
                lorand: r.lorand,
                hirand: r.hirand,
                group: r.group,
                off_by: r.off_by,
                off_fast: r.off_fast,
                gain: 10f32.powf(r.volume_db / 20.0) * r.amplitude,
                veltrack: r.veltrack,
                semitones: r.tune_cents / 100.0 + r.transpose as f32,
                keycenter: r.keycenter,
                keytrack: r.keytrack,
            });
        }
        if skipped > 0 {
            warnings.push(format!(
                "{skipped} region(s) left out (sample missing or unreadable)"
            ));
        }
        if regions.is_empty() {
            return Err(format!(
                "{}: no playable samples in this kit",
                path.display()
            ));
        }
        let mut covers = [false; 128];
        for r in &regions {
            for k in r.lokey..=r.hikey.min(127) {
                covers[k as usize] = true;
            }
        }
        let name = path
            .file_stem()
            .map_or("Kit".into(), |s| s.to_string_lossy().into_owned());
        Ok(Loaded {
            kit: SampleKit {
                name,
                path: path.to_path_buf(),
                samples,
                regions,
                covers,
            },
            warnings,
        })
    }

    /// Megabytes of sample memory, for display.
    pub fn megabytes(&self) -> f32 {
        let floats: usize = self.samples.iter().map(|s| s.data.len()).sum();
        (floats * 4) as f32 / 1_048_576.0
    }
}

fn read_sample(file: &Path) -> Result<KitSample, String> {
    let ext = file
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if ext != "wav" {
        return Err(format!(
            "{}: only WAV samples can be read so far (this kit uses .{ext})",
            file.display()
        ));
    }
    let (data, rate, channels) = engine::wav::read(file)?;
    let channels = (channels as usize).max(1);
    let mono: Box<[f32]> = data
        .chunks(channels)
        .map(|f| f.iter().sum::<f32>() / channels as f32)
        .collect();
    if mono.iter().any(|s| !s.is_finite()) {
        return Err(format!("{} contains NaN/inf samples", file.display()));
    }
    Ok(KitSample {
        data: mono,
        rate: rate as f32,
    })
}

/// Most samples sounding at once.
pub const KIT_VOICES: usize = 48;
/// A choked sound fades out over this long (`off_mode=fast`), or the longer time.
const CHOKE_FAST_MS: f32 = 5.0;
const CHOKE_NORMAL_MS: f32 = 60.0;
/// A stolen voice (all in use) fades this fast so it doesn't click.
const STEAL_MS: f32 = 2.0;

#[derive(Clone, Copy, Default)]
struct Voice {
    active: bool,
    sample: usize,
    pos: f64,
    end: f64,
    step: f64,
    gain: f32,
    /// Which level knob applies (index into the gains given to `render`).
    level: usize,
    off_by: Option<i64>,
    /// 1 while playing; falls to 0 when choked (then the voice stops).
    fade: f32,
    fade_step: f32,
    age: u64,
}

/// Plays a [`SampleKit`]. Real-time safe: voices are a fixed array.
pub struct KitPlayer {
    kit: Arc<SampleKit>,
    voices: [Voice; KIT_VOICES],
    /// Round-robin counter per key.
    seq: [u32; 128],
    dice: Noise,
    age: u64,
}

impl KitPlayer {
    pub fn new(kit: Arc<SampleKit>) -> Self {
        Self {
            kit,
            voices: [Voice::default(); KIT_VOICES],
            seq: [0; 128],
            dice: Noise::new(0x5EED),
            age: 0,
        }
    }

    pub fn kit(&self) -> &Arc<SampleKit> {
        &self.kit
    }

    pub fn covers(&self, note: u8) -> bool {
        self.kit.covers[note as usize & 127]
    }

    /// Start every region that matches this hit. `level` picks the level knob
    /// (see [`render`](Self::render)).
    pub fn hit(&mut self, note: u8, velocity: f32, sample_rate: f32, level: usize) {
        let note = note & 127;
        let vel = (velocity * 127.0).round().clamp(1.0, 127.0) as u8;
        let count = self.seq[note as usize];
        self.seq[note as usize] = count.wrapping_add(1);
        let random = (self.dice.tick() + 1.0) * 0.5;
        let kit = self.kit.clone();
        // Voices started by this same hit (layered samples) never choke each other.
        let before = self.age;
        for r in &kit.regions {
            let plays = (r.lokey..=r.hikey).contains(&note)
                && (r.lovel..=r.hivel).contains(&vel)
                && (r.seq_length <= 1 || count % r.seq_length + 1 == r.seq_position)
                && random >= r.lorand
                && random < r.hirand;
            if !plays {
                continue;
            }
            // Choke whatever this region's group cuts off (a closed hat ending an
            // open one).
            for v in self
                .voices
                .iter_mut()
                .filter(|v| v.active && v.age <= before)
            {
                if v.off_by == Some(r.group) {
                    let ms = if r.off_fast {
                        CHOKE_FAST_MS
                    } else {
                        CHOKE_NORMAL_MS
                    };
                    v.fade_step = v.fade_step.max(1.0 / (ms * 0.001 * sample_rate));
                }
            }
            let sample = &kit.samples[r.sample];
            let semis = r.semitones + (note as f32 - r.keycenter as f32) * r.keytrack / 100.0;
            let step = sample.rate as f64 / sample_rate as f64 * 2f64.powf(semis as f64 / 12.0);
            let v = vel as f32 / 127.0;
            let velocity_gain = (1.0 - r.veltrack.abs()) + r.veltrack.abs() * v * v;
            let i = self.free_voice(sample_rate);
            self.age += 1;
            self.voices[i] = Voice {
                active: true,
                sample: r.sample,
                pos: r.start as f64,
                end: r.end as f64,
                step,
                gain: r.gain * velocity_gain,
                level,
                off_by: r.off_by,
                fade: 1.0,
                fade_step: 0.0,
                age: self.age,
            };
        }
    }

    /// A voice for a new sound: a free one if there is one. If all are busy, the
    /// oldest starts a quick fade (so it's free, silently, soon) and the voice that
    /// has faded furthest is reused (the oldest, if none is fading yet).
    fn free_voice(&mut self, sample_rate: f32) -> usize {
        if let Some(i) = self.voices.iter().position(|v| !v.active) {
            return i;
        }
        // All busy: start fading the oldest one out (so it doesn't click when it's
        // reused next time) and take the one fading the furthest.
        let oldest = (0..KIT_VOICES)
            .min_by_key(|&i| self.voices[i].age)
            .unwrap_or(0);
        let quietest = (0..KIT_VOICES)
            .filter(|&i| self.voices[i].fade_step > 0.0)
            .min_by(|&a, &b| self.voices[a].fade.total_cmp(&self.voices[b].fade));
        let steal = 1.0 / (STEAL_MS * 0.001 * sample_rate);
        self.voices[oldest].fade_step = self.voices[oldest].fade_step.max(steal);
        quietest.unwrap_or(oldest)
    }

    /// Add the playing samples into `out`, times `scale`. Each voice's level knob
    /// `gains[level]` = (at the block's start, at its end) is ramped across it.
    pub fn render(&mut self, out: &mut [f32], gains: &[(f32, f32)], scale: f32) {
        let n = out.len();
        if n == 0 {
            return;
        }
        let kit = &self.kit;
        for v in self.voices.iter_mut().filter(|v| v.active) {
            let data = &kit.samples[v.sample].data;
            let (g0, g1) = gains.get(v.level).copied().unwrap_or((1.0, 1.0));
            let dg = (g1 - g0) / n as f32;
            let mut g = g0;
            for x in out.iter_mut() {
                g += dg;
                if v.pos >= v.end - 1.0 {
                    v.active = false;
                    break;
                }
                let i = v.pos as usize;
                let frac = (v.pos - i as f64) as f32;
                let a = data[i];
                let b = data[i + 1];
                *x += (a + (b - a) * frac) * v.gain * v.fade * g * scale;
                v.pos += v.step;
                if v.fade_step > 0.0 {
                    v.fade -= v.fade_step;
                    if v.fade <= 0.0 {
                        v.active = false;
                        break;
                    }
                }
            }
        }
    }

    pub fn active_voices(&self) -> usize {
        self.voices.iter().filter(|v| v.active).count()
    }

    pub fn reset(&mut self) {
        for v in &mut self.voices {
            v.active = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A kit in memory: one sample per region, `len` frames of `value` each.
    fn kit(regions: Vec<KitRegion>, values: &[f32], len: usize, rate: f32) -> Arc<SampleKit> {
        let mut covers = [false; 128];
        for r in &regions {
            for k in r.lokey..=r.hikey {
                covers[k as usize] = true;
            }
        }
        Arc::new(SampleKit {
            name: "test".into(),
            path: PathBuf::new(),
            samples: values
                .iter()
                .map(|&v| KitSample {
                    data: vec![v; len].into_boxed_slice(),
                    rate,
                })
                .collect(),
            regions,
            covers,
        })
    }

    fn region(sample: usize, key: u8) -> KitRegion {
        KitRegion {
            sample,
            start: 0,
            end: 1000,
            lokey: key,
            hikey: key,
            lovel: 1,
            hivel: 127,
            seq_length: 1,
            seq_position: 1,
            lorand: 0.0,
            hirand: 1.0,
            group: 0,
            off_by: None,
            off_fast: true,
            gain: 1.0,
            veltrack: 0.0,
            semitones: 0.0,
            keycenter: key,
            keytrack: 0.0,
        }
    }

    fn play(p: &mut KitPlayer, n: usize) -> Vec<f32> {
        let mut out = vec![0.0; n];
        p.render(&mut out, &[(1.0, 1.0)], 1.0);
        out
    }

    #[test]
    fn velocity_layers_and_round_robin_pick_the_right_sample() {
        let soft = KitRegion {
            hivel: 63,
            ..region(0, 38)
        };
        let loud_a = KitRegion {
            lovel: 64,
            seq_length: 2,
            seq_position: 1,
            ..region(1, 38)
        };
        let loud_b = KitRegion {
            lovel: 64,
            seq_length: 2,
            seq_position: 2,
            ..region(2, 38)
        };
        let mut p = KitPlayer::new(kit(
            vec![soft, loud_a, loud_b],
            &[0.1, 0.5, 0.7],
            1000,
            48_000.0,
        ));
        assert!(p.covers(38) && !p.covers(36));
        let first = |p: &mut KitPlayer, vel: f32| {
            p.hit(38, vel, 48_000.0, 0);
            let v = play(p, 4)[1];
            p.reset();
            v
        };
        assert_eq!(first(&mut p, 0.3), 0.1, "soft layer");
        // The round-robin counter counts every hit on the key (the soft one too).
        assert_eq!(first(&mut p, 0.9), 0.7);
        assert_eq!(first(&mut p, 0.9), 0.5);
        assert_eq!(first(&mut p, 0.9), 0.7);
    }

    #[test]
    fn a_closed_hat_chokes_the_open_one_without_a_click() {
        let closed = KitRegion {
            group: 1,
            ..region(0, 42)
        };
        let open = KitRegion {
            group: 2,
            off_by: Some(1),
            end: 48_000,
            ..region(1, 46)
        };
        let mut p = KitPlayer::new(kit(vec![closed, open], &[0.0, 0.5], 48_000, 48_000.0));
        p.hit(46, 1.0, 48_000.0, 0);
        play(&mut p, 100);
        p.hit(42, 1.0, 48_000.0, 0);
        let out = play(&mut p, 1000);
        // Fades over 5 ms (240 samples), smoothly.
        assert!(out[0] > 0.49);
        assert_eq!(out[400], 0.0);
        let step = out
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max);
        assert!(step < 0.01, "{step}");
    }

    #[test]
    fn other_sample_rates_and_tuning_change_the_speed() {
        // A 24 kHz sample at 48 kHz plays at half speed: 1000 frames last 2000.
        let mut p = KitPlayer::new(kit(vec![region(0, 36)], &[0.5], 1000, 24_000.0));
        p.hit(36, 1.0, 48_000.0, 0);
        let out = play(&mut p, 3000);
        assert!(out[1990] > 0.4 && out[2010] == 0.0);
        // Tuned up an octave: twice as fast.
        let up = KitRegion {
            semitones: 12.0,
            ..region(0, 36)
        };
        let mut p = KitPlayer::new(kit(vec![up], &[0.5], 1000, 48_000.0));
        p.hit(36, 1.0, 48_000.0, 0);
        let out = play(&mut p, 1000);
        assert!(out[490] > 0.4 && out[510] == 0.0);
    }

    #[test]
    fn many_hits_never_overflow_and_stay_finite() {
        let mut p = KitPlayer::new(kit(vec![region(0, 36)], &[0.5], 48_000, 48_000.0));
        for _ in 0..200 {
            p.hit(36, 1.0, 48_000.0, 0);
            let out = play(&mut p, 7);
            assert!(out.iter().all(|s| s.is_finite()));
        }
        assert!(p.active_voices() <= KIT_VOICES);
    }
}
