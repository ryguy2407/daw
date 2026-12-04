//! Effects: things that change the sound passing through a track (filters,
//! distortion, delay, reverb...), and the chain of them each track has.
//!
//! Effects work in stereo, in place: they get a block of left and right samples and
//! overwrite them with the result. Like instruments, they're built off the audio
//! thread (from the `effects` crate's registry) and handed over in a `Box`.

use dsp::Smoother;

use crate::instrument::{ParamDef, Preset, preset_values};

/// A sound processor on a track.
///
/// Everything except construction runs on the audio thread and must follow the
/// real-time rules: no allocation, locks, I/O or printing.
pub trait Effect: Send {
    fn name(&self) -> &str;
    /// Parameter `id`s used by `set_param` are indices into this slice.
    fn params(&self) -> &'static [ParamDef];
    /// May be called on the audio thread, so it must not allocate: size any buffers
    /// when the effect is created (e.g. for a long-enough delay at a high rate).
    fn set_sample_rate(&mut self, sr: f32);
    /// The song tempo, for effects that sync to it (delay times, LFOs). Called when
    /// the effect is added and whenever the tempo changes.
    fn set_tempo(&mut self, _bpm: f64) {}
    /// Where the song is, for effects that act on beat lines (e.g. a beat repeater):
    /// the beat at the start of the next `process` block, how far one sample moves
    /// it, and whether the transport is playing. Called before every block while the
    /// chain is told the position; when it isn't (or before the first call), an
    /// effect that needs a beat should count one itself from the tempo.
    fn set_position(&mut self, _beat: f64, _beats_per_sample: f64, _playing: bool) {}
    /// `value` is in the parameter's own units, clamped to its range.
    fn set_param(&mut self, id: usize, value: f32);
    /// Process a block of stereo audio in place. Both slices are the same length.
    fn process(&mut self, left: &mut [f32], right: &mut [f32]);
    /// Forget everything (filter memory, delay lines), e.g. on Panic.
    fn reset(&mut self);
}

/// Set an effect's parameters from a preset (unlisted ones get their defaults).
/// Returns the preset's unknown keys (likely typos).
pub fn apply_effect_preset(effect: &mut dyn Effect, preset: &Preset) -> Vec<&'static str> {
    let params = effect.params();
    preset_values(params, preset, |i, v| effect.set_param(i, v))
}

/// Most effects on one track.
pub const MAX_EFFECTS: usize = 8;
/// Turning an effect on or off crossfades over about this long (ms), so it doesn't click.
const BYPASS_MS: f32 = 10.0;
/// The chain processes at most this many frames at a time (longer blocks are split).
const CHAIN_BLOCK: usize = 1024;

struct Slot {
    effect: Box<dyn Effect>,
    /// How much of the effect is heard: glides to 1 (on) or 0 (off/bypassed).
    wet: Smoother,
}

/// A track's effects, in order: the sound goes through the first, then the second...
///
/// Slots are a fixed array (filled from the front), so adding, removing and reordering
/// effects only moves pointers around: nothing is allocated on the audio thread.
pub struct EffectChain {
    slots: [Option<Slot>; MAX_EFFECTS],
    /// The sound before an effect, for crossfading while it's turned on or off.
    dry: [Vec<f32>; 2],
    sample_rate: f32,
    bpm: f64,
    /// Song position for the next `process` call: (beat, beats per sample, playing).
    position: Option<(f64, f64, bool)>,
}

impl EffectChain {
    /// Allocates: call off the audio thread.
    pub fn new(sample_rate: f32) -> Self {
        Self {
            slots: std::array::from_fn(|_| None),
            dry: [vec![0.0; CHAIN_BLOCK], vec![0.0; CHAIN_BLOCK]],
            sample_rate,
            bpm: 120.0,
            position: None,
        }
    }

    pub fn len(&self) -> usize {
        self.slots.iter().take_while(|s| s.is_some()).count()
    }

    pub fn is_empty(&self) -> bool {
        self.slots[0].is_none()
    }

    /// Put an effect at `index` (or the end, if past it), moving later ones along.
    /// When the chain is full the effect is handed back.
    pub fn insert(
        &mut self,
        index: usize,
        mut effect: Box<dyn Effect>,
    ) -> Result<(), Box<dyn Effect>> {
        let len = self.len();
        if len == MAX_EFFECTS {
            return Err(effect);
        }
        effect.set_sample_rate(self.sample_rate);
        effect.set_tempo(self.bpm);
        let index = index.min(len);
        // [a, b, c, None] with index 1 -> [a, None, b, c] -> [a, new, b, c].
        self.slots[index..=len].rotate_right(1);
        self.slots[index] = Some(Slot {
            effect,
            wet: Smoother::new(1.0, BYPASS_MS / 3.0, self.sample_rate),
        });
        Ok(())
    }

    /// Take out the effect at `index`, moving later ones up.
    pub fn remove(&mut self, index: usize) -> Option<Box<dyn Effect>> {
        let len = self.len();
        if index >= len {
            return None;
        }
        let slot = self.slots[index].take();
        self.slots[index..len].rotate_left(1);
        slot.map(|s| s.effect)
    }

    /// Move the effect at `from` to position `to` (the others keep their order).
    pub fn move_effect(&mut self, from: usize, to: usize) {
        let len = self.len();
        if from >= len || to >= len || from == to {
            return;
        }
        if from < to {
            self.slots[from..=to].rotate_left(1);
        } else {
            self.slots[to..=from].rotate_right(1);
        }
    }

    pub fn set_param(&mut self, index: usize, id: usize, value: f32) {
        if let Some(Some(slot)) = self.slots.get_mut(index) {
            let Some(p) = slot.effect.params().get(id) else {
                return;
            };
            if value.is_finite() {
                slot.effect.set_param(id, value.clamp(p.min, p.max));
            }
        }
    }

    /// Turn an effect on, or off (bypassed: the sound passes by it unchanged).
    pub fn set_enabled(&mut self, index: usize, on: bool) {
        if let Some(Some(slot)) = self.slots.get_mut(index) {
            slot.wet.set_target(if on { 1.0 } else { 0.0 });
        }
    }

    /// Like [`set_enabled`](Self::set_enabled), but immediately (before playback).
    pub fn snap_enabled(&mut self, index: usize, on: bool) {
        if let Some(Some(slot)) = self.slots.get_mut(index) {
            slot.wet.snap(if on { 1.0 } else { 0.0 });
        }
    }

    /// Tell every effect the song tempo.
    pub fn set_tempo(&mut self, bpm: f64) {
        self.bpm = bpm;
        for slot in self.slots.iter_mut().flatten() {
            slot.effect.set_tempo(bpm);
        }
    }

    /// Where the song is at the start of the next [`process`](Self::process) call
    /// (passed on to every effect, block by block). Only lasts for that call.
    pub fn set_position(&mut self, beat: f64, beats_per_sample: f64, playing: bool) {
        self.position = Some((beat, beats_per_sample, playing));
    }

    pub fn reset(&mut self) {
        for slot in self.slots.iter_mut().flatten() {
            slot.effect.reset();
        }
    }

    /// Remove every effect, passing each to `f` (to be freed elsewhere).
    pub fn take_all(&mut self, mut f: impl FnMut(Box<dyn Effect>)) {
        for slot in &mut self.slots {
            if let Some(s) = slot.take() {
                f(s.effect);
            }
        }
    }

    /// Run the sound through every effect in turn. Real-time safe.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let position = self.position.take();
        if self.is_empty() {
            return;
        }
        let mut done = 0;
        for (l, r) in left
            .chunks_mut(CHAIN_BLOCK)
            .zip(right.chunks_mut(CHAIN_BLOCK))
        {
            if let Some((beat, per, playing)) = position {
                let beat = beat + done as f64 * per;
                for slot in self.slots.iter_mut().map_while(Option::as_mut) {
                    slot.effect.set_position(beat, per, playing);
                }
            }
            done += l.len();
            self.process_block(l, r);
        }
    }

    fn process_block(&mut self, left: &mut [f32], right: &mut [f32]) {
        let n = left.len().min(right.len());
        let (left, right) = (&mut left[..n], &mut right[..n]);
        let [dry_l, dry_r] = &mut self.dry;
        for slot in self.slots.iter_mut().map_while(Option::as_mut) {
            if slot.wet.is_settled() {
                if slot.wet.current() == 0.0 {
                    continue; // bypassed
                }
                slot.effect.process(left, right);
                continue;
            }
            // Being turned on or off: blend between the sound before and after it.
            dry_l[..n].copy_from_slice(left);
            dry_r[..n].copy_from_slice(right);
            slot.effect.process(left, right);
            for i in 0..n {
                let g = slot.wet.tick();
                left[i] = dry_l[i] + (left[i] - dry_l[i]) * g;
                right[i] = dry_r[i] + (right[i] - dry_r[i]) * g;
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Multiplies by its `gain` param (id 0) and adds `id` (its label) to the left
    /// side's first sample, so tests can see the order effects ran in.
    pub struct Gain {
        pub gain: f32,
        pub label: f32,
    }

    pub fn gain(label: f32) -> Box<dyn Effect> {
        Box::new(Gain { gain: 1.0, label })
    }

    const PARAMS: &[ParamDef] = &[ParamDef::new(
        "gain",
        "Gain",
        0.0,
        4.0,
        1.0,
        crate::Unit::None,
        crate::Curve::Linear,
    )];

    impl Effect for Gain {
        fn name(&self) -> &str {
            "gain"
        }
        fn params(&self) -> &'static [ParamDef] {
            PARAMS
        }
        fn set_sample_rate(&mut self, _: f32) {}
        fn set_param(&mut self, _: usize, value: f32) {
            self.gain = value;
        }
        fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
            for s in left.iter_mut().chain(right.iter_mut()) {
                *s *= self.gain;
            }
            left[0] = left[0] * 10.0 + self.label;
        }
        fn reset(&mut self) {}
    }

    fn order(chain: &mut EffectChain) -> f32 {
        let (mut l, mut r) = ([0.0f32; 4], [0.0f32; 4]);
        chain.process(&mut l, &mut r);
        l[0]
    }

    #[test]
    fn insert_remove_and_move_keep_the_order() {
        let mut chain = EffectChain::new(48_000.0);
        assert!(chain.is_empty());
        chain.insert(0, gain(1.0)).ok().unwrap();
        chain.insert(9, gain(3.0)).ok().unwrap(); // past the end: appended
        chain.insert(1, gain(2.0)).ok().unwrap();
        assert_eq!(chain.len(), 3);
        // Each effect shifts the previous digits up: 1, then 2, then 3 -> 123.
        assert_eq!(order(&mut chain), 123.0);
        chain.move_effect(0, 2);
        assert_eq!(order(&mut chain), 231.0);
        chain.move_effect(2, 0);
        assert_eq!(order(&mut chain), 123.0);
        let removed = chain.remove(1);
        assert!(removed.is_some());
        assert_eq!(order(&mut chain), 13.0);
        assert!(chain.remove(5).is_none());
        let mut freed = 0;
        chain.take_all(|_| freed += 1);
        assert_eq!(freed, 2);
        assert!(chain.is_empty());
    }

    /// Records the positions it's told.
    struct Where(std::sync::Arc<std::sync::Mutex<Vec<(f64, usize)>>>, f64);

    impl Effect for Where {
        fn name(&self) -> &str {
            "where"
        }
        fn params(&self) -> &'static [ParamDef] {
            PARAMS
        }
        fn set_sample_rate(&mut self, _: f32) {}
        fn set_position(&mut self, beat: f64, _: f64, playing: bool) {
            if playing {
                self.1 = beat;
            }
        }
        fn set_param(&mut self, _: usize, _: f32) {}
        fn process(&mut self, left: &mut [f32], _: &mut [f32]) {
            self.0.lock().unwrap().push((self.1, left.len()));
        }
        fn reset(&mut self) {}
    }

    #[test]
    fn each_block_is_told_its_own_beat() {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut chain = EffectChain::new(48_000.0);
        chain
            .insert(0, Box::new(Where(seen.clone(), -1.0)))
            .ok()
            .unwrap();
        // 2500 frames = blocks of 1024, 1024, 452, starting at beat 8 (1024 samples a beat).
        let (mut l, mut r) = (vec![0.0f32; 2500], vec![0.0f32; 2500]);
        chain.set_position(8.0, 1.0 / 1024.0, true);
        chain.process(&mut l, &mut r);
        assert_eq!(
            *seen.lock().unwrap(),
            [(8.0, 1024), (9.0, 1024), (10.0, 452)]
        );
        // The position only lasts one call: without a new one, nothing is told.
        seen.lock().unwrap().clear();
        chain.process(&mut l[..10], &mut r[..10]);
        assert_eq!(*seen.lock().unwrap(), [(10.0, 10)]);
    }

    #[test]
    fn a_full_chain_hands_the_effect_back() {
        let mut chain = EffectChain::new(48_000.0);
        for i in 0..MAX_EFFECTS {
            chain.insert(i, gain(0.0)).ok().unwrap();
        }
        assert!(chain.insert(0, gain(0.0)).is_err());
    }

    #[test]
    fn bypass_crossfades_instead_of_jumping() {
        let mut chain = EffectChain::new(48_000.0);
        chain
            .insert(
                0,
                Box::new(Gain {
                    gain: 0.0,
                    label: 0.0,
                }),
            )
            .ok()
            .unwrap();
        let (mut l, mut r) = ([1.0f32; 64], [1.0f32; 64]);
        chain.process(&mut l, &mut r);
        assert_eq!(r[63], 0.0, "on: the effect silences");
        chain.set_enabled(0, false);
        let (mut l, mut r) = (vec![1.0f32; 4800], vec![1.0f32; 4800]);
        chain.process(&mut l, &mut r);
        let biggest_step = r
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max);
        assert!(biggest_step < 0.01, "step {biggest_step}");
        assert!((r[4799] - 1.0).abs() < 1e-5, "off: passes the sound by");
        // Settled off: the effect isn't even run.
        let (mut l, mut r) = ([1.0f32; 8], [1.0f32; 8]);
        chain.process(&mut l, &mut r);
        assert_eq!((l[0], r[7]), (1.0, 1.0));
    }
}
