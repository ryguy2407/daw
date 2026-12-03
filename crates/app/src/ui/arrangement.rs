//! The Arrangement View: each track's timeline, left to right, with a ruler of bars
//! on top. Clips are copies placed at song positions; drag them to move, drag their
//! edges to trim (left) or to loop/shorten (right). Right-click a lane to add clips.
//!
//! Every edit builds a new timeline and goes through [`DawApp::edit_lanes`] (undoable),
//! which also sends it to the engine. While a drag is under way only a preview is
//! drawn; the edit happens on release.

use std::sync::atomic::Ordering;

use eframe::egui::{self, Color32, CursorIcon, Rect, Sense, Stroke, pos2, vec2};
use engine::{Clip, Command, MidiClip, Placement};

use super::DawApp;
use super::session::{AUDIO_CLIP, CLIP, PLAYING};
use crate::track::SCENES;

/// Width of the track names on the left.
const HEADER_W: f32 = 110.0;
const RULER_H: f32 = 28.0;
/// The strip along the top of the ruler where the loop is drawn and dragged.
const LOOP_H: f32 = 9.0;
const LOOP_ON: Color32 = Color32::from_rgb(220, 140, 40);
const LANE_H: f32 = 44.0;
/// How close to a clip's edge (pixels) grabs the edge instead of the clip.
const EDGE_PX: f32 = 6.0;
const MIN_PX_PER_BEAT: f64 = 1.5;
const MAX_PX_PER_BEAT: f64 = 120.0;
/// Shortest clip on the timeline (beats).
const MIN_LENGTH: f64 = 1.0 / 16.0;
/// Clip being moved to a track that can't play it (MIDI onto an audio track).
const WRONG_TRACK: Color32 = Color32::from_rgb(120, 60, 60);

#[derive(Debug, Clone, Copy, PartialEq)]
enum Part {
    /// The left edge: trim the start.
    Start,
    Body,
    /// The right edge: shorten, or lengthen (the clip loops).
    End,
}

/// What a drag in the loop strip changes.
#[derive(Debug, Clone, Copy, PartialEq)]
enum LoopDrag {
    Start,
    End,
    /// The whole loop, grabbed at this song position (with the loop as it was).
    Move(f64, f64, f64),
    /// A new loop from here.
    New(f64),
}

/// Recording the session onto the timeline: what each track plays becomes clips.
#[derive(Default)]
struct Recording {
    /// Engine track slot → (scene, song position it started, beats into the clip).
    open: Vec<(usize, usize, f64, f64)>,
    /// Finished: (engine track slot, the clip on the timeline).
    done: Vec<(usize, Placement)>,
    /// The transport has been seen playing (so a stop means "finished").
    started: bool,
}

/// A clip being dragged.
struct Drag {
    part: Part,
    /// Index into `tracks` and into that track's timeline.
    track: usize,
    index: usize,
    /// Song position where the pointer grabbed it.
    grab: f64,
    orig: Placement,
    /// Where it would go now: (track, placement).
    to: (usize, Placement),
}

pub struct ArrangementView {
    /// Showing the Arrangement View (else the Session View).
    pub shown: bool,
    /// Where Play starts (beats), set by clicking the ruler or a lane.
    pub marker: f64,
    px_per_beat: f64,
    /// Song position at the left edge.
    view_start: f64,
    /// The selected clip: (engine track slot, index in its timeline).
    pub selected: Option<(usize, usize)>,
    drag: Option<Drag>,
    /// Dragging the start marker along the ruler.
    marker_drag: bool,
    /// What was right-clicked: (index into tracks, song position, clip under it).
    menu: Option<(usize, f64, Option<usize>)>,
    /// The loop (beats) and whether it's on.
    pub loop_start: f64,
    pub loop_end: f64,
    pub loop_on: bool,
    loop_drag: Option<LoopDrag>,
    /// Recording the session performance onto the timeline.
    recording: Option<Recording>,
    /// The timeline was clicked last (not the piano roll): Delete and Ctrl+D act on
    /// the selected clip.
    focused: bool,
}

impl Default for ArrangementView {
    fn default() -> Self {
        Self {
            shown: false,
            marker: 0.0,
            px_per_beat: 8.0,
            view_start: 0.0,
            selected: None,
            drag: None,
            marker_drag: false,
            menu: None,
            loop_start: 0.0,
            loop_end: 16.0,
            loop_on: false,
            loop_drag: None,
            recording: None,
            focused: false,
        }
    }
}

impl ArrangementView {
    /// Back to the start, nothing selected (for a new set). Stays the view it was.
    pub fn reset(&mut self) {
        *self = Self {
            shown: self.shown,
            ..Self::default()
        };
    }

    pub fn save_to(&self, p: &mut project::Project) {
        p.loop_start = self.loop_start;
        p.loop_end = self.loop_end;
        p.loop_on = self.loop_on;
    }

    pub fn load_from(&mut self, p: &project::Project) {
        if p.loop_start.is_finite() && p.loop_end.is_finite() && p.loop_end > p.loop_start {
            self.loop_start = p.loop_start.max(0.0);
            self.loop_end = p.loop_end;
        }
        self.loop_on = p.loop_on;
    }
}

/// `p` with its start moved to `start` and its end left where it was: the clip plays
/// from a later (or earlier) point in itself.
pub fn trim_start(p: &Placement, start: f64) -> Placement {
    let shift = start - p.start;
    let len = p.clip.length().max(MIN_LENGTH);
    Placement {
        start,
        length: p.length - shift,
        offset: (p.offset + shift).rem_euclid(len),
        clip: p.clip.clone(),
    }
}

/// A timeline with `[from, to)` cleared: clips there are removed, cut short, trimmed
/// or split in two.
pub fn clear_range(lane: &[Placement], from: f64, to: f64) -> Vec<Placement> {
    let mut out = Vec::new();
    for q in lane {
        if q.end() <= from || q.start >= to {
            out.push(q.clone());
            continue;
        }
        if q.start < from {
            out.push(Placement {
                length: from - q.start,
                ..q.clone()
            });
        }
        if q.end() > to {
            out.push(trim_start(q, to));
        }
    }
    out.retain(|p| p.length >= MIN_LENGTH * 0.5);
    out
}

/// A timeline with `p` put in (clearing the space it covers, like Ableton). Returns the
/// new timeline, sorted, and where `p` is in it.
pub fn place(lane: &[Placement], p: Placement) -> (Vec<Placement>, usize) {
    let mut out = clear_range(lane, p.start, p.end());
    let at = out.partition_point(|q| q.start < p.start);
    out.insert(at, p);
    (out, at)
}

/// Snap spacing (beats) for a zoom level: the finest of 1/4 beat, 1 beat, 1 bar,
/// 4 bars that's at least 10 pixels wide.
pub fn grid_for(px_per_beat: f64, beats_per_bar: u32) -> f64 {
    let bar = beats_per_bar.max(1) as f64;
    [0.25, 1.0, bar, 4.0 * bar]
        .into_iter()
        .find(|g| g * px_per_beat >= 10.0)
        .unwrap_or(4.0 * bar)
}

/// Round to the grid (None = no snapping).
fn snap(beat: f64, grid: Option<f64>) -> f64 {
    match grid {
        Some(g) => (beat / g).round() * g,
        None => beat,
    }
}

/// Where a song position falls on a timeline: (index, which part), using `edge`
/// beats as the edge grab zone (at most a third of the clip).
fn hit(lane: &[Placement], beat: f64, edge: f64) -> Option<(usize, Part)> {
    // Later clips are drawn on top: check them first.
    let i = lane
        .iter()
        .rposition(|p| beat >= p.start && beat < p.end())?;
    let p = &lane[i];
    let edge = edge.min(p.length / 3.0);
    Some(if beat < p.start + edge {
        (i, Part::Start)
    } else if beat >= p.end() - edge {
        (i, Part::End)
    } else {
        (i, Part::Body)
    })
}

/// Can a track play this clip? (Audio clips need an audio track and MIDI clips an
/// instrument.)
fn fits(audio_track: bool, clip: &Clip) -> bool {
    audio_track == clip.as_audio().is_some()
}

impl DawApp {
    /// Where the song ends: the end of the last clip on any timeline.
    fn song_end(&self) -> f64 {
        self.tracks
            .iter()
            .flat_map(|t| &t.arrangement)
            .map(Placement::end)
            .fold(0.0, f64::max)
    }

    /// The arrangement's length in whole bars (for the Export row).
    pub(super) fn arrangement_bars(&self) -> u32 {
        let per_bar = self.transport.beats_per_bar().max(1) as f64;
        (self.song_end() / per_bar).ceil() as u32
    }

    /// Put each track's clip from `scene` on the timeline after everything else, all
    /// lasting as long as the scene's longest clip (shorter ones loop).
    fn append_scene(&mut self, scene: usize) {
        let per_bar = self.transport.beats_per_bar().max(1) as f64;
        let start = (self.song_end() / per_bar).ceil() * per_bar;
        let longest = self
            .tracks
            .iter()
            .filter_map(|t| t.clips[scene].as_ref())
            .filter(|c| !c.is_open())
            .map(Clip::length)
            .fold(0.0, f64::max);
        if longest <= 0.0 {
            return;
        }
        let length = (longest / per_bar).ceil() * per_bar;
        let mut lanes = Vec::new();
        for (i, t) in self.tracks.iter().enumerate() {
            if let Some(clip) = t.clips[scene].as_ref().filter(|c| !c.is_open()) {
                let p = Placement {
                    length,
                    ..Placement::new(start, clip.clone())
                };
                lanes.push((i, place(&t.arrangement, p).0));
            }
        }
        self.edit_lanes(lanes);
        self.arrangement.selected = None;
    }

    /// Put a copy of `clip` on track `i`'s timeline at `start`, and select it.
    fn insert_clip(&mut self, i: usize, start: f64, clip: Clip) {
        let (lane, at) = place(&self.tracks[i].arrangement, Placement::new(start, clip));
        self.edit_lanes(vec![(i, lane)]);
        self.arrangement.selected = Some((self.tracks[i].slot, at));
        self.detail = super::Detail::Clip;
    }

    /// The selected clip: (index into tracks, index in its timeline).
    fn selected_placement(&self) -> Option<(usize, usize)> {
        let (slot, index) = self.arrangement.selected?;
        let i = self.tracks.iter().position(|t| t.slot == slot)?;
        (index < self.tracks[i].arrangement.len()).then_some((i, index))
    }

    fn delete_placement(&mut self, i: usize, index: usize) {
        let mut lane = self.tracks[i].arrangement.clone();
        lane.remove(index);
        self.edit_lanes(vec![(i, lane)]);
        self.arrangement.selected = None;
    }

    /// A copy right after the original, selected.
    fn duplicate_placement(&mut self, i: usize, index: usize) {
        let p = self.tracks[i].arrangement[index].clone();
        let copy = Placement {
            start: p.end(),
            ..p
        };
        let (lane, at) = place(&self.tracks[i].arrangement, copy);
        self.edit_lanes(vec![(i, lane)]);
        self.arrangement.selected = Some((self.tracks[i].slot, at));
    }

    /// Tell the engine about the loop.
    pub(super) fn send_loop(&self) {
        let a = &self.arrangement;
        self.shared.send(Command::SetLoop(
            a.loop_on.then_some((a.loop_start, a.loop_end)),
        ));
    }

    /// Turn recording onto the timeline on or off.
    fn toggle_arrangement_record(&mut self) {
        if self.arrangement.recording.is_some() {
            self.finish_arrangement_record();
            return;
        }
        let playing = self.shared.playing.load(Ordering::Relaxed);
        let mut rec = Recording::default();
        if playing {
            // Clips already playing are recorded from here on.
            let beat = self.shared.beat.get();
            for t in &self.tracks {
                let state = engine::ClipState::unpack(
                    self.shared.clip_states[t.slot].load(Ordering::Relaxed),
                );
                if let Some(scene) = state.playing {
                    let into = self.shared.clip_positions[t.slot].get();
                    rec.open.push((t.slot, scene, beat, into));
                }
            }
        } else {
            self.shared.send(Command::PlayFrom(self.arrangement.marker));
        }
        self.arrangement.recording = Some(rec);
        // No looping while recording (it would jump back over what's being written).
        self.shared.send(Command::SetLoop(None));
    }

    /// Close a track's open clip at `end`, adding it to what's been recorded.
    fn close_recorded(&mut self, slot: usize, end: f64) {
        let Some(rec) = self.arrangement.recording.as_mut() else {
            return;
        };
        let Some(at) = rec.open.iter().position(|o| o.0 == slot) else {
            return;
        };
        let (_, scene, start, offset) = rec.open.remove(at);
        let clip = self
            .tracks
            .iter()
            .find(|t| t.slot == slot)
            .and_then(|t| t.clips.get(scene).cloned().flatten())
            .filter(|c| !c.is_open());
        if let Some(clip) = clip
            && end - start >= MIN_LENGTH
        {
            let len = clip.length().max(MIN_LENGTH);
            rec.done.push((
                slot,
                Placement {
                    start,
                    length: end - start,
                    offset: offset.rem_euclid(len),
                    clip,
                },
            ));
        }
    }

    /// Stop recording: write everything recorded onto the timelines (one undo step).
    fn finish_arrangement_record(&mut self) {
        let beat = self.shared.beat.get();
        let open: Vec<usize> = self
            .arrangement
            .recording
            .as_ref()
            .map_or_else(Vec::new, |r| r.open.iter().map(|o| o.0).collect());
        for slot in open {
            self.close_recorded(slot, beat);
        }
        let Some(rec) = self.arrangement.recording.take() else {
            return;
        };
        let mut lanes: Vec<(usize, Vec<Placement>)> = Vec::new();
        for (slot, p) in rec.done {
            let Some(i) = self.tracks.iter().position(|t| t.slot == slot) else {
                continue;
            };
            let at = match lanes.iter().position(|(j, _)| *j == i) {
                Some(at) => at,
                None => {
                    lanes.push((i, self.tracks[i].arrangement.clone()));
                    lanes.len() - 1
                }
            };
            lanes[at].1 = place(&lanes[at].1, p).0;
        }
        self.edit_lanes(lanes);
        self.send_loop();
    }

    /// Every frame: take the engine's reports of clips starting and stopping, and if
    /// recording onto the timeline, turn them into clips.
    pub(super) fn poll_launches(&mut self) {
        while let Some(l) = self.shared.launches.pop() {
            if self.arrangement.recording.is_none() {
                continue;
            }
            let slot = l.track;
            self.close_recorded(slot, l.beat);
            if let (Some(scene), Some(rec)) = (l.slot, self.arrangement.recording.as_mut()) {
                rec.open.push((slot, scene, l.beat, 0.0));
            }
        }
        // The transport stopped: recording's over.
        let playing = self.shared.playing.load(Ordering::Relaxed);
        if let Some(rec) = self.arrangement.recording.as_mut() {
            if playing {
                rec.started = true;
            } else if rec.started {
                self.finish_arrangement_record();
            }
        }
    }

    /// Loop the selected clip (Ctrl+L).
    fn loop_selection(&mut self) {
        if let Some((i, index)) = self.selected_placement() {
            let p = &self.tracks[i].arrangement[index];
            self.arrangement.loop_start = p.start;
            self.arrangement.loop_end = p.end();
            self.arrangement.loop_on = true;
            self.send_loop();
        }
    }

    /// Set where Play starts (and jump there if playing).
    fn set_marker(&mut self, beat: f64, jump: bool) {
        self.arrangement.marker = beat.max(0.0);
        self.transport.start = self.arrangement.marker;
        if jump && self.shared.playing.load(Ordering::Relaxed) {
            self.shared.send(Command::PlayFrom(self.arrangement.marker));
        }
    }

    /// The whole Arrangement View: toolbar, ruler and a lane per track.
    pub(super) fn arrangement_view(&mut self, ui: &mut egui::Ui) {
        self.arrangement_toolbar(ui);
        ui.add_space(4.0);
        self.timeline(ui);
    }

    fn arrangement_toolbar(&mut self, ui: &mut egui::Ui) {
        let away = self
            .tracks
            .iter()
            .any(|t| !self.shared.following[t.slot].load(Ordering::Relaxed));
        ui.horizontal_wrapped(|ui| {
            let back = egui::Button::new("▶ Back to Arrangement").fill(if away {
                Color32::from_rgb(200, 120, 30)
            } else {
                ui.visuals().widgets.inactive.weak_bg_fill
            });
            if ui
                .add(back)
                .on_hover_text(
                    "Launching a session clip takes its track off the timeline \
                     (it shows grey). This puts every track back on it.",
                )
                .clicked()
            {
                self.shared.send(Command::BackToArrangement);
            }
            ui.separator();
            let recording = self.arrangement.recording.is_some();
            let flash = (ui.input(|i| i.time) * 4.0) as i64 % 2 == 0;
            let rec = egui::Button::new(egui::RichText::new("● Record to Arrangement").color(
                if recording && flash {
                    Color32::from_rgb(230, 60, 60)
                } else {
                    ui.visuals().text_color()
                },
            ));
            if ui
                .add(rec)
                .on_hover_text(
                    "Play your scenes and clips in the Session View (or here) and they're \
                     written onto the timeline as they play. Click again or Stop to finish. \
                     Then click Back to Arrangement to hear the result.",
                )
                .clicked()
            {
                self.toggle_arrangement_record();
            }
            if recording {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(125));
            }
            let lp = egui::Button::selectable(self.arrangement.loop_on, "⟲ Loop");
            if ui
                .add(lp)
                .on_hover_text(
                    "Play the stretch marked along the top of the ruler over and over. \
                     Drag there to mark it (or Ctrl+L: loop the selected clip).",
                )
                .clicked()
            {
                self.arrangement.loop_on = !self.arrangement.loop_on;
                self.send_loop();
            }
            ui.separator();
            ui.label("Add scene at the end:");
            for scene in 0..SCENES {
                if self.tracks.iter().any(|t| t.clips[scene].is_some())
                    && ui
                        .small_button(format!("{}", scene + 1))
                        .on_hover_text("Copy this scene's clips onto the end of the song")
                        .clicked()
                {
                    self.append_scene(scene);
                }
            }
            ui.separator();
            if ui.small_button("−").on_hover_text("Zoom out").clicked() {
                self.arrangement.px_per_beat =
                    (self.arrangement.px_per_beat / 1.5).max(MIN_PX_PER_BEAT);
            }
            if ui.small_button("+").on_hover_text("Zoom in").clicked() {
                self.arrangement.px_per_beat =
                    (self.arrangement.px_per_beat * 1.5).min(MAX_PX_PER_BEAT);
            }
            self.undo_buttons(ui);
        });
        ui.weak(
            "Right-click a lane to add clips · drag clips to move, their edges to trim or \
             loop · Alt: no snap · Ctrl+D duplicate · Del delete · Ctrl+L loop it · Ctrl+wheel \
             zoom · Shift+wheel scroll · click the ruler to set where Play starts, drag along \
             its top to mark a loop",
        );
    }

    /// Ruler and lanes, with all the mouse handling.
    fn timeline(&mut self, ui: &mut egui::Ui) {
        let per_bar = self.transport.beats_per_bar().max(1);
        let bar = per_bar as f64;
        let width = ui.available_width().max(HEADER_W + 200.0);
        let height = RULER_H + self.tracks.len() as f32 * LANE_H;
        let (outer, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let ruler = Rect::from_min_max(
            pos2(outer.left() + HEADER_W, outer.top()),
            pos2(outer.right(), outer.top() + RULER_H),
        );
        let lanes = Rect::from_min_max(pos2(ruler.left(), ruler.bottom()), outer.max);
        let headers = Rect::from_min_max(
            pos2(outer.left(), lanes.top()),
            pos2(lanes.left(), outer.bottom()),
        );
        let ruler_resp = ui.interact(
            ruler,
            egui::Id::unique("arr ruler"),
            Sense::click_and_drag(),
        );
        let lanes_resp = ui.interact(
            lanes,
            egui::Id::unique("arr lanes"),
            Sense::click_and_drag(),
        );
        let headers_resp = ui.interact(headers, egui::Id::unique("arr headers"), Sense::click());

        // Zoom (Ctrl+wheel, around the pointer) and scroll (Shift+wheel or sideways).
        let view = &mut self.arrangement;
        if ruler_resp.hovered() || lanes_resp.hovered() {
            let (scroll, mods, pointer) =
                ui.input(|i| (i.smooth_scroll_delta, i.modifiers, i.pointer.hover_pos()));
            if scroll != egui::Vec2::ZERO && (mods.command || mods.shift || scroll.x != 0.0) {
                if mods.command {
                    let anchor = pointer.map_or(view.view_start, |p| {
                        view.view_start + (p.x - lanes.left()) as f64 / view.px_per_beat
                    });
                    let zoom = (view.px_per_beat * (scroll.y as f64 * 0.004).exp())
                        .clamp(MIN_PX_PER_BEAT, MAX_PX_PER_BEAT);
                    view.view_start = anchor - (anchor - view.view_start) * view.px_per_beat / zoom;
                    view.px_per_beat = zoom;
                } else {
                    let dx = if scroll.x != 0.0 { scroll.x } else { scroll.y };
                    view.view_start -= dx as f64 / view.px_per_beat;
                }
                view.view_start = view.view_start.max(0.0);
                ui.input_mut(|i| i.smooth_scroll_delta = egui::Vec2::ZERO);
            }
        }
        let (view_start, ppb) = (view.view_start, view.px_per_beat);
        let beat_at = |x: f32| view_start + (x - lanes.left()) as f64 / ppb;
        let x_at = |beat: f64| lanes.left() + ((beat - view_start) * ppb) as f32;
        let track_at = |y: f32| ((y - lanes.top()) / LANE_H).floor() as usize;
        let mods = ui.input(|i| i.modifiers);
        let grid_step = grid_for(ppb, per_bar);
        let grid = (!mods.alt).then_some(grid_step);
        let edge = EDGE_PX as f64 / ppb;
        let primary_pressed = ui.input(|i| i.pointer.primary_pressed());
        let primary_down = ui.input(|i| i.pointer.primary_down());

        // Which was clicked last, the timeline or something else (the piano roll)?
        if primary_pressed {
            let here = ruler_resp.is_pointer_button_down_on()
                || lanes_resp.is_pointer_button_down_on()
                || headers_resp.is_pointer_button_down_on();
            self.arrangement.focused = here;
            if here {
                self.roll.clear_selection();
            }
        }

        // Ruler: press or drag to move the start marker; along its top, the loop.
        let in_loop_strip = |y: f32| y < ruler.top() + LOOP_H + 2.0;
        if primary_pressed
            && ruler_resp.is_pointer_button_down_on()
            && let Some(p) = ruler_resp.interact_pointer_pos()
        {
            if in_loop_strip(p.y) {
                let a = &self.arrangement;
                let beat = beat_at(p.x);
                let (xs, xe) = (x_at(a.loop_start), x_at(a.loop_end));
                self.arrangement.loop_drag = Some(if (p.x - xs).abs() <= EDGE_PX {
                    LoopDrag::Start
                } else if (p.x - xe).abs() <= EDGE_PX {
                    LoopDrag::End
                } else if p.x > xs && p.x < xe {
                    LoopDrag::Move(beat, a.loop_start, a.loop_end)
                } else {
                    LoopDrag::New(snap(beat, grid).max(0.0))
                });
            } else {
                self.arrangement.marker_drag = true;
            }
        }
        if let Some(drag) = self.arrangement.loop_drag {
            let min = grid.unwrap_or(MIN_LENGTH);
            if let Some(p) = ruler_resp.interact_pointer_pos() {
                let beat = snap(beat_at(p.x), grid).max(0.0);
                let a = &mut self.arrangement;
                match drag {
                    LoopDrag::Start => a.loop_start = beat.min(a.loop_end - min),
                    LoopDrag::End => a.loop_end = beat.max(a.loop_start + min),
                    LoopDrag::Move(grab, s, e) => {
                        let delta = snap(s + beat_at(p.x) - grab, grid).max(0.0) - s;
                        (a.loop_start, a.loop_end) = (s + delta, e + delta);
                    }
                    LoopDrag::New(from) => {
                        if (beat - from).abs() >= min {
                            (a.loop_start, a.loop_end) = (from.min(beat), from.max(beat));
                            a.loop_on = true;
                        }
                    }
                }
            }
            if !primary_down {
                self.arrangement.loop_drag = None;
                self.send_loop();
            }
        }
        if self.arrangement.marker_drag {
            if let Some(p) = ruler_resp.interact_pointer_pos() {
                let beat = snap(beat_at(p.x), grid);
                self.set_marker(beat, false);
            }
            if !primary_down {
                self.arrangement.marker_drag = false;
                let marker = self.arrangement.marker;
                self.set_marker(marker, true);
            }
        }

        // Track names: click to select.
        if headers_resp.clicked()
            && let Some(p) = headers_resp.interact_pointer_pos()
        {
            let i = track_at(p.y);
            if i < self.tracks.len() {
                self.select_track(i);
                self.editing_return = None;
                self.detail = super::Detail::Device;
            }
        }

        // Press in a lane: grab a clip (or its edge), or set the marker there.
        let pointer = lanes_resp.interact_pointer_pos().or(lanes_resp.hover_pos());
        if primary_pressed
            && lanes_resp.is_pointer_button_down_on()
            && let Some(p) = pointer
        {
            let (i, beat) = (track_at(p.y), beat_at(p.x));
            if i < self.tracks.len() {
                if i != self.current {
                    self.select_track(i);
                }
                self.editing_return = None;
                let slot = self.tracks[i].slot;
                match hit(&self.tracks[i].arrangement, beat, edge) {
                    Some((index, part)) => {
                        let orig = self.tracks[i].arrangement[index].clone();
                        self.arrangement.selected = Some((slot, index));
                        self.detail = super::Detail::Clip;
                        self.arrangement.drag = Some(Drag {
                            part,
                            track: i,
                            index,
                            grab: beat,
                            to: (i, orig.clone()),
                            orig,
                        });
                    }
                    None => {
                        self.arrangement.selected = None;
                        self.set_marker(snap(beat, grid), true);
                    }
                }
            }
        }

        // Dragging: work out where the clip would go.
        if let Some(drag) = self.arrangement.drag.as_mut()
            && let Some(p) = pointer
        {
            let beat = beat_at(p.x);
            let o = &drag.orig;
            let min = grid.unwrap_or(MIN_LENGTH).min(o.length);
            drag.to = match drag.part {
                Part::Body => {
                    let start = snap(o.start + beat - drag.grab, grid).max(0.0);
                    let over = track_at(p.y).min(self.tracks.len() - 1);
                    (over, Placement { start, ..o.clone() })
                }
                Part::End => {
                    let end = snap(o.end() + beat - drag.grab, grid).max(o.start + min);
                    (
                        drag.track,
                        Placement {
                            length: end - o.start,
                            ..o.clone()
                        },
                    )
                }
                Part::Start => {
                    let start = snap(o.start + beat - drag.grab, grid).clamp(0.0, o.end() - min);
                    (drag.track, trim_start(o, start))
                }
            };
        }

        // Release: make the edit.
        if self.arrangement.drag.is_some() && !primary_down {
            let drag = self.arrangement.drag.take().unwrap();
            let (to, p) = drag.to;
            let changed = to != drag.track
                || p.start != drag.orig.start
                || p.length != drag.orig.length
                || p.offset != drag.orig.offset;
            if changed && fits(self.tracks[to].audio, &p.clip) {
                let mut from_lane = self.tracks[drag.track].arrangement.clone();
                from_lane.remove(drag.index);
                let (lane, at) = if to == drag.track {
                    place(&from_lane, p)
                } else {
                    place(&self.tracks[to].arrangement, p)
                };
                let mut edits = vec![(to, lane)];
                if to != drag.track {
                    edits.push((drag.track, from_lane));
                    self.select_track(to);
                }
                self.edit_lanes(edits);
                self.arrangement.selected = Some((self.tracks[to].slot, at));
            }
        }

        // Right-click: remember what's under the pointer for the menu.
        if lanes_resp.secondary_clicked()
            && let Some(p) = pointer
        {
            let (i, beat) = (track_at(p.y), beat_at(p.x));
            if i < self.tracks.len() {
                let under = hit(&self.tracks[i].arrangement, beat, 0.0).map(|(index, _)| index);
                if let Some(index) = under {
                    self.arrangement.selected = Some((self.tracks[i].slot, index));
                }
                let start = match grid {
                    Some(g) => (beat / g).floor() * g,
                    None => beat,
                };
                self.arrangement.menu = Some((i, start.max(0.0), under));
            }
        }
        lanes_resp.context_menu(|ui| self.lane_menu(ui));

        // Keys: Delete, Ctrl+D, Esc.
        let typing = ui.ctx().memory(|m| m.focused().is_some());
        if !typing && self.arrangement.drag.is_none() && self.arrangement.focused {
            let (del, dup, esc, lp) = ui.input_mut(|i| {
                (
                    i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace),
                    i.consume_key(egui::Modifiers::COMMAND, egui::Key::D),
                    i.key_pressed(egui::Key::Escape),
                    i.consume_key(egui::Modifiers::COMMAND, egui::Key::L),
                )
            });
            if lp {
                self.loop_selection();
            }
            if let Some((i, index)) = self.selected_placement() {
                if del {
                    self.delete_placement(i, index);
                } else if dup {
                    self.duplicate_placement(i, index);
                }
            }
            if esc {
                self.arrangement.selected = None;
            }
        }

        // Cursor: arrows over edges, a hand over clips.
        if self.arrangement.drag.is_none()
            && let Some(p) = lanes_resp.hover_pos()
        {
            let i = track_at(p.y);
            if let Some((_, part)) = self
                .tracks
                .get(i)
                .and_then(|t| hit(&t.arrangement, beat_at(p.x), edge))
            {
                ui.ctx().set_cursor_icon(match part {
                    Part::Body => CursorIcon::Grab,
                    _ => CursorIcon::ResizeHorizontal,
                });
            }
        } else if self.arrangement.drag.is_some() {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        }

        // ---- Drawing ----
        let painter = ui.painter_at(outer);
        let visuals = ui.visuals().clone();
        let weak = visuals.widgets.noninteractive.bg_stroke.color;
        let text = visuals.text_color();
        painter.rect_filled(ruler, 0.0, visuals.faint_bg_color);
        painter.rect_filled(lanes, 0.0, visuals.extreme_bg_color);
        // Grid lines and bar numbers.
        let last = beat_at(lanes.right());
        let label_every = if bar * ppb >= 28.0 {
            1
        } else if 4.0 * bar * ppb >= 28.0 {
            4
        } else {
            16
        };
        let mut b = (view_start / grid_step).floor() * grid_step;
        while b <= last {
            let x = x_at(b);
            let is_bar = (b / bar).fract().abs() < 1e-9;
            let colour = if is_bar {
                weak
            } else {
                weak.gamma_multiply(0.4)
            };
            if x >= lanes.left() {
                painter.vline(x, lanes.y_range(), Stroke::new(1.0, colour));
                let bar_no = (b / bar).round() as i64;
                if is_bar && bar_no % label_every == 0 {
                    painter.vline(
                        x,
                        ruler.bottom() - 6.0..=ruler.bottom(),
                        Stroke::new(1.0, text),
                    );
                    painter.text(
                        pos2(x + 3.0, ruler.top() + LOOP_H + 2.0),
                        egui::Align2::LEFT_TOP,
                        format!("{}", bar_no + 1),
                        egui::FontId::proportional(11.0),
                        text,
                    );
                }
            }
            b += grid_step;
        }
        // Lanes: header, separator, clips.
        let lane_painter = ui.painter_at(lanes);
        for (i, t) in self.tracks.iter().enumerate() {
            let top = lanes.top() + i as f32 * LANE_H;
            let row =
                Rect::from_min_max(pos2(lanes.left(), top), pos2(lanes.right(), top + LANE_H));
            let following = self.shared.following[t.slot].load(Ordering::Relaxed);
            let head = Rect::from_min_max(
                pos2(outer.left(), top),
                pos2(lanes.left() - 2.0, top + LANE_H),
            );
            let fill = if i == self.current {
                visuals.selection.bg_fill.gamma_multiply(0.35)
            } else {
                visuals.faint_bg_color
            };
            painter.rect_filled(head.shrink(1.0), 2.0, fill);
            painter.text(
                head.left_top() + vec2(6.0, 5.0),
                egui::Align2::LEFT_TOP,
                t.name(),
                egui::FontId::proportional(13.0),
                text,
            );
            if !following {
                painter.text(
                    head.left_top() + vec2(6.0, 24.0),
                    egui::Align2::LEFT_TOP,
                    "▶ session clip",
                    egui::FontId::proportional(10.0),
                    Color32::from_rgb(200, 120, 30),
                );
            }
            lane_painter.hline(lanes.x_range(), row.bottom(), Stroke::new(1.0, weak));
            for (index, p) in t.arrangement.iter().enumerate() {
                let dragged = self
                    .arrangement
                    .drag
                    .as_ref()
                    .is_some_and(|d| d.track == i && d.index == index);
                if dragged {
                    continue;
                }
                let selected = self.arrangement.selected == Some((t.slot, index));
                draw_placement(&lane_painter, row, p, &x_at, selected, following, None);
            }
        }
        // What's being recorded (shown as it grows).
        if let Some(rec) = &self.arrangement.recording {
            let now = self.shared.beat.get();
            let open = rec.open.iter().filter_map(|&(slot, scene, start, offset)| {
                let t = self.tracks.iter().find(|t| t.slot == slot)?;
                let clip = t.clips.get(scene)?.clone()?;
                Some((
                    slot,
                    Placement {
                        start,
                        length: (now - start).max(MIN_LENGTH),
                        offset,
                        clip,
                    },
                ))
            });
            for (slot, p) in rec.done.iter().cloned().chain(open) {
                if let Some(i) = self.tracks.iter().position(|t| t.slot == slot) {
                    let top = lanes.top() + i as f32 * LANE_H;
                    let row = Rect::from_min_max(
                        pos2(lanes.left(), top),
                        pos2(lanes.right(), top + LANE_H),
                    );
                    draw_placement(
                        &lane_painter,
                        row,
                        &p,
                        &x_at,
                        false,
                        true,
                        Some(Color32::from_rgb(150, 55, 55)),
                    );
                }
            }
        }
        // The clip being dragged, where it would land.
        if let Some(drag) = &self.arrangement.drag {
            let (to, p) = &drag.to;
            let top = lanes.top() + *to as f32 * LANE_H;
            let row =
                Rect::from_min_max(pos2(lanes.left(), top), pos2(lanes.right(), top + LANE_H));
            let wrong = (!fits(self.tracks[*to].audio, &p.clip)).then_some(WRONG_TRACK);
            draw_placement(&lane_painter, row, p, &x_at, true, true, wrong);
        }
        // The loop: a bar along the top of the ruler, and a tint over the lanes.
        {
            let a = &self.arrangement;
            let (xs, xe) = (x_at(a.loop_start).max(ruler.left()), x_at(a.loop_end));
            if xe > ruler.left() {
                let strip =
                    Rect::from_min_max(pos2(xs, ruler.top() + 1.0), pos2(xe, ruler.top() + LOOP_H));
                let colour = if a.loop_on {
                    LOOP_ON
                } else {
                    Color32::from_gray(90)
                };
                painter.rect_filled(strip, 2.0, colour);
                if a.loop_on {
                    let tint = Rect::from_x_y_ranges(xs..=xe, lanes.y_range());
                    lane_painter.rect_filled(
                        tint,
                        0.0,
                        Color32::from_rgba_unmultiplied(220, 140, 40, 18),
                    );
                }
            }
        }
        // Start marker and playhead.
        let mx = x_at(self.arrangement.marker);
        if mx >= ruler.left() {
            let tip = pos2(mx, ruler.bottom());
            painter.add(egui::Shape::convex_polygon(
                vec![tip, tip + vec2(-5.0, -8.0), tip + vec2(5.0, -8.0)],
                Color32::from_rgb(230, 200, 80),
                Stroke::NONE,
            ));
            lane_painter.vline(
                mx,
                lanes.y_range(),
                Stroke::new(1.0, Color32::from_rgba_unmultiplied(230, 200, 80, 90)),
            );
        }
        if self.shared.playing.load(Ordering::Relaxed) {
            let beat = self.shared.beat.get();
            let x = x_at(beat);
            if beat >= 0.0 && x >= lanes.left() {
                painter.vline(x, ruler.top()..=lanes.bottom(), Stroke::new(1.5, PLAYING));
            }
            ui.ctx().request_repaint();
        }
    }

    /// The right-click menu for a lane.
    fn lane_menu(&mut self, ui: &mut egui::Ui) {
        let Some((i, start, under)) = self.arrangement.menu else {
            ui.close();
            return;
        };
        if i >= self.tracks.len() {
            ui.close();
            return;
        }
        if let Some(index) = under.filter(|&x| x < self.tracks[i].arrangement.len()) {
            if ui.button("Duplicate   Ctrl+D").clicked() {
                self.duplicate_placement(i, index);
                ui.close();
            }
            if ui.button("Delete   Del").clicked() {
                self.delete_placement(i, index);
                ui.close();
            }
            return;
        }
        let per_bar = self.transport.beats_per_bar().max(1) as f64;
        let clips: Vec<(usize, Clip)> = self.tracks[i]
            .clips
            .iter()
            .enumerate()
            .filter_map(|(s, c)| Some((s, c.clone()?)))
            .filter(|(_, c)| !c.is_open())
            .collect();
        if clips.is_empty() && self.tracks[i].audio {
            ui.weak("This track has no clips yet: record or load one in the Session View");
        }
        for (scene, clip) in clips {
            if ui
                .button(format!("Insert “{}” (slot {})", clip.name(), scene + 1))
                .clicked()
            {
                self.insert_clip(i, start, clip);
                ui.close();
            }
        }
        if !self.tracks[i].audio && ui.button("Insert an empty MIDI clip (1 bar)").clicked() {
            let clip = MidiClip::new("Clip", per_bar, Vec::new()).into();
            self.insert_clip(i, start, clip);
            ui.close();
        }
    }

    /// Under the timeline: the selected clip, to edit. Its notes, name and loop length
    /// belong to this copy only (not the session clip it came from).
    pub(super) fn placement_editor(&mut self, ui: &mut egui::Ui) {
        let Some((i, index)) = self.selected_placement() else {
            ui.weak("Click a clip on the timeline to edit it here.");
            return;
        };
        let p = self.tracks[i].arrangement[index].clone();
        let slot = self.tracks[i].slot;
        let per_bar = self.transport.beats_per_bar().max(1);
        let bar = per_bar as f64;
        let bar_beat = |beat: f64| {
            let bars = (beat / bar).floor();
            format!(
                "{}.{}",
                bars as i64 + 1,
                ((beat - bars * bar) + 1.0).floor() as i64
            )
        };
        // A changed copy of this clip goes back in its place.
        let mut changed: Option<(Clip, bool)> = None;
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!("Timeline clip: track {}", slot + 1));
            let mut name = p.clip.name().to_string();
            if ui
                .add(egui::TextEdit::singleline(&mut name).desired_width(110.0))
                .on_hover_text("Clip name")
                .changed()
            {
                let mut c = p.clip.clone();
                c.set_name(name);
                changed = Some((c, true));
            }
            ui.label(format!(
                "at {} · {:.2} bars on the timeline",
                bar_beat(p.start),
                p.length / bar
            ));
            let mut loop_bars = (p.clip.length() / bar).max(0.25);
            if ui
                .add(
                    egui::DragValue::new(&mut loop_bars)
                        .range(0.25..=64.0)
                        .speed(0.05)
                        .max_decimals(2)
                        .prefix("Loop: ")
                        .suffix(" bars"),
                )
                .on_hover_text(
                    "Length of the clip's loop: if the timeline clip is longer, it repeats",
                )
                .changed()
            {
                let mut c = p.clip.clone();
                c.set_length(loop_bars * bar);
                changed = Some((c, true));
            }
            if ui.small_button("Duplicate").clicked() {
                self.duplicate_placement(i, index);
            }
            if ui.small_button("Delete").clicked() {
                self.delete_placement(i, index);
            }
            self.undo_buttons(ui);
        });
        if self.selected_placement() != Some((i, index)) {
            return; // deleted or duplicated just now
        }
        let beat = self.shared.beat.get();
        let playhead = (self.shared.playing.load(Ordering::Relaxed)
            && self.shared.following[slot].load(Ordering::Relaxed)
            && beat >= p.start
            && beat < p.end())
        .then(|| p.clip_pos(beat));
        match &p.clip {
            Clip::Midi(m) => {
                let key = (slot, SCENES + index);
                let out = self.roll.show(ui, key, m, per_bar, playhead);
                for (note, on) in out.audition {
                    self.shared.send(if on {
                        Command::NoteOn {
                            note,
                            velocity: 0.8,
                        }
                    } else {
                        Command::NoteOff { note }
                    });
                }
                if let Some(edited) = out.commit {
                    changed = Some((edited.into(), false));
                }
                ui.weak(
                    "Click: add a note · drag: move · drag the end: resize · double/right-click: \
                     remove · Shift-drag: box select · bars underneath: velocity · Alt: no snap",
                );
            }
            Clip::Audio(a) => super::session::wave_preview(ui, a, per_bar, playhead),
        }
        if let Some((clip, mergeable)) = changed {
            let mut lane = self.tracks[i].arrangement.clone();
            lane[index] = Placement { clip, ..p };
            self.edit_lanes_merging(vec![(i, lane)], mergeable);
            self.arrangement.selected = Some((slot, index));
        }
    }
}

/// One clip on the timeline: a coloured box with its name, its notes (MIDI) and lines
/// where it loops round.
fn draw_placement(
    painter: &egui::Painter,
    row: Rect,
    p: &Placement,
    x_at: &impl Fn(f64) -> f32,
    selected: bool,
    following: bool,
    fill: Option<Color32>,
) {
    let (x0, x1) = (x_at(p.start), x_at(p.end()));
    if x1 < row.left() || x0 > row.right() {
        return;
    }
    let rect = Rect::from_min_max(
        pos2(x0, row.top() + 2.0),
        pos2(x1.max(x0 + 2.0), row.bottom() - 2.0),
    );
    let base = fill.unwrap_or(if p.clip.as_audio().is_some() {
        AUDIO_CLIP
    } else {
        CLIP
    });
    let base = if following {
        base
    } else {
        // Its track is playing a session clip instead: grey it out.
        Color32::from_gray(70)
    };
    painter.rect_filled(rect, 2.0, base);
    if selected {
        painter.rect_stroke(
            rect,
            2.0,
            Stroke::new(1.5, Color32::WHITE),
            egui::StrokeKind::Inside,
        );
    }
    let clip_len = p.clip.length();
    let detail = painter.with_clip_rect(rect.intersect(row));
    // Loop boundaries.
    if clip_len > 0.0 {
        let origin = p.start - p.offset;
        let mut k = ((p.start - origin) / clip_len).floor() + 1.0;
        while origin + k * clip_len < p.end() - 1e-9 {
            let x = x_at(origin + k * clip_len);
            detail.vline(
                x,
                rect.y_range(),
                Stroke::new(1.0, Color32::from_black_alpha(120)),
            );
            k += 1.0;
        }
    }
    // Notes, under the name.
    if let Some(m) = p.clip.as_midi()
        && clip_len > 0.0
        && !m.notes().is_empty()
    {
        let notes = m.notes();
        let lo = notes.iter().map(|n| n.note).min().unwrap_or(60) as f32;
        let hi = notes.iter().map(|n| n.note).max().unwrap_or(60) as f32;
        let area = Rect::from_min_max(
            pos2(rect.left(), rect.top() + 15.0),
            rect.max - vec2(0.0, 2.0),
        );
        let row_h = (area.height() / (hi - lo + 1.0)).clamp(1.0, 4.0);
        let origin = p.start - p.offset;
        let first = ((p.start - origin) / clip_len).floor() as i64;
        let last = ((p.end() - origin) / clip_len).ceil() as i64;
        let visible = row.x_range();
        for k in first..last {
            let base = origin + k as f64 * clip_len;
            if x_at(base) > visible.max || x_at(base + clip_len) < visible.min {
                continue;
            }
            for n in notes {
                let (s, e) = ((base + n.start).max(p.start), (base + n.end()).min(p.end()));
                if e <= s {
                    continue;
                }
                let y = area.bottom() - (n.note as f32 - lo + 1.0) * row_h;
                let r = Rect::from_min_max(
                    pos2(x_at(s), y),
                    pos2(x_at(e).max(x_at(s) + 1.0), y + row_h),
                );
                detail.rect_filled(r, 0.0, Color32::from_white_alpha(150));
            }
        }
    }
    detail.text(
        rect.left_top() + vec2(4.0, 1.0),
        egui::Align2::LEFT_TOP,
        p.clip.name(),
        egui::FontId::proportional(11.0),
        Color32::WHITE,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(length: f64) -> Clip {
        MidiClip::new("c", length, Vec::new()).into()
    }

    fn at(start: f64, length: f64) -> Placement {
        Placement {
            length,
            ..Placement::new(start, clip(4.0))
        }
    }

    fn spans(lane: &[Placement]) -> Vec<(f64, f64, f64)> {
        lane.iter().map(|p| (p.start, p.length, p.offset)).collect()
    }

    #[test]
    fn trimming_the_start_keeps_the_end_and_moves_into_the_clip() {
        let p = trim_start(&at(4.0, 8.0), 5.0);
        assert_eq!((p.start, p.length, p.offset), (5.0, 7.0, 1.0));
        // Pulled earlier than the clip's start: it loops backwards (offset 3 of 4).
        let p = trim_start(&at(4.0, 8.0), 3.0);
        assert_eq!((p.start, p.length, p.offset), (3.0, 9.0, 3.0));
    }

    #[test]
    fn placing_a_clip_clears_its_space() {
        // Clips at 0-4, 4-8, 8-16. Put one over 2-10: the first is cut short, the
        // second removed, the third trimmed to start at 10 (2 beats into its clip).
        let lane = vec![at(0.0, 4.0), at(4.0, 4.0), at(8.0, 8.0)];
        let (out, index) = place(&lane, at(2.0, 8.0));
        assert_eq!(
            spans(&out),
            [(0.0, 2.0, 0.0), (2.0, 8.0, 0.0), (10.0, 6.0, 2.0)]
        );
        assert_eq!(index, 1);
        // Inside one long clip: it's split in two around the new one.
        let (out, index) = place(&[at(0.0, 16.0)], at(4.0, 4.0));
        assert_eq!(
            spans(&out),
            [(0.0, 4.0, 0.0), (4.0, 4.0, 0.0), (8.0, 8.0, 0.0)]
        );
        assert_eq!(index, 1);
    }

    #[test]
    fn grid_follows_the_zoom() {
        assert_eq!(grid_for(60.0, 4), 0.25);
        assert_eq!(grid_for(20.0, 4), 1.0);
        assert_eq!(grid_for(8.0, 4), 4.0);
        assert_eq!(grid_for(1.5, 4), 16.0);
        assert_eq!(snap(5.4, Some(4.0)), 4.0);
        assert_eq!(snap(5.4, None), 5.4);
    }

    #[test]
    fn hits_find_the_clip_and_its_edges() {
        let lane = vec![at(0.0, 4.0), at(8.0, 4.0)];
        assert_eq!(hit(&lane, 0.1, 0.5), Some((0, Part::Start)));
        assert_eq!(hit(&lane, 2.0, 0.5), Some((0, Part::Body)));
        assert_eq!(hit(&lane, 3.8, 0.5), Some((0, Part::End)));
        assert_eq!(hit(&lane, 6.0, 0.5), None);
        assert_eq!(hit(&lane, 9.0, 0.5), Some((1, Part::Body)));
        // A tiny clip: the edges take at most a third each.
        let lane = vec![at(0.0, 0.3)];
        assert_eq!(hit(&lane, 0.15, 1.0), Some((0, Part::Body)));
    }
}
