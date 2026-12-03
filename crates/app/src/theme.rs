//! The app's look, after Ableton Live's dark theme: flat charcoal panels, two-tone grey
//! buttons with a dark outline, and a few strong colours that mean the same thing
//! everywhere: orange = on / selected, yellow = track on, blue = solo, red = record,
//! green = playing.

use eframe::egui::{self, Color32, CornerRadius, Stroke, Theme, Visuals};

/// On / selected: toggles, selected tabs, knob arcs.
pub const ACCENT: Color32 = Color32::from_rgb(255, 160, 40);
/// Text drawn on a coloured (lit) button.
pub const ON_TEXT: Color32 = Color32::from_rgb(24, 24, 24);
/// A track that's switched on (not muted).
pub const TRACK_ON: Color32 = Color32::from_rgb(240, 200, 50);
pub const SOLO: Color32 = Color32::from_rgb(90, 175, 240);
pub const RECORD: Color32 = Color32::from_rgb(225, 65, 55);
pub const PLAY: Color32 = Color32::from_rgb(95, 200, 90);

/// Window and panel background.
const PANEL: Color32 = Color32::from_gray(38);
/// Track columns, the ruler: a step lighter than the panel.
const SURFACE: Color32 = Color32::from_gray(50);
/// Empty clip slots, text boxes, meters: the deepest tone.
const WELL: Color32 = Color32::from_gray(26);
/// The selected track's column.
pub const SELECTED_SURFACE: Color32 = Color32::from_gray(66);
/// Return tracks: the surface with a hint of blue, to set them apart.
pub const RETURN_SURFACE: Color32 = Color32::from_rgb(44, 46, 54);
/// Outline round buttons and frames.
const OUTLINE: Color32 = Color32::from_gray(20);
/// The selected clip's outline.
pub const SELECTED_OUTLINE: Color32 = Color32::from_gray(235);

/// Set the dark theme up like this (call once at startup).
pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(Theme::Dark);
    ctx.set_visuals_of(Theme::Dark, visuals());
    ctx.style_mut_of(Theme::Dark, |style| {
        style.spacing.button_padding = egui::vec2(6.0, 3.0);
        style.spacing.item_spacing = egui::vec2(6.0, 4.0);
    });
}

fn visuals() -> Visuals {
    let mut v = Visuals::dark();
    let radius = CornerRadius::same(2);
    v.panel_fill = PANEL;
    v.window_fill = Color32::from_gray(44);
    v.window_stroke = Stroke::new(1.0, OUTLINE);
    v.window_corner_radius = CornerRadius::same(4);
    v.menu_corner_radius = CornerRadius::same(3);
    v.faint_bg_color = SURFACE;
    v.extreme_bg_color = WELL;
    v.code_bg_color = WELL;

    // Two tones: a grey button face, a darker outline, lighter when hovered.
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = SURFACE;
    w.noninteractive.weak_bg_fill = SURFACE;
    w.noninteractive.bg_stroke = Stroke::new(1.0, Color32::from_gray(28));
    w.noninteractive.fg_stroke = Stroke::new(1.0, Color32::from_gray(200));
    for (state, face, text) in [
        (&mut w.inactive, 74, 215),
        (&mut w.hovered, 92, 240),
        (&mut w.active, 108, 255),
        (&mut w.open, 74, 230),
    ] {
        state.bg_fill = Color32::from_gray(face);
        state.weak_bg_fill = Color32::from_gray(face);
        state.bg_stroke = Stroke::new(1.0, OUTLINE);
        state.fg_stroke = Stroke::new(1.0, Color32::from_gray(text));
        state.corner_radius = radius;
        state.expansion = 0.0;
    }
    w.noninteractive.corner_radius = radius;

    // Selected / switched on: orange with dark text.
    v.selection.bg_fill = ACCENT;
    v.selection.stroke = Stroke::new(1.0, ON_TEXT);
    v.hyperlink_color = ACCENT;
    v
}

/// A two-tone toggle button: grey when off, `colour` with dark text when on.
/// Returns its response; `on` is flipped when clicked.
pub fn toggle(
    ui: &mut egui::Ui,
    on: &mut bool,
    label: &str,
    colour: Color32,
    size: egui::Vec2,
) -> egui::Response {
    let text = egui::RichText::new(label).color(if *on {
        ON_TEXT
    } else {
        ui.visuals().widgets.inactive.fg_stroke.color
    });
    let mut button = egui::Button::new(text);
    if *on {
        button = button.fill(colour);
    }
    let mut response = ui.add_sized(size, button);
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response
}

/// A plain button that lights up in `colour` (with dark text) while `lit`.
pub fn lit_button(label: &str, lit: bool, colour: Color32) -> egui::Button<'static> {
    let text = egui::RichText::new(label.to_owned());
    if lit {
        egui::Button::new(text.color(ON_TEXT)).fill(colour)
    } else {
        egui::Button::new(text)
    }
}
