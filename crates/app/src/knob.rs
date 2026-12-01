//! A rotary knob widget built from a `ParamDef`.

use eframe::egui::{self, Align2, FontId, Sense, Shape, Stroke, Vec2, pos2, vec2};
use engine::ParamDef;

const SIZE: Vec2 = vec2(72.0, 92.0);
const RADIUS: f32 = 20.0;
/// The knob sweeps 270°, starting bottom-left.
const START: f32 = std::f32::consts::PI * 0.75;
const SWEEP: f32 = std::f32::consts::PI * 1.5;

/// Drag up/down to change (hold Shift for fine control), double-click to reset.
/// Returns true if the value changed.
pub fn knob(ui: &mut egui::Ui, def: &ParamDef, value: &mut f32) -> bool {
    let (rect, response) = ui.allocate_exact_size(SIZE, Sense::click_and_drag());
    let id = response.id;
    let mut changed = false;

    if response.drag_started() {
        // Remember the unsnapped position while dragging, so choice knobs (which snap
        // to whole steps) still move with small drags.
        ui.data_mut(|d| d.insert_temp(id, def.to_normalized(*value)));
    }
    if response.dragged() {
        let fine = ui.input(|i| i.modifiers.shift);
        let speed = if fine { 0.0008 } else { 0.005 };
        let mut n: f32 = ui
            .data(|d| d.get_temp(id))
            .unwrap_or(def.to_normalized(*value));
        n = (n - response.drag_delta().y * speed).clamp(0.0, 1.0);
        ui.data_mut(|d| d.insert_temp(id, n));
        let new = def.from_normalized(n);
        if new != *value {
            *value = new;
            changed = true;
        }
    }
    if response.double_clicked() && *value != def.default {
        *value = def.default;
        changed = true;
    }

    if ui.is_rect_visible(rect) {
        let visuals = ui.style().interact(&response);
        let center = pos2(rect.center().x, rect.top() + RADIUS + 6.0);
        let n = def.to_normalized(*value);
        let arc = |from: f32, to: f32| -> Vec<egui::Pos2> {
            let steps = 32;
            (0..=steps)
                .map(|i| {
                    let a = from + (to - from) * i as f32 / steps as f32;
                    center + RADIUS * vec2(a.cos(), a.sin())
                })
                .collect()
        };
        let painter = ui.painter();
        let track = ui.visuals().widgets.inactive.bg_fill;
        let accent = ui.visuals().selection.bg_fill;
        painter.add(Shape::line(
            arc(START, START + SWEEP),
            Stroke::new(4.0, track),
        ));
        painter.add(Shape::line(
            arc(START, START + SWEEP * n),
            Stroke::new(4.0, accent),
        ));
        let a = START + SWEEP * n;
        painter.line_segment(
            [center, center + (RADIUS - 4.0) * vec2(a.cos(), a.sin())],
            Stroke::new(2.0, visuals.fg_stroke.color),
        );
        let text = ui.visuals().text_color();
        painter.text(
            pos2(center.x, rect.bottom() - 26.0),
            Align2::CENTER_CENTER,
            def.name,
            FontId::proportional(12.0),
            text,
        );
        painter.text(
            pos2(center.x, rect.bottom() - 10.0),
            Align2::CENTER_CENTER,
            def.format(*value),
            FontId::monospace(11.0),
            ui.visuals().weak_text_color(),
        );
    }
    response.on_hover_text("Drag up/down · Shift = fine · Double-click = reset");
    changed
}
