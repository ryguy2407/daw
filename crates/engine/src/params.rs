use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// An `f32` that can be shared safely between threads without a lock.
///
/// The standard library has no atomic float type, so we store the float's raw bits
/// in an `AtomicU32`. The UI thread calls `set`, the audio thread calls `get`, and
/// neither ever waits for the other. That's what the real-time rules require.
#[derive(Debug)]
pub struct AtomicF32(AtomicU32);

impl AtomicF32 {
    pub fn new(v: f32) -> Self {
        Self(AtomicU32::new(v.to_bits()))
    }

    #[inline]
    pub fn get(&self) -> f32 {
        // `Relaxed` = "just give me the latest value; no ordering guarantees with other
        // variables". That's fine for independent knob values.
        f32::from_bits(self.0.load(Ordering::Relaxed))
    }

    #[inline]
    pub fn set(&self, v: f32) {
        self.0.store(v.to_bits(), Ordering::Relaxed);
    }
}

/// An `f64` shared between threads without a lock (same trick as [`AtomicF32`]).
#[derive(Debug)]
pub struct AtomicF64(AtomicU64);

impl AtomicF64 {
    pub fn new(v: f64) -> Self {
        Self(AtomicU64::new(v.to_bits()))
    }

    #[inline]
    pub fn get(&self) -> f64 {
        f64::from_bits(self.0.load(Ordering::Relaxed))
    }

    #[inline]
    pub fn set(&self, v: f64) {
        self.0.store(v.to_bits(), Ordering::Relaxed);
    }
}
