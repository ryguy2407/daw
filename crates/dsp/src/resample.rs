/// Converts a live stream from one sample rate to another, a block at a time.
///
/// A mic might run at 44.1 kHz while the speakers run at 48 kHz; without converting,
/// the voice would play slightly fast or slow and the buffer between them would empty
/// or overflow. Uses linear interpolation (a weighted blend of neighbouring samples),
/// which slightly dulls the very top end — fine for a vocoder's input. Real-time safe.
#[derive(Debug, Clone)]
pub struct StreamResampler {
    /// Input samples per output sample.
    step: f64,
    /// Where the next output sample falls between `prev` (0.0) and the next input (1.0).
    pos: f64,
    prev: f32,
}

impl StreamResampler {
    pub fn new(from_rate: f32, to_rate: f32) -> Self {
        Self {
            step: from_rate as f64 / to_rate as f64,
            pos: 0.0,
            prev: 0.0,
        }
    }

    pub fn is_passthrough(&self) -> bool {
        self.step == 1.0
    }

    /// Feed input samples; `emit` is called once per output sample.
    #[inline]
    pub fn process(&mut self, input: &[f32], mut emit: impl FnMut(f32)) {
        for &x in input {
            while self.pos < 1.0 {
                emit(self.prev + (x - self.prev) * self.pos as f32);
                self.pos += self.step;
            }
            self.pos -= 1.0;
            self.prev = x;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    #[test]
    fn converts_rate_without_changing_pitch() {
        for (from, to) in [
            (44_100.0, 48_000.0),
            (48_000.0, 44_100.0),
            (48_000.0, 48_000.0),
        ] {
            let mut r = StreamResampler::new(from, to);
            let mut out = Vec::new();
            // One second of 440 Hz, fed in uneven blocks like a real device would.
            let x: Vec<f32> = (0..from as usize)
                .map(|i| (i as f32 * 440.0 / from * TAU).sin())
                .collect();
            for block in x.chunks(441) {
                r.process(block, |s| out.push(s));
            }
            assert!(
                (out.len() as f32 - to).abs() <= 2.0,
                "{from}->{to}: {}",
                out.len()
            );
            // Same sine at the new rate, one input sample later (the resampler's delay).
            let worst = out
                .iter()
                .enumerate()
                .skip(1)
                .map(|(i, v)| (v - ((i as f32 / to - 1.0 / from) * 440.0 * TAU).sin()).abs())
                .fold(0.0, f32::max);
            assert!(worst < 0.01, "{from}->{to}: error {worst}");
        }
    }
}
