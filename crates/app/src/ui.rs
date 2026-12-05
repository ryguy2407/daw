use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use eframe::egui;
use engine::{Command, Host, HostShared, MAX_TRACKS};
use instruments::INSTRUMENTS;

use crate::audio::{self, AudioDevice, AudioOutput};
use crate::controller::{Controller, Model};
use crate::input::InputPanel;
use crate::meter::Meter;
use crate::returns::ReturnUi;
use crate::screenshot::Screenshot;
use crate::track::{self, TrackUi};

mod arrangement;
mod controller;
mod history;
mod session;
pub(crate) mod set;
use crate::transport::TransportPanel;
use crate::{keys, midi};

/// Velocity for notes played on the computer keyboard.
const KEY_VELOCITY: f32 = 0.8;

/// What the bottom area shows: the selected clip, or the selected track's (or
/// return's) instrument and effects. Like Ableton's Clip/Device View.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Detail {
    Clip,
    Device,
    /// Chord progressions (later bass and melody) for the selected track.
    Songwriter,
}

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

    // Grid controller (Launchpad / APC Mini)
    controller_ports: Vec<String>,
    controller_selected: Option<String>,
    controller: Option<Controller>,
    controller_error: Option<String>,

    /// Audio input (mic or looped WAV) for instruments like the vocoder.
    input: InputPanel,
    /// Play/stop, tempo, metronome.
    transport: TransportPanel,

    /// The tracks, left to right. Each knows its engine slot.
    tracks: Vec<TrackUi>,
    /// Return tracks A and B.
    returns: Vec<ReturnUi>,
    /// The return being edited below the grid (instead of the current track).
    editing_return: Option<usize>,
    /// Undo/redo of clip edits.
    history: history::History,
    /// The clip editor for MIDI clips.
    roll: crate::piano_roll::PianoRoll,
    /// The Arrangement View (and which view is showing).
    arrangement: arrangement::ArrangementView,
    /// Tab was pressed (taken from egui's input in `raw_input_hook`): switch views.
    tab_pressed: bool,
    /// Shift+Tab was pressed: switch the bottom area between clip and device.
    shift_tab_pressed: bool,
    /// What the bottom area shows.
    detail: Detail,
    songwriter: crate::songwriter::SongwriterPanel,
    /// Master volume (dB) and meter levels.
    master_db: f32,
    master_meter: Meter,
    /// Index into `tracks` of the track being edited and played live.
    current: usize,
    /// The clip slot clicked last: (track slot, scene).
    selected_clip: Option<(usize, usize)>,
    /// The session grid was clicked last (so Delete deletes the selected clip, not
    /// notes in the piano roll).
    grid_focused: bool,
    /// Path typed into the clip panel's "Load MIDI" box.
    midi_path: String,
    /// Problem loading a clip.
    clip_message: Option<String>,
    /// Recordings made so far (for naming them "Take 1", "Take 2"...).
    takes: u32,

    // Computer keyboard
    /// MIDI note of the C that the A key plays.
    base_note: u8,
    /// Which note each held key started, so releasing it stops the right note even if
    /// the octave changed meanwhile.
    held_keys: HashMap<egui::Key, u8>,
    /// Dev aid (see screenshot.rs).
    screenshot: Screenshot,

    // Project
    /// Where the set was last saved / opened from (None = never saved).
    project_path: Option<PathBuf>,
    /// Result of the last save or open.
    project_message: Option<String>,
    /// Some(name being typed) while the "Save as" box is open.
    save_as: Option<String>,
    /// The Export row, while open.
    export: Option<set::ExportForm>,
    /// An export rendering in the background: its result arrives here.
    export_job: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    /// Folder the last export went to (for the "Show" button).
    export_dir: Option<PathBuf>,
    /// The set as text when last saved or opened (see `snapshot`), and whether it
    /// differs now (checked every second).
    saved_snapshot: String,
    dirty: bool,
    dirty_checked_at: f64,
    /// Waiting for an answer to "Save changes?", and the name typed there.
    pending: Option<set::Pending>,
    pending_name: String,
    /// The user has answered: the window may close.
    allow_close: bool,
    /// When the next autosave is due (seconds), what it last saved, and the thread
    /// writing it.
    autosave_due: f64,
    autosaved_snapshot: String,
    autosave_job: Option<std::thread::JoinHandle<()>>,
    /// A copy left by a session that ended without saving, until the user decides.
    recovery: Option<project::Autosave>,
}

impl DawApp {
    pub fn new(ctx: &egui::Context) -> Self {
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
            controller_ports: Vec::new(),
            controller_selected: None,
            controller: None,
            controller_error: None,
            input: InputPanel::new(),
            transport: TransportPanel::new(),
            tracks: vec![TrackUi::new(0, &INSTRUMENTS[0])],
            returns: ReturnUi::defaults(),
            editing_return: None,
            history: Default::default(),
            roll: Default::default(),
            arrangement: Default::default(),
            tab_pressed: false,
            shift_tab_pressed: false,
            detail: Detail::Device,
            songwriter: Default::default(),
            master_db: 0.0,
            master_meter: Meter::default(),
            current: 0,
            selected_clip: None,
            grid_focused: false,
            midi_path: String::new(),
            clip_message: None,
            takes: 0,
            base_note: 60,
            held_keys: HashMap::new(),
            screenshot: Screenshot::from_env(),
            project_path: None,
            project_message: None,
            save_as: None,
            export: None,
            export_job: None,
            export_dir: None,
            saved_snapshot: String::new(),
            dirty: false,
            dirty_checked_at: 0.0,
            pending: None,
            pending_name: String::new(),
            allow_close: false,
            autosave_due: 120.0,
            autosaved_snapshot: String::new(),
            autosave_job: None,
            recovery: project::find_autosave(),
        };
        // The starting set counts as "saved": nothing to lose yet.
        app.saved_snapshot = app.snapshot();
        app.autosaved_snapshot = app.saved_snapshot.clone();
        app.refresh_devices();
        if let Some(d) = app.devices.first().cloned() {
            app.open_device(&d);
        }
        app.refresh_midi();
        // Connect to the first MIDI keyboard automatically, if there is one (a grid
        // controller isn't a keyboard: it has its own row).
        let keyboard = app
            .midi_ports
            .iter()
            .find(|p| Model::detect(p).is_none() && !p.to_lowercase().contains("launchpad"))
            .cloned();
        if let Some(port) = keyboard {
            app.connect_midi(port);
        }
        app.refresh_controllers();
        if let Some(port) = app.controller_ports.first().cloned() {
            app.connect_controller(Some(port), ctx);
        }
        // Development aid (with DAW_SCREENSHOT): open a set at startup.
        if let Some(path) = std::env::var_os("DAW_OPEN") {
            app.open_project(path.into());
        }
        // Development aid: open on a given bottom tab (for screenshots).
        if std::env::var("DAW_DETAIL").is_ok_and(|d| d.eq_ignore_ascii_case("songwriter")) {
            app.detail = Detail::Songwriter;
        }
        app
    }

    fn refresh_devices(&mut self) {
        self.devices = audio::list_output_devices();
    }

    fn open_device(&mut self, dev: &AudioDevice) {
        // Drop the old stream first so two devices aren't both open.
        self.output = None;
        self.settle_open_recordings();
        let shared = self.shared.clone();
        let (tracks, current) = (&self.tracks, self.tracks[self.play_index()].slot);
        let returns = &self.returns;
        let master_gain = track::db_to_gain(self.master_db);
        let result = AudioOutput::start(&dev.device, |sr| {
            // A fresh engine: put every track back on it before it starts.
            let mut host = Host::new(None, shared, sr);
            for t in tracks {
                t.set_up(&mut host, sr);
            }
            for r in returns {
                r.set_up(&mut host, sr);
            }
            host.select_track(current);
            host.set_master_volume(master_gain);
            host.snap_volumes();
            host
        });
        match result {
            Ok(out) => {
                // The new Host starts afresh: hand it the current input and transport
                // settings again.
                self.input.apply(&self.shared, Some(out.sample_rate));
                self.transport.apply(&self.shared);
                self.send_loop();
                for t in &self.tracks {
                    t.send_settings(&self.shared);
                }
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

    fn release_all_keys(&mut self) {
        for (_, note) in self.held_keys.drain() {
            self.shared.send(Command::NoteOff { note });
        }
    }

    /// The notes held on the computer keyboard, lowest first. Shows what the app
    /// actually receives: some laptop keyboards can't report every combination of keys.
    fn held_keys_line(&self, ui: &mut egui::Ui) {
        let mut notes: Vec<u8> = self.held_keys.values().copied().collect();
        if notes.is_empty() {
            return;
        }
        notes.sort_unstable();
        let names: Vec<String> = notes.into_iter().map(keys::note_name).collect();
        ui.label(format!("Keys held: {}", names.join(" ")));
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
        self.controller_row(ui);

        let sample_rate = self.output.as_ref().map(|o| o.sample_rate);
        let needs_input = if self.tracks.iter().any(|t| t.audio) {
            Some("Audio tracks record the input: pick a mic / interface input.")
        } else if self.tracks.iter().any(|t| t.instrument.uses_input) {
            Some("This instrument shapes audio input: pick a mic, or a WAV file to loop.")
        } else {
            None
        };
        self.input.ui(ui, &self.shared, sample_rate, needs_input);
    }

    fn sample_rate(&self) -> Option<f32> {
        self.output.as_ref().map(|o| o.sample_rate)
    }

    fn select_track(&mut self, index: usize) {
        self.current = index.min(self.tracks.len() - 1);
        self.send_play_target();
    }

    /// The track live playing goes to (and Rec records on): the armed one, else
    /// the selected one (like Live's auto-arm).
    fn play_index(&self) -> usize {
        self.tracks
            .iter()
            .position(|t| t.armed)
            .unwrap_or(self.current)
    }

    fn send_play_target(&self) {
        self.shared
            .send(Command::SelectTrack(self.tracks[self.play_index()].slot));
    }

    /// The ● on `tracks[i]` was clicked: arm it (and no other), or disarm it.
    fn arm_track(&mut self, i: usize) {
        let arm = !self.tracks[i].armed;
        for (j, t) in self.tracks.iter_mut().enumerate() {
            t.armed = arm && j == i;
        }
        self.send_play_target();
    }

    fn add_track(&mut self) {
        let Some(slot) = (0..MAX_TRACKS).find(|s| self.tracks.iter().all(|t| t.slot != *s)) else {
            return;
        };
        // (A removed track's engine slot was put back to the mixer defaults, which a
        // new track starts with.)
        let track = TrackUi::new(slot, &INSTRUMENTS[0]);
        self.tracks.push(track);
        self.select_track(self.tracks.len() - 1);
        self.send_instrument(self.current);
    }

    /// Send the current instrument of `tracks[index]` to the engine.
    fn send_instrument(&self, index: usize) {
        if let Some(sr) = self.sample_rate() {
            self.tracks[index].send_instrument(&self.shared, sr);
        }
    }

    fn remove_track(&mut self, index: usize) {
        if self.tracks.len() <= 1 {
            return;
        }
        let track = self.tracks.remove(index);
        // Stops its clips and hands its instrument and clips back to be freed.
        self.shared.send(Command::ClearTrack(track.slot));
        let current = if self.current > index || self.current == self.tracks.len() {
            self.current.saturating_sub(1)
        } else {
            self.current
        };
        self.select_track(current);
    }
}

impl DawApp {
    /// Session / Arrangement tabs (Tab switches, unless typing).
    /// Clip | Device switch above the bottom area (Shift+Tab).
    fn detail_switch(&mut self, ui: &mut egui::Ui) {
        if std::mem::take(&mut self.shift_tab_pressed) {
            self.detail = match self.detail {
                Detail::Clip => Detail::Device,
                Detail::Device | Detail::Songwriter => Detail::Clip,
            };
        }
        ui.horizontal(|ui| {
            for (d, label, hint) in [
                (Detail::Clip, "Clip", "Shift+Tab"),
                (Detail::Device, "Device", "Shift+Tab"),
                (
                    Detail::Songwriter,
                    "Songwriter",
                    "Chord progressions for the selected track",
                ),
            ] {
                if ui
                    .selectable_label(self.detail == d, label)
                    .on_hover_text(hint)
                    .clicked()
                {
                    self.detail = d;
                }
            }
        });
    }

    fn view_switch(&mut self, ui: &mut egui::Ui) {
        if std::mem::take(&mut self.tab_pressed) {
            self.arrangement.shown = !self.arrangement.shown;
        }
        ui.horizontal(|ui| {
            let shown = self.arrangement.shown;
            if ui
                .selectable_label(!shown, "Session")
                .on_hover_text("Tab")
                .clicked()
            {
                self.arrangement.shown = false;
            }
            if ui
                .selectable_label(shown, "Arrangement")
                .on_hover_text("Tab")
                .clicked()
            {
                self.arrangement.shown = true;
            }
        });
    }
}

impl eframe::App for DawApp {
    /// Runs before egui sees the input. egui uses Tab to move between buttons, so
    /// take it here (unless typing in a text box) to switch views instead.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if ctx.text_edit_focused() {
            return;
        }
        raw_input.events.retain(|e| match e {
            egui::Event::Key {
                key: egui::Key::Tab,
                pressed,
                repeat,
                modifiers,
                ..
            } if modifiers.is_none() || *modifiers == egui::Modifiers::SHIFT => {
                // (Holding Tab down doesn't flip back and forth.)
                if *pressed && !*repeat {
                    if modifiers.shift {
                        self.shift_tab_pressed = true;
                    } else {
                        self.tab_pressed = true;
                    }
                }
                false
            }
            _ => true,
        });
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.undo_keys(&ctx);
        self.handle_keys(&ctx);
        self.screenshot.update(&ctx);
        // Free any instrument the audio thread has swapped out.
        self.shared.collect_garbage();
        self.apply_recorded();
        self.poll_launches();
        self.update_controller();
        let sample_rate = self.sample_rate();
        for t in &mut self.tracks {
            t.poll_kit(&self.shared, sample_rate);
        }
        // Redraw a few times a second so the voice count stays current.
        ctx.request_repaint_after(Duration::from_millis(100));

        egui::Panel::top("transport").show(ui, |ui| {
            ui.add_space(4.0);
            self.project_row(ui);
            ui.separator();
            if self.transport.ui(ui, &self.shared) {
                self.toggle_record();
            }
            ui.add_space(2.0);
        });
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                // Device setup folds away; it opens by itself if something's wrong.
                let trouble = self.output.is_none() || self.error.is_some();
                egui::CollapsingHeader::new("Setup: audio, MIDI, input")
                    .default_open(trouble)
                    .open(trouble.then_some(true))
                    .show(ui, |ui| self.device_section(ui));
                ui.separator();
                self.view_switch(ui);
                if self.arrangement.shown {
                    self.arrangement_view(ui);
                } else {
                    self.session_grid(ui);
                }
                ui.separator();
                self.detail_switch(ui);
                if self.detail != Detail::Songwriter {
                    self.songwriter.release(&self.shared);
                }
                match self.detail {
                    Detail::Songwriter => {
                        let label = |t: &TrackUi| {
                            let what = if t.audio { "audio" } else { t.instrument.name };
                            format!("Track {} ({what})", t.slot + 1)
                        };
                        let targets: Vec<_> = self
                            .tracks
                            .iter()
                            .map(|t| crate::songwriter::Target {
                                slot: t.slot,
                                label: label(t),
                            })
                            .collect();
                        let current = &self.tracks[self.current];
                        let selected = crate::songwriter::Target {
                            slot: current.slot,
                            label: label(current),
                        };
                        if let Some(made) =
                            self.songwriter.ui(ui, &self.shared, &targets, &selected)
                        {
                            let i = made
                                .slot
                                .and_then(|s| self.tracks.iter().position(|t| t.slot == s))
                                .unwrap_or(self.current);
                            self.place_made_clip(i, made.clip);
                        }
                    }
                    Detail::Clip if self.arrangement.shown => self.placement_editor(ui),
                    Detail::Clip => self.clip_panel(ui),
                    Detail::Device => {
                        let sample_rate = self.sample_rate();
                        match self.editing_return {
                            Some(k) => self.returns[k].editor_ui(ui, &self.shared, sample_rate),
                            None => {
                                let made = self.tracks[self.current].editor_ui(
                                    ui,
                                    &self.shared,
                                    sample_rate,
                                );
                                if let Some(clip) = made {
                                    self.place_made_clip(self.current, clip);
                                }
                            }
                        }
                    }
                }
                ui.separator();
                self.held_keys_line(ui);
                ui.weak(format!(
                    "Play: A–L white keys, W E T Y U O black keys · Z/X octave (A = {}) · \
                     MIDI keyboard + sustain pedal supported · Tab: Session/Arrangement · \
                     Shift+Tab: Clip/Device",
                    keys::note_name(self.base_note)
                ));
            });
        });
    }
}
