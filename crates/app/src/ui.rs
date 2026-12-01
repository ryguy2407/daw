use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use eframe::egui;
use engine::{Command, Host, HostShared};
use instruments::{INSTRUMENTS, InstrumentInfo};

use crate::audio::{self, AudioOutput, OutputDevice};
use crate::knob::knob;
use crate::{keys, midi};

/// Velocity for notes played on the computer keyboard.
const KEY_VELOCITY: f32 = 0.8;

pub struct DawApp {
    /// Queues shared with the audio thread and the MIDI thread.
    shared: Arc<HostShared>,

    // Audio output
    devices: Vec<OutputDevice>,
    /// Id of the chosen device (ids survive a Refresh; list positions might not).
    selected: Option<String>,
    output: Option<AudioOutput>,
    error: Option<String>,

    // MIDI input
    midi_ports: Vec<String>,
    midi_selected: Option<String>,
    midi: Option<midi::MidiConnection>,
    midi_error: Option<String>,

    // Instrument. The UI keeps its own copy of every parameter value; the audio
    // thread's instrument is only ever changed by sending commands.
    instrument: &'static InstrumentInfo,
    params: &'static [engine::ParamDef],
    preset: Option<usize>,
    values: Vec<f32>,

    // Computer keyboard
    /// MIDI note of the C that the A key plays.
    base_note: u8,
    /// Which note each held key started, so releasing it stops the right note even if
    /// the octave changed meanwhile.
    held_keys: HashMap<egui::Key, u8>,
}

impl DawApp {
    pub fn new() -> Self {
        let instrument = &INSTRUMENTS[0];
        let mut app = Self {
            shared: HostShared::new(),
            devices: Vec::new(),
            selected: None,
            output: None,
            error: None,
            midi_ports: Vec::new(),
            midi_selected: None,
            midi: None,
            midi_error: None,
            instrument,
            params: &[],
            preset: None,
            values: Vec::new(),
            base_note: 60,
            held_keys: HashMap::new(),
        };
        app.reset_values();
        app.refresh_devices();
        if let Some(d) = app.devices.first().cloned() {
            app.open_device(&d);
        }
        app.refresh_midi();
        // Connect to the first MIDI keyboard automatically, if there is one.
        if let Some(port) = app.midi_ports.first().cloned() {
            app.connect_midi(port);
        }
        app
    }

    fn reset_values(&mut self) {
        self.params = (self.instrument.create)(48_000.0).params();
        self.values = self.params.iter().map(|p| p.default).collect();
    }

    /// A fresh instance of the current instrument with the UI's parameter values.
    fn build_instrument(&self, sample_rate: f32) -> Box<dyn engine::Instrument> {
        let mut inst = (self.instrument.create)(sample_rate);
        for (id, &v) in self.values.iter().enumerate() {
            inst.set_param(id, v);
        }
        inst
    }

    fn refresh_devices(&mut self) {
        self.devices = audio::list_output_devices();
    }

    fn open_device(&mut self, dev: &OutputDevice) {
        // Drop the old stream first so two devices aren't both open.
        self.output = None;
        let shared = self.shared.clone();
        let result = AudioOutput::start(&dev.device, |sr| {
            Host::new(Some(self.build_instrument(sr)), shared, sr)
        });
        match result {
            Ok(out) => {
                self.output = Some(out);
                self.error = None;
            }
            Err(e) => self.error = Some(e),
        }
        self.selected = Some(dev.id.clone());
    }

    fn refresh_midi(&mut self) {
        match midi::list_inputs() {
            Ok(ports) => {
                self.midi_ports = ports;
                self.midi_error = None;
            }
            Err(e) => {
                self.midi_ports.clear();
                self.midi_error = Some(format!("MIDI unavailable: {e}"));
            }
        }
    }

    fn connect_midi(&mut self, port: String) {
        self.midi = None;
        match midi::connect(&port, self.shared.clone()) {
            Ok(conn) => {
                self.midi = Some(conn);
                self.midi_error = None;
            }
            Err(e) => self.midi_error = Some(e),
        }
        self.midi_selected = Some(port);
    }

    fn select_instrument(&mut self, info: &'static InstrumentInfo) {
        self.instrument = info;
        self.preset = None;
        self.reset_values();
        if let Some(out) = &self.output {
            let inst = self.build_instrument(out.sample_rate);
            self.shared.send(Command::SetInstrument(inst));
        }
    }

    fn select_preset(&mut self, index: usize) {
        let Some(preset) = self.instrument.presets.get(index) else {
            return;
        };
        let params = self.params;
        self.values = params.iter().map(|p| p.default).collect();
        for &(key, value) in preset.values {
            if let Some(i) = engine::param_index(params, key) {
                self.values[i] = value.clamp(params[i].min, params[i].max);
            }
        }
        for (id, &value) in self.values.iter().enumerate() {
            self.shared.send(Command::SetParam { id, value });
        }
        self.preset = Some(index);
    }

    fn release_all_keys(&mut self) {
        for (_, note) in self.held_keys.drain() {
            self.shared.send(Command::NoteOff { note });
        }
    }

    /// Computer-keyboard playing. Ignored while a text field has focus.
    fn handle_keys(&mut self, ctx: &egui::Context) {
        if ctx.memory(|m| m.focused().is_some()) {
            return;
        }
        let events = ctx.input(|i| i.events.clone());
        for event in events {
            match event {
                egui::Event::Key {
                    key,
                    pressed,
                    repeat: false,
                    modifiers,
                    ..
                } if !modifiers.ctrl && !modifiers.command && !modifiers.alt => {
                    if let Some(semi) = keys::semitone(key) {
                        if pressed && !self.held_keys.contains_key(&key) {
                            let note = (self.base_note + semi).min(127);
                            self.held_keys.insert(key, note);
                            self.shared.send(Command::NoteOn {
                                note,
                                velocity: KEY_VELOCITY,
                            });
                        } else if !pressed && let Some(note) = self.held_keys.remove(&key) {
                            self.shared.send(Command::NoteOff { note });
                        }
                    } else if pressed && key == egui::Key::Z {
                        self.base_note = self.base_note.saturating_sub(12).max(12);
                    } else if pressed && key == egui::Key::X {
                        self.base_note = (self.base_note + 12).min(108);
                    }
                }
                // If the window loses focus we'll never see the key-up events, so
                // release everything now rather than leave notes stuck on.
                egui::Event::WindowFocused(false) => self.release_all_keys(),
                _ => {}
            }
        }
    }

    fn device_section(&mut self, ui: &mut egui::Ui) {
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
                .width((ui.available_width() - 80.0).max(120.0))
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

        let mut chosen_midi = None;
        ui.horizontal(|ui| {
            ui.label("MIDI in:");
            let current = match (&self.midi_selected, self.midi_ports.is_empty()) {
                (Some(p), _) => p.as_str(),
                (None, true) => "(no MIDI inputs found)",
                (None, false) => "(none)",
            };
            egui::ComboBox::from_id_salt("midi")
                .selected_text(current)
                .width((ui.available_width() - 80.0).max(120.0))
                .show_ui(ui, |ui| {
                    for port in &self.midi_ports {
                        let is_selected = self.midi_selected.as_ref() == Some(port);
                        if ui.selectable_label(is_selected, port).clicked() {
                            chosen_midi = Some(port.clone());
                        }
                    }
                });
            if ui.button("Refresh").clicked() {
                self.refresh_midi();
            }
        });
        if let Some(port) = chosen_midi {
            self.connect_midi(port);
        }
        if let Some(err) = &self.midi_error {
            ui.colored_label(ui.visuals().warn_fg_color, err);
        }
    }

    fn instrument_section(&mut self, ui: &mut egui::Ui) {
        let mut new_instrument = None;
        let mut new_preset = None;
        ui.horizontal_wrapped(|ui| {
            ui.label("Instrument:");
            egui::ComboBox::from_id_salt("instrument")
                .selected_text(self.instrument.name)
                .show_ui(ui, |ui| {
                    for info in INSTRUMENTS {
                        let selected = std::ptr::eq(info, self.instrument);
                        if ui
                            .selectable_label(selected, info.name)
                            .on_hover_text(info.description)
                            .clicked()
                        {
                            new_instrument = Some(info);
                        }
                    }
                });
            ui.label("Preset:");
            let current = self
                .preset
                .and_then(|i| self.instrument.presets.get(i))
                .map_or("(custom)", |p| p.name);
            egui::ComboBox::from_id_salt("preset")
                .selected_text(current)
                .show_ui(ui, |ui| {
                    for (i, p) in self.instrument.presets.iter().enumerate() {
                        if ui
                            .selectable_label(self.preset == Some(i), p.name)
                            .clicked()
                        {
                            new_preset = Some(i);
                        }
                    }
                });
            if ui
                .button("Panic")
                .on_hover_text("Silence all notes immediately")
                .clicked()
            {
                self.release_all_keys();
                self.shared.send(Command::Panic);
            }
            let voices = self.shared.active_voices.load(Ordering::Relaxed);
            ui.weak(format!("{voices} voice(s)"));
        });
        if let Some(info) = new_instrument {
            self.select_instrument(info);
        }
        if let Some(i) = new_preset {
            self.select_preset(i);
        }

        ui.add_space(8.0);
        // Knobs are generated from the instrument's parameter list. They wrap onto new
        // rows as the window narrows, which suits tiling window managers.
        let params = self.params;
        ui.horizontal_wrapped(|ui| {
            for (id, def) in params.iter().enumerate() {
                if knob(ui, def, &mut self.values[id]) {
                    self.shared.send(Command::SetParam {
                        id,
                        value: self.values[id],
                    });
                    self.preset = None; // edited: no longer exactly the preset
                }
            }
        });
    }
}

impl eframe::App for DawApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_keys(&ctx);
        // Free any instrument the audio thread has swapped out.
        self.shared.collect_garbage();
        // Redraw a few times a second so the voice count stays current.
        ctx.request_repaint_after(Duration::from_millis(100));

        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                self.device_section(ui);
                ui.separator();
                self.instrument_section(ui);
                ui.separator();
                ui.weak(format!(
                    "Play: A–L white keys, W E T Y U O black keys · Z/X octave (A = {}) · \
                     MIDI keyboard + sustain pedal supported",
                    keys::note_name(self.base_note)
                ));
            });
        });
    }
}
