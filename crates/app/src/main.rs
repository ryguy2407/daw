mod audio;
mod controller;
mod fx;
mod input;
mod keys;
mod knob;
mod meter;
mod midi;
mod piano_roll;
mod platform;
mod presets;
mod returns;
mod screenshot;
mod track;
mod transport;
mod ui;

// In debug builds, swap in an allocator that can detect allocations. Any allocation
// made inside `assert_no_alloc(|| ...)` (we wrap the audio callback in it) aborts the
// program with a message, so real-time rule violations show up straight away.
// Release builds use the normal allocator with zero overhead.
#[cfg(debug_assertions)]
#[global_allocator]
static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("DAW")
            .with_inner_size([1000.0, 780.0])
            .with_min_inner_size([360.0, 300.0]),
        ..Default::default()
    };
    eframe::run_native(
        "DAW",
        options,
        Box::new(|cc| {
            // Always dark, whatever the OS is set to (egui follows the system theme by
            // default). The grid's colours are designed for a dark background.
            cc.egui_ctx.set_theme(eframe::egui::Theme::Dark);
            Ok(Box::new(ui::DawApp::new(&cc.egui_ctx)))
        }),
    )
}
