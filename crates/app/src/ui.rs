use std::sync::Arc;
use std::sync::atomic::Ordering;

use eframe::egui;
use engine::ToneParams;
use engine::tone::{MAX_FREQ, MIN_FREQ};

use crate::audio::{self, AudioOutput, OutputDevice};

pub struct DawApp {
    devices: Vec<OutputDevice>,
    /// Id of the chosen device (ids survive a Refresh; list positions might not).
    selected: Option<String>,
    output: Option<AudioOutput>,
    error: Option<String>,
    params: Arc<ToneParams>,
    // UI copies of the params (egui sliders need a `&mut f32`).
    freq: f32,
    volume_db: f32,
}

impl DawApp {
    pub fn new() -> Self {
        let params = Arc::new(ToneParams::default());
        let mut app = Self {
            devices: Vec::new(),
            selected: None,
            output: None,
            error: None,
            freq: params.freq.get(),
            volume_db: 20.0 * params.volume.get().log10(),
            params,
        };
        app.refresh_devices();
        // The default device (if any) is first in the list.
        if let Some(d) = app.devices.first().cloned() {
            app.open_device(&d);
        }
        app
    }

    fn refresh_devices(&mut self) {
        self.devices = audio::list_output_devices();
    }

    fn open_device(&mut self, dev: &OutputDevice) {
        // Drop the old stream first so two devices aren't both open.
        self.output = None;
        match AudioOutput::start(&dev.device, self.params.clone()) {
            Ok(out) => {
                self.output = Some(out);
                self.error = None;
            }
            Err(e) => self.error = Some(e),
        }
        self.selected = Some(dev.id.clone());
    }
}

impl eframe::App for DawApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.heading("Test tone");
            ui.add_space(8.0);

            // --- Device picker ---
            let mut chosen = None;
            ui.horizontal(|ui| {
                ui.label("Output:");
                let current = self
                    .devices
                    .iter()
                    .find(|d| Some(&d.id) == self.selected.as_ref())
                    .map_or("(none)", |d| d.label.as_str());
                egui::ComboBox::from_id_salt("device")
                    .selected_text(current)
                    .width(ui.available_width() - 80.0)
                    .show_ui(ui, |ui| {
                        for dev in &self.devices {
                            let is_selected = self.selected.as_ref() == Some(&dev.id);
                            if ui.selectable_label(is_selected, &dev.label).clicked() {
                                chosen = Some(dev.clone());
                            }
                        }
                    });
                if ui.button("Refresh").clicked() {
                    self.refresh_devices();
                }
            });
            if let Some(dev) = chosen {
                self.open_device(&dev);
            }

            if let Some(out) = &self.output {
                if out.status.failed.load(Ordering::Relaxed) {
                    ui.colored_label(
                        ui.visuals().error_fg_color,
                        "Audio stopped: device lost? Try Refresh and pick it again.",
                    );
                } else {
                    let glitches = out.status.glitches.load(Ordering::Relaxed);
                    if glitches == 0 {
                        ui.weak(&out.description);
                    } else {
                        ui.weak(format!("{}  ·  {glitches} glitch(es)", out.description));
                    }
                }
            }
            if let Some(err) = &self.error {
                ui.colored_label(ui.visuals().error_fg_color, err);
            }
            ui.separator();

            // --- Tone controls ---
            let playing = self.params.playing.load(Ordering::Relaxed);
            if ui
                .button(if playing { "■ Stop" } else { "▶ Play" })
                .clicked()
            {
                self.params.playing.store(!playing, Ordering::Relaxed);
            }

            ui.add_space(8.0);
            let slider_width = (ui.available_width() - 120.0).max(100.0);
            ui.spacing_mut().slider_width = slider_width;
            if ui
                .add(
                    egui::Slider::new(&mut self.freq, MIN_FREQ..=MAX_FREQ)
                        .logarithmic(true)
                        .suffix(" Hz")
                        .text("Frequency"),
                )
                .changed()
            {
                self.params.freq.set(self.freq);
            }
            if ui
                .add(
                    egui::Slider::new(&mut self.volume_db, -60.0..=0.0)
                        .suffix(" dB")
                        .text("Volume"),
                )
                .changed()
            {
                // Decibels feel natural to the ear; convert to linear gain for the engine.
                let gain = if self.volume_db <= -60.0 {
                    0.0
                } else {
                    10f32.powf(self.volume_db / 20.0)
                };
                self.params.volume.set(gain);
            }
        });
    }
}
