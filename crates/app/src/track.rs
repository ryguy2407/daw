//! One track in the UI: its instrument, preset and knob values, volume and mute. An
//! *audio track* has no instrument: it records and plays audio clips.
//!
//! The UI keeps its own copy of every value; the audio thread's track is only ever
//! changed by sending commands (tagged with the track's engine `slot`).

use eframe::egui;
use engine::{AtomicF32, Clip, Command, Host, HostShared, MAX_RETURNS};
use instruments::{INSTRUMENTS, InstrumentInfo};

use crate::fx::EffectUi;
use crate::knob::knob;
use crate::platform;
use crate::presets::{self, UserPreset};

/// Which preset is loaded: a built-in one or one saved to disk.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PresetChoice {
    Factory(usize),
    User(usize),
}

/// Clip slots shown per track (rows in the grid). The engine has room for more.
pub const SCENES: usize = 8;

/// Track volume range in dB. The bottom of the range means silent.
pub const MIN_DB: f32 = -60.0;
pub const MAX_DB: f32 = 6.0;

pub struct TrackUi {
    /// Which engine track this is (stays the same when other tracks are removed).
    pub slot: usize,
    pub instrument: &'static InstrumentInfo,
    params: &'static [engine::ParamDef],
    /// None once a knob has been changed (the sound no longer matches any preset).
    preset: Option<PresetChoice>,
    values: Vec<f32>,
    user_presets: Vec<UserPreset>,
    /// Problems reading preset files, or the result of the last save.
    preset_messages: Vec<String>,
    /// Some(name) while the "save as" box is open.
    save_name: Option<String>,
    /// The clips in this track's slots (the UI's copy; the engine has its own, though
    /// audio clips share their samples).
    pub clips: Vec<Option<Clip>>,
    /// An audio track: no instrument; ● Rec records the audio input.
    pub audio: bool,
    /// Hear the input through this track (audio tracks).
    pub monitor: bool,
    pub volume_db: f32,
    /// -1 (left) ..= 1 (right).
    pub pan: f32,
    pub muted: bool,
    pub solo: bool,
    /// Meter levels shown, [left, right].
    pub level: [f32; 2],
    /// The effect chain, in order.
    pub effects: Vec<EffectUi>,
    /// Send level (dB) to each return; [`MIN_DB`] = off.
    pub sends_db: [f32; MAX_RETURNS],
}

impl TrackUi {
    pub fn new(slot: usize, instrument: &'static InstrumentInfo) -> Self {
        let mut t = Self {
            slot,
            instrument,
            params: &[],
            preset: None,
            values: Vec::new(),
            user_presets: Vec::new(),
            preset_messages: Vec::new(),
            save_name: None,
            clips: vec![None; SCENES],
            audio: false,
            monitor: false,
            volume_db: 0.0,
            pan: 0.0,
            muted: false,
            solo: false,
            level: [0.0; 2],
            effects: Vec::new(),
            sends_db: [MIN_DB; MAX_RETURNS],
        };
        t.reset_values();
        t.refresh_user_presets();
        t
    }

    /// Short name for the track header.
    pub fn name(&self) -> String {
        if self.audio {
            format!("{} Audio", self.slot + 1)
        } else {
            format!("{} {}", self.slot + 1, self.instrument.name)
        }
    }

    pub fn gain(&self) -> f32 {
        db_to_gain(self.volume_db)
    }

    /// Put this track (instrument with its values, mixer settings, clips) on a fresh
    /// host, before it starts running.
    pub fn set_up(&self, host: &mut Host, sample_rate: f32) {
        host.set_instrument(self.slot, self.build_instrument(sample_rate));
        host.set_track_volume(self.slot, self.gain());
        host.set_track_pan(self.slot, self.pan);
        host.set_track_mute(self.slot, self.muted);
        host.set_track_solo(self.slot, self.solo);
        for (send, &db) in self.sends_db.iter().enumerate() {
            host.set_send(self.slot, send, db_to_gain(db));
        }
        for (i, fx) in self.effects.iter().enumerate() {
            // (Can't fail: the UI never holds more than the engine has room for.)
            let _ = host.insert_effect(self.slot, i, fx.build(sample_rate));
            host.set_effect_enabled(self.slot, i, fx.enabled);
        }
        for (scene, clip) in self.clips.iter().enumerate() {
            if let Some(clip) = clip {
                host.set_clip(self.slot, scene, Some(Box::new(clip.clone())));
            }
        }
    }

    /// Settings that are sent as commands even to a fresh host.
    pub fn send_settings(&self, shared: &HostShared) {
        shared.send(Command::SetTrackMonitor {
            track: self.slot,
            on: self.audio && self.monitor,
        });
    }

    /// Put a clip in one of this track's slots (None = empty it), here and in the engine.
    pub fn set_clip(&mut self, scene: usize, clip: Option<Clip>, shared: &HostShared) {
        if scene >= SCENES {
            return;
        }
        self.clips[scene] = clip.clone();
        shared.send(Command::SetClip {
            track: self.slot,
            slot: scene,
            clip: clip.map(Box::new),
        });
    }

    /// Send a fresh instance of the instrument to the engine track.
    pub fn send_instrument(&self, shared: &HostShared, sample_rate: f32) {
        shared.send(Command::SetInstrument {
            track: self.slot,
            instrument: self.build_instrument(sample_rate),
        });
    }

    fn reset_values(&mut self) {
        self.params = (self.instrument.create)(48_000.0).params();
        self.values = self.params.iter().map(|p| p.default).collect();
    }

    /// A fresh instance of the instrument with the UI's parameter values (None for an
    /// audio track).
    fn build_instrument(&self, sample_rate: f32) -> Option<Box<dyn engine::Instrument>> {
        if self.audio {
            return None;
        }
        let mut inst = (self.instrument.create)(sample_rate);
        for (id, &v) in self.values.iter().enumerate() {
            inst.set_param(id, v);
        }
        Some(inst)
    }

    fn select_instrument(
        &mut self,
        info: &'static InstrumentInfo,
        shared: &HostShared,
        sample_rate: Option<f32>,
    ) {
        self.audio = false;
        self.instrument = info;
        self.preset = None;
        self.save_name = None;
        self.reset_values();
        self.refresh_user_presets();
        if let Some(sr) = sample_rate {
            self.send_instrument(shared, sr);
        }
    }

    fn refresh_user_presets(&mut self) {
        let (list, errors) = presets::list(self.instrument.id);
        self.user_presets = list;
        self.preset_messages = errors;
    }

    /// Replace every parameter value and send them all to the audio thread.
    fn apply_values(&mut self, values: Vec<f32>, shared: &HostShared) {
        self.values = values;
        for (id, &value) in self.values.iter().enumerate() {
            shared.send(Command::SetParam {
                track: self.slot,
                id,
                value,
            });
        }
    }

    fn select_preset(&mut self, choice: PresetChoice, shared: &HostShared) {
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
                self.apply_values(values, shared);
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
                self.apply_values(loaded.values, shared);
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

    /// The selected track's editor: instrument and preset pickers, then the knobs.
    /// The selected track's editor: its instrument, then its effects.
    pub fn editor_ui(&mut self, ui: &mut egui::Ui, shared: &HostShared, sample_rate: Option<f32>) {
        self.instrument_ui(ui, shared, sample_rate);
        ui.add_space(8.0);
        ui.separator();
        ui.strong("Effects");
        self.effects_ui(ui, shared, sample_rate);
    }

    fn instrument_ui(&mut self, ui: &mut egui::Ui, shared: &HostShared, sample_rate: Option<f32>) {
        let mut new_instrument = None;
        let mut new_preset = None;
        let mut make_audio = false;
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!("Track {}", self.slot + 1));
            ui.label("Instrument:");
            let shown = if self.audio {
                "Audio track"
            } else {
                self.instrument.name
            };
            egui::ComboBox::from_id_salt(("instrument", self.slot))
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(self.audio, "Audio track")
                        .on_hover_text("No instrument: record your mic or interface into clips")
                        .clicked()
                    {
                        make_audio = true;
                    }
                    ui.separator();
                    for info in INSTRUMENTS {
                        let selected = !self.audio && std::ptr::eq(info, self.instrument);
                        if ui
                            .selectable_label(selected, info.name)
                            .on_hover_text(info.description)
                            .clicked()
                        {
                            new_instrument = Some(info);
                        }
                    }
                });
            if self.audio {
                if ui
                    .toggle_value(&mut self.monitor, "Monitor")
                    .on_hover_text(
                        "Hear the input through this track. Leave off if your audio \
                         interface has its own (zero-latency) monitoring, or with a mic \
                         near speakers (feedback!)",
                    )
                    .changed()
                {
                    self.send_settings(shared);
                }
                return;
            }
            ui.label("Preset:");
            let current = self
                .preset
                .and_then(|c| self.preset_name(c))
                .unwrap_or("(custom)");
            egui::ComboBox::from_id_salt(("preset", self.slot))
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
            let voices = shared.track_voices[self.slot].load(std::sync::atomic::Ordering::Relaxed);
            ui.weak(format!("{voices} voice(s)"));
        });
        if make_audio && !self.audio {
            self.audio = true;
            self.preset = None;
            self.save_name = None;
            if sample_rate.is_some() {
                self.send_instrument(shared, 0.0);
            }
            self.send_settings(shared);
        }
        if let Some(info) = new_instrument {
            self.select_instrument(info, shared, sample_rate);
            self.send_settings(shared);
        }
        if self.audio {
            ui.weak(
                "Audio track: pick an input under Setup, select an empty slot and press \
                 ● Rec. Recordings loop in time; changing the tempo speeds them up or \
                 slows them down (and changes their pitch), like a record.",
            );
            return;
        }
        if let Some(choice) = new_preset {
            self.select_preset(choice, shared);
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
                    shared.send(Command::SetParam {
                        track: self.slot,
                        id,
                        value: self.values[id],
                    });
                    self.preset = None; // edited: no longer exactly the preset
                }
            }
        });
    }

    /// Update the meter from the audio thread's peaks.
    pub fn read_meter(&mut self, shared: &HostShared) {
        read_peaks(&shared.track_peaks[self.slot], &mut self.level);
    }
}

/// dB to linear gain; the bottom of the range ([`MIN_DB`]) is silent.
pub fn db_to_gain(db: f32) -> f32 {
    if db <= MIN_DB {
        0.0
    } else {
        10f32.powf(db / 20.0)
    }
}

/// Update meter levels from the audio thread's [left, right] peaks (read and reset
/// them): jump up to a new peak, fall back slowly.
pub fn read_peaks(peaks: &[AtomicF32; 2], level: &mut [f32; 2]) {
    for (p, l) in peaks.iter().zip(level.iter_mut()) {
        *l = p.get().max(*l * 0.85);
        p.set(0.0);
    }
}

/// A small stereo level meter (left bar above right): green, then yellow above
/// -12 dB, red above -3 dB.
pub fn meter(ui: &mut egui::Ui, level: [f32; 2], width: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 7.0), egui::Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 2.0, ui.visuals().extreme_bg_color);
    for (side, &level) in level.iter().enumerate() {
        let db = 20.0 * level.max(1e-6).log10();
        let fill = ((db - MIN_DB) / -MIN_DB).clamp(0.0, 1.0);
        if fill > 0.0 {
            let colour = if db > -3.0 {
                egui::Color32::from_rgb(230, 70, 60)
            } else if db > -12.0 {
                egui::Color32::from_rgb(230, 200, 60)
            } else {
                egui::Color32::from_rgb(90, 200, 100)
            };
            let top = rect.top() + side as f32 * 4.0;
            let bar = egui::Rect::from_min_size(
                egui::pos2(rect.left(), top),
                egui::vec2(rect.width() * fill, 3.0),
            );
            painter.rect_filled(bar, 1.0, colour);
        }
    }
}

/// A dB value box for volumes: drag to change, double-click for 0 dB. Returns true
/// when the value changed.
pub fn volume_box(ui: &mut egui::Ui, db: &mut f32) -> bool {
    let r = ui.add(
        egui::DragValue::new(db)
            .range(MIN_DB..=MAX_DB)
            .speed(0.3)
            .max_decimals(1)
            .custom_formatter(|db, _| {
                if db <= MIN_DB as f64 {
                    "-inf dB".into()
                } else {
                    format!("{db:.1} dB")
                }
            }),
    );
    if r.double_clicked() {
        *db = 0.0;
    }
    r.changed() || r.double_clicked()
}

/// A send level box: "A -inf" .. "A 0.0", drag to change, double-click for off.
pub fn send_box(ui: &mut egui::Ui, letter: char, db: &mut f32) -> bool {
    let r = ui
        .add(
            egui::DragValue::new(db)
                .range(MIN_DB..=0.0)
                .speed(0.3)
                .max_decimals(1)
                .custom_formatter(move |db, _| {
                    if db <= MIN_DB as f64 {
                        format!("{letter} off")
                    } else {
                        format!("{letter} {db:.0}")
                    }
                })
                .custom_parser(|t| {
                    let t = t
                        .trim()
                        .trim_start_matches(|c: char| c.is_alphabetic())
                        .trim();
                    t.trim_end_matches("dB").trim().parse().ok()
                }),
        )
        .on_hover_text(format!(
            "Send to return {letter} (dB; drag up from off; double-click for off)"
        ));
    if r.double_clicked() {
        *db = MIN_DB;
    }
    r.changed() || r.double_clicked()
}

/// A pan value box: "50L" .. "C" .. "50R" (like Ableton), double-click to centre.
pub fn pan_box(ui: &mut egui::Ui, pan: &mut f32) -> bool {
    let r = ui
        .add(
            egui::DragValue::new(pan)
                .range(-1.0..=1.0)
                .speed(0.01)
                .custom_formatter(|p, _| {
                    let n = (p * 50.0).round();
                    if n == 0.0 {
                        "C".into()
                    } else if n < 0.0 {
                        format!("{}L", -n)
                    } else {
                        format!("{n}R")
                    }
                })
                .custom_parser(|text| {
                    let t = text.trim().to_ascii_uppercase();
                    if t == "C" {
                        return Some(0.0);
                    }
                    let (num, sign) = match t.strip_suffix('L') {
                        Some(n) => (n, -1.0),
                        None => (t.strip_suffix('R').unwrap_or(&t), 1.0),
                    };
                    num.trim().parse::<f64>().ok().map(|n| sign * n / 50.0)
                }),
        )
        .on_hover_text("Pan (double-click to centre)");
    if r.double_clicked() {
        *pan = 0.0;
    }
    r.changed() || r.double_clicked()
}
