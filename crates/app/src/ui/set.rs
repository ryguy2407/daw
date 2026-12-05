//! (Called `set` rather than `project` so it doesn't clash with the `project` crate.)
//!
//! The Project row: new, open, save and "save as" for sets (see the `project` crate
//! for the file format). Opening a set rebuilds the engine from it, the same way
//! switching audio device does.

use std::path::PathBuf;
use std::sync::mpsc;

use eframe::egui;
use engine::{MAX_RETURNS, MAX_TRACKS};
use instruments::INSTRUMENTS;
use project::Project;

use super::DawApp;
use crate::platform;
use crate::returns::ReturnUi;
use crate::track::SCENES;
use crate::track::TrackUi;
use crate::transport::TransportPanel;

/// Something that would throw away unsaved changes, waiting for "Save changes?".
#[derive(Debug, Clone)]
pub enum Pending {
    New,
    Open(PathBuf),
    Quit,
}

/// How often unsaved work is copied to the autosave (seconds).
const AUTOSAVE_EVERY: f64 = 120.0;
/// How often to check whether there are unsaved changes (seconds).
const DIRTY_CHECK_EVERY: f64 = 1.0;

/// The Export row's choices.
#[derive(Debug, Clone, Copy, Default)]
pub struct ExportForm {
    /// The Arrangement View timeline (then `scene` and `bars` don't apply).
    arrangement: bool,
    /// None = every scene with clips, in order.
    scene: Option<usize>,
    /// Bars per scene; 0 = each scene's own length (its longest clip).
    bars: u32,
}

impl DawApp {
    /// The whole set as a project, plus warnings about anything left out.
    fn to_project(&self) -> (Project, Vec<String>) {
        let mut warnings = Vec::new();
        let mut p = Project {
            master_volume_db: self.master_db,
            tracks: self
                .tracks
                .iter()
                .map(|t| t.to_file(&mut warnings))
                .collect(),
            returns: self.returns.iter().map(ReturnUi::to_file).collect(),
            songwriter: Some(self.songwriter.save(&self.track_slots())),
            ..Project::default()
        };
        self.transport.save_to(&mut p);
        self.arrangement.save_to(&mut p);
        (p, warnings)
    }

    /// Each track's engine slot, in track order (how the Songwriter's part targets
    /// are saved).
    fn track_slots(&self) -> Vec<usize> {
        self.tracks.iter().map(|t| t.slot).collect()
    }

    /// The set as text (without audio samples), for spotting unsaved changes: if it's
    /// the same as when last saved or opened, nothing has changed.
    pub(super) fn snapshot(&self) -> String {
        serde_json::to_string(&self.to_project().0).unwrap_or_default()
    }

    /// The set now matches what's on disk (just saved, opened or started afresh), so
    /// the recovery copy isn't needed any more.
    fn mark_clean(&mut self) {
        self.saved_snapshot = self.snapshot();
        self.autosaved_snapshot = self.saved_snapshot.clone();
        self.dirty = false;
        self.finish_autosave();
        if self.recovery.is_none() {
            project::clear_autosave();
        }
    }

    /// Wait for an autosave being written (a moment), so it can't land after a clear.
    fn finish_autosave(&mut self) {
        if let Some(job) = self.autosave_job.take() {
            let _ = job.join();
        }
    }

    /// Returns true if it was saved.
    pub(super) fn save_project(&mut self, path: PathBuf) -> bool {
        let (mut p, warnings) = self.to_project();
        match p.save(&path) {
            Ok(()) => {
                let name = project::name_of(&path);
                self.project_path = Some(path);
                self.project_message = Some(if warnings.is_empty() {
                    format!("Saved {name}")
                } else {
                    format!("Saved {name}. {}", warnings.join(". "))
                });
                self.mark_clean();
                true
            }
            Err(e) => {
                self.project_message = Some(format!("Couldn't save: {e}"));
                false
            }
        }
    }

    pub(super) fn open_project(&mut self, path: PathBuf) {
        if self.load_set(path) {
            self.mark_clean();
        }
    }

    /// Replace the set with the one in `path`. Returns true if it loaded.
    fn load_set(&mut self, path: PathBuf) -> bool {
        let (p, mut warnings) = match Project::load(&path) {
            Ok(loaded) => loaded,
            Err(e) => {
                self.project_message = Some(format!("Couldn't open: {e}"));
                return false;
            }
        };
        if p.tracks.len() > MAX_TRACKS {
            warnings.push(format!("Only the first {MAX_TRACKS} tracks were loaded"));
        }
        let mut tracks: Vec<TrackUi> = p
            .tracks
            .iter()
            .take(MAX_TRACKS)
            .enumerate()
            .map(|(slot, t)| TrackUi::from_file(slot, t, &mut warnings))
            .collect();
        if tracks.is_empty() {
            tracks.push(TrackUi::new(0, &INSTRUMENTS[0]));
        }
        // Only one track can be armed (a hand-edited set might have more).
        let mut seen = false;
        for t in tracks.iter_mut().filter(|t| t.armed) {
            t.armed = !seen;
            seen = true;
        }
        let returns = if p.returns.is_empty() {
            ReturnUi::defaults()
        } else {
            (0..MAX_RETURNS)
                .map(|i| {
                    let r = p.returns.get(i).cloned().unwrap_or_default();
                    ReturnUi::from_file(i, &r, &mut warnings)
                })
                .collect()
        };
        let name = project::name_of(&path);
        self.replace_set(tracks, returns, &p);
        self.project_path = Some(path);
        self.project_message = Some(if warnings.is_empty() {
            format!("Opened {name}")
        } else {
            format!("Opened {name}. {}", warnings.join(". "))
        });
        true
    }

    pub(super) fn new_project(&mut self) {
        let fresh = Project::default();
        self.transport = TransportPanel::new();
        self.replace_set(
            vec![TrackUi::new(0, &INSTRUMENTS[0])],
            ReturnUi::defaults(),
            &fresh,
        );
        self.project_path = None;
        self.project_message = Some("New set".into());
        self.mark_clean();
    }

    /// Do something that replaces the set (or closes the app), asking "Save
    /// changes?" first if there are any.
    fn request(&mut self, action: Pending, ctx: &egui::Context) {
        self.dirty = self.snapshot() != self.saved_snapshot;
        if self.dirty {
            self.pending_name.clear();
            self.pending = Some(action);
        } else {
            self.perform(action, ctx);
        }
    }

    fn perform(&mut self, action: Pending, ctx: &egui::Context) {
        self.pending = None;
        match action {
            Pending::New => self.new_project(),
            Pending::Open(path) => self.open_project(path),
            Pending::Quit => {
                // Leaving without saving on purpose: no recovery copy needed (unless
                // there's an old one the user hasn't decided about yet).
                self.allow_close = true;
                self.finish_autosave();
                if self.recovery.is_none() {
                    project::clear_autosave();
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    /// The "Save changes?" dialog, while something is waiting for it.
    fn pending_dialog(&mut self, ctx: &egui::Context) {
        let Some(action) = self.pending.clone() else {
            return;
        };
        let name = self
            .project_path
            .as_deref()
            .map_or_else(|| "This set".to_string(), project::name_of);
        let before = match &action {
            Pending::New => "starting a new set".to_string(),
            Pending::Open(p) => format!("opening {}", project::name_of(p)),
            Pending::Quit => "closing".to_string(),
        };
        let mut choice = None;
        egui::Modal::new(egui::Id::unique("save changes")).show(ctx, |ui| {
            ui.set_width(340.0);
            ui.heading("Save changes?");
            ui.label(format!(
                "{name} has changes that aren't saved. Save them before {before}?"
            ));
            let path = match &self.project_path {
                Some(p) => Some(p.clone()),
                None => {
                    ui.horizontal(|ui| {
                        ui.label("Name:");
                        ui.text_edit_singleline(&mut self.pending_name);
                    });
                    project::path_for(&self.pending_name)
                }
            };
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(path.is_some(), egui::Button::new("Save"))
                    .clicked()
                {
                    choice = path.map(Some);
                }
                if ui.button("Don't save").clicked() {
                    choice = Some(None);
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.pending = None;
                }
            });
        });
        match choice {
            Some(Some(path)) => {
                if self.save_project(path) {
                    self.perform(action, ctx);
                }
            }
            Some(None) => self.perform(action, ctx),
            None => {}
        }
    }

    /// Keep `dirty` up to date, write the autosave now and then, and catch the
    /// window being closed with unsaved changes.
    fn housekeeping(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        if now - self.dirty_checked_at >= DIRTY_CHECK_EVERY {
            self.dirty_checked_at = now;
            self.dirty = self.snapshot() != self.saved_snapshot;
        }
        // Autosave: a copy in the app's data folder, never over the set itself. Not
        // while an old copy is waiting to be recovered (that would overwrite it).
        if now >= self.autosave_due {
            self.autosave_due = now + AUTOSAVE_EVERY;
            let snapshot = self.snapshot();
            let finished = self.autosave_job.as_ref().is_none_or(|j| j.is_finished());
            if self.recovery.is_none() && finished && snapshot != self.autosaved_snapshot {
                self.finish_autosave();
                self.autosaved_snapshot = snapshot;
                let (mut p, _) = self.to_project();
                let origin = self.project_path.clone();
                self.autosave_job = Some(std::thread::spawn(move || {
                    let _ = project::write_autosave(&mut p, origin.as_deref());
                }));
            }
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close {
            self.dirty = self.snapshot() != self.saved_snapshot;
            if self.dirty {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.request(Pending::Quit, ctx);
            } else {
                self.perform(Pending::Quit, ctx);
            }
        }
        self.pending_dialog(ctx);
    }

    /// Offer to bring back work from a session that ended without saving.
    fn recovery_row(&mut self, ui: &mut egui::Ui) {
        let Some(found) = self.recovery.clone() else {
            return;
        };
        let mut recover = false;
        let mut discard = false;
        ui.horizontal_wrapped(|ui| {
            let minutes = found.age.as_secs() / 60;
            let when = match minutes {
                0 => "less than a minute ago".to_string(),
                1 => "1 minute ago".to_string(),
                m if m < 120 => format!("{m} minutes ago"),
                m => format!("{} hours ago", m / 60),
            };
            let what = found
                .origin
                .as_deref()
                .map_or_else(|| "an unsaved set".to_string(), project::name_of);
            ui.colored_label(
                ui.visuals().warn_fg_color,
                format!("The app closed without saving. There's a copy of {what} from {when}."),
            );
            recover = ui.button("Recover").clicked();
            discard = ui.button("Discard").clicked();
        });
        if recover && self.load_set(found.path.clone()) {
            // Back as it was, but not saved yet: keep the copy until it is.
            self.project_path = found.origin.clone();
            self.saved_snapshot.clear();
            self.dirty = true;
            self.recovery = None;
            self.project_message = Some("Recovered: save it to keep it".into());
        } else if discard {
            self.recovery = None;
            project::clear_autosave();
        }
    }

    /// Swap in a whole new set and rebuild the engine with it.
    fn replace_set(&mut self, tracks: Vec<TrackUi>, returns: Vec<ReturnUi>, p: &Project) {
        self.tracks = tracks;
        self.returns = returns;
        let slots = self.track_slots();
        self.songwriter
            .load(p.songwriter.clone().unwrap_or_default(), &slots);
        self.transport.load_from(p);
        self.master_db = p.master_volume_db;
        self.current = 0;
        self.editing_return = None;
        self.selected_clip = None;
        self.history.clear();
        // The timeline view starts at the top (and stays the view it was).
        self.arrangement.reset();
        self.arrangement.load_from(p);
        self.send_loop();
        self.transport.start = 0.0;
        // Carry on numbering recordings after the set's own "Take n" clips.
        self.takes = self
            .tracks
            .iter()
            .flat_map(|t| t.clips.iter().flatten())
            .filter_map(|c| c.name().strip_prefix("Take ")?.parse::<u32>().ok())
            .max()
            .unwrap_or(0);
        self.restart_engine();
    }

    /// Build a fresh engine from the current set, on the same audio device.
    fn restart_engine(&mut self) {
        let device = self
            .selected
            .as_ref()
            .and_then(|id| self.devices.iter().find(|d| &d.id == id))
            .cloned();
        if let Some(dev) = device {
            self.open_device(&dev);
        }
    }

    /// The Project row at the top of the window.
    pub(super) fn project_row(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.housekeeping(&ctx);
        // Ctrl+S (Cmd+S on a Mac): save, or ask for a name the first time.
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::S)) {
            match self.project_path.clone() {
                Some(path) => {
                    self.save_project(path);
                }
                None => self.save_as = Some(String::new()),
            }
        }
        // Drop a .dawset file on the window to open it.
        let dropped = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .find(|p| p.extension().is_some_and(|e| e == project::EXTENSION))
        });
        if let Some(path) = dropped {
            self.request(Pending::Open(path), &ctx);
        }

        let mut open = None;
        ui.horizontal_wrapped(|ui| {
            let name = self
                .project_path
                .as_deref()
                .map_or_else(|| "Untitled".to_string(), project::name_of);
            let star = if self.dirty { " *" } else { "" };
            ui.strong(format!("{name}{star}"))
                .on_hover_text(if self.dirty { "Not saved" } else { "Saved" });
            if ui
                .button("New")
                .on_hover_text("Start an empty set")
                .clicked()
            {
                self.request(Pending::New, &ctx);
            }
            ui.menu_button("Open", |ui| {
                let found = project::list();
                if found.is_empty() {
                    ui.weak("No projects yet");
                }
                for (name, path) in found {
                    if ui.button(name).clicked() {
                        open = Some(path);
                        ui.close();
                    }
                }
            })
            .response
            .on_hover_text("Open a project (or drop a .dawset file on the window)");
            let save = ui.button("Save").on_hover_text("Save (Ctrl+S)");
            if save.clicked() {
                match self.project_path.clone() {
                    Some(path) => {
                        self.save_project(path);
                    }
                    None => self.save_as = Some(String::new()),
                }
            }
            if ui.button("Save as…").clicked() {
                self.save_as = Some(String::new());
            }
            let exporting = self.export_job.is_some();
            if ui
                .add_enabled(!exporting, egui::Button::new("Export…"))
                .on_hover_text("Render scenes to a WAV file")
                .clicked()
            {
                let has_timeline = self.tracks.iter().any(|t| !t.arrangement.is_empty());
                self.export = Some(self.export.unwrap_or(ExportForm {
                    arrangement: has_timeline,
                    ..ExportForm::default()
                }));
            }
            if ui
                .button("Folder")
                .on_hover_text("Show the projects folder")
                .clicked()
                && let Some(dir) = project::projects_dir()
                && let Err(e) = platform::open_folder(&dir)
            {
                self.project_message = Some(e);
            }
            if exporting {
                ui.spinner();
                ui.weak("Exporting…");
            } else if let Some(msg) = &self.project_message {
                ui.weak(msg);
            }
            if !exporting
                && let Some(dir) = &self.export_dir
                && ui
                    .small_button("Show")
                    .on_hover_text("Show the exports folder")
                    .clicked()
                && let Err(e) = platform::open_folder(dir)
            {
                self.project_message = Some(e);
            }
        });
        if let Some(path) = open {
            self.request(Pending::Open(path), &ctx);
        }
        self.recovery_row(ui);
        self.save_as_row(ui);
        self.export_row(ui);
        self.poll_export();
    }

    /// The Export row: which scenes, how long, and the Export button.
    fn export_row(&mut self, ui: &mut egui::Ui) {
        let Some(mut form) = self.export else {
            return;
        };
        let used: Vec<usize> = (0..SCENES)
            .filter(|&s| self.tracks.iter().any(|t| t.clips[s].is_some()))
            .collect();
        let has_timeline = self.tracks.iter().any(|t| !t.arrangement.is_empty());
        let mut go = false;
        let mut cancel = false;
        ui.horizontal_wrapped(|ui| {
            ui.label("Export:");
            let shown = match (form.arrangement, form.scene) {
                (true, _) => "Arrangement".to_string(),
                (false, None) => "All scenes, in order".to_string(),
                (false, Some(s)) => format!("Scene {}", s + 1),
            };
            egui::ComboBox::from_id_salt("export scene")
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    if has_timeline
                        && ui
                            .selectable_label(form.arrangement, "Arrangement")
                            .clicked()
                    {
                        form.arrangement = true;
                    }
                    let mut pick = |ui: &mut egui::Ui, scene: Option<usize>, name: String| {
                        let on = !form.arrangement && form.scene == scene;
                        if ui.selectable_label(on, name).clicked() {
                            form.arrangement = false;
                            form.scene = scene;
                        }
                    };
                    pick(ui, None, "All scenes, in order".into());
                    for &s in &used {
                        pick(ui, Some(s), format!("Scene {}", s + 1));
                    }
                });
            if form.arrangement {
                let bars = self.arrangement_bars();
                ui.weak(format!("{bars} bar{}", if bars == 1 { "" } else { "s" }));
            } else {
                ui.label("Bars:");
                ui.add(
                    egui::DragValue::new(&mut form.bars)
                        .range(0..=256)
                        .custom_formatter(|n, _| {
                            if n == 0.0 {
                                "Auto".into()
                            } else {
                                format!("{n}")
                            }
                        }),
                )
                .on_hover_text("Bars each scene plays (Auto: its longest clip)");
            }
            let ready = if form.arrangement {
                has_timeline
            } else {
                !used.is_empty()
            };
            if ui.add_enabled(ready, egui::Button::new("Export")).clicked() {
                go = true;
            }
            if ui.button("Cancel").clicked() {
                cancel = true;
            }
            if !ready {
                ui.weak("Nothing to export: add some clips first");
            }
        });
        self.export = if cancel { None } else { Some(form) };
        if go {
            self.export = None;
            self.start_export(form, &used, ui.ctx());
        }
    }

    /// Render in the background (it can take a few seconds) and write the WAV.
    fn start_export(&mut self, form: ExportForm, used: &[usize], ctx: &egui::Context) {
        let (p, warnings) = self.to_project();
        let scenes = form.scene.map_or_else(|| used.to_vec(), |s| vec![s]);
        let plan: Vec<(usize, u32)> = scenes
            .iter()
            .map(|&s| {
                (
                    s,
                    if form.bars == 0 {
                        project::scene_bars(&p, s)
                    } else {
                        form.bars
                    },
                )
            })
            .collect();
        let name = self
            .project_path
            .as_deref()
            .map_or_else(|| "Untitled".to_string(), project::name_of);
        let Some(dir) = self
            .project_path
            .as_deref()
            .and_then(|p| p.parent())
            .map(|d| d.to_path_buf())
            .or_else(|| project::projects_dir().map(|d| d.join("Untitled")))
        else {
            self.project_message = Some("Couldn't find a folder to export to".into());
            return;
        };
        let dir = dir.join("Exports");
        let file = match (form.arrangement, form.scene) {
            (true, _) => format!("{name} - arrangement.wav"),
            (false, None) => format!("{name}.wav"),
            (false, Some(s)) => format!("{name} - scene {}.wav", s + 1),
        };
        let path = dir.join(file);
        let sample_rate = self.sample_rate().map_or(48_000, |r| r.round() as u32);
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let r = if form.arrangement {
                project::render_arrangement(&p, sample_rate)
            } else {
                project::render(&p, &plan, sample_rate)
            };
            let peak = r.audio.iter().fold(0.0f32, |m, s| m.max(s.abs()));
            let result = engine::wav::write(&path, &r.audio, 2, sample_rate).map(|()| {
                let seconds = r.audio.len() as f64 / 2.0 / sample_rate as f64;
                let mut msg = format!(
                    "Exported {} ({seconds:.1} s, peak {:.1} dB)",
                    path.file_name()
                        .map_or_else(String::new, |f| f.to_string_lossy().into_owned()),
                    20.0 * peak.max(1e-9).log10()
                );
                if peak > 1.0 {
                    msg.push_str(". It goes over 0 dB: turn the master down and export again");
                }
                for w in warnings.iter().chain(&r.warnings) {
                    msg.push_str(". ");
                    msg.push_str(w);
                }
                msg
            });
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        self.export_job = Some(rx);
        self.export_dir = Some(dir);
    }

    /// Pick up a finished export's result.
    fn poll_export(&mut self) {
        let Some(rx) = &self.export_job else {
            return;
        };
        match rx.try_recv() {
            Ok(result) => {
                self.project_message =
                    Some(result.unwrap_or_else(|e| format!("Export failed: {e}")));
                self.export_job = None;
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.project_message = Some("Export failed".into());
                self.export_job = None;
            }
        }
    }

    /// The name box shown while saving under a new name.
    fn save_as_row(&mut self, ui: &mut egui::Ui) {
        let Some(name) = self.save_as.as_mut() else {
            return;
        };
        let mut save = None;
        let mut cancel = false;
        ui.horizontal(|ui| {
            ui.label("Save as:");
            let edit = ui.add(
                egui::TextEdit::singleline(name)
                    .hint_text("Song name")
                    .desired_width(200.0),
            );
            if !edit.has_focus() && name.is_empty() {
                edit.request_focus();
            }
            let path = project::path_for(name);
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui
                .add_enabled(path.is_some(), egui::Button::new("Save"))
                .clicked()
                || (enter && path.is_some())
            {
                save = path.clone();
            }
            if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                cancel = true;
            }
            if let Some(p) = &path
                && p.exists()
                && Some(p) != self.project_path.as_ref()
            {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    "A project with this name exists: Save replaces it",
                );
            }
        });
        if let Some(path) = save {
            self.save_as = None;
            self.save_project(path);
        } else if cancel {
            self.save_as = None;
        }
    }
}
