//! Electric piano: a physical-ish model of tine and reed electric pianos. 16 voices.
//!
//! Signal flow per voice:
//!   mallet pulse --> tine + tone bar + bell resonators --> pickup curve --> out
//!   mallet / damper noise ---------------------------------------------^
//!
//! * **Mallet**: a short, soft bump of force. Stiffer mallets and harder hits make a
//!   shorter bump, and a shorter bump has more high frequencies in it, so it sets off
//!   the bell overtone more: brighter.
//! * **Fork**: three [`Resonator`]s ("modes"). The tine rings at the note's pitch, the
//!   tone bar at the same pitch but much longer (the long tail), and the bell is the
//!   tine's own higher, inharmonic overtone (about 7× the pitch) that dies quickly.
//!   Low notes ring longer than high ones.
//! * **Damper**: letting go of the key presses felt on the tine: everything dies fast.
//! * **Pickup**: where the character comes from. The tine's movement goes through a
//!   curve that isn't a straight line, which adds harmonics. Bigger swings (louder
//!   notes, more Drive) go further round the curve, so loud notes bark and soft notes
//!   stay clean, like the real thing. *Tine* is a magnetic pickup (the field falls off
//!   either side of the pickup); *Reed* is electrostatic (a capacitor whose plate the
//!   reed swings towards: nasal, odd). *Symmetry* is how far off-centre the tine sits:
//!   off-centre gives the classic bark, dead centre gives a hollow octave sound.

use dsp::{DcBlocker, Noise, Resonator, SineOsc, Smoother, Svf, SvfCoeffs, midi_to_hz};
use engine::{Curve, Instrument, ParamDef, Preset, Unit};

use crate::InstrumentInfo;
use crate::common::{VoiceState, db_to_gain, p, pick_voice};

pub const INFO: InstrumentInfo = InstrumentInfo {
    id: "epiano",
    name: "Electric Piano",
    description: "Modelled tine and reed electric pianos: mallet, fork, damper, pickup",
    create: |sr| Box::new(EPiano::new(sr)),
    presets: PRESETS,
    uses_input: false,
    drums: false,
    make_clip: None,
    xy_pad: None,
    create_with_kit: None,
};

const MAX_VOICES: usize = 16;
const VOICE_GAIN: f32 = 0.1;
/// The bell overtone, as a multiple of the note's pitch. A plain bar clamped at one
/// end would give 6.27; the tine's tuning spring pushes it up a bit.
const BELL_RATIO: f32 = 7.1;
/// A stiffer, higher mode moves less for the same hit.
const BELL_LEVEL: f32 = 0.5;
/// How long the bell rings, compared with the tine.
const BELL_DECAY: f32 = 0.12;
/// Ringing time halves every this many semitones up.
const DECAY_HALVING: f32 = 18.0;
/// A stolen voice fades out this fast before its new note starts.
const STEAL_MS: f32 = 3.0;
/// A voice below this level (with its key up and no noise left) is finished.
const SILENT: f32 = 1e-4;

const STIFFNESS: usize = 0;
const FORCE: usize = 1;
const NOISE: usize = 2;
const TINE_DECAY: usize = 3;
const BELL: usize = 4;
const TONE_LEVEL: usize = 5;
const TONE_DECAY: usize = 6;
const RELEASE: usize = 7;
const DAMPER_NOISE: usize = 8;
const PICKUP: usize = 9;
const SYMMETRY: usize = 10;
const DISTANCE: usize = 11;
const DRIVE: usize = 12;
const TONE: usize = 13;
const TREMOLO: usize = 14;
const TREM_RATE: usize = 15;
const VOLUME: usize = 16;

static PARAMS: &[ParamDef] = &[
    // Mallet
    p(
        "stiffness",
        "Stiffness",
        0.0,
        1.0,
        0.5,
        Unit::Percent,
        Curve::Linear,
    ),
    // How much harder playing changes the sound (louder and brighter).
    p(
        "force",
        "Force",
        0.0,
        1.0,
        0.7,
        Unit::Percent,
        Curve::Linear,
    ),
    p(
        "noise",
        "Mallet Noise",
        0.0,
        1.0,
        0.15,
        Unit::Percent,
        Curve::Linear,
    ),
    // Fork
    p(
        "tine_decay",
        "Tine Decay",
        200.0,
        10_000.0,
        1_800.0,
        Unit::Ms,
        Curve::Log,
    ),
    p("bell", "Bell", 0.0, 1.0, 0.35, Unit::Percent, Curve::Linear),
    p(
        "tone_level",
        "Tone Bar",
        0.0,
        1.0,
        0.5,
        Unit::Percent,
        Curve::Linear,
    ),
    p(
        "tone_decay",
        "Tone Decay",
        500.0,
        20_000.0,
        6_000.0,
        Unit::Ms,
        Curve::Log,
    ),
    // Damper
    p(
        "release",
        "Release",
        10.0,
        2_000.0,
        120.0,
        Unit::Ms,
        Curve::Log,
    ),
    p(
        "damper_noise",
        "Damper Noise",
        0.0,
        1.0,
        0.2,
        Unit::Percent,
        Curve::Linear,
    ),
    // Pickup
    p(
        "pickup",
        "Pickup",
        0.0,
        1.0,
        0.0,
        Unit::Choice(&["Tine", "Reed"]),
        Curve::Linear,
    ),
    p(
        "symmetry",
        "Symmetry",
        -1.0,
        1.0,
        0.5,
        Unit::None,
        Curve::Linear,
    ),
    p(
        "distance",
        "Distance",
        0.0,
        1.0,
        0.5,
        Unit::Percent,
        Curve::Linear,
    ),
    p(
        "drive",
        "Drive",
        0.0,
        1.0,
        0.5,
        Unit::Percent,
        Curve::Linear,
    ),
    // Output
    p(
        "tone",
        "Tone",
        500.0,
        18_000.0,
        9_000.0,
        Unit::Hz,
        Curve::Log,
    ),
    p(
        "tremolo",
        "Tremolo",
        0.0,
        1.0,
        0.0,
        Unit::Percent,
        Curve::Linear,
    ),
    p(
        "trem_rate",
        "Trem Rate",
        0.5,
        12.0,
        5.0,
        Unit::Hz,
        Curve::Log,
    ),
    p(
        "volume",
        "Volume",
        -60.0,
        0.0,
        -6.0,
        Unit::Db,
        Curve::Linear,
    ),
];

static PRESETS: &[Preset] = &[
    Preset {
        // The default: round and warm when played softly, barks when you dig in.
        name: "Classic Tine",
        values: &[],
    },
    Preset {
        // Hard mallets, tine closer and further off-centre: growls even at medium
        // velocity. The rock/funk sound.
        name: "Barking Tine",
        values: &[
            ("stiffness", 0.75),
            ("force", 0.85),
            ("noise", 0.25),
            ("bell", 0.45),
            ("symmetry", 0.7),
            ("distance", 0.25),
            ("drive", 0.7),
            ("tone", 12_000.0),
            ("volume", -8.0),
        ],
    },
    Preset {
        // Soft mallets, pickup far away, rolled-off top: a dark ballad piano with a
        // slow, wide tremolo.
        name: "Mellow Ballad",
        values: &[
            ("stiffness", 0.2),
            ("force", 0.5),
            ("noise", 0.05),
            ("bell", 0.15),
            ("tone_level", 0.7),
            ("tone_decay", 9_000.0),
            ("symmetry", 0.35),
            ("distance", 0.8),
            ("drive", 0.3),
            ("tone", 3_000.0),
            ("tremolo", 0.3),
            ("trem_rate", 3.5),
        ],
    },
    Preset {
        // Hard mallet, lots of bell, almost no bark: glassy, like the 80s FM pianos.
        name: "Glass Tine",
        values: &[
            ("stiffness", 0.9),
            ("bell", 0.9),
            ("tine_decay", 2_500.0),
            ("tone_level", 0.3),
            ("symmetry", 0.15),
            ("distance", 0.9),
            ("drive", 0.25),
            ("tone", 16_000.0),
            ("volume", -8.0),
        ],
    },
    Preset {
        // Reed piano: nasal and quick to die away, with the built-in tremolo.
        name: "Reed Pop",
        values: &[
            ("pickup", 1.0),
            ("stiffness", 0.6),
            ("noise", 0.2),
            ("tine_decay", 1_200.0),
            ("bell", 0.25),
            ("tone_level", 0.25),
            ("tone_decay", 2_500.0),
            ("release", 80.0),
            ("symmetry", 0.2),
            ("distance", 0.45),
            ("drive", 0.55),
            ("tone", 7_000.0),
            ("tremolo", 0.4),
            ("trem_rate", 5.5),
            ("volume", -7.0),
        ],
    },
    Preset {
        // The reed driven hard: a gritty, distorted reed piano.
        name: "Reed Grit",
        values: &[
            ("pickup", 1.0),
            ("stiffness", 0.7),
            ("force", 0.75),
            ("noise", 0.3),
            ("tine_decay", 1_000.0),
            ("bell", 0.3),
            ("tone_level", 0.2),
            ("tone_decay", 2_000.0),
            ("release", 70.0),
            ("symmetry", 0.45),
            ("distance", 0.2),
            ("drive", 0.9),
            ("tone", 6_000.0),
            ("volume", -9.0),
        ],
    },
];

/// The pickup's shape: what it outputs for a tine `u` away from rest.
#[derive(Debug, Clone, Copy)]
struct Pickup {
    reed: bool,
    /// Tine's offset from the pickup's centre.
    offset: f32,
    /// Gap between tine and pickup.
    gap: f32,
    /// Divide by this so different settings come out about as loud.
    norm: f32,
}

impl Pickup {
    fn new(reed: bool, symmetry: f32, distance: f32, swing: f32) -> Self {
        let gap = 0.25 * 8f32.powf(distance);
        let mut p = Self {
            reed,
            offset: symmetry * gap * 0.6,
            gap,
            norm: 1.0,
        };
        // How loud a medium-hard note comes out (its RMS, from 16 points round one
        // cycle), so moving these knobs changes the tone more than the volume.
        let a = 0.5 * swing;
        let power = (0..16)
            .map(|i| {
                p.shape(a * (std::f32::consts::TAU * i as f32 / 16.0).sin())
                    .powi(2)
            })
            .sum::<f32>()
            / 16.0;
        p.norm = (power.sqrt() / (0.5 * std::f32::consts::SQRT_2)).max(1e-6);
        p
    }

    /// Raw curve, 0 at rest.
    #[inline]
    fn shape(&self, u: f32) -> f32 {
        self.curve(u) - self.curve(0.0)
    }

    #[inline]
    fn curve(&self, u: f32) -> f32 {
        if self.reed {
            // A capacitor: output grows as 1/gap. The reed can't touch the plate, so
            // its reach is softly limited to 90 % of the gap.
            let reach = 0.9 * self.gap;
            let x = reach * ((u + self.offset) / reach).tanh();
            self.gap / (self.gap - x)
        } else {
            // A magnet's field, strongest where the tine lines up with the pickup.
            let q = (u - self.offset) / self.gap;
            1.0 / (1.0 + q * q)
        }
    }

    #[inline]
    fn tick(&self, u: f32) -> f32 {
        self.shape(u) / self.norm
    }
}

struct Voice {
    note: u8,
    age: u64,
    held: bool,
    /// Making sound (or about to).
    active: bool,
    tine: Resonator,
    tone: Resonator,
    bell: Resonator,
    /// Bell is above the highest frequency we can play: skip it.
    bell_on: bool,
    /// Mallet pulse: samples done, length, size.
    pulse_pos: usize,
    pulse_len: usize,
    pulse_amp: f32,
    /// Mallet or damper noise: level, fall per sample, colour.
    noise_env: f32,
    noise_decay: f32,
    noise_filter: Svf,
    noise_coeffs: SvfCoeffs,
    /// Fades a stolen voice out; then `pending` starts.
    fade: f32,
    pending: Option<(u8, f32)>,
    /// Samples until the next "is it finished?" check.
    check: u32,
}

impl Voice {
    fn new() -> Self {
        Self {
            note: 0,
            age: 0,
            held: false,
            active: false,
            tine: Resonator::new(),
            tone: Resonator::new(),
            bell: Resonator::new(),
            bell_on: false,
            pulse_pos: 0,
            pulse_len: 0,
            pulse_amp: 0.0,
            noise_env: 0.0,
            noise_decay: 0.0,
            noise_filter: Svf::new(),
            noise_coeffs: SvfCoeffs::default(),
            fade: 1.0,
            pending: None,
            check: 0,
        }
    }

    fn level(&self) -> f32 {
        self.tine.amplitude() + self.tone.amplitude()
    }

    fn silence(&mut self) {
        self.active = false;
        self.held = false;
        self.pending = None;
        self.tine.reset();
        self.tone.reset();
        self.bell.reset();
        self.pulse_pos = self.pulse_len;
        self.noise_env = 0.0;
        self.noise_filter.reset();
        self.fade = 1.0;
    }
}

pub struct EPiano {
    sample_rate: f32,
    values: [f32; PARAMS.len()],
    voices: [Voice; MAX_VOICES],
    next_age: u64,
    noise: Noise,
    lfo: SineOsc,
    tone: Svf,
    dc: DcBlocker,
    pickup: Pickup,
    // Smoothed so turning knobs while notes play doesn't zipper or click.
    symmetry: Smoother,
    distance: Smoother,
    swing: Smoother,
    cutoff: Smoother,
    gain: Smoother,
}

impl EPiano {
    pub fn new(sample_rate: f32) -> Self {
        let mut s = Self {
            sample_rate,
            values: [0.0; PARAMS.len()],
            voices: std::array::from_fn(|_| Voice::new()),
            next_age: 0,
            noise: Noise::new(0xe1ec),
            lfo: SineOsc::new(sample_rate),
            tone: Svf::new(),
            dc: DcBlocker::new(sample_rate),
            pickup: Pickup::new(false, 0.0, 0.5, 1.0),
            symmetry: Smoother::new(0.0, 30.0, sample_rate),
            distance: Smoother::new(0.0, 30.0, sample_rate),
            swing: Smoother::new(0.0, 30.0, sample_rate),
            cutoff: Smoother::new(1000.0, 30.0, sample_rate),
            gain: Smoother::new(0.0, 20.0, sample_rate),
        };
        for (i, p) in PARAMS.iter().enumerate() {
            s.set_param(i, p.default);
        }
        s.snap_smoothers();
        s
    }

    fn snap_smoothers(&mut self) {
        let v = self.values;
        self.symmetry.snap(v[SYMMETRY]);
        self.distance.snap(v[DISTANCE]);
        self.swing.snap(swing(v[DRIVE]));
        self.cutoff.snap(v[TONE]);
        self.gain.snap(db_to_gain(v[VOLUME]));
        self.update_pickup();
    }

    fn update_pickup(&mut self) {
        self.pickup = Pickup::new(
            self.values[PICKUP] >= 0.5,
            self.symmetry.current(),
            self.distance.current(),
            self.swing.current(),
        );
    }

    /// Strike: start the mallet on voice `i` (which keeps ringing if it already was).
    fn strike(&mut self, i: usize, note: u8, velocity: f32) {
        let vals = self.values;
        let sr = self.sample_rate;
        let force = vals[FORCE];
        let vel = velocity.clamp(0.0, 1.0);
        let age = self.next_age;
        self.next_age += 1;
        // Contact time: 4 ms (soft) .. 0.3 ms (hard), shorter when hit harder and
        // in the treble (where the real hammer tips are harder too).
        let contact_ms = 4.0
            * (0.3f32 / 4.0).powf(vals[STIFFNESS])
            * (1.0 - 0.5 * vel * force)
            * 0.5f32.powf((note as f32 - 60.0) / 24.0);
        let len = ((contact_ms * 0.001 * sr) as usize).clamp(2, (0.01 * sr) as usize);
        // Force 0: every note equally loud; 1: soft notes ~20 dB quieter.
        let loud = vel.powf(2.0 * force);
        let hz = midi_to_hz(note as f32);

        let v = &mut self.voices[i];
        v.note = note;
        v.age = age;
        v.held = true;
        v.active = true;
        v.pulse_pos = 0;
        v.pulse_len = len;
        v.pulse_amp = loud;
        // Mallet noise: a few ms of hiss around a couple of kHz above the note.
        v.noise_env = vals[NOISE] * loud * 0.5;
        v.noise_decay = 0.001f32.powf(1.0 / (0.008 * sr));
        v.noise_coeffs = SvfCoeffs::new((hz * 4.0).clamp(1_500.0, 6_000.0), 1.2, sr);
        v.check = 0;
        tune(&vals, sr, v);
    }

    fn render_voice(&mut self, i: usize, noise: &[f32], out: &mut [f32]) {
        let sr = self.sample_rate;
        let bell = self.values[BELL];
        let tone_level = self.values[TONE_LEVEL];
        let pickup = self.pickup;
        let swing = self.swing.current();
        let fade_step = 1000.0 / (STEAL_MS * sr);
        let v = &mut self.voices[i];
        for (o, &n) in out.iter_mut().zip(noise) {
            // A raised-cosine bump with area `pulse_amp`.
            let push = if v.pulse_pos < v.pulse_len {
                let len = v.pulse_len as f32;
                let ph = (v.pulse_pos as f32 + 0.5) / len;
                v.pulse_pos += 1;
                v.pulse_amp * (1.0 - (std::f32::consts::TAU * ph).cos()) / len
            } else {
                0.0
            };
            let mut x = v.tine.tick(push) + tone_level * v.tone.tick(push);
            if v.bell_on {
                x += bell * BELL_LEVEL * v.bell.tick(push);
            }
            let mut y = pickup.tick(x * swing);
            if v.noise_env > 1e-5 {
                y += v.noise_env * v.noise_filter.tick(n, &v.noise_coeffs).1 * 2.0;
                v.noise_env *= v.noise_decay;
            }
            if v.pending.is_some() {
                v.fade = (v.fade - fade_step).max(0.0);
            }
            *o += y * v.fade;
        }
    }
}

/// Drive knob → how far a full-force tine swings, measured in pickup gaps.
fn swing(drive: f32) -> f32 {
    0.1 * 10f32.powf(drive)
}

/// Ringing times for `note`: (tine, tone bar). Higher notes die away sooner.
fn decays(values: &[f32], note: u8) -> (f32, f32) {
    let k = 0.5f32.powf((note as f32 - 60.0) / DECAY_HALVING);
    (values[TINE_DECAY] * k, values[TONE_DECAY] * k)
}

/// Set a voice's resonators for its note and whether its key is down.
fn tune(values: &[f32], sr: f32, v: &mut Voice) {
    let (mut tine, mut tone) = decays(values, v.note);
    let mut bell = tine * BELL_DECAY;
    if !v.held {
        // Damped: everything dies away within the release time.
        let rel = values[RELEASE];
        (tine, tone, bell) = (rel.min(tine), rel.min(tone), rel.min(bell));
    }
    let freq = midi_to_hz(v.note as f32);
    v.tine.set(freq, tine, sr);
    v.tone.set(freq, tone, sr);
    v.bell.set(freq * BELL_RATIO, bell, sr);
    v.bell_on = freq * BELL_RATIO < sr * 0.45;
}

impl Instrument for EPiano {
    fn name(&self) -> &str {
        INFO.name
    }

    fn params(&self) -> &'static [ParamDef] {
        PARAMS
    }

    fn set_sample_rate(&mut self, sr: f32) {
        self.sample_rate = sr;
        self.lfo.set_sample_rate(sr);
        self.dc.set_sample_rate(sr);
        for s in [
            &mut self.symmetry,
            &mut self.distance,
            &mut self.swing,
            &mut self.cutoff,
            &mut self.gain,
        ] {
            s.set_sample_rate(sr);
        }
        self.reset();
    }

    fn note_on(&mut self, note: u8, velocity: f32) {
        let i = pick_voice(note, MAX_VOICES, |i| {
            let v = &self.voices[i];
            VoiceState {
                note: v.pending.map_or(v.note, |(n, _)| n),
                active: v.active,
                releasing: !v.held,
                level: v.level(),
                age: v.age,
            }
        });
        let v = &mut self.voices[i];
        if v.active && v.note != note && v.level() > SILENT {
            // Stolen while ringing a different pitch: fade it out quickly first.
            v.pending = Some((note, velocity));
            v.held = true;
            v.age = self.next_age;
            self.next_age += 1;
        } else {
            // Free, or the same note again: hit it (a ringing tine just gets hit again).
            v.pending = None;
            self.strike(i, note, velocity);
        }
    }

    fn note_off(&mut self, note: u8) {
        let damper = self.values[DAMPER_NOISE];
        let sr = self.sample_rate;
        for v in &mut self.voices {
            if let Some((n, _)) = v.pending {
                if n == note {
                    v.pending = None;
                    v.silence();
                }
                continue;
            }
            if v.active && v.held && v.note == note {
                v.held = false;
                // The felt landing on the tine: a soft, low thump.
                let hz = midi_to_hz(note as f32);
                v.noise_env = damper * v.level().min(1.0) * 0.15;
                v.noise_decay = 0.001f32.powf(1.0 / (0.03 * sr));
                v.noise_coeffs = SvfCoeffs::new((hz * 2.0).clamp(200.0, 1_200.0), 1.5, sr);
                tune(&self.values, sr, v);
            }
        }
    }

    fn set_param(&mut self, id: usize, value: f32) {
        let Some(def) = PARAMS.get(id) else { return };
        let value = if value.is_finite() {
            value.clamp(def.min, def.max)
        } else {
            def.default
        };
        self.values[id] = value;
        match id {
            SYMMETRY => self.symmetry.set_target(value),
            DISTANCE => self.distance.set_target(value),
            DRIVE => self.swing.set_target(swing(value)),
            TONE => self.cutoff.set_target(value),
            VOLUME => self.gain.set_target(db_to_gain(value)),
            PICKUP => self.update_pickup(),
            TINE_DECAY | TONE_DECAY | RELEASE => {
                for v in self.voices.iter_mut().filter(|v| v.active) {
                    tune(&self.values, self.sample_rate, v);
                }
            }
            _ => {}
        }
    }

    fn process(&mut self, _audio_in: &[f32], out: &mut [f32]) {
        out.fill(0.0);
        let sr = self.sample_rate;
        // Work in short pieces: the pickup curve is updated from the smoothed knobs
        // between them (it's a few divisions, too many to redo every sample).
        const PIECE: usize = 32;
        let mut noise = [0.0f32; PIECE];
        for chunk in out.chunks_mut(PIECE) {
            let n = chunk.len();
            let knobs = [&mut self.symmetry, &mut self.distance, &mut self.swing];
            if knobs.iter().any(|k| !k.is_settled()) {
                for k in knobs {
                    for _ in 0..n {
                        k.tick();
                    }
                }
                self.update_pickup();
            }
            for x in &mut noise[..n] {
                *x = self.noise.tick();
            }
            for i in 0..MAX_VOICES {
                if !self.voices[i].active {
                    continue;
                }
                self.render_voice(i, &noise[..n], chunk);
                let v = &mut self.voices[i];
                // Stolen voice faded out: start its new note.
                if v.fade <= 0.0
                    && let Some((note, vel)) = v.pending.take()
                {
                    v.silence();
                    self.strike(i, note, vel);
                    continue;
                }
                v.check += n as u32;
                if v.check >= 256 {
                    v.check = 0;
                    let done_pulse = v.pulse_pos >= v.pulse_len;
                    if done_pulse && v.noise_env <= 1e-5 && v.level() < SILENT {
                        v.silence();
                    }
                }
            }
            let rate = self.values[TREM_RATE];
            let depth = self.values[TREMOLO];
            for x in chunk.iter_mut() {
                let cutoff = self.cutoff.tick();
                let lfo = self.lfo.tick(rate);
                let trem = 1.0 - depth * 0.5 * (1.0 - lfo);
                let y = self.tone.lowpass(self.dc.tick(*x), cutoff, 0.0, sr);
                *x = y * VOICE_GAIN * self.gain.tick() * trem;
            }
        }
    }

    fn reset(&mut self) {
        for v in &mut self.voices {
            v.silence();
        }
        self.tone.reset();
        self.dc.reset();
    }

    fn max_voices(&self) -> usize {
        MAX_VOICES
    }

    fn active_voices(&self) -> usize {
        self.voices.iter().filter(|v| v.active).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::apply_preset;

    const SR: f32 = 48_000.0;

    /// Level (dB, relative to full scale) of harmonic `h` of `hz` in `x`.
    fn harmonic_db(x: &[f32], hz: f32, h: usize) -> f32 {
        let w = std::f32::consts::TAU * hz * h as f32 / SR;
        let (mut re, mut im) = (0.0f32, 0.0f32);
        for (i, &s) in x.iter().enumerate() {
            // Hann window, so neighbours don't leak in.
            let win = 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / x.len() as f32).cos();
            re += s * win * (w * i as f32).cos();
            im += s * win * (w * i as f32).sin();
        }
        20.0 * ((re * re + im * im).sqrt() * 4.0 / x.len() as f32)
            .max(1e-9)
            .log10()
    }

    fn play(ep: &mut EPiano, note: u8, vel: f32, samples: usize) -> Vec<f32> {
        let mut buf = vec![0.0; samples];
        ep.note_on(note, vel);
        ep.process(&[], &mut buf);
        buf
    }

    fn set(ep: &mut EPiano, key: &str, v: f32) {
        ep.set_param(engine::param_index(PARAMS, key).unwrap(), v);
        ep.snap_smoothers();
    }

    /// Harmonics 1..=3 of A3 (220 Hz), from 50 to 250 ms after the hit.
    fn harmonics(ep: &mut EPiano, vel: f32) -> [f32; 3] {
        let buf = play(ep, 57, vel, 12_000);
        let x = &buf[2_400..];
        [1, 2, 3].map(|h| harmonic_db(x, 220.0, h))
    }

    fn peak(x: &[f32]) -> f32 {
        x.iter().fold(0.0f32, |m, s| m.max(s.abs()))
    }

    #[test]
    fn soft_notes_are_clean_and_hard_ones_bark() {
        let [s1, s2, _] = harmonics(&mut EPiano::new(SR), 0.3);
        let [l1, l2, l3] = harmonics(&mut EPiano::new(SR), 1.0);
        assert!(s1 - s2 > 20.0, "soft: h1 {s1:.1}, h2 {s2:.1}");
        assert!(l1 - s1 > 8.0, "louder: {s1:.1} -> {l1:.1}");
        assert!(
            l1 - l2 < 15.0 && l1 - l3 < 30.0,
            "bark: {l1:.1} {l2:.1} {l3:.1}"
        );
    }

    #[test]
    fn a_centred_tine_sounds_the_octave() {
        let mut ep = EPiano::new(SR);
        set(&mut ep, "symmetry", 0.0);
        let [h1, h2, _] = harmonics(&mut ep, 0.8);
        assert!(h2 > h1 + 10.0, "h1 {h1:.1}, h2 {h2:.1}");
    }

    #[test]
    fn low_notes_ring_longer_and_release_damps_them() {
        let mut ep = EPiano::new(SR);
        let mut buf = vec![0.0; 48_000];
        ep.note_on(36, 0.8);
        ep.note_on(84, 0.8);
        ep.process(&[], &mut buf);
        // After a second, both still sound; the low one's tine far more.
        let low = ep.voices.iter().find(|v| v.note == 36).unwrap().level();
        let high = ep.voices.iter().find(|v| v.note == 84).unwrap().level();
        assert!(low > 4.0 * high && high > 0.0, "low {low}, high {high}");
        ep.note_off(36);
        ep.note_off(84);
        // Release is 120 ms: well within half a second it's silent and the voices free.
        ep.process(&[], &mut buf[..24_000]);
        assert_eq!(ep.active_voices(), 0);
        ep.process(&[], &mut buf[..4_800]);
        assert!(buf[..4_800].iter().all(|&x| x.abs() < 1e-6));
    }

    #[test]
    fn stealing_a_voice_fades_it_instead_of_clicking() {
        let mut ep = EPiano::new(SR);
        set(&mut ep, "stiffness", 0.0);
        set(&mut ep, "noise", 0.0);
        let mut buf = vec![0.0; 9_600];
        for n in 0..MAX_VOICES as u8 {
            ep.note_on(40 + 2 * n, 0.8);
        }
        ep.process(&[], &mut buf);
        let jump = |x: &[f32]| x.windows(2).fold(0.0f32, |m, w| m.max((w[1] - w[0]).abs()));
        let before = jump(&buf[4_800..]);
        ep.note_on(90, 0.8); // all 16 busy: steals one
        ep.process(&[], &mut buf[..960]);
        let after = jump(&buf[..960]);
        assert!(after < 1.5 * before, "before {before}, after {after}");
        assert_eq!(ep.active_voices(), MAX_VOICES);
    }

    #[test]
    fn every_preset_stays_finite_and_below_full_scale() {
        for preset in PRESETS {
            let mut ep = EPiano::new(SR);
            apply_preset(&mut ep, preset);
            ep.snap_smoothers();
            // A loud 8-note chord, then a run of more notes than voices (stealing).
            let mut buf = vec![0.0; 24_000];
            for n in [45, 52, 57, 60, 64, 67, 72, 76] {
                ep.note_on(n, 1.0);
            }
            ep.process(&[], &mut buf);
            let chord = peak(&buf);
            for n in 0..20 {
                ep.note_on(30 + 3 * n, 0.7);
            }
            ep.process(&[], &mut buf);
            assert!(buf.iter().all(|x| x.is_finite()), "{}", preset.name);
            let all = peak(&buf).max(chord);
            assert!(all < 1.0, "{}: peak {all}", preset.name);
        }
    }
}
