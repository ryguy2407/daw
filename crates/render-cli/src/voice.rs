//! A synthetic test voice, so vocoder-style instruments can be tested without a
//! recording (and in CI).
//!
//! Formant synthesis: a buzzy source (like vocal cords) is shaped by three resonant
//! band-pass filters (like the throat and mouth). The filters' frequencies, the
//! *formants*, decide which vowel you hear. Consonants are short bursts of filtered
//! noise. It won't fool anyone, but it has what a vocoder needs: vowels whose spectra
//! differ, sibilants with high-frequency noise, gaps, and known pitches.

use dsp::{BlepOsc, Noise, SineOsc, Svf, SvfCoeffs, Waveform, midi_to_hz};

use crate::pattern::Note;

/// Formant frequencies (Hz) of an adult male voice, from classic phonetics tables.
#[derive(Clone, Copy)]
struct Vowel([f32; 3]);
const A: Vowel = Vowel([730.0, 1090.0, 2440.0]); // "ah" as in father
const E: Vowel = Vowel([530.0, 1840.0, 2480.0]); // "eh" as in bed
const I: Vowel = Vowel([270.0, 2290.0, 3010.0]); // "ee" as in see
const O: Vowel = Vowel([570.0, 840.0, 2410.0]); // "aw" as in law
const U: Vowel = Vowel([300.0, 870.0, 2240.0]); // "oo" as in boot

#[derive(Clone, Copy, PartialEq)]
enum Consonant {
    /// Hiss, high noise.
    S,
    /// Short click-like burst.
    T,
    K,
}

struct Syllable {
    start: f32,
    length: f32,
    consonant: Consonant,
    /// Vowel at the start and end (glides between them, like a diphthong).
    vowels: (Vowel, Vowel),
    /// Pitch (MIDI note, fractional) at the start and end.
    pitch: (f32, f32),
}

/// Length of the generated voice.
pub const SECONDS: f32 = 6.0;
const FORMANT_GAINS: [f32; 3] = [1.0, 0.5, 0.25];
/// Formant bandwidths in Hz (how wide each resonance is).
const FORMANT_BW: [f32; 3] = [80.0, 100.0, 140.0];

fn script() -> Vec<Syllable> {
    let sung = |start, consonant, vowel, note: f32| Syllable {
        start,
        length: 0.6,
        consonant,
        vowels: (vowel, vowel),
        pitch: (note, note),
    };
    vec![
        // Sung: "sa te si ko su" on D3 F3 G3 A3 G3 (steady pitches, for pitch tracking).
        sung(0.2, Consonant::S, A, 50.0),
        sung(0.9, Consonant::T, E, 53.0),
        sung(1.6, Consonant::S, I, 55.0),
        sung(2.3, Consonant::K, O, 57.0),
        sung(3.0, Consonant::S, U, 55.0),
        // Spoken-style: gliding pitch and vowels ("sa-ee", "ko-oo").
        Syllable {
            start: 3.9,
            length: 0.8,
            consonant: Consonant::S,
            vowels: (A, I),
            pitch: (49.0, 44.0),
        },
        Syllable {
            start: 4.8,
            length: 0.8,
            consonant: Consonant::K,
            vowels: (O, U),
            pitch: (47.0, 42.0),
        },
    ]
}

/// The voice (mono, peak -6 dBFS) and chords to play under it, one per syllable.
pub fn generate(sample_rate: u32) -> (Vec<f32>, Vec<Note>) {
    let sr = sample_rate as f32;
    let len = (SECONDS * sr) as usize;
    let mut out = vec![0.0f32; len];
    let mut noise = Noise::new(7);

    for syl in script() {
        let mut glottis = BlepOsc::new(sr);
        let mut vibrato = SineOsc::new(sr);
        let mut formants = [Svf::new(), Svf::new(), Svf::new()];
        let mut hiss = Svf::new();
        let cons_len = match syl.consonant {
            Consonant::S => 0.14,
            Consonant::T | Consonant::K => 0.03,
        };
        let cons_start = ((syl.start - cons_len).max(0.0) * sr) as usize;
        let vowel_start = (syl.start * sr) as usize;
        let vowel_len = (syl.length * sr) as usize;

        // Consonant: noise through a band-pass (S high and long, T/K short bursts).
        let (center, k) = match syl.consonant {
            Consonant::S => (6000.0, 1.0),
            Consonant::T => (3500.0, 0.8),
            Consonant::K => (1800.0, 0.6),
        };
        let c = SvfCoeffs::new(center, k, sr);
        for (i, s) in out[cons_start..vowel_start].iter_mut().enumerate() {
            let t = i as f32 / (vowel_start - cons_start).max(1) as f32;
            let env = (t * 8.0).min(1.0) * (1.0 - t).sqrt(); // quick in, fade out
            *s += 0.5 * env * c.k * hiss.tick(noise.tick(), &c).1;
        }

        // Vowel: buzz -> three formant filters, with a smooth amplitude envelope.
        for i in 0..vowel_len.min(len - vowel_start) {
            let t = i as f32 / vowel_len as f32;
            let lerp = |a: f32, b: f32| a + (b - a) * t;
            let pitch = lerp(syl.pitch.0, syl.pitch.1) + 0.15 * vibrato.tick(5.0);
            let buzz = glottis.tick(midi_to_hz(pitch), Waveform::Saw);
            let mut v = 0.0;
            for (f, filter) in formants.iter_mut().enumerate() {
                let freq = lerp(syl.vowels.0.0[f], syl.vowels.1.0[f]);
                let c = SvfCoeffs::new(freq, FORMANT_BW[f] / freq, sr);
                v += FORMANT_GAINS[f] * c.k * filter.tick(buzz, &c).1;
            }
            let env = (t / 0.05).min(1.0) * ((1.0 - t) / 0.1).min(1.0);
            out[vowel_start + i] += v * env;
        }
    }

    // Normalise to -6 dBFS peak.
    let peak = out.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    if peak > 0.0 {
        let g = 0.5 / peak;
        out.iter_mut().for_each(|s| *s *= g);
    }

    // A chord per syllable (root, fifth and the octave below), starting a little early
    // so the carrier is ready when the consonant arrives.
    let mut notes = Vec::new();
    for syl in script() {
        let root = syl.pitch.0.round() as u8;
        for n in [root - 12, root, root + 7] {
            notes.push(Note {
                start: (syl.start - 0.2).max(0.0) as f64,
                length: (syl.length + 0.25) as f64,
                note: n,
                velocity: 0.8,
            });
        }
    }
    (out, notes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_is_sensible() {
        let (v, notes) = generate(48_000);
        assert_eq!(v.len(), (SECONDS * 48_000.0) as usize);
        let peak = v.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!((peak - 0.5).abs() < 1e-4);
        assert!(v.iter().all(|s| s.is_finite()));
        assert_eq!(notes.len(), 3 * script().len());
        // Silent at the very start and end, with gaps between syllables.
        assert!(v[..100].iter().all(|&s| s == 0.0));
        assert!(v[v.len() - 100..].iter().all(|&s| s == 0.0));
    }

    /// End to end: the vocoder in follow mode, fed this voice, should sing back the
    /// notes the voice sang (checked by pitch-detecting the *output*).
    #[test]
    fn vocoder_follow_mode_sings_the_sung_notes() {
        let sr = 48_000;
        let (voice, _) = generate(sr);
        let info = instruments::find("vocoder").unwrap();
        let preset = info
            .presets
            .iter()
            .find(|p| p.name == "Auto Robot")
            .unwrap();
        let mut inst = (info.create)(sr as f32);
        engine::apply_preset(inst.as_mut(), preset);
        let mut out = vec![0.0; voice.len()];
        for (i, o) in voice.chunks(256).zip(out.chunks_mut(256)) {
            inst.process(i, o);
        }

        // Pitch of the output, sampled half-way through each sung syllable.
        let mut detector = dsp::PitchDetector::new(sr as f32);
        let mut trace = vec![None; out.len()];
        for (t, &s) in trace.iter_mut().zip(&out) {
            detector.tick(s);
            *t = detector.pitch().map(dsp::hz_to_midi);
        }
        for syl in script().iter().filter(|s| s.pitch.0 == s.pitch.1) {
            let at = ((syl.start + syl.length / 2.0) * sr as f32) as usize;
            let got = trace[at].expect("output should be pitched mid-syllable");
            assert!(
                (got - syl.pitch.0).abs() < 0.15,
                "at {:.2}s: sang {}, robot sang {got:.2}",
                syl.start,
                syl.pitch.0
            );
        }
    }
}
