use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use eframe::egui;
use engine::{Command, Host, HostShared, MAX_TRACKS};
use instruments::INSTRUMENTS;

use crate::audio::{self, AudioDevice, AudioOutput};
use crate::input::InputPanel;
use crate::screenshot::Screenshot;
use crate::track::{self, TrackUi};
use crate::transport::TransportPanel;
use crate::{keys, midi};

/// Width of a track column.
const TRACK_WIDTH: f32 = 130.0;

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

    /// The tracks, left to right. Each knows its engine slot.
    tracks: Vec<TrackUi>,
    /// Index into `tracks` of the track being edited and played live.
    current: usize,

    // Computer keyboard
    /// MIDI note of the C that the A key plays.
    base_note: u8,
    /// Which note each held key started, so releasing it stops the right note even if
    /// the octave changed meanwhile.
    held_keys: HashMap<egui::Key, u8>,
    /// Dev aid (see screenshot.rs).
    screenshot: Screenshot,
}

impl DawApp {
    pub fn new() -> Self {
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
            tracks: vec![TrackUi::new(0, &INSTRUMENTS[0])],
            current: 0,
            base_note: 60,
            held_keys: HashMap::new(),
            screenshot: Screenshot::from_env(),
        };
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

    fn refresh_devices(&mut self) {
        self.devices = audio::list_output_devices();
    }

    fn open_device(&mut self, dev: &AudioDevice) {
        // Drop the old stream first so two devices aren't both open.
        self.output = None;
        let shared = self.shared.clone();
        let (tracks, current) = (&self.tracks, self.tracks[self.current].slot);
        let result = AudioOutput::start(&dev.device, |sr| {
            // A fresh engine: put every track back on it before it starts.
            let mut host = Host::new(None, shared, sr);
            for t in tracks {
                t.set_up(&mut host, sr);
            }
            host.select_track(current);
            host.snap_volumes();
            host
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
        let needs_input = self.tracks.iter().any(|t| t.instrument.uses_input);
        self.input.ui(ui, &self.shared, sample_rate, needs_input);
    }

    fn sample_rate(&self) -> Option<f32> {
        self.output.as_ref().map(|o| o.sample_rate)
    }

    fn select_track(&mut self, index: usize) {
        self.current = index.min(self.tracks.len() - 1);
        self.shared
            .send(Command::SelectTrack(self.tracks[self.current].slot));
    }

    fn add_track(&mut self) {
        let Some(slot) = (0..MAX_TRACKS).find(|s| self.tracks.iter().all(|t| t.slot != *s)) else {
            return;
        };
        let track = TrackUi::new(slot, &INSTRUMENTS[0]);
        // The engine slot may have been used by a removed track: reset its volume.
        self.shared.send(Command::SetTrackVolume {
            track: slot,
            gain: track.gain(),
        });
        self.shared.send(Command::SetTrackMute {
            track: slot,
            muted: false,
        });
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
        self.shared.send(Command::SetInstrument {
            track: track.slot,
            instrument: None,
        });
        let current = if self.current > index || self.current == self.tracks.len() {
            self.current.saturating_sub(1)
        } else {
            self.current
        };
        self.select_track(current);
    }

    /// The tracks as columns, like Ableton's Session View: click a name to select it
    /// (the selected track gets the keyboard and the knobs below).
    fn tracks_section(&mut self, ui: &mut egui::Ui) {
        let mut select = None;
        let mut remove = None;
        let can_remove = self.tracks.len() > 1;
        egui::ScrollArea::horizontal().show(ui, |ui| {
            ui.horizontal(|ui| {
                for (i, t) in self.tracks.iter_mut().enumerate() {
                    let level = t.read_meter(&self.shared);
                    let selected = i == self.current;
                    let frame = egui::Frame::group(ui.style()).fill(if selected {
                        ui.visuals().selection.bg_fill.gamma_multiply(0.35)
                    } else {
                        ui.visuals().faint_bg_color
                    });
                    frame.show(ui, |ui| {
                        ui.set_width(TRACK_WIDTH);
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                let name = egui::Button::selectable(selected, t.name())
                                    .truncate()
                                    .min_size(egui::vec2(TRACK_WIDTH - 24.0, 0.0));
                                if ui.add_sized([TRACK_WIDTH - 24.0, 18.0], name).clicked() {
                                    select = Some(i);
                                }
                                if ui
                                    .add_enabled(can_remove, egui::Button::new("✕").small())
                                    .on_hover_text("Remove track")
                                    .clicked()
                                {
                                    remove = Some(i);
                                }
                            });
                            track::meter(ui, level, TRACK_WIDTH);
                            ui.horizontal(|ui| {
                                let vol = ui.add(
                                    egui::DragValue::new(&mut t.volume_db)
                                        .range(track::MIN_DB..=track::MAX_DB)
                                        .speed(0.3)
                                        .max_decimals(1)
                                        .custom_formatter(|db, _| {
                                            if db <= track::MIN_DB as f64 {
                                                "-inf dB".into()
                                            } else {
                                                format!("{db:.1} dB")
                                            }
                                        }),
                                );
                                if vol.double_clicked() {
                                    t.volume_db = 0.0;
                                }
                                if vol.changed() || vol.double_clicked() {
                                    self.shared.send(Command::SetTrackVolume {
                                        track: t.slot,
                                        gain: t.gain(),
                                    });
                                }
                                if ui
                                    .toggle_value(&mut t.muted, "M")
                                    .on_hover_text("Mute")
                                    .changed()
                                {
                                    self.shared.send(Command::SetTrackMute {
                                        track: t.slot,
                                        muted: t.muted,
                                    });
                                }
                            });
                        });
                    });
                }
                if self.tracks.len() < MAX_TRACKS && ui.button("+ Track").clicked() {
                    self.add_track();
                }
            });
        });
        if let Some(i) = remove {
            self.remove_track(i);
        } else if let Some(i) = select {
            self.select_track(i);
        }
        ui.horizontal(|ui| {
            if ui
                .button("Panic")
                .on_hover_text("Silence all notes on all tracks immediately")
                .clicked()
            {
                self.release_all_keys();
                self.shared.send(Command::Panic);
            }
            let voices = self.shared.active_voices.load(Ordering::Relaxed);
            ui.weak(format!("{voices} voice(s) in total"));
        });
    }
}

impl eframe::App for DawApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_keys(&ctx);
        self.screenshot.update(&ctx);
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
                self.tracks_section(ui);
                ui.separator();
                let sample_rate = self.sample_rate();
                self.tracks[self.current].editor_ui(ui, &self.shared, sample_rate);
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
