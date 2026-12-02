//! Undo and redo for clip edits.
//!
//! Every change to a clip from the clip panel (notes, quantize, length, name, delete,
//! new) goes through [`DawApp::edit_clip`], which remembers the clip before and after.
//! Clips are cheap to copy here: an audio clip's samples are shared (`Arc`), not
//! copied. Recordings aren't undoable (stop and delete the clip instead).

use std::time::{Duration, Instant};

use eframe::egui;
use engine::Clip;

use super::DawApp;

/// Edits remembered.
const MAX_UNDO: usize = 100;
/// A dragged value (like Length) makes a change every frame: changes to the same
/// slot this close together count as one edit.
const MERGE_WITHIN: Duration = Duration::from_millis(600);

struct ClipEdit {
    /// Engine track slot and scene.
    slot: usize,
    scene: usize,
    before: Option<Clip>,
    after: Option<Clip>,
    at: Instant,
    mergeable: bool,
}

#[derive(Default)]
pub struct History {
    undo: Vec<ClipEdit>,
    redo: Vec<ClipEdit>,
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
    fn record(
        &mut self,
        slot: usize,
        scene: usize,
        before: Option<Clip>,
        after: Option<Clip>,
        mergeable: bool,
    ) {
        let now = Instant::now();
        self.redo.clear();
        if mergeable
            && let Some(last) = self.undo.last_mut()
            && last.mergeable
            && (last.slot, last.scene) == (slot, scene)
            && now.duration_since(last.at) < MERGE_WITHIN
        {
            last.after = after;
            last.at = now;
            return;
        }
        self.undo.push(ClipEdit {
            slot,
            scene,
            before,
            after,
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
        self.history
            .record(track.slot, scene, before, clip.clone(), mergeable);
        track.set_clip(scene, clip, &self.shared);
    }

    pub(super) fn undo(&mut self) {
        if let Some(edit) = self.history.undo.pop() {
            self.apply_edit(edit.slot, edit.scene, edit.before.clone());
            self.history.redo.push(edit);
        }
    }

    pub(super) fn redo(&mut self) {
        if let Some(edit) = self.history.redo.pop() {
            self.apply_edit(edit.slot, edit.scene, edit.after.clone());
            self.history.undo.push(edit);
        }
    }

    /// Put a clip back (undo/redo), and show the slot it's in.
    fn apply_edit(&mut self, slot: usize, scene: usize, clip: Option<Clip>) {
        // The track may have been removed since: then there's nothing to put back.
        let Some(i) = self.tracks.iter().position(|t| t.slot == slot) else {
            return;
        };
        self.tracks[i].set_clip(scene, clip, &self.shared);
        self.selected_clip = Some((slot, scene));
        self.editing_return = None;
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
