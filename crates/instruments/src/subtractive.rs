//! Classic subtractive synth: two detuned saw/square oscillators -> resonant low-pass
//! filter (with its own envelope) -> amp envelope. 8 voices.

use dsp::{Adsr, BlepOsc, Smoother, Svf, Waveform, midi_to_hz};
use engine::{Curve, Instrument, ParamDef, Preset, Unit};

use crate::InstrumentInfo;

pub const INFO: InstrumentInfo = InstrumentInfo {
    id: "subtractive",
    name: "Subtractive",
    description: "Two detuned oscillators into a resonant low-pass filter",
    create: |sr| Box::new(Subtractive::new(sr)),
    presets: PRESETS,
};

const MAX_VOICES: usize = 8;
/// Per-voice level. Leaves headroom for chords at typical volumes; the volume knob
/// covers the rest.
const VOICE_GAIN: f32 = 0.3;
/// Filter envelope at 100 % sweeps the cutoff up by this many octaves.
const FENV_OCTAVES: f32 = 6.0;

// Parameter ids (indices into PARAMS).
const WAVE: usize = 0;
const DETUNE: usize = 1;
const CUTOFF: usize = 2;
const RESONANCE: usize = 3;
const FENV_AMOUNT: usize = 4;
const FENV_DECAY: usize = 5;
const ATTACK: usize = 6;
const DECAY: usize = 7;
const SUSTAIN: usize = 8;
const RELEASE: usize = 9;
const VOLUME: usize = 10;

const fn p(
    key: &'static str,
    name: &'static str,
    min: f32,
    max: f32,
    default: f32,
    unit: Unit,
    curve: Curve,
) -> ParamDef {
    ParamDef {
        key,
        name,
        min,
        max,
        default,
        unit,
        curve,
    }
}

static PARAMS: &[ParamDef] = &[
    p(
        "wave",
        "Waveform",
        0.0,
        1.0,
        0.0,
        Unit::Choice(&["Saw", "Square"]),
        Curve::Linear,
    ),
    p(
        "detune",
        "Detune",
        0.0,
        50.0,
        8.0,
        Unit::Cents,
        Curve::Linear,
    ),
    p(
        "cutoff",
        "Cutoff",
        20.0,
        18_000.0,
        2_000.0,
        Unit::Hz,
        Curve::Log,
    ),
    p(
        "resonance",
        "Resonance",
        0.0,
        1.0,
        0.2,
        Unit::Percent,
        Curve::Linear,
    ),
    p(
        "fenv_amount",
        "Filter Env",
        0.0,
        1.0,
        0.3,
        Unit::Percent,
        Curve::Linear,
    ),
    p(
        "fenv_decay",
        "Filter Decay",
        5.0,
        5_000.0,
        300.0,
        Unit::Ms,
        Curve::Log,
    ),
    p("attack", "Attack", 1.0, 5_000.0, 5.0, Unit::Ms, Curve::Log),
    p("decay", "Decay", 5.0, 5_000.0, 300.0, Unit::Ms, Curve::Log),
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
        name: "Warm Pad",
        values: &[
            ("detune", 12.0),
            ("cutoff", 900.0),
            ("resonance", 0.15),
            ("fenv_amount", 0.15),
            ("fenv_decay", 1500.0),
            ("attack", 600.0),
            ("decay", 1000.0),
            ("sustain", 0.8),
            ("release", 1500.0),
            ("volume", -6.0),
        ],
    },
    Preset {
        name: "Pluck",
        values: &[
            ("detune", 5.0),
            ("cutoff", 300.0),
            ("resonance", 0.3),
            ("fenv_amount", 0.7),
            ("fenv_decay", 250.0),
            ("attack", 1.0),
            ("decay", 400.0),
            ("sustain", 0.0),
            ("release", 300.0),
            ("volume", -3.0),
        ],
    },
    Preset {
        name: "Fat Bass",
        values: &[
            ("detune", 10.0),
            ("cutoff", 180.0),
            ("resonance", 0.35),
            ("fenv_amount", 0.45),
            ("fenv_decay", 200.0),
            ("attack", 2.0),
            ("decay", 300.0),
            ("sustain", 0.8),
            ("release", 80.0),
            ("volume", -4.0),
        ],
    },
    Preset {
        name: "Square Lead",
        values: &[
            ("wave", 1.0),
            ("detune", 6.0),
            ("cutoff", 2500.0),
            ("resonance", 0.2),
            ("fenv_amount", 0.2),
            ("fenv_decay", 400.0),
            ("attack", 8.0),
            ("decay", 200.0),
            ("sustain", 0.9),
            ("release", 200.0),
            ("volume", -6.0),
        ],
    },
    Preset {
        name: "Acid Squelch",
        values: &[
            ("detune", 0.0),
            ("cutoff", 250.0),
            ("resonance", 0.85),
            ("fenv_amount", 0.6),
            ("fenv_decay", 180.0),
            ("attack", 1.0),
            ("decay", 200.0),
            ("sustain", 0.6),
            ("release", 60.0),
            ("volume", -6.0),
        ],
    },
];

struct Voice {
    note: u8,
    /// Note frequency in Hz, worked out once at note-on rather than every sample.
    freq: f32,
    velocity: f32,
    /// Higher = started more recently (used to pick which voice to steal).
    age: u64,
    osc1: BlepOsc,
    osc2: BlepOsc,
    filter: Svf,
    amp: Adsr,
    fenv: Adsr,
}

impl Voice {
    fn new(sr: f32) -> Self {
        Self {
            note: 0,
            freq: 0.0,
            velocity: 0.0,
            age: 0,
            osc1: BlepOsc::new(sr),
            osc2: BlepOsc::new(sr),
            filter: Svf::new(),
            amp: Adsr::new(sr),
            fenv: Adsr::new(sr),
        }
    }
}

pub struct Subtractive {
    sample_rate: f32,
    values: [f32; PARAMS.len()],
    /// Fixed-size array, not a Vec: all voices exist up front, nothing allocates later.
    voices: [Voice; MAX_VOICES],
    next_age: u64,
    rng: u32,
    /// Smoothed in octaves (log2 Hz) so sweeps sound even across the range.
    cutoff_oct: Smoother,
    gain: Smoother,
}

impl Subtractive {
    pub fn new(sample_rate: f32) -> Self {
        let mut s = Self {
            sample_rate,
            values: [0.0; PARAMS.len()],
            voices: std::array::from_fn(|_| Voice::new(sample_rate)),
            next_age: 0,
            rng: 0x1234_5678,
            cutoff_oct: Smoother::new(0.0, 20.0, sample_rate),
            gain: Smoother::new(0.0, 20.0, sample_rate),
        };
        for (i, p) in PARAMS.iter().enumerate() {
            s.set_param(i, p.default);
        }
        s.cutoff_oct.snap(s.values[CUTOFF].log2());
        s.gain.snap(db_to_gain(s.values[VOLUME]));
        s
    }

    /// Cheap pseudo-random number 0.0..1.0 (xorshift), for oscillator start phases.
    fn random(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        (self.rng >> 8) as f32 / (1u32 << 24) as f32
    }

    fn update_envelopes(&mut self) {
        let v = self.values;
        for voice in &mut self.voices {
            voice.amp.set(v[ATTACK], v[DECAY], v[SUSTAIN], v[RELEASE]);
            // Filter envelope: instant attack, then decays to nothing.
            voice.fenv.set(1.0, v[FENV_DECAY], 0.0, v[FENV_DECAY]);
        }
    }

    /// Pick a voice for a new note: the same note if it's already sounding, else a
    /// free voice, else the quietest releasing voice, else the oldest one.
    fn pick_voice(&self, note: u8) -> usize {
        let v = &self.voices;
        let idx = |f: &dyn Fn(&Voice) -> bool| v.iter().position(f);
        idx(&|x| x.amp.is_active() && x.note == note)
            .or_else(|| idx(&|x| !x.amp.is_active()))
            .or_else(|| {
                (0..v.len())
                    .filter(|&i| v[i].amp.stage() == dsp::adsr::Stage::Release)
                    .min_by(|&a, &b| v[a].amp.level().total_cmp(&v[b].amp.level()))
            })
            .unwrap_or_else(|| (0..v.len()).min_by_key(|&i| v[i].age).unwrap_or(0))
    }
}

fn db_to_gain(db: f32) -> f32 {
    if db <= -60.0 {
        0.0
    } else {
        10f32.powf(db / 20.0)
    }
}

impl Instrument for Subtractive {
    fn name(&self) -> &str {
        INFO.name
    }

    fn params(&self) -> &'static [ParamDef] {
        PARAMS
    }

    fn set_sample_rate(&mut self, sr: f32) {
        self.sample_rate = sr;
        for v in &mut self.voices {
            v.osc1.set_sample_rate(sr);
            v.osc2.set_sample_rate(sr);
            v.amp.set_sample_rate(sr);
            v.fenv.set_sample_rate(sr);
        }
        self.cutoff_oct.set_sample_rate(sr);
        self.gain.set_sample_rate(sr);
        self.update_envelopes();
    }

    fn note_on(&mut self, note: u8, velocity: f32) {
        let i = self.pick_voice(note);
        let (p1, p2) = (self.random(), self.random());
        let age = self.next_age;
        self.next_age += 1;
        let voice = &mut self.voices[i];
        if !voice.amp.is_active() {
            // Fresh voice: clear old filter state and randomise phases. A stolen voice
            // keeps both, so its waveform carries on smoothly into the new note.
            voice.filter.reset();
            voice.osc1.set_phase(p1);
            voice.osc2.set_phase(p2);
        }
        voice.note = note;
        voice.freq = midi_to_hz(note as f32);
        voice.velocity = velocity.clamp(0.0, 1.0);
        voice.age = age;
        voice.amp.note_on();
        voice.fenv.note_on();
    }

    fn note_off(&mut self, note: u8) {
        for v in &mut self.voices {
            if v.note == note && v.amp.is_active() {
                v.amp.note_off();
                v.fenv.note_off();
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
            CUTOFF => self.cutoff_oct.set_target(value.log2()),
            VOLUME => self.gain.set_target(db_to_gain(value)),
            ATTACK | DECAY | SUSTAIN | RELEASE | FENV_DECAY => self.update_envelopes(),
            _ => {}
        }
    }

    fn process(&mut self, _audio_in: &[f32], out: &mut [f32]) {
        let wave = if self.values[WAVE] >= 0.5 {
            Waveform::Square
        } else {
            Waveform::Saw
        };
        let detune = self.values[DETUNE];
        let spread = 2f32.powf(detune / 1200.0); // cents -> frequency ratio
        let osc2_mix = (detune / 3.0).min(1.0); // fade the 2nd osc in over the first 3 cents
        let osc_norm = 1.0 / (1.0 + osc2_mix);
        let resonance = self.values[RESONANCE];
        let fenv_amount = self.values[FENV_AMOUNT] * FENV_OCTAVES;
        let sr = self.sample_rate;

        for sample in out.iter_mut() {
            let base_oct = self.cutoff_oct.tick();
            let gain = self.gain.tick() * VOICE_GAIN;
            let mut mix = 0.0;
            for v in &mut self.voices {
                if !v.amp.is_active() {
                    continue;
                }
                let freq = v.freq;
                let osc = (v.osc1.tick(freq / spread, wave)
                    + osc2_mix * v.osc2.tick(freq * spread, wave))
                    * osc_norm;
                // Harder hits open the filter further, like most real synths.
                let env_oct = fenv_amount * v.fenv.tick() * (0.5 + 0.5 * v.velocity);
                let cutoff = 2f32.powf(base_oct + env_oct);
                let filtered = v.filter.lowpass(osc, cutoff, resonance, sr);
                let vel_gain = 0.2 + 0.8 * v.velocity;
                mix += filtered * v.amp.tick() * vel_gain;
                if !v.amp.is_active() {
                    v.filter.reset(); // voice finished: clear state so it can't decay into denormals
                }
            }
            *sample = mix * gain;
        }
    }

    fn reset(&mut self) {
        for v in &mut self.voices {
            v.amp.reset();
            v.fenv.reset();
            v.filter.reset();
        }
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

    #[test]
    fn plays_and_goes_quiet() {
        let mut s = Subtractive::new(48_000.0);
        let mut buf = [0.0f32; 4800];
        s.note_on(60, 1.0);
        s.process(&[], &mut buf);
        assert!(buf.iter().any(|x| x.abs() > 0.01));
        s.note_off(60);
        for _ in 0..20 {
            s.process(&[], &mut buf);
        }
        assert_eq!(s.active_voices(), 0);
        assert!(buf.iter().all(|&x| x == 0.0));
    }

    #[test]
    fn steals_voices_when_full() {
        let mut s = Subtractive::new(48_000.0);
        for n in 0..20 {
            s.note_on(40 + n, 0.8);
        }
        assert_eq!(s.active_voices(), MAX_VOICES);
        let mut buf = [0.0f32; 512];
        s.process(&[], &mut buf);
        assert!(buf.iter().all(|x| x.is_finite() && x.abs() < 1.0));
    }
}
