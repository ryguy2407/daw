//! Undo and redo for clip and timeline edits.
//!
//! Every change to a clip from the clip panel (notes, quantize, length, name, delete,
//! new) goes through [`DawApp::edit_clip`], which remembers the clip before and after;
//! every change to a track's Arrangement View timeline goes through
//! [`DawApp::edit_lane`]. Clips are cheap to copy here: an audio clip's samples are
//! shared (`Arc`), not copied. Recordings aren't undoable (stop and delete the clip
//! instead).

use std::time::{Duration, Instant};

use eframe::egui;
use engine::{Clip, Placement};

use super::DawApp;

/// Edits remembered.
const MAX_UNDO: usize = 100;
/// A dragged value (like Length) makes a change every frame: changes to the same
/// slot this close together count as one edit.
const MERGE_WITHIN: Duration = Duration::from_millis(600);

/// A timeline before and after: (engine track slot, before, after).
type LaneChange = (usize, Vec<Placement>, Vec<Placement>);

/// What changed: one clip slot (scene, before, after), or timelines (one edit can
/// change several, like moving a clip to another track).
#[derive(Clone)]
enum Change {
    Clip(usize, Option<Clip>, Option<Clip>),
    Lanes(Vec<LaneChange>),
}

impl Change {
    /// What it changed, for merging: the same slot, or the timeline.
    fn target(&self) -> Option<usize> {
        match self {
            Change::Clip(scene, ..) => Some(*scene),
            Change::Lanes(..) => None,
        }
    }

    /// The other way round (to undo it).
    fn reversed(self) -> Self {
        match self {
            Change::Clip(scene, before, after) => Change::Clip(scene, after, before),
            Change::Lanes(lanes) => Change::Lanes(
                lanes
                    .into_iter()
                    .map(|(slot, before, after)| (slot, after, before))
                    .collect(),
            ),
        }
    }
}

struct Edit {
    /// Engine track slot.
    slot: usize,
    change: Change,
    at: Instant,
    mergeable: bool,
}

#[derive(Default)]
pub struct History {
    undo: Vec<Edit>,
    redo: Vec<Edit>,
}

impl History {
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Remember an edit (`mergeable`: part of a drag, so it may join the last edit).
    fn record(&mut self, slot: usize, change: Change, mergeable: bool) {
        let now = Instant::now();
        self.redo.clear();
        if mergeable
            && let Some(last) = self.undo.last_mut()
            && last.mergeable
            && last.slot == slot
            && last.change.target() == change.target()
            && matches!(&last.change, Change::Clip(..)) == matches!(&change, Change::Clip(..))
            && !matches!(&change, Change::Lanes(l) if l.len() != 1)
            && now.duration_since(last.at) < MERGE_WITHIN
        {
            // Keep the first edit's "before", take this one's "after".
            match (&mut last.change, change) {
                (Change::Clip(_, _, after), Change::Clip(_, _, new)) => *after = new,
                // One timeline each (the same one: `slot` matched).
                (Change::Lanes(old), Change::Lanes(new)) if old.len() == 1 && new.len() == 1 => {
                    old[0].2 = new.into_iter().next().unwrap().2;
                }
                _ => {}
            }
            last.at = now;
            return;
        }
        self.undo.push(Edit {
            slot,
            change,
            at: now,
            mergeable,
        });
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
        }
    }
}

impl DawApp {
    /// Put `clip` in `tracks[i]`'s slot `scene` (here and in the engine), undoably.
    /// `mergeable`: a step of a drag (see [`MERGE_WITHIN`]).
    pub(super) fn edit_clip(
        &mut self,
        i: usize,
        scene: usize,
        clip: Option<Clip>,
        mergeable: bool,
    ) {
        let track = &mut self.tracks[i];
        let before = track.clips.get(scene).cloned().flatten();
        let change = Change::Clip(scene, before, clip.clone());
        self.history.record(track.slot, change, mergeable);
        track.set_clip(scene, clip, &self.shared);
    }

    /// Replace timelines (`(index into tracks, new timeline)`, here and in the
    /// engine) as one undoable edit.
    pub(super) fn edit_lanes(&mut self, lanes: Vec<(usize, Vec<Placement>)>) {
        self.edit_lanes_merging(lanes, false);
    }

    /// [`edit_lanes`](Self::edit_lanes), and `mergeable`: a step of a drag or of typing
    /// (see [`MERGE_WITHIN`]).
    pub(super) fn edit_lanes_merging(
        &mut self,
        lanes: Vec<(usize, Vec<Placement>)>,
        mergeable: bool,
    ) {
        let Some(&(first, _)) = lanes.first() else {
            return;
        };
        let mut changes = Vec::new();
        for (i, placements) in lanes {
            let track = &mut self.tracks[i];
            changes.push((track.slot, track.arrangement.clone(), placements.clone()));
            track.set_arrangement(placements, &self.shared);
        }
        let slot = self.tracks[first].slot;
        self.history.record(slot, Change::Lanes(changes), mergeable);
    }

    pub(super) fn undo(&mut self) {
        if let Some(edit) = self.history.undo.pop() {
            self.apply_edit(edit.slot, edit.change.clone().reversed());
            self.history.redo.push(edit);
        }
    }

    pub(super) fn redo(&mut self) {
        if let Some(edit) = self.history.redo.pop() {
            self.apply_edit(edit.slot, edit.change.clone());
            self.history.undo.push(edit);
        }
    }

    /// Make a change's "after" true (undo passes it reversed), and show where.
    fn apply_edit(&mut self, slot: usize, change: Change) {
        // The track may have been removed since: then there's nothing to put back.
        let Some(i) = self.tracks.iter().position(|t| t.slot == slot) else {
            return;
        };
        match change {
            Change::Clip(scene, _, clip) => {
                self.tracks[i].set_clip(scene, clip, &self.shared);
                self.selected_clip = Some((slot, scene));
            }
            Change::Lanes(lanes) => {
                for (slot, _, placements) in lanes {
                    if let Some(t) = self.tracks.iter_mut().find(|t| t.slot == slot) {
                        t.set_arrangement(placements, &self.shared);
                    }
                }
                self.arrangement.selected = None;
            }
        }
        self.editing_return = None;
        // Show what changed.
        self.detail = super::Detail::Clip;
        if i != self.current {
            self.select_track(i);
        }
    }

    /// Ctrl+Z undoes; Ctrl+Shift+Z or Ctrl+Y redoes. (Not while typing in a text box,
    /// which has its own undo.)
    pub(super) fn undo_keys(&mut self, ctx: &egui::Context) {
        if ctx.memory(|m| m.focused().is_some()) {
            return;
        }
        let (undo, redo) = ctx.input_mut(|i| {
            let redo = i.consume_key(
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                egui::Key::Z,
            ) || i.consume_key(egui::Modifiers::COMMAND, egui::Key::Y);
            let undo = i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z);
            (undo, redo)
        });
        if redo {
            self.redo();
        } else if undo {
            self.undo();
        }
    }
}
