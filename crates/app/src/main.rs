mod audio;
mod controller;
mod fx;
mod input;
mod keys;
mod kits;
mod knob;
mod meter;
mod midi;
mod mixer;
mod piano_roll;
mod platform;
mod presets;
mod returns;
mod screenshot;
mod songwriter;
mod theme;
mod track;
mod transport;
mod ui;
mod xy_pad;

// In debug builds, swap in an allocator that can detect allocations. Any allocation
// made inside `assert_no_alloc(|| ...)` (we wrap the audio callback in it) aborts the
// program with a message, so real-time rule violations show up straight away.
// Release builds use the normal allocator with zero overhead.
#[cfg(debug_assertions)]
#[global_allocator]
static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;

fn main() -> eframe::Result {
    // `DAW_WINDOW_SIZE=1000x1100` (development aid, e.g. for taller screenshots).
    let size = std::env::var("DAW_WINDOW_SIZE")
        .ok()
        .and_then(|v| {
            let (w, h) = v.split_once('x')?;
            Some([w.trim().parse().ok()?, h.trim().parse().ok()?])
        })
        .unwrap_or([1000.0, 780.0]);
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("DAW")
            .with_inner_size(size)
            .with_min_inner_size([360.0, 300.0]),
        ..Default::default()
    };
    eframe::run_native(
        "DAW",
        options,
        Box::new(|cc| {
            // Always our dark theme, whatever the OS is set to (egui follows the
            // system theme by default). The grid's colours are designed for it.
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(ui::DawApp::new(&cc.egui_ctx)))
        }),
    )
}
