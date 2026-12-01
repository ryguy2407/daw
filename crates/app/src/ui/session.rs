//! The Session View grid: tracks as columns, clip slots as rows ("scenes"). Click a
//! clip to launch it (it starts on the next bar, by default), the ■ under a track to
//! stop it, and a scene's ▶ on the right to launch the whole row.
//!
//! This is a child module of `ui`, so it can use `DawApp`'s private fields.

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use eframe::egui::{self, Color32, Sense, Stroke, StrokeKind, vec2};
use engine::{ClipState, Command, MAX_TRACKS, MidiClip};

use super::DawApp;
use crate::track::{self, SCENES};

/// Sizes, kept the same in every column so the rows line up.
pub(super) const TRACK_WIDTH: f32 = 130.0;
const SCENE_WIDTH: f32 = 70.0;
const HEADER_H: f32 = 20.0;
const CELL_H: f32 = 22.0;

const PLAYING: Color32 = Color32::from_rgb(70, 170, 90);
const PLAYING_DIM: Color32 = Color32::from_rgb(40, 95, 55);
const CLIP: Color32 = Color32::from_rgb(70, 95, 140);

/// How a clip slot should look.
struct Cell<'a> {
    clip: Option<&'a MidiClip>,
    playing: bool,
    /// Waiting to launch.
    pending: bool,
    /// 0..1 through the clip, while playing.
    progress: f32,
    selected: bool,
}

/// Draw one clip slot; returns its response (for clicks).
fn clip_cell(ui: &mut egui::Ui, cell: Cell, flash: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(TRACK_WIDTH, CELL_H), Sense::click());
    let visuals = ui.visuals();
    let fill = match cell.clip {
        None => visuals.extreme_bg_color,
        Some(_) if cell.playing && cell.pending && flash => PLAYING_DIM,
        Some(_) if cell.playing => PLAYING,
        Some(_) if cell.pending && flash => PLAYING_DIM,
        Some(_) => CLIP,
    };
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, fill);
    if let Some(clip) = cell.clip {
        let marker = if cell.playing { "▶" } else { "▷" };
        painter.text(
            rect.left_center() + vec2(5.0, 0.0),
            egui::Align2::LEFT_CENTER,
            format!("{marker} {}", clip.name),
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
            Stroke::new(2.0, visuals.selection.stroke.color),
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
        let mut stop_track = None;
        let can_remove = self.tracks.len() > 1;
        // Flash pending launches twice a second.
        let flash = (ui.input(|i| i.time) * 4.0) as i64 % 2 == 0;

        egui::ScrollArea::horizontal().show(ui, |ui| {
            ui.horizontal_top(|ui| {
                for (i, t) in self.tracks.iter_mut().enumerate() {
                    let level = t.read_meter(&self.shared);
                    let state =
                        ClipState::unpack(self.shared.clip_states[t.slot].load(Ordering::Relaxed));
                    let position = self.shared.clip_positions[t.slot].get();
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
                                let cell = Cell {
                                    clip,
                                    playing,
                                    pending: state.pending == Some(Some(scene)),
                                    progress: clip.map_or(0.0, |c| (position / c.length) as f32),
                                    selected: self.selected_clip == Some((t.slot, scene)),
                                };
                                if clip_cell(ui, cell, flash).clicked() {
                                    clicked_cell = Some((i, scene));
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
                    });
                });

                if self.tracks.len() < MAX_TRACKS && ui.button("+ Track").clicked() {
                    self.add_track();
                }
            });
        });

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

    /// Index into `tracks` and scene of the selected clip slot, if it still exists.
    fn selected_slot(&self) -> Option<(usize, usize)> {
        let (slot, scene) = self.selected_clip?;
        let i = self.tracks.iter().position(|t| t.slot == slot)?;
        Some((i, scene))
    }

    fn load_midi_into_selected(&mut self, path: PathBuf) {
        let Some((i, scene)) = self.selected_slot() else {
            self.clip_message = Some("Click an empty clip slot first.".into());
            return;
        };
        let name = path
            .file_stem()
            .map_or("MIDI".into(), |s| s.to_string_lossy().into_owned());
        let result = std::fs::read(&path)
            .map_err(|e| format!("Couldn't read {}: {e}", path.display()))
            .and_then(|bytes| {
                MidiClip::from_midi_file(&name, &bytes, self.transport.beats_per_bar())
            });
        match result {
            Ok(clip) => {
                self.clip_message = None;
                self.tracks[i].set_clip(scene, Some(clip), &self.shared);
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
            self.load_midi_into_selected(path);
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
                    ui.menu_button("Add example ▾", |ui| {
                        for clip in engine::clip::examples() {
                            if ui.button(&clip.name).clicked() {
                                self.tracks[i].set_clip(scene, Some(clip), &self.shared);
                                ui.close();
                            }
                        }
                    });
                    let edit = ui.add(
                        egui::TextEdit::singleline(&mut self.midi_path)
                            .hint_text("path/to/riff.mid")
                            .desired_width(200.0),
                    );
                    let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if (ui.button("Load MIDI").clicked() || enter)
                        && !self.midi_path.trim().is_empty()
                    {
                        let path = PathBuf::from(self.midi_path.trim());
                        self.load_midi_into_selected(path);
                    }
                    ui.weak("or drop a .mid file on the window");
                }
                Some(clip) => {
                    ui.label(format!("“{}”, {} notes", clip.name, clip.notes().len()));
                    let bar = self.transport.beats_per_bar().max(1) as f64;
                    let mut bars = (clip.length / bar).round().max(1.0) as u32;
                    let resp = ui.add(
                        egui::DragValue::new(&mut bars)
                            .range(1..=64)
                            .prefix("Length: ")
                            .suffix(" bars"),
                    );
                    if resp.changed() {
                        let longer = clip.with_length(bars as f64 * bar);
                        self.tracks[i].set_clip(scene, Some(longer), &self.shared);
                    }
                    if ui.button("Delete").clicked() {
                        self.tracks[i].set_clip(scene, None, &self.shared);
                    }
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
            note_preview(ui, clip, self.transport.beats_per_bar(), playhead);
        }
    }
}

/// A read-only piano-roll picture of a clip: notes as bars, bar lines, and the
/// playhead if it's playing.
fn note_preview(ui: &mut egui::Ui, clip: &MidiClip, beats_per_bar: u32, playhead: Option<f64>) {
    let width = ui.available_width().clamp(200.0, 900.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 80.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, ui.visuals().extreme_bg_color);
    let x = |beat: f64| rect.left() + (beat / clip.length) as f32 * rect.width();
    // Bar lines.
    let mut beat = 0.0;
    while beat < clip.length {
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
