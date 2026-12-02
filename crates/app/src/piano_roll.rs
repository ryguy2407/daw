//! The piano roll: edit a MIDI clip's notes.
//!
//! - Click an empty spot to add a note (one grid step long; drag right while still
//!   holding to make it longer).
//! - Drag a note to move it (in time and pitch); drag its right edge to change its
//!   length.
//! - Shift-drag on an empty spot to select notes with a box; Shift-click a note to add
//!   it to (or take it out of) the selection; Ctrl+A selects all, Esc none. Dragging
//!   any selected note moves (or resizes) them all.
//! - Double-click or right-click a note, or press Delete, to remove it (Delete removes
//!   every selected note).
//! - The velocity lane underneath: drag a note's bar up or down to make it louder or
//!   softer (all selected notes together, if it's one of them).
//! - Notes snap to the grid; hold Alt to place them freely.
//! - Mouse wheel scrolls up and down; Shift+wheel scrolls sideways; Ctrl+wheel zooms.
//!
//! While you drag, the roll edits its own copy of the clip; when you let go it hands
//! the finished clip back (`Output::commit`) to be sent to the engine in one go.

use eframe::egui::{self, Color32, CursorIcon, Pos2, Rect, Sense, Stroke, pos2, vec2};
use engine::{ClipNote, MidiClip, clip::MIN_NOTE};

use crate::keys;

/// Height of one note row (pixels).
const ROW_H: f32 = 12.0;
/// Width of the keyboard down the left side.
const KEYS_W: f32 = 38.0;
/// How close to a note's right end (pixels) counts as grabbing the end to resize it.
const EDGE_PX: f32 = 6.0;
/// Height of the velocity lane under the notes.
const LANE_H: f32 = 52.0;
/// How near a velocity bar (pixels) counts as grabbing it.
const BAR_PX: f32 = 5.0;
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

/// Move a group of notes together by `beats` and `notes`, limited so the whole group
/// stays inside the clip and the note range (so it keeps its shape at the edges).
pub fn move_group(origs: &[ClipNote], beats: f64, notes: i32, length: f64) -> Vec<ClipNote> {
    let min_start = origs.iter().map(|n| n.start).fold(f64::INFINITY, f64::min);
    let max_start = origs
        .iter()
        .map(|n| n.start)
        .fold(f64::NEG_INFINITY, f64::max);
    let min_note = origs.iter().map(|n| n.note as i32).min().unwrap_or(0);
    let max_note = origs.iter().map(|n| n.note as i32).max().unwrap_or(127);
    let beats = beats.clamp(-min_start, (length - MIN_NOTE - max_start).max(-min_start));
    let notes = notes.clamp(-min_note, 127 - max_note);
    origs
        .iter()
        .map(|n| moved(n, beats, notes, length))
        .collect()
}

/// Lengthen (or shorten) a group of notes by the same amount the grabbed one changed.
pub fn resize_group(origs: &[ClipNote], change: f64, length: f64) -> Vec<ClipNote> {
    origs
        .iter()
        .map(|n| ClipNote {
            length: (n.length + change).max(MIN_NOTE).min(length - n.start),
            ..*n
        })
        .collect()
}

/// Indices of notes touching the box from beat `b0` to `b1` and note `n0` to `n1`.
pub fn in_box(notes: &[ClipNote], b0: f64, b1: f64, n0: i32, n1: i32) -> Vec<usize> {
    let (b0, b1) = (b0.min(b1), b0.max(b1));
    let (n0, n1) = (n0.min(n1), n0.max(n1));
    (0..notes.len())
        .filter(|&i| {
            let n = &notes[i];
            n.end() > b0 && n.start < b1 && (n0..=n1).contains(&(n.note as i32))
        })
        .collect()
}

/// What a drag is doing. `group` lists the notes being changed: their indices in the
/// working copy and how they were when the drag began.
#[derive(Debug, Clone)]
enum Drag {
    Move {
        grab_beat: f64,
        grab_note: i32,
        group: Vec<(usize, ClipNote)>,
    },
    Resize {
        grabbed: ClipNote,
        group: Vec<(usize, ClipNote)>,
    },
    /// Shift-drag on an empty spot: select with a box (adding to `before`).
    Select { from: Pos2, before: Vec<ClipNote> },
    /// Dragging bars in the velocity lane.
    Velocity {
        grab_y: f32,
        group: Vec<(usize, ClipNote)>,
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
    /// The selected notes (by value: indices change when notes are re-sorted).
    selected: Vec<ClipNote>,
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
            selected: Vec::new(),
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

/// The notes of `group` in `notes` (found by value), each with its index.
fn group_of(notes: &[ClipNote], group: &[ClipNote]) -> Vec<(usize, ClipNote)> {
    let mut taken = vec![false; notes.len()];
    group
        .iter()
        .filter_map(|g| {
            let i = (0..notes.len()).find(|&i| !taken[i] && notes[i] == *g)?;
            taken[i] = true;
            Some((i, notes[i]))
        })
        .collect()
}

impl PianoRoll {
    /// Forget the selected notes (so Delete doesn't remove them).
    pub fn clear_selection(&mut self) {
        self.selected.clear();
    }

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
        self.selected.clear();
        self.just_created = None;
    }

    /// The group a press on `notes[index]` drags: the whole selection if the note is
    /// in it, otherwise (after selecting it alone) just that note.
    fn grab_group(&mut self, notes: &[ClipNote], index: usize) -> Vec<(usize, ClipNote)> {
        let n = notes[index];
        if !self.selected.contains(&n) {
            self.selected = vec![n];
        }
        let mut group = group_of(notes, &self.selected);
        if !group.iter().any(|&(i, _)| i == index) {
            group.push((index, n));
        }
        group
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
        let (outer, _) = ui.allocate_exact_size(vec2(width, height + 4.0 + LANE_H), Sense::hover());
        let keys_rect =
            Rect::from_min_max(outer.min, pos2(outer.left() + KEYS_W, outer.top() + height));
        let rect = Rect::from_min_max(
            pos2(keys_rect.right() + 2.0, outer.top()),
            pos2(outer.right(), outer.top() + height),
        );
        let lane = Rect::from_min_max(pos2(rect.left(), rect.bottom() + 4.0), outer.max);
        let response = ui.interact(
            rect,
            egui::Id::unique(("piano roll", key)),
            Sense::click_and_drag(),
        );
        let lane_response = ui.interact(
            lane,
            egui::Id::unique(("velocity lane", key)),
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
        if response.hovered() || lane_response.hovered() {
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
                } else if response.hovered() {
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

        let mods = ui.input(|i| i.modifiers);
        let grid = (!mods.alt).then_some(self.grid);
        let edge = EDGE_PX as f64 / px_per_beat;
        let pointer = response
            .interact_pointer_pos()
            .or(response.hover_pos())
            .or(lane_response.interact_pointer_pos())
            .or(lane_response.hover_pos());
        let primary_pressed = ui.input(|i| i.pointer.primary_pressed());

        // Press in the notes: grab a note (or the selection), make one, or start a box.
        if primary_pressed
            && response.is_pointer_button_down_on()
            && let Some(p) = pointer
        {
            let mut working = clip.clone();
            let (beat, note) = (beat_at(p.x), note_at(p.y));
            match hit(working.notes(), beat, note, edge) {
                Some((index, _)) if mods.shift => {
                    // Shift-click: add the note to the selection, or take it out.
                    let n = working.notes()[index];
                    match self.selected.iter().position(|s| *s == n) {
                        Some(at) => {
                            self.selected.remove(at);
                        }
                        None => self.selected.push(n),
                    }
                }
                Some((index, part)) => {
                    let n = working.notes()[index];
                    self.velocity = n.velocity;
                    let group = self.grab_group(working.notes(), index);
                    self.drag = Some(match part {
                        Part::End => Drag::Resize { grabbed: n, group },
                        Part::Body => {
                            start_sound(&mut self.sounding, n.note, &mut out);
                            Drag::Move {
                                grab_beat: beat,
                                grab_note: note,
                                group,
                            }
                        }
                    });
                }
                None if mods.shift => {
                    self.drag = Some(Drag::Select {
                        from: p,
                        before: self.selected.clone(),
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
                    self.selected = vec![n];
                    self.just_created = Some(n);
                    start_sound(&mut self.sounding, n.note, &mut out);
                    self.drag = Some(Drag::Resize {
                        grabbed: n,
                        group: vec![(working.notes().len() - 1, n)],
                    });
                }
                None => self.selected.clear(),
            }
            // Only a drag needs a working copy (a Shift-click just changes the selection).
            self.working = self.drag.is_some().then_some(working);
        }

        // Press in the velocity lane: grab the nearest note's bar.
        if primary_pressed
            && lane_response.is_pointer_button_down_on()
            && let Some(p) = pointer
        {
            let notes = clip.notes();
            let nearest = (0..notes.len())
                .map(|i| (i, (x_at(notes[i].start) - p.x).abs()))
                .filter(|&(_, d)| d <= BAR_PX)
                // Prefer selected notes where bars overlap (chords).
                .min_by(|a, b| {
                    let sel = |i: usize| !self.selected.contains(&notes[i]);
                    (sel(a.0), a.1)
                        .partial_cmp(&(sel(b.0), b.1))
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
            if let Some((index, _)) = nearest {
                let group = self.grab_group(notes, index);
                self.working = Some(clip.clone());
                self.drag = Some(Drag::Velocity { grab_y: p.y, group });
            }
        }

        // Drag: move, resize, select or change velocity.
        if let (Some(drag), Some(p)) = (self.drag.clone(), pointer) {
            let (beat, note) = (beat_at(p.x), note_at(p.y));
            match drag {
                Drag::Select { from, before } => {
                    let notes = clip.notes();
                    let mut selected = before;
                    for i in in_box(notes, beat_at(from.x), beat, note_at(from.y), note) {
                        if !selected.contains(&notes[i]) {
                            selected.push(notes[i]);
                        }
                    }
                    self.selected = selected;
                }
                Drag::Move {
                    grab_beat,
                    grab_note,
                    group,
                } => {
                    let origs: Vec<ClipNote> = group.iter().map(|g| g.1).collect();
                    let new = move_group(
                        &origs,
                        snap_delta(beat - grab_beat, grid),
                        note - grab_note,
                        length,
                    );
                    if let Some(first) = new.first()
                        && self.sounding != Some(first.note)
                        && first.note != origs[0].note
                    {
                        start_sound(&mut self.sounding, first.note, &mut out);
                    }
                    self.apply(&group, new);
                }
                Drag::Resize { grabbed, group } => {
                    let change =
                        resized(&grabbed, beat, grid).min(length - grabbed.start) - grabbed.length;
                    let origs: Vec<ClipNote> = group.iter().map(|g| g.1).collect();
                    let new = resize_group(&origs, change, length);
                    if let Some(j) = self.just_created
                        && let Some(at) = origs.iter().position(|o| *o == grabbed)
                        && grabbed.start == j.start
                    {
                        self.just_created = Some(new[at]);
                    }
                    self.apply(&group, new);
                }
                Drag::Velocity { grab_y, group } => {
                    let change = (grab_y - p.y) / lane.height();
                    let new = group
                        .iter()
                        .map(|&(_, n)| ClipNote {
                            velocity: (n.velocity + change).clamp(0.01, 1.0),
                            ..n
                        })
                        .collect();
                    self.apply(&group, new);
                    if let Some(&(_, n)) = group.first() {
                        self.velocity = (n.velocity + change).clamp(0.01, 1.0);
                    }
                }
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

        // Keys: Ctrl+A selects all, Esc none, Delete removes the selection.
        let base = out.commit.as_ref().unwrap_or(clip);
        let typing = ui.ctx().memory(|m| m.focused().is_some());
        let mut delete: Vec<ClipNote> = Vec::new();
        if !typing && self.drag.is_none() {
            let (all, none, del) = ui.input_mut(|i| {
                (
                    i.consume_key(egui::Modifiers::COMMAND, egui::Key::A),
                    i.key_pressed(egui::Key::Escape),
                    i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace),
                )
            });
            if all {
                self.selected = base.notes().to_vec();
            }
            if none {
                self.selected.clear();
            }
            if del {
                delete = self.selected.clone();
            }
        }
        // Double-click or right-click a note: remove it.
        if (response.double_clicked() || response.secondary_clicked())
            && let Some(p) = pointer
            && let Some((index, _)) = hit(base.notes(), beat_at(p.x), note_at(p.y), 0.0)
        {
            let n = base.notes()[index];
            let fresh = response.double_clicked() && self.just_created == Some(n);
            if !fresh {
                delete = vec![n];
            }
        }
        if response.double_clicked() {
            self.just_created = None;
        }
        if !delete.is_empty() {
            let mut edited = base.clone();
            let gone = group_of(edited.notes(), &delete);
            let mut index = 0;
            edited.notes_mut().retain(|_| {
                let keep = !gone.iter().any(|&(i, _)| i == index);
                index += 1;
                keep
            });
            if edited.notes() != base.notes() {
                self.selected.retain(|s| !delete.contains(s));
                out.commit = Some(edited);
            }
        }

        // Cursor: arrows over a note's end, a hand over a note, up/down on a bar.
        if self.drag.is_none() {
            if let Some(p) = response.hover_pos() {
                match hit(clip.notes(), beat_at(p.x), note_at(p.y), edge) {
                    Some((_, Part::End)) => ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal),
                    Some((_, Part::Body)) => ui.ctx().set_cursor_icon(CursorIcon::Grab),
                    None => {}
                }
            } else if let Some(p) = lane_response.hover_pos()
                && clip
                    .notes()
                    .iter()
                    .any(|n| (x_at(n.start) - p.x).abs() <= BAR_PX)
            {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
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
            let stroke = if self.selected.contains(n) {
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
        // The selection box.
        if let (Some(Drag::Select { from, .. }), Some(p)) = (&self.drag, pointer) {
            let r = Rect::from_two_pos(*from, p).intersect(rect);
            painter.rect_filled(r, 0.0, Color32::from_white_alpha(18));
            painter.rect_stroke(
                r,
                0.0,
                Stroke::new(1.0, Color32::from_white_alpha(120)),
                egui::StrokeKind::Inside,
            );
        }
        // The velocity lane: a bar per note, as tall as it's loud.
        painter.rect_filled(lane, 2.0, Color32::from_gray(20));
        painter.text(
            pos2(keys_rect.right() - 3.0, lane.center().y),
            egui::Align2::RIGHT_CENTER,
            "Vel",
            egui::FontId::proportional(10.0),
            visuals.weak_text_color(),
        );
        for n in shown.notes() {
            let x = x_at(n.start);
            if x < lane.left() - 1.0 || x > lane.right() + 1.0 {
                continue;
            }
            let top = lane.bottom() - 2.0 - (lane.height() - 4.0) * n.velocity;
            let selected = self.selected.contains(n);
            let colour = if selected {
                Color32::WHITE
            } else {
                NOTE.gamma_multiply(0.45 + 0.55 * n.velocity)
            };
            painter.vline(x + 1.0, top..=lane.bottom() - 2.0, Stroke::new(2.0, colour));
            painter.circle_filled(pos2(x + 1.0, top), 2.5, colour);
        }
        out
    }

    /// Put `new` notes in place of the `group` in the working copy, and select them.
    fn apply(&mut self, group: &[(usize, ClipNote)], new: Vec<ClipNote>) {
        let Some(working) = self.working.as_mut() else {
            return;
        };
        for (&(i, _), n) in group.iter().zip(&new) {
            if let Some(slot) = working.notes_mut().get_mut(i) {
                *slot = *n;
            }
        }
        self.selected = new;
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

    #[test]
    fn groups_move_together_and_keep_their_shape_at_the_edges() {
        let chord = [n(0.5, 1.0, 60), n(0.5, 1.0, 64), n(1.5, 1.0, 67)];
        let m = move_group(&chord, 1.0, 2, 4.0);
        assert_eq!(
            m.iter().map(|x| (x.start, x.note)).collect::<Vec<_>>(),
            [(1.5, 62), (1.5, 66), (2.5, 69)]
        );
        // Dragged too far left/down: stops when the first note hits the edge.
        let m = move_group(&chord, -3.0, -100, 4.0);
        assert_eq!(
            m.iter().map(|x| (x.start, x.note)).collect::<Vec<_>>(),
            [(0.0, 0), (0.0, 4), (1.0, 7)]
        );
        // Too far up: the top note stops at 127.
        let m = move_group(&chord, 0.0, 100, 4.0);
        assert_eq!(m[2].note, 127);
        assert_eq!(m[0].note, 120);
    }

    #[test]
    fn group_resize_changes_every_note_by_the_same_amount() {
        let notes = [n(0.0, 1.0, 60), n(3.0, 0.5, 62)];
        let r = resize_group(&notes, 0.75, 4.0);
        assert_eq!(
            (r[0].length, r[1].length),
            (1.75, 1.0),
            "the second is cut at the loop end"
        );
        let r = resize_group(&notes, -0.75, 4.0);
        assert_eq!((r[0].length, r[1].length), (0.25, MIN_NOTE));
    }

    #[test]
    fn box_selects_notes_it_touches() {
        let notes = [n(0.0, 1.0, 60), n(1.0, 1.0, 64), n(3.0, 1.0, 60)];
        assert_eq!(in_box(&notes, 0.5, 1.5, 59, 65), vec![0, 1]);
        assert_eq!(
            in_box(&notes, 1.5, 0.5, 65, 59),
            vec![0, 1],
            "dragged backwards"
        );
        assert_eq!(in_box(&notes, 2.0, 4.0, 60, 60), vec![2]);
        assert!(in_box(&notes, 2.0, 2.9, 0, 127).is_empty());
    }

    #[test]
    fn groups_are_found_by_value_even_with_duplicates() {
        let notes = [n(0.0, 1.0, 60), n(0.0, 1.0, 60), n(1.0, 1.0, 62)];
        let g = group_of(&notes, &[n(0.0, 1.0, 60), n(0.0, 1.0, 60)]);
        assert_eq!(g.iter().map(|x| x.0).collect::<Vec<_>>(), [0, 1]);
    }
}
