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

use dsp::adsr::Stage;
use dsp::{
    Adsr, Bitcrusher, BlepOsc, DcBlocker, EnvFollower, Noise, Smoother, Svf, SvfCoeffs, Waveform,
    midi_to_hz,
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
        for s in [&mut self.input_gain, &mut self.voice_mix, &mut self.gain] {
            s.set_sample_rate(sr);
        }
        self.update_bands();
        self.update_envelopes();
    }

    fn note_on(&mut self, note: u8, velocity: f32) {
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
    }

    fn max_voices(&self) -> usize {
        MAX_VOICES
    }

    fn active_voices(&self) -> usize {
        self.voices.iter().filter(|v| v.amp.is_active()).count()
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
}
