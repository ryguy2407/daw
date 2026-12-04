//! One track in the UI: its instrument, preset and knob values, volume and mute. An
//! *audio track* has no instrument: it records and plays audio clips.
//!
//! The UI keeps its own copy of every value; the audio thread's track is only ever
//! changed by sending commands (tagged with the track's engine `slot`).

use eframe::egui;
use engine::{Clip, Command, Host, HostShared, Lane, MAX_RETURNS, MidiClip, Placement};
use instruments::{INSTRUMENTS, InstrumentInfo};

use crate::fx::EffectUi;
use crate::kits::{KitSlot, Pick};
use crate::knob::knob;
use crate::meter::Meter;
use crate::platform;
use crate::presets::{self, UserPreset};
use crate::xy_pad;

/// Which preset is loaded: a built-in one or one saved to disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    /// The Arrangement View timeline (the UI's copy), sorted by start.
    pub arrangement: Vec<Placement>,
    /// An audio track: no instrument; ● Rec records the audio input.
    pub audio: bool,
    /// Hear the input through this track (audio tracks).
    pub monitor: bool,
    pub volume_db: f32,
    /// -1 (left) ..= 1 (right).
    pub pan: f32,
    pub muted: bool,
    pub solo: bool,
    pub meter: Meter,
    /// The effect chain, in order.
    pub effects: Vec<EffectUi>,
    /// Send level (dB) to each return; [`MIN_DB`] = off.
    pub sends_db: [f32; MAX_RETURNS],
    /// A sampled kit, for instruments that can play one.
    pub kit: KitSlot,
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
            arrangement: Vec::new(),
            audio: false,
            monitor: false,
            volume_db: 0.0,
            pan: 0.0,
            muted: false,
            solo: false,
            meter: Meter::default(),
            effects: Vec::new(),
            sends_db: [MIN_DB; MAX_RETURNS],
            kit: KitSlot::default(),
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
        host.set_lane(self.slot, self.lane());
    }

    /// The engine's copy of the timeline (None if it's empty).
    fn lane(&self) -> Option<Box<Lane>> {
        (!self.arrangement.is_empty()).then(|| Box::new(Lane::new(self.arrangement.clone())))
    }

    /// Replace the timeline, here and in the engine.
    pub fn set_arrangement(&mut self, mut placements: Vec<Placement>, shared: &HostShared) {
        placements.sort_by(|a, b| a.start.total_cmp(&b.start));
        self.arrangement = placements;
        shared.send(Command::SetLane {
            track: self.slot,
            lane: self.lane(),
        });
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
        let mut inst = self.instrument.build(sample_rate, self.kit.kit.as_ref());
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
        if !info.uses_kits() {
            self.kit.clear(); // (switching Drums <-> Drummer keeps it)
        }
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

    /// The selected track's editor: its instrument, then its effects. Returns a clip
    /// the instrument made ("Make clip"), for the caller to put in a slot.
    pub fn editor_ui(
        &mut self,
        ui: &mut egui::Ui,
        shared: &HostShared,
        sample_rate: Option<f32>,
    ) -> Option<MidiClip> {
        let made = self.instrument_ui(ui, shared, sample_rate);
        ui.add_space(8.0);
        ui.separator();
        ui.strong("Effects");
        self.effects_ui(ui, shared, sample_rate);
        made
    }

    /// Instrument and preset pickers, then the knobs.
    fn instrument_ui(
        &mut self,
        ui: &mut egui::Ui,
        shared: &HostShared,
        sample_rate: Option<f32>,
    ) -> Option<MidiClip> {
        let mut made = None;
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
            if let Some(make) = self.instrument.make_clip
                && ui
                    .button("Make clip")
                    .on_hover_text(
                        "Write what it's playing (8 bars) into a clip on this track: the \
                         selected empty slot, or the first empty one. Edit it in the piano \
                         roll. Once the track has clips, they're in charge: launch one to \
                         hear it, stop it for silence (delete them all to hand back)",
                    )
                    .clicked()
            {
                made = Some(make(&self.values));
            }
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
            return made;
        }
        if let Some(choice) = new_preset {
            self.select_preset(choice, shared);
        }
        self.save_row(ui);
        for msg in &self.preset_messages {
            ui.weak(msg);
        }

        if self.instrument.uses_kits() {
            match self.kit.ui(ui, self.slot) {
                Some(Pick::Load(path)) => self.kit.load(path),
                Some(Pick::Modelled) => {
                    self.kit.clear();
                    if let Some(sr) = sample_rate {
                        self.send_instrument(shared, sr);
                    }
                }
                None => {}
            }
        }
        ui.add_space(8.0);
        // Knobs are generated from the instrument's parameter list. They wrap onto new
        // rows as the window narrows, which suits tiling window managers.
        let params = self.params;
        let index = |key: &str| params.iter().position(|p| p.key == key);
        let mut changed: Vec<usize> = Vec::new();
        // An X/Y pad first (with its knobs beside it), if the instrument has one.
        let mut on_pad: Vec<usize> = Vec::new();
        if let Some(pad) = &self.instrument.xy_pad
            && let (Some(xi), Some(yi)) = (index(pad.x), index(pad.y))
        {
            let beside: Vec<usize> = pad.beside.iter().filter_map(|k| index(k)).collect();
            on_pad.extend([xi, yi]);
            on_pad.extend(&beside);
            ui.horizontal_top(|ui| {
                let (mut x, mut y) = (self.values[xi], self.values[yi]);
                if xy_pad::xy_pad(ui, pad, &params[xi], &mut x, &params[yi], &mut y) {
                    self.values[xi] = x;
                    self.values[yi] = y;
                    changed.extend([xi, yi]);
                }
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    for row in beside.chunks(3) {
                        ui.horizontal(|ui| {
                            for &id in row {
                                if knob(ui, &params[id], &mut self.values[id]) {
                                    changed.push(id);
                                }
                            }
                        });
                    }
                });
            });
            ui.add_space(4.0);
        }
        ui.horizontal_wrapped(|ui| {
            for (id, def) in params.iter().enumerate() {
                if !on_pad.contains(&id) && knob(ui, def, &mut self.values[id]) {
                    changed.push(id);
                }
            }
        });
        for id in changed {
            shared.send(Command::SetParam {
                track: self.slot,
                id,
                value: self.values[id],
            });
            self.preset = None; // edited: no longer exactly the preset
        }
        made
    }

    /// For saving in a project. Clips still being recorded are left out (with a
    /// message in `warnings`).
    pub fn to_file(&self, warnings: &mut Vec<String>) -> project::Track {
        let instrument = (!self.audio).then(|| {
            let preset = self.preset.and_then(|c| self.preset_name(c));
            let mut device =
                project::Device::new(self.instrument.id, self.params, &self.values, preset);
            if self.instrument.uses_kits() {
                device.kit = self.kit.path.clone();
            }
            device
        });
        let mut clips = Vec::new();
        for (scene, clip) in self.clips.iter().enumerate() {
            let Some(clip) = clip else { continue };
            if clip.is_open() {
                warnings.push(format!(
                    "Track {} slot {}: still recording, not saved",
                    self.slot + 1,
                    scene + 1
                ));
                continue;
            }
            let clip = project::ClipData::from_clip(clip);
            clips.push(project::Slot { scene, clip });
        }
        project::Track {
            instrument,
            monitor: self.monitor,
            volume_db: self.volume_db,
            pan: self.pan,
            mute: self.muted,
            solo: self.solo,
            sends_db: self.sends_db.to_vec(),
            effects: self.effects.iter().map(EffectUi::to_device).collect(),
            clips,
            arrangement: self
                .arrangement
                .iter()
                .map(project::Placed::from_placement)
                .collect(),
        }
    }

    /// From a loaded project, as engine track `slot`. Problems (an unknown
    /// instrument or effect) go into `warnings`.
    pub fn from_file(slot: usize, t: &project::Track, warnings: &mut Vec<String>) -> Self {
        let mut track = Self::new(slot, &INSTRUMENTS[0]);
        match &t.instrument {
            None => track.audio = true,
            Some(d) => match instruments::find(&d.id) {
                Some(info) => {
                    track.instrument = info;
                    track.reset_values();
                    track.refresh_user_presets();
                    track.values = d.values(track.params).0;
                    track.preset = d.preset.as_deref().and_then(|name| {
                        let factory = info.presets.iter().position(|p| p.name == name);
                        let user = || track.user_presets.iter().position(|p| p.name == name);
                        factory
                            .map(PresetChoice::Factory)
                            .or_else(|| user().map(PresetChoice::User))
                    });
                    if let Some(path) = d.kit.clone().filter(|_| info.uses_kits()) {
                        // Plays the modelled kit until this has loaded.
                        track.kit.path = Some(path.clone());
                        track.kit.load(path);
                    }
                }
                None => warnings.push(format!(
                    "Track {}: unknown instrument '{}', using {}",
                    slot + 1,
                    d.id,
                    INSTRUMENTS[0].name
                )),
            },
        }
        track.monitor = t.monitor;
        track.volume_db = t.volume_db.clamp(MIN_DB, MAX_DB);
        track.pan = t.pan.clamp(-1.0, 1.0);
        track.muted = t.mute;
        track.solo = t.solo;
        for (send, &db) in track.sends_db.iter_mut().zip(&t.sends_db) {
            *send = db.clamp(MIN_DB, 0.0);
        }
        track.effects = t
            .effects
            .iter()
            .filter_map(|d| EffectUi::from_device(d).map_err(|e| warnings.push(e)).ok())
            .collect();
        for s in &t.clips {
            if s.scene >= SCENES {
                warnings.push(format!(
                    "Track {}: a clip beyond slot {SCENES} left out",
                    slot + 1
                ));
                continue;
            }
            track.clips[s.scene] = s.clip.to_clip();
        }
        track.arrangement = t
            .arrangement
            .iter()
            .filter_map(project::Placed::to_placement)
            .collect();
        track
            .arrangement
            .sort_by(|a, b| a.start.total_cmp(&b.start));
        track
    }

    /// Check on a kit being loaded; once it's ready, the instrument is rebuilt to
    /// play it.
    pub fn poll_kit(&mut self, shared: &HostShared, sample_rate: Option<f32>) {
        if self.kit.poll()
            && let Some(sr) = sample_rate
        {
            self.send_instrument(shared, sr);
        }
    }

    /// Update the meter from the audio thread's peaks (`now` in seconds).
    pub fn read_meter(&mut self, shared: &HostShared, now: f64) {
        self.meter.update(&shared.track_peaks[self.slot], now);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::EffectUi;
    use engine::{AudioClip, AudioData, ClipNote, MidiClip};

    #[test]
    fn a_track_survives_saving_and_loading() {
        let fm = instruments::find("fm").unwrap();
        let mut t = TrackUi::new(3, fm);
        t.values[1] += 0.25;
        t.preset = Some(PresetChoice::Factory(1));
        t.volume_db = -4.5;
        t.pan = 0.3;
        t.solo = true;
        t.sends_db = [-10.0, MIN_DB];
        let mut fx = EffectUi::with_preset(effects::find("delay").unwrap(), "Ping-Pong");
        fx.enabled = false;
        t.effects.push(fx);
        let note = ClipNote {
            start: 1.0,
            length: 0.5,
            note: 64,
            velocity: 0.7,
        };
        t.clips[2] = Some(MidiClip::new("Riff", 8.0, vec![note]).into());
        let data = AudioData::from_samples(&[0.1, 0.2, 0.3], 48_000.0, 100.0);
        t.clips[5] = Some(
            AudioClip {
                gain: 0.5,
                tempo: Some(90.0),
                ..AudioClip::new("Take 3", data, 4.0)
            }
            .into(),
        );
        // On the timeline: the riff at bar 3, starting a beat in, for 6 beats.
        t.arrangement.push(Placement {
            start: 8.0,
            length: 6.0,
            offset: 1.0,
            clip: t.clips[2].clone().unwrap(),
        });

        let mut warnings = Vec::new();
        let file = t.to_file(&mut warnings);
        // Through JSON, as on disk (audio data travels separately, in its WAV).
        let json = serde_json::to_string(&file).unwrap();
        let mut back: project::Track = serde_json::from_str(&json).unwrap();
        back.clips[1].clip = file.clips[1].clip.clone();
        let loaded = TrackUi::from_file(3, &back, &mut warnings);
        assert!(warnings.is_empty(), "{warnings:?}");

        assert!(std::ptr::eq(loaded.instrument, fm));
        assert_eq!(loaded.values, t.values);
        assert_eq!(loaded.preset, Some(PresetChoice::Factory(1)));
        assert_eq!(
            (loaded.volume_db, loaded.pan, loaded.solo, loaded.sends_db),
            (-4.5, 0.3, true, [-10.0, MIN_DB])
        );
        assert_eq!(loaded.effects.len(), 1);
        assert_eq!(loaded.effects[0].to_device(), t.effects[0].to_device());
        match loaded.clips[2].as_ref().and_then(Clip::as_midi) {
            Some(m) => assert_eq!((m.length, m.notes()), (8.0, &[note][..])),
            None => panic!("MIDI clip missing"),
        }
        match loaded.clips[5].as_ref().and_then(Clip::as_audio) {
            Some(a) => {
                assert_eq!(
                    (a.name.as_str(), a.data.len(), a.length, a.tempo()),
                    ("Take 3", 3, 4.0, 90.0)
                );
                assert!((a.gain - 0.5).abs() < 1e-5);
            }
            None => panic!("audio clip missing"),
        }
        let p = &loaded.arrangement[0];
        assert_eq!((p.start, p.length, p.offset), (8.0, 6.0, 1.0));
        assert_eq!(p.clip.as_midi().map(|m| m.notes()), Some(&[note][..]));
    }

    #[test]
    fn an_audio_track_stays_an_audio_track() {
        let mut t = TrackUi::new(0, &INSTRUMENTS[0]);
        t.audio = true;
        t.monitor = true;
        let loaded = TrackUi::from_file(0, &t.to_file(&mut Vec::new()), &mut Vec::new());
        assert!(loaded.audio && loaded.monitor);
    }
}
