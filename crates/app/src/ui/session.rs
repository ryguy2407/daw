//! The Session View grid: tracks as columns, clip slots as rows ("scenes"). Click a
//! clip to launch it (it starts on the next bar, by default), the ■ under a track to
//! stop it, and a scene's ▶ on the right to launch the whole row.
//!
//! This is a child module of `ui`, so it can use `DawApp`'s private fields.

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use eframe::egui::{self, Color32, Sense, Stroke, StrokeKind, vec2};
use engine::audio_clip::FREE_RECORD_SECONDS;
use engine::{AudioClip, Clip, ClipState, Command, MAX_TRACKS, MidiClip, RecordEvent, RecordState};

use super::DawApp;
use crate::meter::Meter;
use crate::mixer;
use crate::returns;
use crate::theme;
use crate::track::{self, SCENES};

/// Sizes, kept the same in every column so the rows line up.
pub(super) const TRACK_WIDTH: f32 = 130.0;
const SCENE_WIDTH: f32 = 70.0;
const HEADER_H: f32 = 20.0;
/// Track on/off, solo and arm buttons.
const MIXER_BUTTON: egui::Vec2 = vec2(36.0, 20.0);
const CELL_H: f32 = 22.0;
/// The volume fader and the meter beside it.
const FADER_W: f32 = 24.0;
const METER_W: f32 = 12.0;
const FADER_H: f32 = 110.0;

pub(super) const PLAYING: Color32 = Color32::from_rgb(70, 170, 90);
const PLAYING_DIM: Color32 = Color32::from_rgb(40, 95, 55);
pub(super) const CLIP: Color32 = Color32::from_rgb(70, 95, 140);
pub(super) const AUDIO_CLIP: Color32 = Color32::from_rgb(150, 100, 50);
const RECORDING: Color32 = theme::RECORD;
const RECORDING_DIM: Color32 = Color32::from_rgb(110, 35, 35);

/// Quantize choices in the clip panel: (grid in beats, label).
const GRID: [(f64, &str); 4] = [(1.0, "1/4"), (0.5, "1/8"), (0.25, "1/16"), (0.125, "1/32")];

/// How a clip slot should look.
struct Cell<'a> {
    clip: Option<&'a Clip>,
    playing: bool,
    /// Waiting to launch.
    pending: bool,
    /// 0..1 through the clip, while playing.
    progress: f32,
    selected: bool,
    /// Being recorded: Some(started) (false = counting in / waiting for the bar).
    recording: Option<bool>,
}

/// Draw one clip slot; returns its response (for clicks).
fn clip_cell(ui: &mut egui::Ui, cell: Cell, flash: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(TRACK_WIDTH, CELL_H), Sense::click());
    let visuals = ui.visuals();
    let fill = match cell.clip {
        _ if cell.recording == Some(true) => RECORDING,
        _ if cell.recording == Some(false) && flash => RECORDING_DIM,
        None => visuals.extreme_bg_color,
        Some(_) if cell.playing && cell.pending && flash => PLAYING_DIM,
        Some(_) if cell.playing => PLAYING,
        Some(_) if cell.pending && flash => PLAYING_DIM,
        Some(Clip::Audio(_)) => AUDIO_CLIP,
        Some(Clip::Midi(_)) => CLIP,
    };
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, fill);
    if let Some(clip) = cell.clip {
        let marker = if cell.recording.is_some() {
            "●"
        } else if cell.playing {
            "▶"
        } else {
            "▷"
        };
        painter.text(
            rect.left_center() + vec2(5.0, 0.0),
            egui::Align2::LEFT_CENTER,
            format!("{marker} {}", clip.name()),
            egui::FontId::proportional(13.0),
            Color32::WHITE,
        );
        if cell.playing {
            let mut bar = rect.shrink(1.0);
            bar.set_top(bar.bottom() - 3.0);
            bar.set_width(bar.width() * cell.progress.clamp(0.0, 1.0));
            painter.rect_filled(bar, 1.0, Color32::from_white_alpha(170));
        }
    }
    if cell.selected {
        painter.rect_stroke(
            rect,
            3.0,
            Stroke::new(2.0, theme::SELECTED_OUTLINE),
            StrokeKind::Inside,
        );
    } else if response.hovered() {
        painter.rect_stroke(
            rect,
            3.0,
            Stroke::new(1.0, visuals.widgets.hovered.fg_stroke.color),
            StrokeKind::Inside,
        );
    }
    response
}

impl DawApp {
    /// The clip grid with each track's mixer controls underneath.
    pub(super) fn session_grid(&mut self, ui: &mut egui::Ui) {
        let mut select_track = None;
        let mut remove = None;
        let mut clicked_cell = None;
        let mut delete_cell = None;
        let mut stop_track = None;
        let mut solo_clicked = None;
        let mut arm_clicked = None;
        let any_armed = self.tracks.iter().any(|t| t.armed);
        let mut select_return = None;
        let can_remove = self.tracks.len() > 1;
        let rec = RecordState::unpack(self.shared.record_state.load(Ordering::Relaxed));
        let per_bar = self.transport.beats_per_bar();
        // Flash pending launches twice a second.
        let now = ui.input(|i| i.time);
        let flash = (now * 4.0) as i64 % 2 == 0;

        let grid = egui::ScrollArea::horizontal().show(ui, |ui| {
            ui.horizontal_top(|ui| {
                for (i, t) in self.tracks.iter_mut().enumerate() {
                    t.read_meter(&self.shared, now);
                    let state =
                        ClipState::unpack(self.shared.clip_states[t.slot].load(Ordering::Relaxed));
                    let position = self.shared.clip_positions[t.slot].get();
                    let selected = i == self.current;
                    let frame = egui::Frame::group(ui.style()).fill(if selected {
                        theme::SELECTED_SURFACE
                    } else {
                        ui.visuals().faint_bg_color
                    });
                    frame.show(ui, |ui| {
                        ui.set_width(TRACK_WIDTH);
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                let name = egui::Button::selectable(selected, t.name()).truncate();
                                if ui.add_sized([TRACK_WIDTH - 26.0, HEADER_H], name).clicked() {
                                    select_track = Some(i);
                                }
                                let x = egui::Button::new("✕");
                                if ui
                                    .add_enabled_ui(can_remove, |ui| {
                                        ui.add_sized([20.0, HEADER_H], x)
                                    })
                                    .inner
                                    .on_hover_text("Remove track")
                                    .clicked()
                                {
                                    remove = Some(i);
                                }
                            });
                            for scene in 0..SCENES {
                                let clip = t.clips[scene].as_ref();
                                let playing = state.playing == Some(scene);
                                let length = clip.map_or(1.0, |c| c.shown_length(per_bar));
                                let cell = Cell {
                                    clip,
                                    playing,
                                    pending: state.pending == Some(Some(scene)),
                                    progress: (position / length) as f32,
                                    selected: self.selected_clip == Some((t.slot, scene)),
                                    recording: rec
                                        .filter(|r| r.track == t.slot && r.slot == scene)
                                        .map(|r| r.started),
                                };
                                let resp = clip_cell(ui, cell, flash);
                                if resp.clicked() {
                                    clicked_cell = Some((i, scene));
                                }
                                if clip.is_some_and(|c| !c.is_open()) {
                                    resp.context_menu(|ui| {
                                        if ui.button("Delete").clicked() {
                                            delete_cell = Some((i, scene));
                                            ui.close();
                                        }
                                    });
                                }
                            }
                            // Stop button: flashes while a stop is waiting for the bar.
                            let stopping = state.pending == Some(None);
                            let stop = egui::Button::new("■").fill(if stopping && flash {
                                PLAYING_DIM
                            } else {
                                ui.visuals().widgets.inactive.weak_bg_fill
                            });
                            if ui
                                .add_sized([TRACK_WIDTH, CELL_H], stop)
                                .on_hover_text("Stop this track's clip")
                                .clicked()
                            {
                                stop_track = Some(t.slot);
                            }
                            ui.add_space(4.0);
                            // Sends and pan, as small knobs.
                            ui.horizontal(|ui| {
                                for (k, db) in t.sends_db.iter_mut().enumerate() {
                                    if mixer::send_knob(ui, returns::letter(k), db) {
                                        self.shared.send(Command::SetSend {
                                            track: t.slot,
                                            send: k,
                                            gain: track::db_to_gain(*db),
                                        });
                                    }
                                }
                                ui.add_space(ui.available_width() - mixer::KNOB_SIZE.x);
                                if mixer::pan_knob(ui, &mut t.pan) {
                                    self.shared.send(Command::SetTrackPan {
                                        track: t.slot,
                                        pan: t.pan,
                                    });
                                }
                            });
                            ui.horizontal(|ui| {
                                // Live's track activator: yellow = on, grey = muted.
                                let mut on = !t.muted;
                                if theme::toggle(
                                    ui,
                                    &mut on,
                                    &(t.slot + 1).to_string(),
                                    theme::TRACK_ON,
                                    MIXER_BUTTON,
                                )
                                .on_hover_text("Track on/off (off = muted)")
                                .changed()
                                {
                                    t.muted = !on;
                                    self.shared.send(Command::SetTrackMute {
                                        track: t.slot,
                                        muted: t.muted,
                                    });
                                }
                                if theme::toggle(ui, &mut t.solo, "S", theme::SOLO, MIXER_BUTTON)
                                    .on_hover_text(
                                        "Solo: hear only soloed tracks \
                                         (Ctrl-click: solo only this one)",
                                    )
                                    .changed()
                                {
                                    solo_clicked = Some((i, ui.input(|i| i.modifiers.command)));
                                }
                                // Arm: lit = armed; dim = nothing is armed, so the
                                // selected track plays and records (Live's auto-arm).
                                let auto = !any_armed && selected;
                                let colour = if t.armed { RECORDING } else { RECORDING_DIM };
                                let arm = theme::lit_button("●", t.armed || auto, colour);
                                if ui
                                    .add_sized(MIXER_BUTTON, arm)
                                    .on_hover_text(
                                        "Arm for recording: your playing goes to this track and \
                                         Rec records on it, whichever track is selected. \
                                         (Dim: nothing is armed, so the selected track plays \
                                         and records.)",
                                    )
                                    .clicked()
                                {
                                    arm_clicked = Some(i);
                                }
                            });
                            if fader_strip(ui, &mut t.volume_db, &mut t.meter) {
                                self.shared.send(Command::SetTrackVolume {
                                    track: t.slot,
                                    gain: t.gain(),
                                });
                            }
                        });
                    });
                }

                // Return tracks: no clips, just their mixer controls (lined up with the
                // tracks'); click the name to edit their effects.
                for (k, r) in self.returns.iter_mut().enumerate() {
                    r.read_meter(&self.shared, now);
                    let selected = self.editing_return == Some(k);
                    let frame = egui::Frame::group(ui.style()).fill(if selected {
                        theme::SELECTED_SURFACE
                    } else {
                        theme::RETURN_SURFACE
                    });
                    frame.show(ui, |ui| {
                        ui.set_width(TRACK_WIDTH);
                        ui.vertical(|ui| {
                            let name = egui::Button::selectable(selected, r.name()).truncate();
                            if ui
                                .add_sized([TRACK_WIDTH, HEADER_H], name)
                                .on_hover_text("Return track: click to edit its effects")
                                .clicked()
                            {
                                select_return = Some(k);
                            }
                            // Where the clip slots and stop button are on a track.
                            let row = CELL_H + ui.spacing().item_spacing.y;
                            ui.add_space((SCENES + 1) as f32 * row);
                            ui.add_space(4.0);
                            let ch = r.channel();
                            // Pan where a track's is (returns have no sends).
                            ui.horizontal(|ui| {
                                ui.add_space(ui.available_width() - mixer::KNOB_SIZE.x);
                                if mixer::pan_knob(ui, &mut r.pan) {
                                    self.shared.send(Command::SetTrackPan {
                                        track: ch,
                                        pan: r.pan,
                                    });
                                }
                            });
                            let mut on = !r.muted;
                            if theme::toggle(
                                ui,
                                &mut on,
                                &returns::letter(k).to_string(),
                                theme::TRACK_ON,
                                MIXER_BUTTON,
                            )
                            .on_hover_text("Return on/off (off = muted)")
                            .changed()
                            {
                                r.muted = !on;
                                self.shared.send(Command::SetTrackMute {
                                    track: ch,
                                    muted: r.muted,
                                });
                            }
                            if fader_strip(ui, &mut r.volume_db, &mut r.meter) {
                                self.shared.send(Command::SetTrackVolume {
                                    track: ch,
                                    gain: r.gain(),
                                });
                            }
                        });
                    });
                }

                // Scene column: launch a whole row, or stop everything.
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.set_width(SCENE_WIDTH);
                    ui.vertical(|ui| {
                        ui.add_sized([SCENE_WIDTH, HEADER_H], egui::Label::new("Scenes"));
                        for scene in 0..SCENES {
                            let any = self.tracks.iter().any(|t| t.clips[scene].is_some());
                            let button = egui::Button::new(format!("▶ {}", scene + 1));
                            if ui
                                .add_enabled_ui(any, |ui| {
                                    ui.add_sized([SCENE_WIDTH, CELL_H], button)
                                })
                                .inner
                                .on_hover_text("Launch this row on every track")
                                .clicked()
                            {
                                self.shared.send(Command::LaunchScene(scene));
                            }
                        }
                        if ui
                            .add_sized([SCENE_WIDTH, CELL_H], egui::Button::new("■ All"))
                            .on_hover_text("Stop all clips")
                            .clicked()
                        {
                            self.shared.send(Command::StopAllClips);
                        }
                        self.master_strip(ui);
                    });
                });

                if self.tracks.len() < MAX_TRACKS && ui.button("+ Track").clicked() {
                    self.add_track();
                }
            });
        });

        // Which was clicked last, the grid or something else (the piano roll)? Delete
        // acts on the grid's selected clip only if it was the grid.
        if ui.input(|i| i.pointer.primary_pressed()) {
            let pointer = ui.input(|i| i.pointer.interact_pos());
            self.grid_focused = pointer.is_some_and(|p| grid.inner_rect.contains(p));
            if self.grid_focused {
                self.roll.clear_selection();
            }
        }
        let typing = ui.ctx().memory(|m| m.focused().is_some());
        if !typing
            && self.grid_focused
            && ui.input(|i| i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace))
            && let Some((i, scene)) = self.selected_slot()
            && self.tracks[i].clips[scene]
                .as_ref()
                .is_some_and(|c| !c.is_open())
        {
            delete_cell = Some((i, scene));
        }
        if let Some((i, scene)) = delete_cell {
            self.edit_clip(i, scene, None, false);
            self.clip_message = None;
        }

        if select_return.is_some() {
            self.editing_return = select_return;
        } else if select_track.is_some() || clicked_cell.is_some() {
            self.editing_return = None;
        }
        // A track or return name shows its device; a clip slot shows the clip.
        if select_return.is_some() || select_track.is_some() {
            self.detail = super::Detail::Device;
        } else if clicked_cell.is_some() {
            self.detail = super::Detail::Clip;
        }
        if let Some((i, exclusive)) = solo_clicked {
            self.solo_track(i, exclusive);
        }
        if let Some(i) = arm_clicked {
            self.arm_track(i);
        }
        if let Some(slot) = stop_track {
            self.shared.send(Command::StopClip { track: slot });
        }
        if let Some((i, scene)) = clicked_cell {
            // Clicking a slot selects it (and its track); clicking a clip also launches it.
            let slot = self.tracks[i].slot;
            self.selected_clip = Some((slot, scene));
            if i != self.current {
                self.select_track(i);
            }
            if self.tracks[i].clips[scene].is_some() {
                self.shared.send(Command::LaunchClip {
                    track: slot,
                    slot: scene,
                });
            }
        }
        if let Some(i) = remove {
            self.remove_track(i);
        } else if let Some(i) = select_track {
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

    /// Record pressed (button or F9): finish the recording in progress, or start one.
    /// MIDI tracks record into the selected slot: a new clip if it's empty, an overdub
    /// if it has one. Audio tracks record the input into the selected slot if it's
    /// empty, else the track's first empty slot.
    /// The master channel, at the bottom of the scene column (lined up with the
    /// tracks' mixer controls).
    fn master_strip(&mut self, ui: &mut egui::Ui) {
        let now = ui.input(|i| i.time);
        self.master_meter.update(&self.shared.master_peaks, now);
        // While anything is sounding (or a meter is still falling), redraw at ~30 fps
        // so the meters move smoothly; otherwise the slower idle redraw is enough.
        if self.master_meter.is_active() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(33));
        }
        // Lined up with the tracks' faders: skip their knob row, then "Master"
        // where their buttons are.
        ui.add_space(4.0 + mixer::KNOB_SIZE.y + ui.spacing().item_spacing.y);
        ui.add_sized([SCENE_WIDTH, MIXER_BUTTON.y], egui::Label::new("Master"));
        ui.horizontal(|ui| {
            if mixer::fader(ui, &mut self.master_db, vec2(FADER_W, FADER_H)) {
                self.shared
                    .send(Command::SetMasterVolume(track::db_to_gain(self.master_db)));
            }
            self.master_meter.ui(ui, vec2(METER_W, FADER_H));
        });
        if track::volume_box(ui, &mut self.master_db) {
            self.shared
                .send(Command::SetMasterVolume(track::db_to_gain(self.master_db)));
        }
    }

    /// The Solo button on `tracks[i]` was toggled. `exclusive` (Ctrl/Cmd held): that
    /// track becomes the only soloed one.
    fn solo_track(&mut self, i: usize, exclusive: bool) {
        if exclusive {
            let on = self.tracks[i].solo;
            for (j, t) in self.tracks.iter_mut().enumerate() {
                let want = j == i && on;
                if t.solo != want || j == i {
                    t.solo = want;
                    self.shared.send(Command::SetTrackSolo {
                        track: t.slot,
                        solo: want,
                    });
                }
            }
        } else {
            let t = &self.tracks[i];
            self.shared.send(Command::SetTrackSolo {
                track: t.slot,
                solo: t.solo,
            });
        }
    }

    pub(super) fn toggle_record(&mut self) {
        if RecordState::unpack(self.shared.record_state.load(Ordering::Relaxed)).is_some() {
            self.shared.send(Command::StopRecording);
            return;
        }
        let first_empty = |t: &crate::track::TrackUi| t.clips.iter().position(Option::is_none);
        let armed = self.tracks.iter().position(|t| t.armed);
        // The selected slot (on the armed track, if one is armed), or else the first
        // empty slot on the armed / current track. Audio never records over a clip.
        let target = match (self.selected_slot(), armed) {
            (Some((i, scene)), _)
                if self.tracks[i].audio && self.tracks[i].clips[scene].is_some() =>
            {
                first_empty(&self.tracks[armed.unwrap_or(i)]).map(|s| (armed.unwrap_or(i), s))
            }
            (Some((i, scene)), None) => Some((i, scene)),
            (Some((i, scene)), Some(a)) if i == a => Some((i, scene)),
            (_, Some(a)) => first_empty(&self.tracks[a]).map(|s| (a, s)),
            (None, None) => first_empty(&self.tracks[self.current]).map(|s| (self.current, s)),
        };
        let Some((i, scene)) = target else {
            self.clip_message =
                Some("No empty slot on this track: pick one to record into.".into());
            return;
        };
        let per_bar = self.transport.beats_per_bar();
        let bars = self.transport.rec_bars;
        self.takes += 1;
        let name = format!("Take {}", self.takes);
        let (buffer, overdub) = if self.tracks[i].audio {
            let Some(sr) = self.sample_rate() else {
                self.clip_message = Some("Pick an audio output first.".into());
                return;
            };
            // Room for the whole take: a fixed length (with some to spare, for the
            // recording offset and tempo changes), or a couple of minutes.
            let seconds = bars.map_or(FREE_RECORD_SECONDS, |b| {
                (b * per_bar) as f64 * 60.0 / self.transport.bpm() * 1.25 + 1.0
            });
            let mut clip = AudioClip::for_recording(name, seconds, sr);
            if let Some(b) = bars {
                clip.length = (b * per_bar) as f64;
            }
            // The UI keeps a copy that shares the samples, so it can draw them.
            self.tracks[i].clips[scene] = Some(Clip::Audio(clip.clone()));
            (Clip::Audio(clip), false)
        } else {
            match &self.tracks[i].clips[scene] {
                Some(Clip::Midi(clip)) => (Clip::Midi(clip.for_overdub()), true),
                Some(Clip::Audio(_)) => {
                    self.clip_message =
                        Some("That slot holds audio: pick an empty slot to record into.".into());
                    return;
                }
                None => {
                    // The UI's copy: the same empty clip, at the same length the engine
                    // will use. (A fresh buffer for the engine: cloning wouldn't keep
                    // the reserved room.)
                    let mut copy = MidiClip::for_recording(name.clone());
                    if let Some(b) = bars {
                        copy.length = (b * per_bar) as f64;
                    }
                    self.tracks[i].clips[scene] = Some(Clip::Midi(copy));
                    (Clip::Midi(MidiClip::for_recording(name)), false)
                }
            }
        };
        // Live notes go to the armed track, else the selected one: with nothing
        // armed, select the track being recorded so they go there.
        if armed.is_none() && i != self.current {
            self.select_track(i);
        }
        let slot = self.tracks[i].slot;
        self.selected_clip = Some((slot, scene));
        self.clip_message = None;
        self.shared.send(Command::Record {
            track: slot,
            slot: scene,
            clip: Box::new(buffer),
            overdub,
            bars,
        });
    }

    /// Copy what the recorder did into the UI's clips.
    pub(super) fn apply_recorded(&mut self) {
        while let Some(ev) = self.shared.recorded.pop() {
            let (track, scene) = match ev {
                RecordEvent::Note { track, slot, .. } | RecordEvent::Ended { track, slot, .. } => {
                    (track, slot)
                }
            };
            let Some(t) = self.tracks.iter_mut().find(|t| t.slot == track) else {
                continue;
            };
            if scene >= SCENES {
                continue;
            }
            match ev {
                RecordEvent::Note { note, .. } => {
                    if let Some(Clip::Midi(clip)) = t.clips[scene].as_mut() {
                        clip.add_note(note);
                    }
                }
                // Cancelled before it began: the slot is empty again.
                RecordEvent::Ended { length: None, .. } => t.clips[scene] = None,
                RecordEvent::Ended {
                    length: Some(length),
                    ..
                } => {
                    if let Some(clip) = t.clips[scene].as_mut() {
                        clip.set_length(length);
                        if let Clip::Midi(midi) = clip {
                            midi.tidy(); // same tidying the engine did
                        }
                    }
                }
            }
        }
    }

    /// The audio output is restarting (new engine, no recorder): give any clip that
    /// was mid-recording a proper length, or drop it if it's empty.
    pub(super) fn settle_open_recordings(&mut self) {
        let per_bar = self.transport.beats_per_bar();
        for t in &mut self.tracks {
            for clip in &mut t.clips {
                if let Some(c) = clip
                    && c.is_open()
                {
                    let empty = match c {
                        Clip::Midi(m) => m.notes().is_empty(),
                        Clip::Audio(a) => a.data.is_empty(),
                    };
                    if empty {
                        *clip = None;
                    } else {
                        c.set_length(c.shown_length(per_bar));
                        if let Clip::Midi(m) = c {
                            m.tidy();
                        }
                    }
                }
            }
        }
    }

    /// Put a clip an instrument or the Songwriter made on track `i`: in the selected
    /// scene if this track's slot there is empty, else the track's first empty slot.
    /// Undoable; then shows it in the clip view.
    pub(super) fn place_made_clip(&mut self, i: usize, clip: MidiClip) {
        let track = &self.tracks[i];
        // The selected scene (on any track) if this track's slot there is empty, so
        // parts made one after another (chords, then bass) line up in one scene.
        let scene = match self.selected_slot() {
            Some((_, s)) if track.clips[s].is_none() => Some(s),
            _ => track.clips.iter().position(Option::is_none),
        };
        let Some(scene) = scene else {
            self.clip_message = Some(format!(
                "Track {} has no empty clip slot: delete a clip first.",
                track.slot + 1
            ));
            return;
        };
        let bars = clip.length / self.transport.beats_per_bar().max(1) as f64;
        self.edit_clip(i, scene, Some(clip.into()), false);
        self.selected_clip = Some((self.tracks[i].slot, scene));
        self.detail = super::Detail::Clip;
        self.clip_message = Some(format!(
            "Made a {bars:.0}-bar clip in scene {}. Launch it to play it.",
            scene + 1
        ));
    }

    /// Index into `tracks` and scene of the selected clip slot, if it still exists.
    fn selected_slot(&self) -> Option<(usize, usize)> {
        let (slot, scene) = self.selected_clip?;
        let i = self.tracks.iter().position(|t| t.slot == slot)?;
        Some((i, scene))
    }

    /// Load a .mid (MIDI clip) or .wav (audio clip) into the selected slot.
    fn load_file_into_selected(&mut self, path: PathBuf) {
        let Some((i, scene)) = self.selected_slot() else {
            self.clip_message = Some("Click an empty clip slot first.".into());
            return;
        };
        let name = path
            .file_stem()
            .map_or("Clip".into(), |s| s.to_string_lossy().into_owned());
        let per_bar = self.transport.beats_per_bar();
        let is_wav = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("wav"));
        let result = if is_wav {
            match self.sample_rate() {
                None => Err("Pick an audio output first.".to_string()),
                Some(sr) => engine::wav::read_mono(&path, sr as u32).map(|wav| {
                    // Taken to be at the current tempo: it plays at its own speed now,
                    // and follows any tempo change from here.
                    let bpm = self.transport.bpm();
                    Clip::Audio(AudioClip::from_samples(
                        name,
                        &wav.samples,
                        sr,
                        bpm,
                        per_bar,
                    ))
                }),
            }
        } else {
            std::fs::read(&path)
                .map_err(|e| format!("Couldn't read {}: {e}", path.display()))
                .and_then(|bytes| MidiClip::from_midi_file(&name, &bytes, per_bar))
                .map(Clip::Midi)
        };
        match result {
            Ok(clip) => {
                self.clip_message = None;
                self.edit_clip(i, scene, Some(clip), false);
            }
            Err(e) => self.clip_message = Some(e),
        }
    }

    /// The selected slot: add a clip to an empty one; show and edit a full one.
    pub(super) fn clip_panel(&mut self, ui: &mut egui::Ui) {
        // A .mid file dropped on the window goes into the selected slot.
        let dropped = ui.ctx().input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .find(|p| {
                    p.extension().is_some_and(|e| {
                        e.eq_ignore_ascii_case("mid") || e.eq_ignore_ascii_case("midi")
                    })
                })
        });
        if let Some(path) = dropped {
            self.midi_path = path.display().to_string();
            self.load_file_into_selected(path);
        }

        let Some((i, scene)) = self.selected_slot() else {
            ui.weak("Click a clip slot to add or edit a clip.");
            return;
        };
        let slot = self.tracks[i].slot;
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!("Clip: track {}, scene {}", slot + 1, scene + 1));
            match self.tracks[i].clips[scene].clone() {
                None => {
                    ui.weak("Empty.");
                    if ui
                        .button("New MIDI clip")
                        .on_hover_text("An empty one-bar clip to draw notes into")
                        .clicked()
                    {
                        let bar = self.transport.beats_per_bar().max(1) as f64;
                        let clip = MidiClip::new("Clip", bar, Vec::new());
                        self.edit_clip(i, scene, Some(clip.into()), false);
                    }
                    ui.menu_button("Add example ▾", |ui| {
                        for clip in engine::clip::examples() {
                            if ui.button(&clip.name).clicked() {
                                self.edit_clip(i, scene, Some(clip.into()), false);
                                ui.close();
                            }
                        }
                    });
                    let edit = ui.add(
                        egui::TextEdit::singleline(&mut self.midi_path)
                            .hint_text("path/to/riff.mid or loop.wav")
                            .desired_width(200.0),
                    );
                    let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if (ui.button("Load").clicked() || enter) && !self.midi_path.trim().is_empty() {
                        let path = PathBuf::from(self.midi_path.trim());
                        self.load_file_into_selected(path);
                    }
                    ui.weak("or drop a .mid file on the window");
                }
                Some(Clip::Midi(clip)) if clip.is_open() => {
                    ui.colored_label(
                        RECORDING,
                        format!("● Recording “{}”: {} notes", clip.name, clip.notes().len()),
                    );
                }
                Some(Clip::Audio(clip)) => {
                    let data = &clip.data;
                    let seconds = data.len() as f64 / data.sample_rate() as f64;
                    if clip.is_open() {
                        ui.colored_label(
                            RECORDING,
                            format!("● Recording “{}”: {seconds:.1} s", clip.name),
                        );
                    } else {
                        self.name_box(ui, i, scene, &Clip::Audio(clip.clone()));
                        ui.label(format!("{seconds:.1} s"));
                        self.audio_settings(ui, i, scene, &clip);
                        self.length_and_delete(ui, i, scene, &Clip::Audio(clip.clone()));
                    }
                }
                Some(Clip::Midi(clip)) => {
                    self.name_box(ui, i, scene, &Clip::Midi(clip.clone()));
                    ui.label(format!("{} notes", clip.notes().len()));
                    let grid_name = GRID
                        .iter()
                        .find(|(g, _)| *g == self.roll.grid)
                        .map_or("?", |(_, name)| name);
                    egui::ComboBox::from_id_salt("roll grid")
                        .selected_text(format!("Grid {grid_name}"))
                        .show_ui(ui, |ui| {
                            for (grid, name) in GRID {
                                ui.selectable_value(&mut self.roll.grid, grid, name);
                            }
                        })
                        .response
                        .on_hover_text("Notes snap to this (hold Alt to place them freely)");
                    ui.menu_button("Quantize ▾", |ui| {
                        ui.weak("Snap note starts to:");
                        for (grid, name) in GRID {
                            if ui.button(name).clicked() {
                                let snapped = clip.quantized(grid);
                                self.edit_clip(i, scene, Some(snapped.into()), false);
                                ui.close();
                            }
                        }
                    });
                    self.length_and_delete(ui, i, scene, &Clip::Midi(clip));
                }
            }
        });
        if let Some(msg) = &self.clip_message {
            ui.colored_label(ui.visuals().warn_fg_color, msg);
        }
        if let Some(clip) = &self.tracks[i].clips[scene] {
            let state = ClipState::unpack(self.shared.clip_states[slot].load(Ordering::Relaxed));
            let playhead =
                (state.playing == Some(scene)).then(|| self.shared.clip_positions[slot].get());
            let per_bar = self.transport.beats_per_bar();
            match clip {
                Clip::Midi(c) if c.is_open() => note_preview(ui, c, per_bar, playhead),
                Clip::Midi(c) => {
                    let out = self.roll.show(ui, (slot, scene), c, per_bar, playhead);
                    for (note, on) in out.audition {
                        self.shared.send(if on {
                            Command::NoteOnTrack {
                                track: slot,
                                note,
                                velocity: 0.8,
                            }
                        } else {
                            Command::NoteOff { note }
                        });
                    }
                    if let Some(edited) = out.commit {
                        self.edit_clip(i, scene, Some(edited.into()), false);
                    }
                    ui.weak(
                        "Click: add a note (drag to lengthen) · drag: move · drag the end: resize · \
                         double/right-click or Delete: remove · Shift-drag: select with a box, \
                         Shift-click: add to selection, Ctrl+A: all · drag the bars under the \
                         notes: velocity · Alt: no snap · wheel: scroll, Shift+wheel: sideways, \
                         Ctrl+wheel: zoom · Ctrl+Z / Ctrl+Shift+Z: undo / redo",
                    );
                }
                Clip::Audio(c) => wave_preview(ui, c, per_bar, playhead),
            }
        }
    }

    /// The clip panel's length box and Delete button.
    fn length_and_delete(&mut self, ui: &mut egui::Ui, i: usize, scene: usize, clip: &Clip) {
        let bar = self.transport.beats_per_bar().max(1) as f64;
        let mut bars = (clip.length() / bar).round().max(1.0) as u32;
        let resp = ui.add(
            egui::DragValue::new(&mut bars)
                .range(1..=64)
                .prefix("Length: ")
                .suffix(" bars"),
        );
        if resp.changed() {
            let length = bars as f64 * bar;
            let resized = match clip {
                Clip::Midi(c) => Clip::Midi(c.with_length(length)),
                Clip::Audio(c) => Clip::Audio(AudioClip {
                    length,
                    ..c.clone()
                }),
            };
            self.edit_clip(i, scene, Some(resized), true);
        }
        if ui.button("Delete").clicked() {
            self.edit_clip(i, scene, None, false);
        }
        self.undo_buttons(ui);
    }

    /// An audio clip's gain and tempo.
    fn audio_settings(&mut self, ui: &mut egui::Ui, i: usize, scene: usize, clip: &AudioClip) {
        let mut db = if clip.gain <= 0.0 {
            track::MIN_DB
        } else {
            20.0 * clip.gain.log10()
        };
        let gain = ui
            .add(
                egui::DragValue::new(&mut db)
                    .range(track::MIN_DB..=12.0)
                    .speed(0.2)
                    .max_decimals(1)
                    .custom_formatter(|db, _| {
                        if db <= track::MIN_DB as f64 {
                            "Gain -inf".into()
                        } else {
                            format!("Gain {db:+.1} dB")
                        }
                    }),
            )
            .on_hover_text("This clip's volume (double-click for 0 dB)");
        let db = if gain.double_clicked() { 0.0 } else { db };
        if gain.changed() || gain.double_clicked() {
            let edited = AudioClip {
                gain: track::db_to_gain(db),
                ..clip.clone()
            };
            self.edit_clip(i, scene, Some(edited.into()), true);
        }
        let mut tempo = clip.tempo();
        let set = |tempo: f64| AudioClip {
            tempo: Some(tempo.clamp(20.0, 999.0)),
            ..clip.clone()
        };
        let mut new_tempo = None;
        if ui
            .add(
                egui::DragValue::new(&mut tempo)
                    .range(20.0..=999.0)
                    .speed(0.1)
                    .max_decimals(2)
                    .prefix("Tempo ")
                    .suffix(" BPM"),
            )
            .on_hover_text(
                "The tempo at which this audio plays at its original speed. At any other song \
                 tempo it's sped up or slowed down (and its pitch with it) to stay in time.",
            )
            .changed()
        {
            new_tempo = Some((tempo, true));
        }
        if ui
            .small_button("×2")
            .on_hover_text("Double the tempo")
            .clicked()
        {
            new_tempo = Some((clip.tempo() * 2.0, false));
        }
        if ui
            .small_button("÷2")
            .on_hover_text("Halve the tempo")
            .clicked()
        {
            new_tempo = Some((clip.tempo() / 2.0, false));
        }
        if ui
            .small_button("Fit")
            .on_hover_text(
                "Set the tempo so the whole recording fills the loop exactly (e.g. a 2-bar \
                 loop in a 2-bar clip). Set Length first.",
            )
            .clicked()
        {
            new_tempo = Some((clip.tempo_to_fit(), false));
        }
        if let Some((tempo, mergeable)) = new_tempo {
            self.edit_clip(i, scene, Some(set(tempo).into()), mergeable);
        }
    }

    /// The clip's name, editable.
    fn name_box(&mut self, ui: &mut egui::Ui, i: usize, scene: usize, clip: &Clip) {
        let mut name = clip.name().to_string();
        let edit = ui
            .add(egui::TextEdit::singleline(&mut name).desired_width(110.0))
            .on_hover_text("Clip name");
        if edit.changed() {
            let mut renamed = clip.clone();
            renamed.set_name(name);
            self.edit_clip(i, scene, Some(renamed), true);
        }
    }

    /// ↶ ↷: undo and redo clip edits.
    pub(super) fn undo_buttons(&mut self, ui: &mut egui::Ui) {
        if ui
            .add_enabled(self.history.can_undo(), egui::Button::new("↶"))
            .on_hover_text("Undo (Ctrl+Z)")
            .clicked()
        {
            self.undo();
        }
        if ui
            .add_enabled(self.history.can_redo(), egui::Button::new("↷"))
            .on_hover_text("Redo (Ctrl+Shift+Z)")
            .clicked()
        {
            self.redo();
        }
    }
}

/// Bar lines across a preview of `length` beats.
fn bar_lines(ui: &egui::Ui, painter: &egui::Painter, rect: egui::Rect, length: f64, per_bar: u32) {
    let colour = ui.visuals().widgets.noninteractive.bg_stroke.color;
    let mut beat = 0.0;
    while beat < length {
        let x = rect.left() + (beat / length) as f32 * rect.width();
        painter.vline(x, rect.y_range(), Stroke::new(1.0, colour));
        beat += per_bar.max(1) as f64;
    }
}

/// An audio clip's waveform (loudness over time) with bar lines and the playhead.
pub(super) fn wave_preview(
    ui: &mut egui::Ui,
    clip: &AudioClip,
    beats_per_bar: u32,
    playhead: Option<f64>,
) {
    let width = ui.available_width().clamp(200.0, 900.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 80.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, ui.visuals().extreme_bg_color);
    let data = &clip.data;
    let per_beat = clip.samples_per_beat();
    let bar = beats_per_bar.max(1) as f64;
    // While recording, show what's there so far plus room to the next bar.
    let length = if clip.is_open() {
        let so_far = data.len() as f64 / per_beat;
        ((so_far / bar).floor() + 1.0) * bar
    } else {
        clip.length
    };
    bar_lines(ui, &painter, rect, length, beats_per_bar);
    let columns = rect.width() as usize;
    let samples = (length * per_beat) as usize;
    let peaks = data.peaks(samples, columns.max(1));
    let mid = rect.center().y;
    let colour = Color32::from_rgb(230, 170, 100);
    for (x, &p) in peaks.iter().enumerate() {
        let h = ((p * clip.gain).min(1.0) * rect.height() * 0.5).max(0.5);
        let x = rect.left() + x as f32 + 0.5;
        painter.vline(x, (mid - h)..=(mid + h), Stroke::new(1.0, colour));
    }
    if let Some(beat) = playhead {
        let x = rect.left() + (beat / length) as f32 * rect.width();
        painter.vline(x, rect.y_range(), Stroke::new(1.5, PLAYING));
    }
    if playhead.is_some() || clip.is_open() {
        ui.ctx().request_repaint();
    }
}

/// A read-only piano-roll picture of a clip: notes as bars, bar lines, and the
/// playhead if it's playing.
fn note_preview(ui: &mut egui::Ui, clip: &MidiClip, beats_per_bar: u32, playhead: Option<f64>) {
    let width = ui.available_width().clamp(200.0, 900.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 80.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, ui.visuals().extreme_bg_color);
    // While recording with no length yet, show what's there so far plus a bar.
    let length = match playhead {
        Some(p) if clip.is_open() => {
            let bar = beats_per_bar.max(1) as f64;
            clip.shown_length(beats_per_bar)
                .max(((p / bar).floor() + 1.0) * bar)
        }
        _ => clip.shown_length(beats_per_bar),
    };
    let x = |beat: f64| rect.left() + (beat / length) as f32 * rect.width();
    // Bar lines.
    let mut beat = 0.0;
    while beat < length {
        let colour = ui.visuals().widgets.noninteractive.bg_stroke.color;
        painter.vline(x(beat), rect.y_range(), Stroke::new(1.0, colour));
        beat += beats_per_bar.max(1) as f64;
    }
    let notes = clip.notes();
    let lo = notes.iter().map(|n| n.note).min().unwrap_or(60) as f32 - 1.0;
    let hi = notes.iter().map(|n| n.note).max().unwrap_or(60) as f32 + 1.0;
    let row = (rect.height() - 4.0) / (hi - lo + 1.0);
    for n in notes {
        let y = rect.bottom() - 2.0 - (n.note as f32 - lo + 1.0) * row;
        let r = egui::Rect::from_min_max(
            egui::pos2(x(n.start), y),
            egui::pos2(x(n.end()).max(x(n.start) + 2.0), y + row.max(2.0)),
        );
        let alpha = (100.0 + 155.0 * n.velocity) as u8;
        painter.rect_filled(
            r,
            1.0,
            Color32::from_rgba_unmultiplied(120, 170, 255, alpha),
        );
    }
    if let Some(beat) = playhead {
        painter.vline(x(beat), rect.y_range(), Stroke::new(1.5, PLAYING));
        ui.ctx().request_repaint();
    }
}

/// A volume fader with its meter beside it and the dB (typed or dragged) to the
/// right. Returns true when `db` changed.
fn fader_strip(ui: &mut egui::Ui, db: &mut f32, meter: &mut Meter) -> bool {
    ui.horizontal_top(|ui| {
        let mut changed = mixer::fader(ui, db, vec2(FADER_W, FADER_H));
        ui.spacing_mut().item_spacing.x = 3.0;
        meter.ui(ui, vec2(METER_W, FADER_H));
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.vertical(|ui| {
            changed |= track::volume_box(ui, db);
        });
        changed
    })
    .inner
}
