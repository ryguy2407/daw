//! A rotary knob widget built from a `ParamDef`.

use eframe::egui::{self, Align2, FontId, Sense, Shape, Stroke, Vec2, pos2, vec2};
use engine::{ParamDef, Unit};

const SIZE: Vec2 = vec2(72.0, 92.0);
const RADIUS: f32 = 20.0;
/// The knob sweeps 270°, starting bottom-left.
const START: f32 = std::f32::consts::PI * 0.75;
const SWEEP: f32 = std::f32::consts::PI * 1.5;

/// Drag up/down to change (hold Shift for fine control), double-click to reset.
/// Choice knobs (e.g. waveform) also step to the next option on a single click.
/// Returns true if the value changed.
pub fn knob(ui: &mut egui::Ui, def: &ParamDef, value: &mut f32) -> bool {
    let (rect, response) = ui.allocate_exact_size(SIZE, Sense::click_and_drag());
    let id = response.id;
    let mut changed = false;
    // Number of options for choice params, else None.
    let choices = match def.unit {
        Unit::Choice(labels) => Some(labels.len().max(2)),
        _ => None,
    };

    if response.drag_started() {
        // Remember the unsnapped position while dragging, so choice knobs (which snap
        // to whole steps) still move with small drags.
        ui.data_mut(|d| d.insert_temp(id, def.to_normalized(*value)));
    }
    if response.dragged() {
        let fine = ui.input(|i| i.modifiers.shift);
        let speed = match choices {
            // About 24 px of drag per option, so choices respond quickly.
            Some(n) => 1.0 / (24.0 * (n - 1) as f32),
            None if fine => 0.0008,
            None => 0.005,
        };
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
    if let Some(n) = choices
        && response.clicked()
    {
        *value = ((value.round() as usize + 1) % n) as f32;
        changed = true;
    }
    if choices.is_none() && response.double_clicked() && *value != def.default {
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
    response.on_hover_text(if choices.is_some() {
        "Click = next option · Drag up/down"
    } else {
        "Drag up/down · Shift = fine · Double-click = reset"
    });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, PointerButton, Pos2, RawInput};
    use engine::Curve;

    const WAVE: ParamDef = ParamDef {
        key: "wave",
        name: "Waveform",
        min: 0.0,
        max: 1.0,
        default: 0.0,
        unit: Unit::Choice(&["Saw", "Square"]),
        curve: Curve::Linear,
    };

    /// Simulate pressing on the knob, dragging upward in small steps, and releasing.
    fn drag_up(def: &ParamDef, start: f32, pixels: f32) -> f32 {
        let ctx = egui::Context::default();
        let mut value = start;
        let p0 = pos2(36.0 + 8.0, 30.0 + 8.0); // inside the knob (CentralPanel has margins)
        let steps = (pixels / 2.0) as usize;
        let mut frames: Vec<Vec<Event>> = vec![vec![Event::PointerMoved(p0)]];
        frames.push(vec![Event::PointerButton {
            pos: p0,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        }]);
        for i in 1..=steps {
            frames.push(vec![Event::PointerMoved(Pos2::new(
                p0.x,
                p0.y - 2.0 * i as f32,
            ))]);
        }
        let end = Pos2::new(p0.x, p0.y - 2.0 * steps as f32);
        frames.push(vec![Event::PointerButton {
            pos: end,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        }]);
        frames.push(vec![]);
        for (i, events) in frames.into_iter().enumerate() {
            let input = RawInput {
                events,
                time: Some(i as f64 * 0.016),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    knob(ui, def, &mut value);
                });
            });
            out.textures_delta.clear(); // headless: nothing to upload to a GPU
        }
        value
    }

    #[test]
    fn choice_knob_switches_with_a_short_drag() {
        assert_eq!(drag_up(&WAVE, 0.0, 40.0), 1.0);
    }

    #[test]
    fn choice_knob_cycles_on_click() {
        // A press and release with no movement is a click.
        assert_eq!(drag_up(&WAVE, 0.0, 0.0), 1.0);
        assert_eq!(drag_up(&WAVE, 1.0, 0.0), 0.0);
    }

    #[test]
    fn continuous_knob_moves_and_ignores_click() {
        let cutoff = ParamDef {
            key: "cutoff",
            name: "Cutoff",
            min: 20.0,
            max: 18_000.0,
            default: 2000.0,
            unit: Unit::Hz,
            curve: Curve::Log,
        };
        assert_eq!(drag_up(&cutoff, 2000.0, 0.0), 2000.0);
        assert!(drag_up(&cutoff, 2000.0, 40.0) > 2000.0);
    }
}
