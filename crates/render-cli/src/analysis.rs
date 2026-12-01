//! Automatic checks on rendered audio, so problems show up without listening.

use std::fmt;

/// Anything quieter than this (RMS) counts as silent.
const SILENCE_DBFS: f32 = -60.0;
/// Average sample value above this counts as DC offset (the waveform is off-centre).
const MAX_DC_OFFSET: f32 = 0.001;

#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub samples: usize,
    pub peak: f32,
    pub rms: f32,
    pub dc_offset: f32,
    /// NaN ("not a number") or infinite samples: always a bug in the DSP.
    pub non_finite: usize,
    /// Samples at or above full scale (|x| >= 1.0), which would distort.
    pub clipped: usize,
    /// RMS of the final 100 ms, when the render is expected to end in silence
    /// (catches stuck notes and releases that never finish).
    pub tail_rms: Option<f32>,
    /// Times (seconds) of clicks found by [`crate::clicks::detect`], when checked.
    pub clicks: Option<Vec<f64>>,
}

/// Convert a linear amplitude to decibels relative to full scale (1.0 = 0 dBFS).
pub fn to_dbfs(x: f32) -> f32 {
    if x <= 0.0 {
        f32::NEG_INFINITY
    } else {
        20.0 * x.log10()
    }
}

impl Report {
    /// Like `analyse`, plus an "ends silent" check on the last 100 ms.
    pub fn analyse_with_tail(samples: &[f32], sample_rate: u32) -> Self {
        let tail_len = (sample_rate as usize / 10).min(samples.len());
        let tail = &samples[samples.len() - tail_len..];
        let tail_sq: f64 = tail.iter().map(|&s| (s as f64) * (s as f64)).sum();
        Self {
            tail_rms: Some((tail_sq / tail_len.max(1) as f64).sqrt() as f32),
            ..Self::analyse(samples)
        }
    }

    pub fn analyse(samples: &[f32]) -> Self {
        let mut peak = 0.0f32;
        let mut sum = 0.0f64;
        let mut sum_sq = 0.0f64;
        let mut non_finite = 0;
        let mut clipped = 0;
        for &s in samples {
            if !s.is_finite() {
                non_finite += 1;
                continue;
            }
            peak = peak.max(s.abs());
            if s.abs() >= 1.0 {
                clipped += 1;
            }
            sum += s as f64;
            sum_sq += (s as f64) * (s as f64);
        }
        let n = samples.len().max(1) as f64;
        Self {
            samples: samples.len(),
            peak,
            rms: (sum_sq / n).sqrt() as f32,
            dc_offset: (sum / n) as f32,
            non_finite,
            clipped,
            tail_rms: None,
            clicks: None,
        }
    }

    /// Add the click check.
    pub fn with_clicks(self, samples: &[f32], channels: usize, sample_rate: u32) -> Self {
        Self {
            clicks: Some(crate::clicks::detect(samples, channels, sample_rate)),
            ..self
        }
    }

    /// Each check as (name, passed, detail).
    pub fn checks(&self) -> Vec<(&'static str, bool, String)> {
        let mut checks = vec![
            (
                "not silent",
                to_dbfs(self.rms) > SILENCE_DBFS,
                format!("RMS {:.1} dBFS", to_dbfs(self.rms)),
            ),
            (
                "no NaN/inf",
                self.non_finite == 0,
                format!("{} bad samples", self.non_finite),
            ),
            (
                "no clipping",
                self.clipped == 0 && self.peak < 1.0,
                format!(
                    "peak {:.2} dBFS, {} clipped samples",
                    to_dbfs(self.peak),
                    self.clipped
                ),
            ),
            (
                "no DC offset",
                self.dc_offset.abs() < MAX_DC_OFFSET,
                format!("mean {:+.5}", self.dc_offset),
            ),
        ];
        if let Some(tail) = self.tail_rms {
            checks.push((
                "ends silent",
                to_dbfs(tail) < SILENCE_DBFS,
                format!("last 100 ms RMS {:.1} dBFS", to_dbfs(tail)),
            ));
        }
        if let Some(clicks) = &self.clicks {
            let detail = match clicks.len() {
                0 => "none found".to_string(),
                n => {
                    let first: Vec<String> =
                        clicks.iter().take(5).map(|t| format!("{t:.3} s")).collect();
                    let more = if n > 5 { ", …" } else { "" };
                    format!("{n} found, at {}{more}", first.join(", "))
                }
            };
            checks.push(("no clicks", clicks.is_empty(), detail));
        }
        checks
    }

    pub fn passed(&self) -> bool {
        self.checks().iter().all(|(_, ok, _)| *ok)
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (name, ok, detail) in self.checks() {
            let mark = if ok { "PASS" } else { "FAIL" };
            writeln!(f, "  [{mark}] {name:<13} {detail}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(amp: f32) -> Vec<f32> {
        (0..48_000)
            .map(|i| amp * (i as f32 * 440.0 / 48_000.0 * std::f32::consts::TAU).sin())
            .collect()
    }

    #[test]
    fn clean_sine_passes() {
        let r = Report::analyse(&sine(0.5));
        assert!(r.passed(), "{r}");
        assert!((to_dbfs(r.peak) - -6.02).abs() < 0.1);
    }

    #[test]
    fn detects_silence() {
        assert!(!Report::analyse(&[0.0; 1000]).passed());
    }

    #[test]
    fn detects_nan() {
        let mut s = sine(0.5);
        s[100] = f32::NAN;
        let r = Report::analyse(&s);
        assert_eq!(r.non_finite, 1);
        assert!(!r.passed());
    }

    #[test]
    fn detects_clipping() {
        let r = Report::analyse(&sine(1.5));
        assert!(r.clipped > 0);
        assert!(!r.passed());
    }

    #[test]
    fn detects_sound_at_the_end() {
        let mut s = sine(0.5);
        assert!(!Report::analyse_with_tail(&s, 48_000).passed());
        s.extend(std::iter::repeat_n(0.0, 4800));
        assert!(Report::analyse_with_tail(&s, 48_000).passed());
    }

    #[test]
    fn detects_dc_offset() {
        let s: Vec<f32> = sine(0.5).iter().map(|x| x + 0.1).collect();
        assert!(!Report::analyse(&s).passed());
    }
}
