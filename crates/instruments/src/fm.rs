//! Two-operator FM synth, voiced for spaghetti western sounds: whistle, twangy baritone
//! guitar, mission bell. 8 voices.
//!
//! Signal flow per voice:
//!   modulator (sine + feedback) --index--> carrier (sine) --> amp envelope --> out
//!   noise --> band-pass at the note's pitch ("breath") ------^
//! The index (brightness) has its own envelope, pitch has a bend envelope, glide and
//! delayed vibrato; a shared LFO also drives tremolo.

use dsp::adsr::Stage;
use dsp::{Adsr, DcBlocker, FmOperator, Glide, Noise, SineOsc, Smoother, Svf, midi_to_hz};
use engine::{Curve, Instrument, ParamDef, Preset, Unit};

use crate::InstrumentInfo;
use crate::common::{VoiceState, db_to_gain, p, pick_voice};

pub const INFO: InstrumentInfo = InstrumentInfo {
    id: "fm",
    name: "FM Western",
    description: "Two-operator FM: whistles, twangy guitars, bells",
    create: |sr| Box::new(Fm::new(sr)),
    presets: PRESETS,
    uses_input: false,
    drums: false,
    make_clip: None,
    xy_pad: None,
    create_with_kit: None,
};

const MAX_VOICES: usize = 8;
/// How long a re-struck voice takes to glide to its new velocity.
const VELOCITY_MS: f32 = 3.0;
const VOICE_GAIN: f32 = 0.3;
/// Vibrato fades in over this long after a note starts, like a singer or whistler.
const VIBRATO_FADE_MS: f32 = 400.0;
/// Breath noise is narrow-band, so it needs a boost to be heard next to the tone.
const BREATH_GAIN: f32 = 2.0;
const BREATH_RESONANCE: f32 = 0.6;

const RATIO: usize = 0;
const INDEX: usize = 1;
const FM_DECAY: usize = 2;
const FM_SUSTAIN: usize = 3;
const FEEDBACK: usize = 4;
const OCTAVE: usize = 5;
const PITCH_ENV: usize = 6;
const PITCH_TIME: usize = 7;
const GLIDE: usize = 8;
const LFO_RATE: usize = 9;
const VIBRATO: usize = 10;
const TREMOLO: usize = 11;
const BREATH: usize = 12;
const ATTACK: usize = 13;
const DECAY: usize = 14;
const SUSTAIN: usize = 15;
const RELEASE: usize = 16;
const VOLUME: usize = 17;

static PARAMS: &[ParamDef] = &[
    // Modulator frequency as a multiple of the note: 1, 2, 3 = harmonic; 1.4, 3.5 = bell.
    p(
        "ratio",
        "Mod Ratio",
        0.25,
        16.0,
        1.0,
        Unit::None,
        Curve::Log,
    ),
    // Modulation index: 0 = pure sine, higher = brighter/buzzier.
    p(
        "fm_amount",
        "FM Amount",
        0.0,
        10.0,
        2.0,
        Unit::None,
        Curve::Linear,
    ),
    p(
        "fm_decay",
        "FM Decay",
        5.0,
        5_000.0,
        400.0,
        Unit::Ms,
        Curve::Log,
    ),
    p(
        "fm_sustain",
        "FM Sustain",
        0.0,
        1.0,
        0.3,
        Unit::Percent,
        Curve::Linear,
    ),
    p(
        "feedback",
        "Feedback",
        0.0,
        1.0,
        0.0,
        Unit::Percent,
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
    // Pitch starts this far off and bends back to the note: negative = scoop up into
    // it (whistle, voice), positive = fall from above (hard pluck).
    p(
        "pitch_env",
        "Pitch Bend",
        -1200.0,
        1200.0,
        0.0,
        Unit::Cents,
        Curve::Linear,
    ),
    p(
        "pitch_time",
        "Bend Time",
        5.0,
        2_000.0,
        80.0,
        Unit::Ms,
        Curve::Log,
    ),
    p("glide", "Glide", 0.0, 1_000.0, 0.0, Unit::Ms, Curve::Linear),
    p("lfo_rate", "LFO Rate", 0.5, 12.0, 5.5, Unit::Hz, Curve::Log),
    p(
        "vibrato",
        "Vibrato",
        0.0,
        100.0,
        0.0,
        Unit::Cents,
        Curve::Linear,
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
        "breath",
        "Breath",
        0.0,
        1.0,
        0.0,
        Unit::Percent,
        Curve::Linear,
    ),
    p("attack", "Attack", 1.0, 5_000.0, 5.0, Unit::Ms, Curve::Log),
    p("decay", "Decay", 5.0, 10_000.0, 300.0, Unit::Ms, Curve::Log),
    p(
        "sustain",
        "Sustain",
        0.0,
        1.0,
        0.7,
        Unit::Percent,
        Curve::Linear,
    ),
    p(
        "release",
        "Release",
        5.0,
        8_000.0,
        250.0,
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
        // Almost a pure sine, two octaves up, scooping into each note and gliding
        // between them, with breath and vibrato that fades in.
        name: "Whistle",
        values: &[
            ("ratio", 2.0),
            ("fm_amount", 0.15),
            ("fm_sustain", 1.0),
            ("octave", 4.0),
            ("pitch_env", -120.0),
            ("pitch_time", 180.0),
            ("glide", 70.0),
            ("lfo_rate", 5.5),
            ("vibrato", 22.0),
            ("breath", 0.2),
            ("attack", 35.0),
            ("decay", 400.0),
            ("sustain", 0.85),
            ("release", 120.0),
            ("volume", -8.0),
        ],
    },
    Preset {
        // Plucked low string: bright attack that mellows (FM decay), a little
        // feedback for edge, a slightly sharp start like a hard pick, long decay.
        name: "Baritone Twang",
        values: &[
            ("ratio", 1.0),
            ("fm_amount", 3.5),
            ("fm_decay", 350.0),
            ("fm_sustain", 0.12),
            ("feedback", 0.35),
            ("octave", 1.0),
            ("pitch_env", 25.0),
            ("pitch_time", 40.0),
            ("attack", 3.0),
            ("decay", 3_000.0),
            ("sustain", 0.0),
            ("release", 400.0),
            ("volume", -4.0),
        ],
    },
    Preset {
        // The same guitar through a throbbing tremolo amp.
        name: "Tremolo Twang",
        values: &[
            ("ratio", 1.0),
            ("fm_amount", 3.0),
            ("fm_decay", 450.0),
            ("fm_sustain", 0.2),
            ("feedback", 0.3),
            ("octave", 1.0),
            ("pitch_env", 20.0),
            ("pitch_time", 40.0),
            ("lfo_rate", 6.5),
            ("tremolo", 0.6),
            ("attack", 3.0),
            ("decay", 4_000.0),
            ("sustain", 0.0),
            ("release", 600.0),
            ("volume", -4.0),
        ],
    },
    Preset {
        // Inharmonic ratio (1.4) gives the clang; the clang fades faster than the hum,
        // and the bell keeps ringing after you let go.
        name: "Mission Bell",
        values: &[
            ("ratio", 1.4),
            ("fm_amount", 6.0),
            ("fm_decay", 2_500.0),
            ("fm_sustain", 0.0),
            ("attack", 3.0),
            ("decay", 8_000.0),
            ("sustain", 0.0),
            ("release", 5_000.0),
            ("volume", -5.0),
        ],
    },
    Preset {
        // Reedy (feedback), bends up into notes, wobbly hands (vibrato + tremolo).
        name: "Desert Harmonica",
        values: &[
            ("ratio", 1.0),
            ("fm_amount", 1.8),
            ("fm_decay", 200.0),
            ("fm_sustain", 0.7),
            ("feedback", 0.5),
            ("octave", 3.0),
            ("pitch_env", -50.0),
            ("pitch_time", 90.0),
            ("lfo_rate", 5.0),
            ("vibrato", 15.0),
            ("tremolo", 0.15),
            ("breath", 0.12),
            ("attack", 40.0),
            ("decay", 200.0),
            ("sustain", 0.85),
            ("release", 100.0),
            ("volume", -7.0),
        ],
    },
];

struct Voice {
    note: u8,
    /// Glides (`VELOCITY_MS`) when a sounding voice is struck again, so a softer
    /// re-strike doesn't step the level down (a click).
    velocity: Smoother,
    age: u64,
    /// Current pitch in semitones (MIDI note number); glides toward the played note.
    pitch: Glide,
    carrier: FmOperator,
    modulator: FmOperator,
    amp: Adsr,
    fm_env: Adsr,
    pitch_env: Adsr,
    /// 0 → 1 over VIBRATO_FADE_MS after the note starts.
    vibrato_fade: f32,
    breath: Svf,
}

impl Voice {
    fn new(sr: f32) -> Self {
        Self {
            note: 0,
            velocity: Smoother::new(0.0, VELOCITY_MS, sr),
            age: 0,
            pitch: Glide::new(60.0),
            carrier: FmOperator::new(sr),
            modulator: FmOperator::new(sr),
            amp: Adsr::new(sr),
            fm_env: Adsr::new(sr),
            pitch_env: Adsr::new(sr),
            vibrato_fade: 0.0,
            breath: Svf::new(),
        }
    }
}

pub struct Fm {
    sample_rate: f32,
    values: [f32; PARAMS.len()],
    voices: [Voice; MAX_VOICES],
    next_age: u64,
    /// Last note played, where the next note glides from.
    last_note: Option<u8>,
    lfo: SineOsc,
    noise: Noise,
    /// FM at whole-number ratios puts a partial at 0 Hz (DC); this removes it.
    dc: DcBlocker,
    // Smoothed so turning these knobs while notes play doesn't zipper or click.
    ratio: Smoother,
    index: Smoother,
    feedback: Smoother,
    gain: Smoother,
}

impl Fm {
    pub fn new(sample_rate: f32) -> Self {
        let mut s = Self {
            sample_rate,
            values: [0.0; PARAMS.len()],
            voices: std::array::from_fn(|_| Voice::new(sample_rate)),
            next_age: 0,
            last_note: None,
            lfo: SineOsc::new(sample_rate),
            noise: Noise::new(0x5eed),
            dc: DcBlocker::new(sample_rate),
            ratio: Smoother::new(1.0, 20.0, sample_rate),
            index: Smoother::new(0.0, 20.0, sample_rate),
            feedback: Smoother::new(0.0, 20.0, sample_rate),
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
        self.ratio.snap(v[RATIO]);
        self.index.snap(v[INDEX]);
        self.feedback.snap(v[FEEDBACK]);
        self.gain.snap(db_to_gain(v[VOLUME]));
    }

    fn update_envelopes(&mut self) {
        let v = self.values;
        let sr = self.sample_rate;
        for voice in &mut self.voices {
            voice.amp.set(v[ATTACK], v[DECAY], v[SUSTAIN], v[RELEASE]);
            // Brightness rises with the volume: a sudden jump in brightness on a voice
            // that's already sounding (a stolen one) would click.
            voice
                .fm_env
                .set(v[ATTACK], v[FM_DECAY], v[FM_SUSTAIN], v[RELEASE]);
            voice.pitch_env.set(1.0, v[PITCH_TIME], 0.0, v[PITCH_TIME]);
            voice.pitch.set_time(v[GLIDE], sr);
        }
    }
}

impl Instrument for Fm {
    fn name(&self) -> &str {
        INFO.name
    }

    fn params(&self) -> &'static [ParamDef] {
        PARAMS
    }

    fn set_sample_rate(&mut self, sr: f32) {
        self.sample_rate = sr;
        for v in &mut self.voices {
            v.carrier.set_sample_rate(sr);
            v.modulator.set_sample_rate(sr);
            v.amp.set_sample_rate(sr);
            v.velocity.set_sample_rate(sr);
            v.fm_env.set_sample_rate(sr);
            v.pitch_env.set_sample_rate(sr);
        }
        self.lfo.set_sample_rate(sr);
        self.dc.set_sample_rate(sr);
        for s in [
            &mut self.ratio,
            &mut self.index,
            &mut self.feedback,
            &mut self.gain,
        ] {
            s.set_sample_rate(sr);
        }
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
        let glide = self.values[GLIDE] > 0.0;
        let from = self.last_note;
        self.last_note = Some(note);
        let age = self.next_age;
        self.next_age += 1;

        let v = &mut self.voices[i];
        if !v.amp.is_active() {
            // Fresh voice: start both sines at phase 0 so every note's attack sounds
            // the same (FM tone depends on how the two line up), and clear the breath
            // filter. A stolen voice keeps going, so it can't click.
            v.carrier.reset();
            v.modulator.reset();
            v.breath.reset();
            v.vibrato_fade = 0.0;
            v.pitch.snap(match from {
                Some(prev) if glide => prev as f32,
                _ => note as f32,
            });
        }
        // A stolen voice glides from wherever its pitch is now (or jumps, if Glide is 0).
        v.pitch.set_target(note as f32);
        v.note = note;
        let velocity = velocity.clamp(0.0, 1.0);
        if v.amp.is_active() {
            v.velocity.set_target(velocity);
        } else {
            v.velocity.snap(velocity);
        }
        v.age = age;
        v.amp.note_on();
        v.fm_env.note_on();
        v.pitch_env.note_on();
    }

    fn note_off(&mut self, note: u8) {
        for v in &mut self.voices {
            if v.note == note && v.amp.is_active() {
                v.amp.note_off();
                v.fm_env.note_off();
                v.pitch_env.note_off();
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
            RATIO => self.ratio.set_target(value),
            INDEX => self.index.set_target(value),
            FEEDBACK => self.feedback.set_target(value),
            VOLUME => self.gain.set_target(db_to_gain(value)),
            FM_DECAY | FM_SUSTAIN | PITCH_TIME | GLIDE | ATTACK | DECAY | SUSTAIN | RELEASE => {
                self.update_envelopes()
            }
            _ => {}
        }
    }

    fn process(&mut self, _audio_in: &[f32], out: &mut [f32]) {
        let vals = self.values;
        let octave = 12.0 * (vals[OCTAVE].round() - 2.0);
        let bend = vals[PITCH_ENV] / 100.0; // cents -> semitones
        let vibrato = vals[VIBRATO] / 100.0;
        let tremolo = vals[TREMOLO];
        let breath = vals[BREATH] * BREATH_GAIN;
        let lfo_rate = vals[LFO_RATE];
        let fade_step = 1000.0 / (VIBRATO_FADE_MS * self.sample_rate);
        let sr = self.sample_rate;

        for sample in out.iter_mut() {
            let ratio = self.ratio.tick();
            let index = self.index.tick();
            let feedback = self.feedback.tick();
            let gain = self.gain.tick() * VOICE_GAIN;
            let lfo = self.lfo.tick(lfo_rate);
            // Tremolo dips the level by up to `tremolo`, never boosts it.
            let trem_gain = 1.0 - tremolo * 0.5 * (1.0 - lfo);
            let noise = self.noise.tick();

            let mut mix = 0.0;
            for v in &mut self.voices {
                if !v.amp.is_active() {
                    continue;
                }
                v.vibrato_fade = (v.vibrato_fade + fade_step).min(1.0);
                let vel = v.velocity.tick();
                let pitch = v.pitch.tick()
                    + octave
                    + bend * v.pitch_env.tick()
                    + vibrato * v.vibrato_fade * lfo;
                let freq = midi_to_hz(pitch);
                // Harder hits are brighter as well as louder.
                let idx = index * v.fm_env.tick() * (0.4 + 0.6 * vel);
                let m = v.modulator.tick(freq * ratio, 0.0, feedback);
                let tone = v.carrier.tick(freq, idx * m, 0.0);
                let air = if breath > 0.0 {
                    breath * v.breath.bandpass(noise, freq, BREATH_RESONANCE, sr)
                } else {
                    0.0
                };
                let vel_gain = 0.2 + 0.8 * vel;
                mix += (tone + air) * v.amp.tick() * vel_gain;
                if !v.amp.is_active() {
                    v.breath.reset(); // finished: no lingering filter state (denormals)
                }
            }
            *sample = self.dc.tick(mix) * gain * trem_gain;
        }
    }

    fn reset(&mut self) {
        for v in &mut self.voices {
            v.amp.reset();
            v.fm_env.reset();
            v.pitch_env.reset();
            v.breath.reset();
        }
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
    use engine::param_index;

    fn set(fm: &mut Fm, key: &str, v: f32) {
        fm.set_param(param_index(PARAMS, key).unwrap(), v);
    }

    /// Frequency from upward zero crossings over `x`.
    fn pitch_hz(x: &[f32], sr: f32) -> f32 {
        let ups = x.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        ups as f32 * sr / x.len() as f32
    }

    #[test]
    fn plays_in_tune_and_goes_quiet() {
        let sr = 48_000.0;
        let mut fm = Fm::new(sr);
        set(&mut fm, "fm_amount", 0.0); // pure sine, so zero crossings = pitch
        set(&mut fm, "octave", 2.0);
        fm.snap_smoothers();
        let mut buf = vec![0.0f32; 48_000];
        fm.note_on(69, 1.0);
        fm.process(&[], &mut buf);
        let hz = pitch_hz(&buf[4_800..], sr);
        assert!((hz - 440.0).abs() < 2.0, "{hz} Hz");
        fm.note_off(69);
        for _ in 0..5 {
            fm.process(&[], &mut buf);
        }
        assert_eq!(fm.active_voices(), 0);
        assert!(buf.iter().all(|&x| x == 0.0));
    }

    #[test]
    fn octave_and_glide_move_the_pitch() {
        let sr = 48_000.0;
        let mut fm = Fm::new(sr);
        set(&mut fm, "fm_amount", 0.0);
        set(&mut fm, "octave", 3.0); // +1 octave
        set(&mut fm, "glide", 300.0);
        fm.snap_smoothers();
        let mut buf = vec![0.0f32; 24_000];
        fm.note_on(57, 1.0); // A3 -> sounds as A4 = 440 Hz
        fm.process(&[], &mut buf);
        assert!((pitch_hz(&buf[4_800..], sr) - 440.0).abs() < 3.0);
        fm.note_off(57);
        fm.note_on(69, 1.0); // glides up an octave, to 880 Hz
        let mut early = vec![0.0f32; 2_400];
        fm.process(&[], &mut early);
        let start = pitch_hz(&early, sr);
        assert!(start < 800.0, "should still be gliding, got {start} Hz");
        fm.process(&[], &mut buf);
        let end = pitch_hz(&buf[12_000..], sr);
        assert!((end - 880.0).abs() < 4.0, "start {start} end {end}");
    }

    #[test]
    fn every_preset_stays_finite_and_below_full_scale_with_all_voices() {
        for preset in PRESETS {
            let mut fm = Fm::new(48_000.0);
            engine::apply_preset(&mut fm, preset);
            for n in 0..12 {
                fm.note_on(36 + 3 * n, 1.0); // more notes than voices: stealing too
            }
            let mut buf = vec![0.0f32; 48_000];
            fm.process(&[], &mut buf);
            assert!(
                buf.iter().all(|x| x.is_finite() && x.abs() < 1.0),
                "{}",
                preset.name
            );
        }
    }
}
