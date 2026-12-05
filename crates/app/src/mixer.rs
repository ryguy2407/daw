//! Mixer controls drawn under each track, after Ableton Live: a vertical volume
//! fader, small knobs for pan and sends.
//!
//! The fader isn't linear in dB. Most of its travel covers the useful range near
//! 0 dB (the quiet end is squeezed), like a real mixing desk's fader: 0 dB sits about
//! four fifths of the way up, the top is +6 dB, the bottom is off. The meters beside
//! the faders use the same scale, so the fader cap lines up with the level it sets.

use eframe::egui::{self, Align2, Color32, FontId, Sense, Shape, Stroke, pos2, vec2};

use crate::theme;
use crate::track::{MAX_DB, MIN_DB};

/// Fader positions (0 = bottom, 1 = top) and the dB they stand for; straight lines
/// in between. The bottom (`MIN_DB`) means off.
const TAPER: [(f32, f32); 6] = [
    (0.0, MIN_DB),
    (0.15, -48.0),
    (0.35, -24.0),
    (0.55, -12.0),
    (0.8, 0.0),
    (1.0, MAX_DB),
];
/// dB values marked beside the fader.
const TICKS: [f32; 5] = [MAX_DB, 0.0, -12.0, -24.0, -48.0];

/// Where `db` sits on a fader (0 = bottom, 1 = top).
pub fn db_to_pos(db: f32) -> f32 {
    if db <= MIN_DB {
        return 0.0;
    }
    for w in TAPER.windows(2) {
        let ((p0, d0), (p1, d1)) = (w[0], w[1]);
        if db <= d1 {
            return p0 + (p1 - p0) * (db - d0) / (d1 - d0);
        }
    }
    1.0
}

/// The dB at fader position `pos` (0 = bottom, 1 = top).
pub fn pos_to_db(pos: f32) -> f32 {
    let pos = pos.clamp(0.0, 1.0);
    for w in TAPER.windows(2) {
        let ((p0, d0), (p1, d1)) = (w[0], w[1]);
        if pos <= p1 {
            return d0 + (d1 - d0) * (pos - p0) / (p1 - p0);
        }
    }
    MAX_DB
}

/// "-6.0", "-inf", "+2.5".
pub fn db_text(db: f32) -> String {
    if db <= MIN_DB {
        "-inf".into()
    } else if db > 0.05 {
        format!("+{db:.1}")
    } else {
        format!("{db:.1}")
    }
}

/// A vertical volume fader `size` big: drag up/down (Shift for fine control),
/// double-click for 0 dB. Returns true when `db` changed.
pub fn fader(ui: &mut egui::Ui, db: &mut f32, size: egui::Vec2) -> bool {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let id = response.id;
    // The cap's travel: inset so the cap stays inside at both ends.
    const CAP_H: f32 = 9.0;
    let top = rect.top() + CAP_H / 2.0;
    let bottom = rect.bottom() - CAP_H / 2.0;
    let y_at = |pos: f32| bottom - (bottom - top) * pos;
    let mut changed = false;

    if response.drag_started() {
        ui.data_mut(|d| d.insert_temp(id, db_to_pos(*db)));
    }
    if response.dragged() {
        let fine = ui.input(|i| i.modifiers.shift);
        let travel = (bottom - top).max(1.0) * if fine { 8.0 } else { 1.0 };
        let mut pos: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(db_to_pos(*db));
        pos = (pos - response.drag_delta().y / travel).clamp(0.0, 1.0);
        ui.data_mut(|d| d.insert_temp(id, pos));
        let new = pos_to_db(pos);
        if new != *db {
            *db = new;
            changed = true;
        }
    }
    if response.double_clicked() && *db != 0.0 {
        *db = 0.0;
        changed = true;
    }

    if ui.is_rect_visible(rect) {
        let painter = ui.painter_at(rect.expand(1.0));
        let x = rect.center().x;
        let tick = Stroke::new(1.0, Color32::from_gray(95));
        for d in TICKS {
            let y = y_at(db_to_pos(d));
            let half = if d == 0.0 { rect.width() / 2.0 } else { 5.0 };
            painter.line_segment([pos2(x - half, y), pos2(x + half, y)], tick);
        }
        // The groove, lit up to the cap like Live's.
        let groove = egui::Rect::from_min_max(pos2(x - 2.0, top), pos2(x + 2.0, bottom));
        painter.rect_filled(groove, 2.0, ui.visuals().extreme_bg_color);
        let cap_y = y_at(db_to_pos(*db));
        if *db > MIN_DB {
            let lit = egui::Rect::from_min_max(pos2(x - 1.0, cap_y), pos2(x + 1.0, bottom));
            painter.rect_filled(lit, 1.0, theme::ACCENT);
        }
        let face = if response.hovered() || response.dragged() {
            Color32::from_gray(215)
        } else {
            Color32::from_gray(180)
        };
        let cap = egui::Rect::from_center_size(pos2(x, cap_y), vec2(rect.width(), CAP_H));
        painter.rect(
            cap,
            2.0,
            face,
            Stroke::new(1.0, Color32::from_gray(20)),
            egui::StrokeKind::Inside,
        );
        painter.line_segment(
            [
                pos2(cap.left() + 2.0, cap_y),
                pos2(cap.right() - 2.0, cap_y),
            ],
            Stroke::new(1.0, Color32::from_gray(40)),
        );
    }
    response.on_hover_text(format!(
        "Volume {} dB (drag; Shift = fine; double-click = 0 dB)",
        db_text(*db)
    ));
    changed
}

/// Size of a small knob, with its value written underneath.
pub const KNOB_SIZE: egui::Vec2 = vec2(38.0, 40.0);
const KNOB_RADIUS: f32 = 11.0;
const START: f32 = std::f32::consts::PI * 0.75;
const SWEEP: f32 = std::f32::consts::PI * 1.5;

/// A small knob for a 0..1 position `n`: drag up/down (Shift = fine), double-click
/// for `default`. The arc grows from the left, or from the middle if `bipolar` (pan).
/// `text` is written under it, `hover` shown when the pointer is over it. Returns
/// true when `n` changed.
pub fn mini_knob(
    ui: &mut egui::Ui,
    n: &mut f32,
    default: f32,
    bipolar: bool,
    text: &str,
    hover: &str,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(KNOB_SIZE, Sense::click_and_drag());
    let id = response.id;
    let mut changed = false;
    if response.drag_started() {
        ui.data_mut(|d| d.insert_temp(id, *n));
    }
    if response.dragged() {
        let speed = if ui.input(|i| i.modifiers.shift) {
            0.0008
        } else {
            0.006
        };
        let mut v: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(*n);
        v = (v - response.drag_delta().y * speed).clamp(0.0, 1.0);
        ui.data_mut(|d| d.insert_temp(id, v));
        if v != *n {
            *n = v;
            changed = true;
        }
    }
    if response.double_clicked() && *n != default {
        *n = default;
        changed = true;
    }

    if ui.is_rect_visible(rect) {
        let painter = ui.painter_at(rect);
        let centre = pos2(rect.center().x, rect.top() + KNOB_RADIUS + 2.0);
        let arc = |from: f32, to: f32, colour: Color32, width: f32| {
            let steps = ((to - from).abs() / 0.1).ceil().max(1.0) as usize;
            let points: Vec<_> = (0..=steps)
                .map(|i| {
                    let a = START + SWEEP * (from + (to - from) * i as f32 / steps as f32);
                    centre + KNOB_RADIUS * vec2(a.cos(), a.sin())
                })
                .collect();
            painter.add(Shape::line(points, Stroke::new(width, colour)));
        };
        arc(0.0, 1.0, ui.visuals().extreme_bg_color, 3.0);
        let from = if bipolar { 0.5 } else { 0.0 };
        if (*n - from).abs() > 0.002 {
            arc(from, *n, theme::ACCENT, 3.0);
        }
        let a = START + SWEEP * *n;
        let face = if response.hovered() || response.dragged() {
            Color32::from_gray(110)
        } else {
            Color32::from_gray(85)
        };
        painter.circle_filled(centre, KNOB_RADIUS - 3.0, face);
        painter.line_segment(
            [
                centre + 2.0 * vec2(a.cos(), a.sin()),
                centre + (KNOB_RADIUS - 3.0) * vec2(a.cos(), a.sin()),
            ],
            Stroke::new(2.0, Color32::from_gray(230)),
        );
        painter.text(
            pos2(rect.center().x, rect.bottom()),
            Align2::CENTER_BOTTOM,
            text,
            FontId::proportional(10.5),
            ui.visuals().widgets.noninteractive.fg_stroke.color,
        );
    }
    response.on_hover_text(hover);
    changed
}

/// Pan as Live writes it: "C", "25L", "50R".
pub fn pan_text(pan: f32) -> String {
    let n = (pan * 50.0).round();
    if n == 0.0 {
        "C".into()
    } else if n < 0.0 {
        format!("{}L", -n)
    } else {
        format!("{n}R")
    }
}

/// A pan knob (-1 left .. 1 right). Returns true when `pan` changed.
pub fn pan_knob(ui: &mut egui::Ui, pan: &mut f32) -> bool {
    let mut n = (*pan + 1.0) / 2.0;
    let changed = mini_knob(
        ui,
        &mut n,
        0.5,
        true,
        &pan_text(*pan),
        "Pan (drag; double-click = centre)",
    );
    if changed {
        // Snap to the middle when close, so centre is easy to find.
        *pan = (n * 2.0 - 1.0).clamp(-1.0, 1.0);
        if pan.abs() < 0.01 {
            *pan = 0.0;
        }
    }
    changed
}

/// A send knob to return `letter` (dB; `MIN_DB` = off, top = 0 dB), on the
/// fader's scale. Returns true when `db` changed.
pub fn send_knob(ui: &mut egui::Ui, letter: char, db: &mut f32) -> bool {
    let full = db_to_pos(0.0);
    let mut n = db_to_pos(*db) / full;
    let text = if *db <= MIN_DB {
        format!("{letter} off")
    } else {
        format!("{letter} {:.0}", db)
    };
    let changed = mini_knob(
        ui,
        &mut n,
        0.0,
        false,
        &text,
        &format!(
            "Send to return {letter}: {} dB (drag; double-click = off)",
            db_text(*db)
        ),
    );
    if changed {
        *db = pos_to_db(n * full).min(0.0);
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taper_round_trips_and_rises() {
        let mut last = -1.0;
        for i in 0..=100 {
            let pos = i as f32 / 100.0;
            let db = pos_to_db(pos);
            assert!(db > last || i == 0, "rises: {db} at {pos}");
            last = db;
            assert!((db_to_pos(db) - pos).abs() < 1e-4, "{pos} → {db}");
        }
        assert_eq!(db_to_pos(MIN_DB), 0.0);
        assert_eq!(db_to_pos(-200.0), 0.0);
        assert_eq!(db_to_pos(MAX_DB), 1.0);
        assert!((db_to_pos(0.0) - 0.8).abs() < 1e-6);
    }

    #[test]
    fn texts() {
        assert_eq!(pan_text(0.0), "C");
        assert_eq!(pan_text(-0.5), "25L");
        assert_eq!(pan_text(1.0), "50R");
        assert_eq!(db_text(MIN_DB), "-inf");
        assert_eq!(db_text(-6.0), "-6.0");
        assert_eq!(db_text(3.0), "+3.0");
    }
}
