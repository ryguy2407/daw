//! Development aid: `DAW_SCREENSHOT=window.ppm cargo run -p app` saves a picture of the
//! window about two seconds after it opens, then quits. Lets the UI be checked from a
//! script (e.g. by Claude, which can't see the screen); add `DAW_OPEN=path/to/x.dawset`
//! to open a set first, `DAW_WINDOW_SIZE=1000x1100` for a different window size and
//! `DAW_DETAIL=songwriter` to open on the Songwriter tab. PPM is a minimal image
//! format: a short text header, then raw RGB bytes.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use eframe::egui;

pub struct Screenshot {
    path: Option<PathBuf>,
    started: Instant,
    requested: bool,
    done: Arc<AtomicBool>,
}

const DELAY: Duration = Duration::from_secs(2);

impl Screenshot {
    pub fn from_env() -> Self {
        Self {
            path: std::env::var_os("DAW_SCREENSHOT").map(PathBuf::from),
            started: Instant::now(),
            requested: false,
            done: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Call once per frame.
    pub fn update(&mut self, ctx: &egui::Context) {
        let Some(path) = &self.path else {
            return;
        };
        if self.done.load(Ordering::Relaxed) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(100));
        if self.requested || self.started.elapsed() < DELAY {
            return;
        }
        self.requested = true;
        let (path, done) = (path.clone(), self.done.clone());
        let ctx2 = ctx.clone();
        ctx.request_screenshot(move |image| {
            let [w, h] = image.size;
            let mut bytes = format!("P6\n{w} {h}\n255\n").into_bytes();
            for p in &image.pixels {
                bytes.extend_from_slice(&[p.r(), p.g(), p.b()]);
            }
            if let Err(e) = std::fs::write(&path, bytes) {
                eprintln!("screenshot: couldn't write {}: {e}", path.display());
            }
            done.store(true, Ordering::Relaxed);
            ctx2.request_repaint();
        });
    }
}
