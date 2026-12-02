//! Bitcrush: the lo-fi sound of old consoles and samplers (see `dsp::Bitcrusher`):
//! fewer bits for grit and hiss, a lower sample rate for metallic, out-of-tune fizz.

use dsp::{Bitcrusher, Smoother};
use engine::{Curve, Effect, ParamDef, Preset, Unit};

use crate::EffectInfo;

pub const INFO: EffectInfo = EffectInfo {
    id: "bitcrush",
    name: "Bitcrush",
    description: "Lo-fi: fewer bits and a lower sample rate, like old consoles and samplers",
    create: |sr| Box::new(Bitcrush::new(sr)),
    params: PARAMS,
    presets: PRESETS,
};

const BITS: usize = 0;
const RATE: usize = 1;
const MIX: usize = 2;

const PARAMS: &[ParamDef] = &[
    ParamDef::new("bits", "Bits", 2.0, 16.0, 8.0, Unit::None, Curve::Linear),
    ParamDef::new(
        "rate",
        "Sample Rate",
        1000.0,
        48_000.0,
        11_025.0,
        Unit::Hz,
        Curve::Log,
    ),
    ParamDef::new("mix", "Mix", 0.0, 1.0, 1.0, Unit::Percent, Curve::Linear),
];

const PRESETS: &[Preset] = &[
    Preset {
        name: "8-bit Console",
        values: &[("bits", 8.0), ("rate", 16_000.0)],
    },
    // The E-mu SP-1200 drum machine: 12 bits at 26 kHz.
    Preset {
        name: "Lo-fi Sampler",
        values: &[("bits", 12.0), ("rate", 26_040.0)],
    },
    Preset {
        name: "Broken Toy",
        values: &[("bits", 4.0), ("rate", 6000.0)],
    },
    Preset {
        name: "Subtle Grit",
        values: &[("bits", 10.0), ("rate", 22_050.0), ("mix", 0.5)],
    },
];

pub struct Bitcrush {
    sample_rate: f32,
    bits: f32,
    rate: f32,
    mix: Smoother,
    crushers: [Bitcrusher; 2],
}

impl Bitcrush {
    pub fn new(sample_rate: f32) -> Self {
        let mut b = Self {
            sample_rate,
            bits: 8.0,
            rate: 11_025.0,
            mix: Smoother::new(1.0, 20.0, sample_rate),
            crushers: [Bitcrusher::new(), Bitcrusher::new()],
        };
        for (i, p) in PARAMS.iter().enumerate() {
            b.set_param(i, p.default);
        }
        b.mix.snap(b.mix.target());
        b
    }
}

impl Effect for Bitcrush {
    fn name(&self) -> &str {
        INFO.name
    }

    fn params(&self) -> &'static [ParamDef] {
        PARAMS
    }

    fn set_sample_rate(&mut self, sr: f32) {
        self.sample_rate = sr;
        self.mix.set_sample_rate(sr);
    }

    fn set_param(&mut self, id: usize, value: f32) {
        match id {
            BITS => self.bits = value,
            RATE => self.rate = value,
            MIX => self.mix.set_target(value),
            _ => {}
        }
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let ratio = (self.rate / self.sample_rate).min(1.0);
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let mix = self.mix.tick();
            for (side, x) in [l, r].into_iter().enumerate() {
                let wet = self.crushers[side].tick(*x, self.bits, ratio);
                *x += (wet - *x) * mix;
            }
        }
    }

    fn reset(&mut self) {
        for c in &mut self.crushers {
            c.reset();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crushes_to_few_levels_and_holds_samples() {
        let mut b = Bitcrush::new(48_000.0);
        b.set_param(BITS, 2.0);
        b.set_param(RATE, 12_000.0);
        let mut l: Vec<f32> = (0..64).map(|i| (i as f32 * 0.1).sin() * 0.9).collect();
        let mut r = l.clone();
        b.process(&mut l, &mut r);
        // 2 bits: only -1, -0.5, 0, 0.5, 1. A quarter of the rate: groups of 4 equal.
        assert!(l.iter().all(|s| (s * 2.0).fract() == 0.0), "{l:?}");
        assert!(l.chunks(4).all(|c| c.iter().all(|&s| s == c[0])), "{l:?}");
    }
}
