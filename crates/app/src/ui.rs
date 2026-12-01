use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use eframe::egui;
use engine::{Command, Host, HostShared};
use instruments::{INSTRUMENTS, InstrumentInfo};

use crate::audio::{self, AudioDevice, AudioOutput};
use crate::input::InputPanel;
use crate::knob::knob;
use crate::presets::{self, UserPreset};
use crate::transport::TransportPanel;
use crate::{keys, midi, platform};

/// Which preset is loaded: a built-in one or one saved to disk.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PresetChoice {
    Factory(usize),
    User(usize),
}

/// Velocity for notes played on the computer keyboard.
const KEY_VELOCITY: f32 = 0.8;

pub struct DawApp {
    /// Queues shared with the audio thread and the MIDI thread.
    shared: Arc<HostShared>,

    // Audio output
    devices: Vec<AudioDevice>,
    /// Id of the chosen device (ids survive a Refresh; list positions might not).
    selected: Option<String>,
    output: Option<AudioOutput>,
    error: Option<String>,

    // MIDI input
    midi_ports: Vec<String>,
    midi_selected: Option<String>,
    midi: Option<midi::MidiConnection>,
    midi_error: Option<String>,

    /// Audio input (mic or looped WAV) for instruments like the vocoder.
    input: InputPanel,
    /// Play/stop, tempo, metronome.
    transport: TransportPanel,

    // Instrument. The UI keeps its own copy of every parameter value; the audio
    // thread's instrument is only ever changed by sending commands.
    instrument: &'static InstrumentInfo,
    params: &'static [engine::ParamDef],
    /// None once a knob has been changed (the sound no longer matches any preset).
    preset: Option<PresetChoice>,
    values: Vec<f32>,
    user_presets: Vec<UserPreset>,
    /// Problems reading preset files, or the result of the last save.
    preset_messages: Vec<String>,
    /// Some(name) while the "save as" box is open.
    save_name: Option<String>,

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
            input: InputPanel::new(),
            transport: TransportPanel::new(),
            instrument,
            params: &[],
            preset: None,
            values: Vec::new(),
            user_presets: Vec::new(),
            preset_messages: Vec::new(),
            save_name: None,
            base_note: 60,
            held_keys: HashMap::new(),
        };
        app.reset_values();
        app.refresh_user_presets();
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

    fn open_device(&mut self, dev: &AudioDevice) {
        // Drop the old stream first so two devices aren't both open.
        self.output = None;
        let shared = self.shared.clone();
        let result = AudioOutput::start(&dev.device, |sr| {
            Host::new(Some(self.build_instrument(sr)), shared, sr)
        });
        match result {
            Ok(out) => {
                // The new Host starts afresh: hand it the current input and transport
                // settings again.
                self.input.apply(&self.shared, Some(out.sample_rate));
                self.transport.apply(&self.shared);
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
        self.save_name = None;
        self.reset_values();
        self.refresh_user_presets();
        if let Some(out) = &self.output {
            let inst = self.build_instrument(out.sample_rate);
            self.shared.send(Command::SetInstrument(inst));
        }
    }

    fn refresh_user_presets(&mut self) {
        let (list, errors) = presets::list(self.instrument.id);
        self.user_presets = list;
        self.preset_messages = errors;
    }

    /// Replace every parameter value and send them all to the audio thread.
    fn apply_values(&mut self, values: Vec<f32>) {
        self.values = values;
        for (id, &value) in self.values.iter().enumerate() {
            self.shared.send(Command::SetParam { id, value });
        }
    }

    fn select_preset(&mut self, choice: PresetChoice) {
        let params = self.params;
        match choice {
            PresetChoice::Factory(i) => {
                let Some(preset) = self.instrument.presets.get(i) else {
                    return;
                };
                let mut values: Vec<f32> = params.iter().map(|p| p.default).collect();
                for &(key, value) in preset.values {
                    if let Some(i) = engine::param_index(params, key) {
                        values[i] = value.clamp(params[i].min, params[i].max);
                    }
                }
                self.apply_values(values);
            }
            PresetChoice::User(i) => {
                let Some(preset) = self.user_presets.get(i) else {
                    return;
                };
                let loaded = preset.file.to_values(params);
                self.preset_messages = if loaded.unknown.is_empty() {
                    Vec::new()
                } else {
                    vec![format!(
                        "'{}' has settings this instrument no longer uses: {}",
                        preset.name,
                        loaded.unknown.join(", ")
                    )]
                };
                self.apply_values(loaded.values);
            }
        }
        self.preset = Some(choice);
    }

    fn preset_name(&self, choice: PresetChoice) -> Option<&str> {
        match choice {
            PresetChoice::Factory(i) => self.instrument.presets.get(i).map(|p| p.name),
            PresetChoice::User(i) => self.user_presets.get(i).map(|p| p.name.as_str()),
        }
    }

    /// Returns true if the preset was saved.
    fn save_preset(&mut self, name: &str) -> bool {
        let Some(path) = presets::path_for(self.instrument.id, name) else {
            self.preset_messages = vec!["Please use a name with some letters or numbers.".into()];
            return false;
        };
        let file = engine::PresetFile::from_values(
            self.instrument.id,
            name.trim(),
            self.params,
            &self.values,
        );
        match presets::save(&path, &file) {
            Ok(()) => {
                self.refresh_user_presets();
                self.preset = self
                    .user_presets
                    .iter()
                    .position(|p| p.path == path)
                    .map(PresetChoice::User);
                self.preset_messages = vec![format!("Saved {}", path.display())];
                true
            }
            Err(e) => {
                self.preset_messages = vec![format!("Couldn't save: {e}")];
                false
            }
        }
    }

    /// The "Save as" row: a name box plus Save/Cancel, with an overwrite check.
    fn save_row(&mut self, ui: &mut egui::Ui) {
        let Some(mut name) = self.save_name.take() else {
            ui.horizontal_wrapped(|ui| {
                if ui.button("Save preset…").clicked() {
                    let start = match self.preset {
                        Some(PresetChoice::User(_)) => {
                            self.preset.and_then(|c| self.preset_name(c))
                        }
                        _ => None,
                    };
                    self.save_name = Some(start.unwrap_or("My Sound").to_string());
                }
                if ui
                    .button("Reload")
                    .on_hover_text("Re-read preset files (e.g. after copying some in)")
                    .clicked()
                {
                    self.refresh_user_presets();
                    self.preset = None;
                }
                if ui
                    .button("Open presets folder")
                    .on_hover_text("Copy .json files here to share presets with the band")
                    .clicked()
                    && let Some(dir) = presets::dir(self.instrument.id)
                    && let Err(e) = platform::open_folder(&dir)
                {
                    self.preset_messages = vec![format!("{e} ({})", dir.display())];
                }
            });
            return;
        };

        let mut keep_open = true;
        ui.horizontal_wrapped(|ui| {
            ui.label("Name:");
            let edit = ui.add(egui::TextEdit::singleline(&mut name).desired_width(180.0));
            if !edit.has_focus() && !edit.lost_focus() {
                edit.request_focus();
            }
            let path = presets::path_for(self.instrument.id, &name);
            let exists = path.as_ref().is_some_and(|p| p.exists());
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let label = if exists { "Overwrite" } else { "Save" };
            if (ui.button(label).clicked() || enter) && self.save_preset(&name) {
                keep_open = false;
            }
            if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                keep_open = false;
            }
            if exists {
                ui.colored_label(ui.visuals().warn_fg_color, "A preset with this name exists");
            }
        });
        if keep_open {
            self.save_name = Some(name);
        }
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

        let sample_rate = self.output.as_ref().map(|o| o.sample_rate);
        self.input
            .ui(ui, &self.shared, sample_rate, self.instrument.uses_input);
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
                .and_then(|c| self.preset_name(c))
                .unwrap_or("(custom)");
            egui::ComboBox::from_id_salt("preset")
                .selected_text(current)
                .show_ui(ui, |ui| {
                    for (i, p) in self.instrument.presets.iter().enumerate() {
                        let choice = PresetChoice::Factory(i);
                        if ui
                            .selectable_label(self.preset == Some(choice), p.name)
                            .clicked()
                        {
                            new_preset = Some(choice);
                        }
                    }
                    if !self.user_presets.is_empty() {
                        ui.separator();
                        ui.weak("My presets");
                        for (i, p) in self.user_presets.iter().enumerate() {
                            let choice = PresetChoice::User(i);
                            if ui
                                .selectable_label(self.preset == Some(choice), &p.name)
                                .clicked()
                            {
                                new_preset = Some(choice);
                            }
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
        if let Some(choice) = new_preset {
            self.select_preset(choice);
        }
        self.save_row(ui);
        for msg in &self.preset_messages {
            ui.weak(msg);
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

        egui::Panel::top("transport").show(ui, |ui| {
            ui.add_space(4.0);
            self.transport.ui(ui, &self.shared);
            ui.add_space(2.0);
        });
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
