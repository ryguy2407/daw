//! Stereo level meters for the mixer: a bar per side, a peak-hold line, and a clip
//! light.
//!
//! The audio thread records the loudest sample since the UI last looked (see
//! `HostShared::track_peaks`); each frame the UI takes those peaks and resets them.
//! The bar jumps up to a new peak and falls back at a steady rate (dB per second, so
//! it looks the same however often the window redraws). The peak-hold line stays at
//! the loudest recent level for a moment, which makes short peaks easy to read. The
//! clip light turns red if the level ever went over 0 dB and stays red until clicked:
//! on the master, that means the sound really clipped at the audio interface.

use eframe::egui::{self, Color32, Sense};
use engine::AtomicF32;

/// Bottom and top of the meter scale (dB). Tracks can go above 0 dB (their volume
/// reaches +6), so the scale does too.
const BOTTOM_DB: f32 = -60.0;
const TOP_DB: f32 = 6.0;
/// How fast the bar falls back (dB per second).
const FALL_DB_PER_S: f32 = 24.0;
/// How long the peak-hold line stays put (seconds) before falling.
const HOLD_S: f64 = 1.5;

const GREEN: Color32 = Color32::from_rgb(90, 200, 100);
const YELLOW: Color32 = Color32::from_rgb(230, 200, 60);
const RED: Color32 = Color32::from_rgb(230, 70, 60);

fn to_db(level: f32) -> f32 {
    (20.0 * level.max(1e-9).log10()).max(BOTTOM_DB)
}

#[derive(Debug, Clone)]
pub struct Meter {
    /// Bar level per side (dB).
    level: [f32; 2],
    /// Peak-hold level per side (dB), and when it was set.
    hold: [f32; 2],
    hold_since: [f64; 2],
    /// Went over 0 dB since the light was last cleared.
    pub clipped: bool,
    /// When `update` last ran (seconds), for the fall rate.
    last: Option<f64>,
}

impl Default for Meter {
    fn default() -> Self {
        Self {
            level: [BOTTOM_DB; 2],
            hold: [BOTTOM_DB; 2],
            hold_since: [0.0; 2],
            clipped: false,
            last: None,
        }
    }
}

impl Meter {
    /// Take the audio thread's peaks (resetting them) at time `now` (seconds).
    pub fn update(&mut self, peaks: &[AtomicF32; 2], now: f64) {
        let new = [peaks[0].get(), peaks[1].get()];
        for p in peaks {
            p.set(0.0);
        }
        self.apply(new, now);
    }

    /// The logic of [`update`](Self::update), with the peaks given (linear).
    fn apply(&mut self, peaks: [f32; 2], now: f64) {
        let dt = self.last.map_or(0.0, |t| (now - t).clamp(0.0, 0.5)) as f32;
        self.last = Some(now);
        let fall = FALL_DB_PER_S * dt;
        for side in 0..2 {
            if peaks[side] > 1.0 {
                self.clipped = true;
            }
            let db = to_db(peaks[side]);
            self.level[side] = db.max(self.level[side] - fall).max(BOTTOM_DB);
            if db >= self.hold[side] {
                self.hold[side] = db;
                self.hold_since[side] = now;
            } else if now - self.hold_since[side] > HOLD_S {
                self.hold[side] = (self.hold[side] - fall).max(self.level[side]);
            }
        }
    }

    /// Showing anything (so the window should keep redrawing smoothly).
    pub fn is_active(&self) -> bool {
        self.level
            .iter()
            .chain(&self.hold)
            .any(|&db| db > BOTTOM_DB)
    }

    /// Draw it `width` wide. Click the clip light to clear it.
    pub fn ui(&mut self, ui: &mut egui::Ui, width: f32) {
        const LIGHT: f32 = 7.0;
        let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 7.0), Sense::click());
        let painter = ui.painter_at(rect);
        let bars =
            egui::Rect::from_min_max(rect.min, egui::pos2(rect.max.x - LIGHT - 2.0, rect.max.y));
        let light = egui::Rect::from_min_max(egui::pos2(rect.max.x - LIGHT, rect.min.y), rect.max);
        painter.rect_filled(bars, 2.0, ui.visuals().extreme_bg_color);
        let x_at = |db: f32| {
            let n = ((db - BOTTOM_DB) / (TOP_DB - BOTTOM_DB)).clamp(0.0, 1.0);
            bars.left() + bars.width() * n
        };
        for side in 0..2 {
            let top = bars.top() + side as f32 * 4.0;
            let db = self.level[side];
            if db > BOTTOM_DB {
                let colour = if db > 0.0 {
                    RED
                } else if db > -12.0 {
                    YELLOW
                } else {
                    GREEN
                };
                let bar = egui::Rect::from_min_max(
                    egui::pos2(bars.left(), top),
                    egui::pos2(x_at(db), top + 3.0),
                );
                painter.rect_filled(bar, 1.0, colour);
            }
            if self.hold[side] > BOTTOM_DB {
                let x = x_at(self.hold[side]);
                let line = egui::Rect::from_min_max(
                    egui::pos2(x - 1.0, top),
                    egui::pos2(x + 1.0, top + 3.0),
                );
                painter.rect_filled(line, 0.0, Color32::from_gray(220));
            }
        }
        // A faint tick at 0 dB: above it is louder than the original sound.
        let zero = x_at(0.0);
        painter.line_segment(
            [
                egui::pos2(zero, bars.top()),
                egui::pos2(zero, bars.bottom()),
            ],
            egui::Stroke::new(1.0, Color32::from_gray(110)),
        );
        let fill = if self.clipped {
            RED
        } else {
            ui.visuals().extreme_bg_color
        };
        painter.rect_filled(light, 2.0, fill);

        let shown = |db: f32| {
            if db <= BOTTOM_DB {
                "-inf".to_string()
            } else {
                format!("{db:+.1}")
            }
        };
        let response = response.on_hover_text(format!(
            "Level L {} / R {} dB, peak {} / {} dB{}",
            shown(self.level[0]),
            shown(self.level[1]),
            shown(self.hold[0]),
            shown(self.hold[1]),
            if self.clipped {
                "\nWent over 0 dB (click to clear the red light)"
            } else {
                ""
            }
        ));
        if response.clicked() {
            self.clipped = false;
            self.hold = self.level;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_falls_steadily_and_hold_waits() {
        let mut m = Meter::default();
        m.apply([0.5, 0.0], 0.0); // about -6 dB on the left
        let start = m.level[0];
        assert!((start + 6.02).abs() < 0.01);
        // Half a second of silence, in uneven frames: the bar falls 12 dB.
        for t in [0.1, 0.13, 0.3, 0.5] {
            m.apply([0.0, 0.0], t);
        }
        assert!((m.level[0] - (start - 12.0)).abs() < 0.01, "{}", m.level[0]);
        assert_eq!(m.hold[0], start, "hold stays for {HOLD_S} s");
        for i in 1..=30 {
            m.apply([0.0, 0.0], 0.5 + i as f64 * 0.1);
        }
        assert!(m.hold[0] < start - 6.0, "then falls: {}", m.hold[0]);
        assert_eq!(m.level[1], BOTTOM_DB);
        assert!(!m.clipped);
    }

    #[test]
    fn clip_light_latches() {
        let mut m = Meter::default();
        m.apply([1.0, 0.9], 0.0);
        assert!(!m.clipped, "exactly full scale isn't over");
        m.apply([0.2, 1.3], 0.1);
        assert!(m.clipped);
        m.apply([0.0, 0.0], 5.0);
        assert!(m.clipped, "stays until cleared");
    }
}
