//! The piano roll: edit a MIDI clip's notes.
//!
//! - Click an empty spot to add a note (one grid step long; drag right while still
//!   holding to make it longer).
//! - Drag a note to move it (in time and pitch); drag its right edge to change its
//!   length.
//! - Double-click or right-click a note, or press Delete with it selected, to remove it.
//! - Notes snap to the grid; hold Alt to place them freely.
//! - Mouse wheel scrolls up and down; Shift+wheel scrolls sideways; Ctrl+wheel zooms.
//!
//! While you drag, the roll edits its own copy of the clip; when you let go it hands
//! the finished clip back (`Output::commit`) to be sent to the engine in one go.

use eframe::egui::{self, Color32, CursorIcon, Rect, Sense, Stroke, pos2, vec2};
use engine::{ClipNote, MidiClip, clip::MIN_NOTE};

use crate::keys;

/// Height of one note row (pixels).
const ROW_H: f32 = 12.0;
/// Width of the keyboard down the left side.
const KEYS_W: f32 = 38.0;
/// How close to a note's right end (pixels) counts as grabbing the end to resize it.
const EDGE_PX: f32 = 6.0;
/// Velocity of new notes until one is picked up (then new notes copy it).
const DEFAULT_VELOCITY: f32 = 0.8;

const NOTE: Color32 = Color32::from_rgb(120, 170, 255);

/// What was grabbed: the middle of a note, or its right end.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Part {
    Body,
    End,
}

/// The note at `beat` and `note`, if any. `edge` is how near the end (in beats)
/// counts as the end. When notes overlap, the last one (drawn on top) wins.
pub fn hit(notes: &[ClipNote], beat: f64, note: i32, edge: f64) -> Option<(usize, Part)> {
    let i = notes
        .iter()
        .rposition(|n| n.note as i32 == note && beat >= n.start && beat < n.end())?;
    let n = &notes[i];
    // Only short notes are all "end": leave at least half of it to grab the body.
    let edge = edge.min(n.length / 2.0);
    let part = if n.end() - beat <= edge {
        Part::End
    } else {
        Part::Body
    };
    Some((i, part))
}

/// Snap a movement of `delta` beats to whole grid steps (`grid` None = no snap).
pub fn snap_delta(delta: f64, grid: Option<f64>) -> f64 {
    match grid {
        Some(g) => (delta / g).round() * g,
        None => delta,
    }
}

/// A note's new length when its end is dragged to `beat`.
pub fn resized(n: &ClipNote, beat: f64, grid: Option<f64>) -> f64 {
    match grid {
        // The end lands on a grid line; at least one step long.
        Some(g) => ((beat / g).round() * g - n.start).max(g),
        None => (beat - n.start).max(MIN_NOTE),
    }
}

/// A note moved by `beats` and `notes` from where it was (`orig`), kept inside the
/// clip (`length` beats) and the MIDI note range.
pub fn moved(orig: &ClipNote, beats: f64, notes: i32, length: f64) -> ClipNote {
    ClipNote {
        start: (orig.start + beats).clamp(0.0, (length - MIN_NOTE).max(0.0)),
        note: (orig.note as i32 + notes).clamp(0, 127) as u8,
        ..*orig
    }
}

#[derive(Debug, Clone, Copy)]
enum Drag {
    Move {
        index: usize,
        grab_beat: f64,
        grab_note: i32,
        orig: ClipNote,
    },
    Resize {
        index: usize,
        orig: ClipNote,
    },
}

/// What the roll wants done after drawing.
#[derive(Default)]
pub struct Output {
    /// The edited clip, to put in the slot (and send to the engine).
    pub commit: Option<MidiClip>,
    /// Notes to sound (true) or stop (false), so you hear what you draw.
    pub audition: Vec<(u8, bool)>,
}

pub struct PianoRoll {
    /// Which clip it's showing (track slot, scene): the view resets for another.
    key: Option<(usize, usize)>,
    /// The clip being changed by a drag.
    working: Option<MidiClip>,
    drag: Option<Drag>,
    /// The selected note (by value: indices change when notes are re-sorted).
    selected: Option<ClipNote>,
    /// The note the last click created, so the second click of a double-click
    /// doesn't delete it straight away.
    just_created: Option<ClipNote>,
    /// Note sounding while dragging.
    sounding: Option<u8>,
    velocity: f32,
    /// Grid step in beats.
    pub grid: f64,
    /// First beat shown, and how many beats fit across.
    view_start: f64,
    view_beats: f64,
    /// The note at the top row.
    top: f32,
}

impl Default for PianoRoll {
    fn default() -> Self {
        Self {
            key: None,
            working: None,
            drag: None,
            selected: None,
            just_created: None,
            sounding: None,
            velocity: DEFAULT_VELOCITY,
            grid: 0.25,
            view_start: 0.0,
            view_beats: 4.0,
            top: 72.0,
        }
    }
}

impl PianoRoll {
    /// Show the clip from scratch: the whole loop across, centred on its notes.
    fn reset_view(&mut self, clip: &MidiClip, rows: f32) {
        self.view_start = 0.0;
        self.view_beats = clip.length.max(MIN_NOTE);
        let notes = clip.notes();
        let middle = if notes.is_empty() {
            60.0
        } else {
            let lo = notes.iter().map(|n| n.note).min().unwrap_or(60) as f32;
            let hi = notes.iter().map(|n| n.note).max().unwrap_or(60) as f32;
            (lo + hi) / 2.0
        };
        self.top = (middle + rows / 2.0).round().clamp(rows, 127.0);
        self.working = None;
        self.drag = None;
        self.selected = None;
        self.just_created = None;
    }

    /// Draw and edit `clip`, which is in slot `key`. `playhead`: beats into the clip,
    /// while it plays.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        key: (usize, usize),
        clip: &MidiClip,
        beats_per_bar: u32,
        playhead: Option<f64>,
    ) -> Output {
        let mut out = Output::default();
        let width = ui.available_width().max(200.0);
        let height = 252.0;
        let rows = height / ROW_H;
        if self.key != Some(key) {
            self.key = Some(key);
            self.reset_view(clip, rows);
        }
        let (outer, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let keys_rect = Rect::from_min_max(outer.min, pos2(outer.left() + KEYS_W, outer.bottom()));
        let rect = Rect::from_min_max(pos2(keys_rect.right() + 2.0, outer.top()), outer.max);
        let response = ui.interact(
            rect,
            egui::Id::unique(("piano roll", key)),
            Sense::click_and_drag(),
        );

        let length = clip.length.max(MIN_NOTE);
        self.view_beats = self.view_beats.clamp(self.grid.min(length), length);
        self.view_start = self
            .view_start
            .clamp(0.0, (length - self.view_beats).max(0.0));
        self.top = self.top.clamp(rows.min(127.0), 127.0 + 1.0);
        let px_per_beat = rect.width() as f64 / self.view_beats;
        // Scrolling and zooming (and keep the page itself from scrolling too).
        if response.hovered() {
            let (scroll, mods, pointer) =
                ui.input(|i| (i.smooth_scroll_delta, i.modifiers, i.pointer.hover_pos()));
            if scroll != egui::Vec2::ZERO {
                if mods.command {
                    let anchor = pointer.map_or(self.view_start, |p| {
                        self.view_start + (p.x - rect.left()) as f64 / px_per_beat
                    });
                    let factor = (-scroll.y as f64 * 0.004).exp();
                    let beats = (self.view_beats * factor).clamp(self.grid.min(length), length);
                    self.view_start = anchor - (anchor - self.view_start) * beats / self.view_beats;
                    self.view_beats = beats;
                } else if mods.shift || scroll.x != 0.0 {
                    let dx = if scroll.x != 0.0 { scroll.x } else { scroll.y };
                    self.view_start -= dx as f64 / px_per_beat;
                    self.view_start = self
                        .view_start
                        .clamp(0.0, (length - self.view_beats).max(0.0));
                } else {
                    self.top = (self.top + scroll.y / ROW_H).clamp(rows.min(127.0), 128.0);
                }
                ui.input_mut(|i| i.smooth_scroll_delta = egui::Vec2::ZERO);
            }
        }

        let px_per_beat = rect.width() as f64 / self.view_beats;
        let (view_start, top) = (self.view_start, self.top);
        let beat_at = |x: f32| view_start + (x - rect.left()) as f64 / px_per_beat;
        let x_at = |beat: f64| rect.left() + ((beat - view_start) * px_per_beat) as f32;
        let note_at = |y: f32| (top - (y - rect.top()) / ROW_H).ceil() as i32;
        let y_at = |note: i32| rect.top() + (top - note as f32) * ROW_H;

        let snap = !ui.input(|i| i.modifiers.alt);
        let grid = snap.then_some(self.grid);
        let edge = EDGE_PX as f64 / px_per_beat;
        let pointer = response.interact_pointer_pos().or(response.hover_pos());

        // Press: grab a note, or make one.
        let pressed =
            response.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed());
        if pressed && let Some(p) = pointer {
            let mut working = clip.clone();
            let (beat, note) = (beat_at(p.x), note_at(p.y));
            match hit(working.notes(), beat, note, edge) {
                Some((index, part)) => {
                    let orig = working.notes()[index];
                    self.selected = Some(orig);
                    self.velocity = orig.velocity;
                    self.drag = Some(match part {
                        Part::End => Drag::Resize { index, orig },
                        Part::Body => {
                            start_sound(&mut self.sounding, orig.note, &mut out);
                            Drag::Move {
                                index,
                                grab_beat: beat,
                                grab_note: note,
                                orig,
                            }
                        }
                    });
                }
                None if (0..=127).contains(&note) && beat < length => {
                    let start = match grid {
                        Some(g) => (beat / g).floor() * g,
                        None => beat,
                    };
                    let n = ClipNote {
                        start,
                        length: self.grid.min(length - start).max(MIN_NOTE),
                        note: note as u8,
                        velocity: self.velocity,
                    };
                    working.add_note(n);
                    self.selected = Some(n);
                    self.just_created = Some(n);
                    start_sound(&mut self.sounding, n.note, &mut out);
                    self.drag = Some(Drag::Resize {
                        index: working.notes().len() - 1,
                        orig: n,
                    });
                }
                None => {}
            }
            self.working = Some(working);
        }

        // Drag: move or resize the grabbed note.
        if let (Some(drag), Some(working), Some(p)) = (self.drag, self.working.as_mut(), pointer) {
            let (beat, note) = (beat_at(p.x), note_at(p.y));
            let changed = match drag {
                Drag::Move {
                    index: _,
                    grab_beat,
                    grab_note,
                    orig,
                } => moved(
                    &orig,
                    snap_delta(beat - grab_beat, grid),
                    note - grab_note,
                    length,
                ),
                Drag::Resize { orig, .. } => ClipNote {
                    length: resized(&orig, beat, grid).min(length - orig.start),
                    ..orig
                },
            };
            let index = match drag {
                Drag::Move { index, .. } | Drag::Resize { index, .. } => index,
            };
            if let Some(n) = working.notes_mut().get_mut(index) {
                if n.note != changed.note {
                    start_sound(&mut self.sounding, changed.note, &mut out);
                }
                *n = changed;
                if self.just_created.is_some() && matches!(drag, Drag::Resize { .. }) {
                    self.just_created = Some(changed);
                }
                self.selected = Some(changed);
            }
        }

        // Release: hand back the edited clip.
        if self.drag.is_some() && !ui.input(|i| i.pointer.primary_down()) {
            self.drag = None;
            stop_sound(&mut self.sounding, &mut out);
            if let Some(mut working) = self.working.take() {
                working.tidy();
                if working.notes() != clip.notes() {
                    out.commit = Some(working);
                }
            }
        }

        // Delete: double-click or right-click a note, or the Delete key.
        let base = out.commit.as_ref().unwrap_or(clip);
        let mut delete = None;
        if (response.double_clicked() || response.secondary_clicked())
            && let Some(p) = pointer
            && let Some((index, _)) = hit(base.notes(), beat_at(p.x), note_at(p.y), 0.0)
        {
            let n = base.notes()[index];
            let fresh = response.double_clicked() && self.just_created == Some(n);
            if !fresh {
                delete = Some(n);
            }
        }
        let typing = ui.ctx().memory(|m| m.focused().is_some());
        if !typing
            && self.drag.is_none()
            && ui.input(|i| i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace))
            && let Some(n) = self.selected
            && base.notes().contains(&n)
        {
            delete = Some(n);
        }
        if response.double_clicked() {
            self.just_created = None;
        }
        if let Some(n) = delete {
            let mut edited = base.clone();
            edited.notes_mut().retain(|x| *x != n);
            self.selected = None;
            out.commit = Some(edited);
        }

        // Cursor: arrows over a note's end, a hand over a note.
        if self.drag.is_none()
            && let Some(p) = response.hover_pos()
        {
            match hit(clip.notes(), beat_at(p.x), note_at(p.y), edge) {
                Some((_, Part::End)) => ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal),
                Some((_, Part::Body)) => ui.ctx().set_cursor_icon(CursorIcon::Grab),
                None => {}
            }
        }

        // Drawing.
        let shown = self
            .working
            .as_ref()
            .or(out.commit.as_ref())
            .unwrap_or(clip);
        let painter = ui.painter_at(outer);
        let visuals = ui.visuals();
        painter.rect_filled(rect, 0.0, Color32::from_gray(20));
        let first = note_at(rect.bottom() - 0.5);
        let last = note_at(rect.top() + 0.5);
        for note in first..=last {
            let y = y_at(note);
            let row = Rect::from_min_max(pos2(rect.left(), y), pos2(rect.right(), y + ROW_H));
            let black = matches!(note.rem_euclid(12), 1 | 3 | 6 | 8 | 10);
            // White-key rows a little lighter than black-key rows, like the keyboard.
            if !black {
                painter.rect_filled(row.intersect(rect), 0.0, Color32::from_gray(30));
            }
            // The keyboard.
            let key_rect = Rect::from_min_max(
                pos2(keys_rect.left(), y),
                pos2(keys_rect.right(), y + ROW_H),
            )
            .intersect(keys_rect);
            let key_colour = if black {
                Color32::from_gray(40)
            } else {
                Color32::from_gray(190)
            };
            painter.rect_filled(key_rect.shrink2(vec2(0.0, 0.5)), 1.0, key_colour);
            if note.rem_euclid(12) == 0 && (0..=127).contains(&note) {
                painter.text(
                    pos2(key_rect.right() - 3.0, key_rect.center().y),
                    egui::Align2::RIGHT_CENTER,
                    keys::note_name(note as u8),
                    egui::FontId::proportional(9.0),
                    Color32::from_gray(30),
                );
                painter.hline(
                    rect.x_range(),
                    y + ROW_H,
                    Stroke::new(1.0, Color32::from_gray(55)),
                );
            }
        }
        // Grid lines: faint grid steps (when there's room), beats, stronger bars.
        let bar = beats_per_bar.max(1) as f64;
        let step = if self.grid * px_per_beat >= 6.0 {
            self.grid
        } else {
            1.0
        };
        let mut beat = (self.view_start / step).floor() * step;
        while beat <= self.view_start + self.view_beats + 1e-9 {
            let x = x_at(beat);
            let on = |n: f64| (beat / n - (beat / n).round()).abs() < 1e-6;
            let colour = if on(bar) {
                Color32::from_gray(110)
            } else if on(1.0) {
                Color32::from_gray(70)
            } else {
                Color32::from_gray(38)
            };
            painter.vline(x, rect.y_range(), Stroke::new(1.0, colour));
            beat += step;
        }
        // Notes.
        for n in shown.notes() {
            let y = y_at(n.note as i32);
            let r = Rect::from_min_max(
                pos2(x_at(n.start), y + 1.0),
                pos2(x_at(n.end()).max(x_at(n.start) + 3.0), y + ROW_H - 1.0),
            );
            if !r.intersects(rect) {
                continue;
            }
            let fill = NOTE.gamma_multiply(0.45 + 0.55 * n.velocity);
            painter.rect_filled(r, 2.0, fill);
            let stroke = if self.selected == Some(*n) {
                Stroke::new(1.5, Color32::WHITE)
            } else {
                Stroke::new(1.0, Color32::from_black_alpha(120))
            };
            painter.rect_stroke(r, 2.0, stroke, egui::StrokeKind::Inside);
        }
        // Notes out of view above or below: a hint at the edge.
        let above = shown.notes().iter().any(|n| n.note as i32 > last);
        let below = shown.notes().iter().any(|n| (n.note as i32) < first);
        for (show, y, text) in [
            (above, rect.top() + 7.0, "▲ more notes"),
            (below, rect.bottom() - 7.0, "▼ more notes"),
        ] {
            if show {
                painter.text(
                    pos2(rect.right() - 4.0, y),
                    egui::Align2::RIGHT_CENTER,
                    text,
                    egui::FontId::proportional(10.0),
                    visuals.weak_text_color(),
                );
            }
        }
        if let Some(beat) = playhead {
            painter.vline(
                x_at(beat),
                rect.y_range(),
                Stroke::new(1.5, Color32::from_rgb(70, 170, 90)),
            );
            ui.ctx().request_repaint();
        }
        out
    }
}

/// Sound `note` (stopping any other), so you hear what you draw.
fn start_sound(sounding: &mut Option<u8>, note: u8, out: &mut Output) {
    stop_sound(sounding, out);
    out.audition.push((note, true));
    *sounding = Some(note);
}

fn stop_sound(sounding: &mut Option<u8>, out: &mut Output) {
    if let Some(n) = sounding.take() {
        out.audition.push((n, false));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(start: f64, length: f64, note: u8) -> ClipNote {
        ClipNote {
            start,
            length,
            note,
            velocity: 0.8,
        }
    }

    #[test]
    fn hits_find_the_note_and_which_part() {
        let notes = [n(0.0, 1.0, 60), n(2.0, 0.25, 60), n(0.5, 1.0, 64)];
        assert_eq!(hit(&notes, 0.3, 60, 0.1), Some((0, Part::Body)));
        assert_eq!(hit(&notes, 0.95, 60, 0.1), Some((0, Part::End)));
        assert_eq!(hit(&notes, 1.2, 60, 0.1), None, "past its end");
        assert_eq!(hit(&notes, 0.3, 61, 0.1), None, "other pitch");
        // A short note: the end zone is at most half of it.
        assert_eq!(hit(&notes, 2.05, 60, 0.5), Some((1, Part::Body)));
        assert_eq!(hit(&notes, 2.2, 60, 0.5), Some((1, Part::End)));
    }

    #[test]
    fn moving_snaps_by_whole_steps_and_stays_in_range() {
        assert_eq!(snap_delta(0.37, Some(0.25)), 0.25);
        assert_eq!(snap_delta(-0.13, Some(0.25)), -0.25);
        assert_eq!(snap_delta(0.37, None), 0.37);
        // Off-grid notes keep their offset when moved by whole steps.
        let m = moved(&n(0.1, 1.0, 60), 0.5, 2, 4.0);
        assert!((m.start - 0.6).abs() < 1e-12 && m.note == 62);
        let m = moved(&n(0.1, 1.0, 126), -3.0, 5, 4.0);
        assert_eq!((m.start, m.note), (0.0, 127));
        let m = moved(&n(3.5, 1.0, 60), 2.0, 0, 4.0);
        assert!(m.start < 4.0);
    }

    #[test]
    fn resizing_ends_on_the_grid_and_never_vanishes() {
        assert_eq!(resized(&n(1.0, 0.25, 60), 2.1, Some(0.25)), 1.0);
        assert_eq!(
            resized(&n(1.0, 0.25, 60), 0.2, Some(0.25)),
            0.25,
            "at least a step"
        );
        assert!((resized(&n(1.0, 0.25, 60), 1.3, None) - 0.3).abs() < 1e-12);
        assert_eq!(resized(&n(1.0, 0.25, 60), 0.5, None), MIN_NOTE);
    }
}
