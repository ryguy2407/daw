//! An X/Y pad: two parameters on one square (e.g. a drummer's Density across and
//! Complexity up). Click or drag anywhere to set both; double-click to reset them.

use eframe::egui::{self, Align2, FontId, Pos2, Rect, Sense, Stroke, pos2, vec2};
use engine::ParamDef;
use instruments::XyPad;

use crate::theme;

const SIDE: f32 = 168.0;
const DOT: f32 = 7.0;

/// The point in `rect` as (across, up), each 0..=1. Up is 1 at the top.
pub fn to_unit(rect: Rect, p: Pos2) -> (f32, f32) {
    let x = (p.x - rect.left()) / rect.width();
    let y = (rect.bottom() - p.y) / rect.height();
    (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0))
}

/// Where (across, up), each 0..=1, is in `rect`.
pub fn to_point(rect: Rect, x: f32, y: f32) -> Pos2 {
    pos2(
        rect.left() + x.clamp(0.0, 1.0) * rect.width(),
        rect.bottom() - y.clamp(0.0, 1.0) * rect.height(),
    )
}

/// Draw the pad for `x_def`/`y_def` and let the user move it. Returns true if either
/// value changed.
pub fn xy_pad(
    ui: &mut egui::Ui,
    pad: &XyPad,
    x_def: &ParamDef,
    x: &mut f32,
    y_def: &ParamDef,
    y: &mut f32,
) -> bool {
    let mut changed = false;
    ui.vertical(|ui| {
        let (rect, response) = ui.allocate_exact_size(vec2(SIDE, SIDE), Sense::click_and_drag());
        let response = response.on_hover_text(format!(
            "Drag: {} ({} → {}) across, {} ({} → {}) up · double-click: reset",
            x_def.name, pad.x_ends.0, pad.x_ends.1, y_def.name, pad.y_ends.0, pad.y_ends.1
        ));
        if response.double_clicked() {
            changed = *x != x_def.default || *y != y_def.default;
            *x = x_def.default;
            *y = y_def.default;
        } else if (response.is_pointer_button_down_on() || response.dragged())
            && let Some(p) = response.interact_pointer_pos()
        {
            let (nx, ny) = to_unit(rect, p);
            let (new_x, new_y) = (x_def.from_normalized(nx), y_def.from_normalized(ny));
            if new_x != *x || new_y != *y {
                *x = new_x;
                *y = new_y;
                changed = true;
            }
        }

        if ui.is_rect_visible(rect) {
            let painter = ui.painter_at(rect.expand(1.0));
            let visuals = ui.visuals();
            painter.rect_filled(rect, 4.0, visuals.extreme_bg_color);
            let grid = Stroke::new(1.0, visuals.widgets.noninteractive.bg_stroke.color);
            for k in 1..4 {
                let f = k as f32 / 4.0;
                let gx = rect.left() + f * rect.width();
                let gy = rect.top() + f * rect.height();
                painter.line_segment([pos2(gx, rect.top()), pos2(gx, rect.bottom())], grid);
                painter.line_segment([pos2(rect.left(), gy), pos2(rect.right(), gy)], grid);
            }
            let weak = visuals.weak_text_color();
            let font = FontId::proportional(11.0);
            let inset = 4.0;
            painter.text(
                rect.left_top() + vec2(inset, inset),
                Align2::LEFT_TOP,
                pad.y_ends.1,
                font.clone(),
                weak,
            );
            painter.text(
                rect.left_bottom() + vec2(inset, -inset),
                Align2::LEFT_BOTTOM,
                pad.y_ends.0,
                font.clone(),
                weak,
            );
            let dot = to_point(rect, x_def.to_normalized(*x), y_def.to_normalized(*y));
            let guide = Stroke::new(1.0, theme::ACCENT.gamma_multiply(0.35));
            painter.line_segment([pos2(dot.x, rect.top()), pos2(dot.x, rect.bottom())], guide);
            painter.line_segment([pos2(rect.left(), dot.y), pos2(rect.right(), dot.y)], guide);
            painter.circle_filled(dot, DOT, theme::ACCENT);
            let outline = if response.hovered() || response.dragged() {
                theme::SELECTED_OUTLINE
            } else {
                visuals.widgets.inactive.bg_stroke.color
            };
            painter.rect_stroke(
                rect,
                4.0,
                Stroke::new(1.0, outline),
                egui::StrokeKind::Inside,
            );
        }

        // What each side means, then the values.
        ui.allocate_ui(vec2(SIDE, 14.0), |ui| {
            ui.horizontal(|ui| {
                ui.set_width(SIDE);
                ui.weak(pad.x_ends.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.weak(format!("{} →", pad.x_ends.1));
                });
            });
        });
        ui.label(format!(
            "{} {} · {} {}",
            x_def.name,
            x_def.format(*x),
            y_def.name,
            y_def.format(*y)
        ));
    });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn up_is_up_and_points_round_trip() {
        let rect = Rect::from_min_size(pos2(10.0, 20.0), vec2(100.0, 200.0));
        assert_eq!(to_unit(rect, rect.left_bottom()), (0.0, 0.0));
        assert_eq!(to_unit(rect, rect.right_top()), (1.0, 1.0));
        assert_eq!(to_unit(rect, pos2(35.0, 170.0)), (0.25, 0.25));
        // Outside the pad (dragging past its edge) stays on the edge.
        assert_eq!(to_unit(rect, pos2(-50.0, 900.0)), (0.0, 0.0));
        let p = to_point(rect, 0.3, 0.8);
        let (x, y) = to_unit(rect, p);
        assert!((x - 0.3).abs() < 1e-6 && (y - 0.8).abs() < 1e-6);
    }
}
