//! Reusable DSP building blocks: oscillators, smoothers, (later) envelopes, filters, LFOs.
//!
//! Everything here is real-time safe: no allocation, no locks, no I/O.

pub mod osc;
pub mod smooth;

pub use osc::SineOsc;
pub use smooth::Smoother;
