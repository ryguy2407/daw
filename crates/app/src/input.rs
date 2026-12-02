//! The "Input" row: picks where an instrument's audio input comes from (a mic, or a
//! WAV file played in a loop), shows a level meter, and hands the source to the audio
//! thread. Instruments that use input (the vocoder) and audio tracks listen to it.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use eframe::egui;
use engine::{Command, HostShared, InputSource};

use crate::audio::{self, AudioDevice, AudioInput};

#[derive(Clone, PartialEq)]
enum Choice {
    Off,
    /// A mic / input device, by id.
    Mic(String),
    /// A WAV file, looped.
    File(PathBuf),
}

pub struct InputPanel {
    devices: Vec<AudioDevice>,
    choice: Choice,
    /// The running mic stream, if any. Dropping it stops the mic.
    stream: Option<AudioInput>,
    /// Showing the file-path row (chosen "WAV file" but maybe not loaded yet).
    file_row: bool,
    path_text: String,
    info: Option<String>,
    error: Option<String>,
    /// Meter level shown (peak, falling back slowly).
    level: f32,
    /// How late the input arrives, for lining up audio recordings (ms).
    latency_ms: f32,
}

impl InputPanel {
    pub fn new() -> Self {
        Self {
            devices: audio::list_input_devices(),
            choice: Choice::Off,
            stream: None,
            file_row: false,
            path_text: String::new(),
            info: None,
            error: None,
            level: 0.0,
            latency_ms: 0.0,
        }
    }

    /// (Re)start the chosen source and send it to the audio thread. Called when the
    /// choice changes and whenever the output restarts (new Host, maybe a new rate).
    pub fn apply(&mut self, shared: &HostShared, sample_rate: Option<f32>) {
        // Stop the old mic first: some systems won't open the same device twice.
        self.stream = None;
        self.info = None;
        self.error = None;
        shared.input_glitches.store(0, Ordering::Relaxed);
        let source = match (&self.choice, sample_rate) {
            (Choice::Off, _) => None,
            (_, None) => {
                self.error = Some("Pick an audio output first.".into());
                None
            }
            (Choice::Mic(id), Some(sr)) => self.start_mic(id.clone(), sr),
            (Choice::File(path), Some(sr)) => self.load_file(&path.clone(), sr),
        };
        shared.send(Command::SetInput(source));
        shared.send(Command::SetInputLatency(self.latency_ms));
    }

    fn start_mic(&mut self, id: String, sr: f32) -> Option<InputSource> {
        let Some(dev) = self.devices.iter().find(|d| d.id == id) else {
            self.error = Some("That input device has gone; press Refresh.".into());
            return None;
        };
        match AudioInput::start(&dev.device, sr) {
            Ok((stream, from)) => {
                self.info = Some(stream.description.clone());
                self.stream = Some(stream);
                Some(InputSource::live(from))
            }
            Err(e) => {
                self.error = Some(format!("Couldn't open {}: {e}", dev.label));
                None
            }
        }
    }

    fn load_file(&mut self, path: &Path, sr: f32) -> Option<InputSource> {
        match engine::wav::read_mono(path, sr as u32) {
            Ok(input) => {
                let name = path
                    .file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy();
                let mut info = format!("{name}: {:.1} s, looping", input.samples.len() as f32 / sr);
                if input.channels > 1 {
                    info += ", mixed to mono";
                }
                if input.file_rate != sr as u32 {
                    info += &format!(", converted from {} Hz", input.file_rate);
                }
                self.info = Some(info);
                Some(InputSource::looped(input.samples))
            }
            Err(e) => {
                self.error = Some(e);
                None
            }
        }
    }

    fn label(&self) -> String {
        match &self.choice {
            Choice::Off if self.file_row => "WAV file (loop)".into(),
            Choice::Off => "Off".into(),
            Choice::Mic(id) => self
                .devices
                .iter()
                .find(|d| &d.id == id)
                .map_or_else(|| id.clone(), |d| d.label.clone()),
            Choice::File(_) => "WAV file (loop)".into(),
        }
    }

    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        shared: &HostShared,
        sample_rate: Option<f32>,
        needed: Option<&str>,
    ) {
        // A .wav dropped anywhere on the window becomes the input.
        let dropped = ui.ctx().input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("wav")))
        });
        if let Some(path) = dropped {
            self.path_text = path.display().to_string();
            self.file_row = true;
            self.choice = Choice::File(path);
            self.apply(shared, sample_rate);
        }

        let mut new_choice = None;
        ui.horizontal(|ui| {
            ui.label("Input:");
            egui::ComboBox::from_id_salt("input")
                .selected_text(self.label())
                .width((ui.available_width() - 80.0).max(120.0))
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(self.choice == Choice::Off && !self.file_row, "Off")
                        .clicked()
                    {
                        new_choice = Some(Choice::Off);
                        self.file_row = false;
                    }
                    for dev in &self.devices {
                        let selected = self.choice == Choice::Mic(dev.id.clone());
                        if ui.selectable_label(selected, &dev.label).clicked() {
                            new_choice = Some(Choice::Mic(dev.id.clone()));
                            self.file_row = false;
                        }
                    }
                    if ui
                        .selectable_label(self.file_row, "WAV file (loop)")
                        .clicked()
                    {
                        self.file_row = true;
                        if !self.path_text.is_empty() {
                            new_choice = Some(Choice::File(PathBuf::from(self.path_text.trim())));
                        }
                    }
                });
            if ui.button("Refresh").clicked() {
                self.devices = audio::list_input_devices();
            }
        });

        if self.file_row {
            ui.horizontal_wrapped(|ui| {
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut self.path_text)
                        .hint_text("path/to/voice.wav")
                        .desired_width(260.0),
                );
                let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (ui.button("Load").clicked() || enter) && !self.path_text.trim().is_empty() {
                    new_choice = Some(Choice::File(PathBuf::from(self.path_text.trim())));
                }
                ui.weak("or drop a .wav file on the window");
            });
        }

        if let Some(choice) = new_choice {
            self.choice = choice;
            self.apply(shared, sample_rate);
        }

        if self.choice != Choice::Off {
            // The audio thread records the loudest sample; read and reset it.
            let peak = shared.input_peak.get();
            shared.input_peak.set(0.0);
            self.level = peak.max(self.level * 0.85);
            let db = 20.0 * self.level.max(1e-6).log10();
            ui.horizontal(|ui| {
                ui.label("Level:");
                let bar = egui::ProgressBar::new(((db + 60.0) / 60.0).clamp(0.0, 1.0))
                    .desired_width(160.0)
                    .text(if db > -60.0 {
                        format!("{db:.0} dB")
                    } else {
                        "silent".into()
                    });
                ui.add(bar);
                if let Some(info) = &self.info {
                    ui.weak(info);
                }
            });
            ui.horizontal(|ui| {
                ui.label("Recording offset:");
                let drag = egui::DragValue::new(&mut self.latency_ms)
                    .range(0.0..=500.0)
                    .speed(0.5)
                    .max_decimals(1)
                    .suffix(" ms");
                if ui
                    .add(drag)
                    .on_hover_text(
                        "Audio reaches the computer a little late. If your recordings \
                         sound behind the beat, raise this until they line up (your \
                         interface's input + output latency is a good start).",
                    )
                    .changed()
                {
                    shared.send(Command::SetInputLatency(self.latency_ms));
                }
            });
            let glitches = shared.input_glitches.load(Ordering::Relaxed)
                + self
                    .stream
                    .as_ref()
                    .map_or(0, |s| s.status.glitches.load(Ordering::Relaxed));
            if glitches > 0 {
                ui.weak(format!("{glitches} input hiccup(s)"));
            }
            if self
                .stream
                .as_ref()
                .is_some_and(|s| s.status.failed.load(Ordering::Relaxed))
            {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    "Input stopped: device unplugged? Press Refresh and pick it again.",
                );
            }
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
        }
        if let Some(err) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, err);
        }
        if let Some(why) = needed
            && self.choice == Choice::Off
        {
            ui.colored_label(ui.visuals().warn_fg_color, why);
        }
    }
}
