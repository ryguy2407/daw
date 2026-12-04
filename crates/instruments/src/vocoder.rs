//! 8-bit vocoder: makes a synth "talk" with your voice.
//!
//! How a vocoder works:
//! 1. The voice (the *modulator*, from the mic) is split into frequency bands by a bank
//!    of band-pass filters, and an envelope follower measures how loud each band is,
//!    moment to moment. That pattern of loudness is what makes vowels and consonants
//!    recognisable.
//! 2. A synth (the *carrier*, played from the keyboard) goes through an identical set
//!    of bands.
//! 3. Each carrier band's volume is set by the matching voice band. The synth's pitch
//!    and tone, shaped by the voice's vowels.
//!
//! The carrier is NES-style pulse waves (plus noise, so "s" and "t" come through);
//! the result can be bitcrushed for the full 8-bit effect.
//!
//! **Follow Voice** mode: instead of playing notes on a keyboard, the carrier's pitch
//! follows the pitch you sing (found by a [`PitchDetector`]), optionally snapped to a
//! scale (a [`Quantizer`]: the hard "auto-tune robot" sound), with optional harmony
//! notes. The keyboard is ignored in this mode.

use dsp::adsr::Stage;
use dsp::{
    Adsr, Bitcrusher, BlepOsc, DcBlocker, EnvFollower, Glide, Noise, PitchDetector, Quantizer,
    Scale, Smoother, Svf, SvfCoeffs, Waveform, hz_to_midi, midi_to_hz,
};
use engine::{Curve, Instrument, ParamDef, Preset, Unit};

use crate::InstrumentInfo;
use crate::common::{VoiceState, db_to_gain, p, pick_voice};

pub const INFO: InstrumentInfo = InstrumentInfo {
    id: "vocoder",
    name: "8-bit Vocoder",
    description: "Turns your voice into a talking chiptune synth (needs audio input)",
    create: |sr| Box::new(Vocoder::new(sr)),
    presets: PRESETS,
    uses_input: true,
    drums: false,
    make_clip: None,
    xy_pad: None,
    create_with_kit: None,
};

const MAX_VOICES: usize = 8;
const MAX_BANDS: usize = 24;
const BAND_CHOICES: [usize; 3] = [8, 16, 24];
/// The band centres are spread evenly (in octaves) across this range, which covers
/// what makes speech understandable.
const LOW_HZ: f32 = 120.0;
const HIGH_HZ: f32 = 7_000.0;
/// Per-carrier-voice level before the filter bank.
const CARRIER_GAIN: f32 = 0.5;
/// Level correction after the filter bank, so output sits near the input level.
/// Found by rendering the test voice (see `render test-voice`).
const MAKEUP: f32 = 6.0;
/// Follow mode keeps the carrier going this long after the last pitched sound, so it
/// doesn't drop out on short consonants between vowels.
const FOLLOW_HANG_SECS: f32 = 0.2;
/// Follow mode's pitch before anything has been sung (C3).
const FOLLOW_START_NOTE: f32 = 48.0;
/// Shortest pitch slide in follow mode: about one pitch estimate apart, so free (not
/// snapped) pitch moves smoothly rather than in little steps.
const MIN_RETUNE_MS: f32 = 6.0;
const SCALES: [Option<Scale>; 6] = [
    None,
    Some(Scale::CHROMATIC),
    Some(Scale::MAJOR),
    Some(Scale::MINOR),
    Some(Scale::MAJOR_PENTATONIC),
    Some(Scale::MINOR_PENTATONIC),
];
/// Extra notes (semitones from the sung note) for each Harmony choice.
const HARMONIES: [&[f32]; 5] = [&[], &[12.0], &[-12.0], &[7.0], &[-12.0, 7.0]];
const MAX_HARMONY: usize = 2;

const BANDS: usize = 0;
const WAVE: usize = 1;
const OCTAVE: usize = 2;
const NOISE: usize = 3;
const FORMANT: usize = 4;
const ENV_ATTACK: usize = 5;
const ENV_RELEASE: usize = 6;
const INPUT_GAIN: usize = 7;
const VOICE_MIX: usize = 8;
const BITS: usize = 9;
const CRUSH_RATE: usize = 10;
const ATTACK: usize = 11;
const RELEASE: usize = 12;
const VOLUME: usize = 13;
const FOLLOW: usize = 14;
const SCALE: usize = 15;
const KEY: usize = 16;
const RETUNE: usize = 17;
const HARMONY: usize = 18;

static PARAMS: &[ParamDef] = &[
    p(
        "bands",
        "Bands",
        0.0,
        2.0,
        1.0,
        Unit::Choice(&["8", "16", "24"]),
        Curve::Linear,
    ),
    p(
        "wave",
        "Waveform",
        0.0,
        3.0,
        1.0,
        Unit::Choice(&["Pulse 12%", "Pulse 25%", "Square", "Saw"]),
        Curve::Linear,
    ),
    p(
        "octave",
        "Octave",
        0.0,
        4.0,
        2.0,
        Unit::Choice(&["-2", "-1", "0", "+1", "+2"]),
        Curve::Linear,
    ),
    // Noise in the carrier lets hissy sounds (s, t, sh) through.
    p(
        "noise",
        "Noise",
        0.0,
        1.0,
        0.15,
        Unit::Percent,
        Curve::Linear,
    ),
    // Moves the vowel shapes up (chipmunk) or down (giant) without changing pitch.
    p(
        "formant",
        "Formant",
        -1200.0,
        1200.0,
        0.0,
        Unit::Cents,
        Curve::Linear,
    ),
    p(
        "env_attack",
        "Env Attack",
        0.5,
        50.0,
        3.0,
        Unit::Ms,
        Curve::Log,
    ),
    p(
        "env_release",
        "Env Release",
        5.0,
        500.0,
        40.0,
        Unit::Ms,
        Curve::Log,
    ),
    p(
        "input_gain",
        "Input Gain",
        -24.0,
        24.0,
        0.0,
        Unit::Db,
        Curve::Linear,
    ),
    p(
        "voice_mix",
        "Dry Voice",
        0.0,
        1.0,
        0.0,
        Unit::Percent,
        Curve::Linear,
    ),
    // 16 = off.
    p("bits", "Bits", 2.0, 16.0, 16.0, Unit::None, Curve::Linear),
    p(
        "crush_rate",
        "Crush Rate",
        1_000.0,
        48_000.0,
        48_000.0,
        Unit::Hz,
        Curve::Log,
    ),
    p("attack", "Attack", 1.0, 2_000.0, 5.0, Unit::Ms, Curve::Log),
    p(
        "release",
        "Release",
        5.0,
        2_000.0,
        80.0,
        Unit::Ms,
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
    // On: the carrier follows your sung pitch instead of the keyboard.
    p(
        "follow",
        "Follow Voice",
        0.0,
        1.0,
        0.0,
        Unit::Choice(&["Off", "On"]),
        Curve::Linear,
    ),
    // Follow mode: which notes the pitch snaps to. Free = no snapping.
    p(
        "scale",
        "Scale",
        0.0,
        5.0,
        1.0,
        Unit::Choice(&[
            "Free",
            "Chromatic",
            "Major",
            "Minor",
            "Major Pent.",
            "Minor Pent.",
        ]),
        Curve::Linear,
    ),
    p(
        "key",
        "Key",
        0.0,
        11.0,
        0.0,
        Unit::Choice(&[
            "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
        ]),
        Curve::Linear,
    ),
    // Follow mode: how long the pitch takes to slide to a new note. 0 = hard robot snap.
    p("retune", "Retune", 0.0, 500.0, 0.0, Unit::Ms, Curve::Linear),
    // Follow mode: extra notes on top of the sung one.
    p(
        "harmony",
        "Harmony",
        0.0,
        4.0,
        0.0,
        Unit::Choice(&["None", "+Oct", "-Oct", "+5th", "Power"]),
        Curve::Linear,
    ),
];

static PRESETS: &[Preset] = &[
    Preset {
        name: "8-Bit Robot",
        values: &[
            ("bands", 1.0),
            ("wave", 1.0),
            ("noise", 0.2),
            ("bits", 6.0),
            ("crush_rate", 11_025.0),
        ],
    },
    Preset {
        // Thin pulse, lots of bands for clear words, light crush: chords sound like a
        // handheld console singing.
        name: "Game Boy Choir",
        values: &[
            ("bands", 2.0),
            ("wave", 0.0),
            ("noise", 0.15),
            ("env_release", 70.0),
            ("bits", 8.0),
            ("crush_rate", 22_050.0),
            ("attack", 30.0),
            ("release", 250.0),
        ],
    },
    Preset {
        // The 70s/80s studio robot: saw carrier, no crushing.
        name: "Classic Vocoder",
        values: &[
            ("bands", 1.0),
            ("wave", 3.0),
            ("noise", 0.1),
            ("env_release", 50.0),
            ("release", 150.0),
        ],
    },
    Preset {
        // Few bands and heavy crushing: a talking toy from 1980.
        name: "Talking Toy",
        values: &[
            ("bands", 0.0),
            ("wave", 2.0),
            ("noise", 0.25),
            ("env_release", 25.0),
            ("bits", 4.0),
            ("crush_rate", 8_000.0),
        ],
    },
    Preset {
        // Vowels shifted up 7 semitones and the carrier up an octave: a tiny robot.
        name: "Chipmunk Bot",
        values: &[
            ("bands", 1.0),
            ("wave", 1.0),
            ("octave", 3.0),
            ("formant", 700.0),
            ("noise", 0.2),
            ("bits", 8.0),
        ],
    },
    Preset {
        // Sing anything: the robot sings it back, snapped to the nearest semitone.
        name: "Auto Robot",
        values: &[
            ("follow", 1.0),
            ("scale", 1.0),
            ("bands", 1.0),
            ("wave", 1.0),
            ("noise", 0.2),
            ("bits", 6.0),
            ("crush_rate", 11_025.0),
        ],
    },
    Preset {
        // Snapped to A minor pentatonic with a power chord under it: you can't sing a
        // wrong note.
        name: "Power Chip",
        values: &[
            ("follow", 1.0),
            ("scale", 5.0),
            ("key", 9.0),
            ("harmony", 4.0),
            ("bands", 1.0),
            ("wave", 0.0),
            ("noise", 0.15),
            ("bits", 8.0),
            ("crush_rate", 22_050.0),
        ],
    },
    Preset {
        // Follows pitch freely (no snapping) with a smooth slide and an octave below:
        // a talkbox-ish robot that keeps your phrasing.
        name: "Smooth Talker",
        values: &[
            ("follow", 1.0),
            ("scale", 0.0),
            ("retune", 40.0),
            ("harmony", 2.0),
            ("bands", 1.0),
            ("wave", 3.0),
            ("noise", 0.1),
            ("env_release", 50.0),
        ],
    },
];

struct CarrierVoice {
    note: u8,
    velocity: f32,
    age: u64,
    osc: BlepOsc,
    amp: Adsr,
}

/// One band: two band-pass filters in a row (steeper sides, so bands overlap less)
/// for the voice and for the carrier, and a follower for the voice's loudness.
#[derive(Default, Clone)]
struct Band {
    voice_filters: [Svf; 2],
    carrier_filters: [Svf; 2],
    voice_coeffs: SvfCoeffs,
    carrier_coeffs: SvfCoeffs,
}

/// Follow-voice mode's carrier: one oscillator for the sung note plus harmony notes.
struct Follower {
    detector: PitchDetector,
    quantizer: Quantizer,
    /// Pitch as a (fractional) MIDI note, sliding between estimates.
    pitch: Glide,
    oscs: [BlepOsc; 1 + MAX_HARMONY],
    /// Fades the carrier in when singing starts and out after it stops.
    gate: Smoother,
    /// Samples since the last pitched sound (`usize::MAX` = nothing sung yet).
    unpitched: usize,
}

impl Follower {
    fn new(sr: f32) -> Self {
        Self {
            detector: PitchDetector::new(sr),
            quantizer: Quantizer::new(),
            pitch: Glide::new(FOLLOW_START_NOTE),
            oscs: std::array::from_fn(|_| BlepOsc::new(sr)),
            gate: Smoother::new(0.0, 10.0, sr),
            unpitched: usize::MAX,
        }
    }

    fn reset(&mut self) {
        self.detector.reset();
        self.quantizer.reset();
        self.pitch.snap(FOLLOW_START_NOTE);
        self.gate.snap(0.0);
        self.unpitched = usize::MAX;
    }
}

pub struct Vocoder {
    sample_rate: f32,
    values: [f32; PARAMS.len()],
    voices: [CarrierVoice; MAX_VOICES],
    next_age: u64,
    bands: [Band; MAX_BANDS],
    followers: [EnvFollower; MAX_BANDS],
    band_count: usize,
    noise: Noise,
    crusher: Bitcrusher,
    dc: DcBlocker,
    input_gain: Smoother,
    voice_mix: Smoother,
    gain: Smoother,
    follower: Follower,
}

impl Vocoder {
    pub fn new(sample_rate: f32) -> Self {
        let mut s = Self {
            sample_rate,
            values: [0.0; PARAMS.len()],
            voices: std::array::from_fn(|_| CarrierVoice {
                note: 0,
                velocity: 0.0,
                age: 0,
                osc: BlepOsc::new(sample_rate),
                amp: Adsr::new(sample_rate),
            }),
            next_age: 0,
            bands: std::array::from_fn(|_| Band::default()),
            followers: std::array::from_fn(|_| EnvFollower::new(3.0, 40.0, sample_rate)),
            band_count: 16,
            noise: Noise::new(0xb0b),
            crusher: Bitcrusher::new(),
            dc: DcBlocker::new(sample_rate),
            input_gain: Smoother::new(1.0, 20.0, sample_rate),
            voice_mix: Smoother::new(0.0, 20.0, sample_rate),
            gain: Smoother::new(0.0, 20.0, sample_rate),
            follower: Follower::new(sample_rate),
        };
        for (i, p) in PARAMS.iter().enumerate() {
            s.set_param(i, p.default);
        }
        s.snap_smoothers();
        s
    }

    fn snap_smoothers(&mut self) {
        let v = self.values;
        self.input_gain.snap(db_to_gain(v[INPUT_GAIN]));
        self.voice_mix.snap(v[VOICE_MIX]);
        self.gain.snap(db_to_gain(v[VOLUME]));
    }

    /// Work out band centres and filter coefficients. Runs when Bands or Formant
    /// change (a few dozen `tan` calls; no allocation, so fine on the audio thread).
    fn update_bands(&mut self) {
        let n = BAND_CHOICES[(self.values[BANDS].round() as usize).min(2)];
        if n != self.band_count {
            // Different layout: old filter states and levels belong to other bands.
            for b in &mut self.bands {
                b.voice_filters = Default::default();
                b.carrier_filters = Default::default();
            }
            self.followers.iter_mut().for_each(EnvFollower::reset);
        }
        self.band_count = n;
        let span = (HIGH_HZ / LOW_HZ).log2(); // octaves covered
        let spacing = span / (n - 1) as f32;
        let k = SvfCoeffs::k_for_bandwidth(spacing);
        let shift = 2f32.powf(self.values[FORMANT] / 1200.0);
        for (i, band) in self.bands.iter_mut().take(n).enumerate() {
            let centre = LOW_HZ * 2f32.powf(i as f32 * spacing);
            band.voice_coeffs = SvfCoeffs::new(centre, k, self.sample_rate);
            band.carrier_coeffs = SvfCoeffs::new(centre * shift, k, self.sample_rate);
        }
    }

    fn update_envelopes(&mut self) {
        let v = self.values;
        let sr = self.sample_rate;
        for f in &mut self.followers {
            f.set(v[ENV_ATTACK], v[ENV_RELEASE], sr);
        }
        for voice in &mut self.voices {
            voice.amp.set(v[ATTACK], 10.0, 1.0, v[RELEASE]);
        }
        let retune = v[RETUNE].max(MIN_RETUNE_MS);
        self.follower.pitch.set_time(retune, sr);
    }

    fn following(&self) -> bool {
        self.values[FOLLOW] >= 0.5
    }

    /// One sample of the follow-voice carrier (and whether it is sounding at all).
    fn tick_follower(&mut self, input: f32, wave: Waveform, octave: f32) -> (f32, f32) {
        let f = &mut self.follower;
        if f.detector.tick(input)
            && let Some(hz) = f.detector.pitch()
        {
            let scale = SCALES[(self.values[SCALE].round() as usize).min(SCALES.len() - 1)];
            let key = self.values[KEY].round() as i32;
            let note = f.quantizer.quantize(hz_to_midi(hz), scale, key);
            if f.unpitched == usize::MAX {
                f.pitch.snap(note); // first note: start there, don't slide in
            } else {
                f.pitch.set_target(note);
            }
            f.unpitched = 0;
        }
        f.unpitched = f.unpitched.saturating_add(1);
        let hang = (FOLLOW_HANG_SECS * self.sample_rate) as usize;
        f.gate
            .set_target(if f.unpitched < hang { 1.0 } else { 0.0 });
        let gate = f.gate.tick();
        let note = f.pitch.tick() + octave;
        if gate < 1e-4 {
            return (0.0, 0.0);
        }
        let harmony = HARMONIES[(self.values[HARMONY].round() as usize).min(HARMONIES.len() - 1)];
        let mut out = f.oscs[0].tick(midi_to_hz(note), wave);
        for (osc, interval) in f.oscs[1..].iter_mut().zip(harmony) {
            out += 0.7 * osc.tick(midi_to_hz(note + interval), wave);
        }
        (out * gate * CARRIER_GAIN, gate)
    }

    fn waveform(&self) -> Waveform {
        match self.values[WAVE].round() as u32 {
            0 => Waveform::Pulse(0.125),
            1 => Waveform::Pulse(0.25),
            2 => Waveform::Square,
            _ => Waveform::Saw,
        }
    }
}

impl Instrument for Vocoder {
    fn name(&self) -> &str {
        INFO.name
    }

    fn params(&self) -> &'static [ParamDef] {
        PARAMS
    }

    fn set_sample_rate(&mut self, sr: f32) {
        self.sample_rate = sr;
        for v in &mut self.voices {
            v.osc.set_sample_rate(sr);
            v.amp.set_sample_rate(sr);
        }
        self.dc.set_sample_rate(sr);
        self.follower = Follower::new(sr);
        for s in [&mut self.input_gain, &mut self.voice_mix, &mut self.gain] {
            s.set_sample_rate(sr);
        }
        self.update_bands();
        self.update_envelopes();
    }

    fn note_on(&mut self, note: u8, velocity: f32) {
        if self.following() {
            return; // the voice sets the pitch; keys are ignored
        }
        let i = pick_voice(note, MAX_VOICES, |i| {
            let v = &self.voices[i];
            VoiceState {
                note: v.note,
                active: v.amp.is_active(),
                releasing: v.amp.stage() == Stage::Release,
                level: v.amp.level(),
                age: v.age,
            }
        });
        let age = self.next_age;
        self.next_age += 1;
        let v = &mut self.voices[i];
        v.note = note;
        v.velocity = velocity.clamp(0.0, 1.0);
        v.age = age;
        v.amp.note_on();
    }

    fn note_off(&mut self, note: u8) {
        for v in &mut self.voices {
            if v.note == note && v.amp.is_active() {
                v.amp.note_off();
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
            BANDS | FORMANT => self.update_bands(),
            ENV_ATTACK | ENV_RELEASE | ATTACK | RELEASE => self.update_envelopes(),
            INPUT_GAIN => self.input_gain.set_target(db_to_gain(value)),
            VOICE_MIX => self.voice_mix.set_target(value),
            VOLUME => self.gain.set_target(db_to_gain(value)),
            RETUNE => self.update_envelopes(),
            FOLLOW => {
                // Switching mode: let held keys fade out, start listening afresh.
                self.voices.iter_mut().for_each(|v| v.amp.note_off());
                self.follower.reset();
            }
            _ => {}
        }
    }

    fn process(&mut self, audio_in: &[f32], out: &mut [f32]) {
        let wave = self.waveform();
        let octave = 12.0 * (self.values[OCTAVE].round() - 2.0);
        let noise_amt = self.values[NOISE];
        let bits = self.values[BITS];
        let rate_ratio = (self.values[CRUSH_RATE] / self.sample_rate).min(1.0);
        let n = self.band_count;

        for (i, sample) in out.iter_mut().enumerate() {
            // No input connected = silence in, so the vocoder is quiet (not broken).
            let input = audio_in.get(i).copied().unwrap_or(0.0) * self.input_gain.tick();

            // Carrier: the played notes (pulse waves) plus a little noise.
            let mut carrier = 0.0;
            // The noise follows the loudest note's envelope, so it fades out with the
            // notes instead of stopping dead (which would click mid-word).
            let mut loudest = 0.0f32;
            for v in &mut self.voices {
                if !v.amp.is_active() {
                    continue;
                }
                let freq = midi_to_hz(v.note as f32 + octave);
                let vel = 0.3 + 0.7 * v.velocity;
                let env = v.amp.tick();
                loudest = loudest.max(env);
                carrier += v.osc.tick(freq, wave) * env * vel * CARRIER_GAIN;
            }
            if self.following() {
                let (tone, gate) = self.tick_follower(input, wave, octave);
                carrier += tone;
                // Keep the noise going while singing, so consonants (no pitch) come
                // through; the voice bands decide when it's actually heard.
                let hang_noise = if self.follower.unpitched == usize::MAX {
                    0.0
                } else {
                    1.0
                };
                loudest = loudest.max(gate).max(hang_noise);
            }
            carrier += noise_amt * self.noise.tick() * loudest;

            // The filter bank: each carrier band, scaled by the voice band's loudness.
            let mut voiced = 0.0;
            for (band, follower) in self.bands.iter_mut().zip(&mut self.followers).take(n) {
                let vc = &band.voice_coeffs;
                let x = band.voice_filters[0].tick(input, vc).1 * vc.k;
                let x = band.voice_filters[1].tick(x, vc).1 * vc.k;
                let level = follower.tick(x);

                let cc = &band.carrier_coeffs;
                let y = band.carrier_filters[0].tick(carrier, cc).1 * cc.k;
                let y = band.carrier_filters[1].tick(y, cc).1 * cc.k;
                voiced += y * level;
            }

            let dry = self.voice_mix.tick() * input;
            let wet = self.dc.tick(voiced * MAKEUP);
            let crushed = self.crusher.tick(wet, bits, rate_ratio);
            *sample = (crushed + dry) * self.gain.tick();
        }
    }

    fn reset(&mut self) {
        for v in &mut self.voices {
            v.amp.reset();
        }
        for b in &mut self.bands {
            b.voice_filters = Default::default();
            b.carrier_filters = Default::default();
        }
        self.followers.iter_mut().for_each(EnvFollower::reset);
        self.crusher.reset();
        self.dc.reset();
        self.follower.reset();
    }

    fn max_voices(&self) -> usize {
        MAX_VOICES
    }

    fn active_voices(&self) -> usize {
        let keys = self.voices.iter().filter(|v| v.amp.is_active()).count();
        let follow = self.follower.gate.current() > 1e-4;
        keys + usize::from(follow)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dsp::SineOsc;
    use engine::param_index;

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|s| s * s).sum::<f32>() / x.len() as f32).sqrt()
    }

    /// A buzzy "voice": a 150 Hz saw, which has energy in every band.
    fn buzz(len: usize) -> Vec<f32> {
        let mut osc = BlepOsc::new(48_000.0);
        (0..len)
            .map(|_| 0.3 * osc.tick(150.0, Waveform::Saw))
            .collect()
    }

    #[test]
    fn needs_both_voice_and_notes() {
        let input = buzz(9_600);
        let silence = vec![0.0; 9_600];
        let mut out = vec![0.0; 9_600];

        let mut v = Vocoder::new(48_000.0);
        v.process(&input, &mut out); // voice, no notes
        assert!(rms(&out) < 1e-4, "voice alone: {}", rms(&out));

        let mut v = Vocoder::new(48_000.0);
        v.note_on(60, 1.0);
        v.process(&silence, &mut out); // notes, no voice
        assert!(rms(&out) < 1e-4, "notes alone: {}", rms(&out));

        let mut v = Vocoder::new(48_000.0);
        v.note_on(60, 1.0);
        v.process(&input, &mut out); // both
        assert!(rms(&out[4_800..]) > 0.02, "both: {}", rms(&out[4_800..]));
        assert!(out.iter().all(|s| s.is_finite() && s.abs() < 1.0));
    }

    #[test]
    fn follows_the_voice_spectrum() {
        // A low voice should mostly light up low bands; a high one, high bands.
        let sr = 48_000.0;
        let band_energy = |freq: f32| {
            let mut v = Vocoder::new(sr);
            let mut osc = SineOsc::new(sr);
            let input: Vec<f32> = (0..9_600).map(|_| 0.5 * osc.tick(freq)).collect();
            v.process(&input, &mut vec![0.0; 9_600]);
            let levels: Vec<f32> = v.followers[..v.band_count]
                .iter()
                .map(|f| f.level())
                .collect();
            levels
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .unwrap()
                .0
        };
        assert!(band_energy(200.0) < 3);
        assert!(band_energy(5_000.0) > 12);
    }

    #[test]
    fn changing_bands_and_formant_is_safe_while_playing() {
        let mut v = Vocoder::new(48_000.0);
        let input = buzz(4_800);
        let mut out = vec![0.0; 4_800];
        v.note_on(48, 1.0);
        for bands in [0.0, 2.0, 1.0] {
            v.set_param(param_index(PARAMS, "bands").unwrap(), bands);
            v.set_param(
                param_index(PARAMS, "formant").unwrap(),
                bands * 500.0 - 500.0,
            );
            v.process(&input, &mut out);
            assert!(out.iter().all(|s| s.is_finite() && s.abs() < 1.0));
        }
        assert_eq!(v.band_count, 16);
    }

    fn follow_vocoder(scale: f32, key: f32) -> Vocoder {
        let mut v = Vocoder::new(48_000.0);
        v.set_param(FOLLOW, 1.0);
        v.set_param(SCALE, scale);
        v.set_param(KEY, key);
        v
    }

    fn saw(hz: f32, len: usize) -> Vec<f32> {
        let mut osc = BlepOsc::new(48_000.0);
        (0..len)
            .map(|_| 0.3 * osc.tick(hz, Waveform::Saw))
            .collect()
    }

    #[test]
    fn follow_mode_snaps_to_the_scale() {
        // 150 Hz is MIDI 50.37: a slightly sharp D3.
        let input = saw(150.0, 14_400);
        let mut out = vec![0.0; input.len()];
        let cases = [
            (0.0, 0.0, 50.37), // free: exactly what was sung
            (1.0, 0.0, 50.0),  // chromatic: D
            (5.0, 4.0, 50.0),  // E minor pentatonic (E G A B D): D is in it
            (2.0, 1.0, 51.0),  // C# major (C# D# F F# G# A# C): D -> D#
        ];
        for (scale, key, want) in cases {
            let mut v = follow_vocoder(scale, key);
            v.process(&input, &mut out);
            let got = v.follower.pitch.current();
            assert!((got - want).abs() < 0.05, "scale {scale} key {key}: {got}");
            assert!(rms(&out[7_200..]) > 0.02, "should be sounding");
            assert!(out.iter().all(|s| s.is_finite() && s.abs() < 1.0));
        }
    }

    #[test]
    fn follow_mode_output_has_the_snapped_pitch() {
        let input = saw(150.0, 24_000);
        let mut out = vec![0.0; input.len()];
        let mut v = follow_vocoder(1.0, 0.0);
        v.process(&input, &mut out);
        let mut d = dsp::PitchDetector::new(48_000.0);
        out.iter().for_each(|&s| {
            d.tick(s);
        });
        let hz = d.pitch().expect("output should be pitched");
        let note = hz_to_midi(hz);
        assert!((note - 50.0).abs() < 0.1, "output note {note}");
    }

    #[test]
    fn follow_mode_ignores_keys_and_is_silent_without_voice() {
        let mut v = follow_vocoder(1.0, 0.0);
        v.note_on(60, 1.0);
        assert_eq!(v.active_voices(), 0);
        let mut out = vec![0.0; 9_600];
        v.process(&vec![0.0; 9_600], &mut out);
        assert!(rms(&out) < 1e-5);
        // Singing then stopping: the carrier closes after the hang time.
        v.process(&saw(200.0, 9_600), &mut out);
        assert_eq!(v.active_voices(), 1);
        for _ in 0..3 {
            v.process(&vec![0.0; 9_600], &mut out);
        }
        assert_eq!(v.active_voices(), 0);
        assert!(rms(&out) < 1e-5);
    }
}
