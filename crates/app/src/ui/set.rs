//! (Called `set` rather than `project` so it doesn't clash with the `project` crate.)
//!
//! The Project row: new, open, save and "save as" for sets (see the `project` crate
//! for the file format). Opening a set rebuilds the engine from it, the same way
//! switching audio device does.

use std::path::PathBuf;

use eframe::egui;
use engine::{MAX_RETURNS, MAX_TRACKS};
use instruments::INSTRUMENTS;
use project::Project;

use super::DawApp;
use crate::platform;
use crate::returns::ReturnUi;
use crate::track::TrackUi;
use crate::transport::TransportPanel;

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
            ..Project::default()
        };
        self.transport.save_to(&mut p);
        (p, warnings)
    }

    pub(super) fn save_project(&mut self, path: PathBuf) {
        let (mut p, warnings) = self.to_project();
        self.project_message = Some(match p.save(&path) {
            Ok(()) => {
                let name = project::name_of(&path);
                self.project_path = Some(path);
                if warnings.is_empty() {
                    format!("Saved {name}")
                } else {
                    format!("Saved {name}. {}", warnings.join(". "))
                }
            }
            Err(e) => format!("Couldn't save: {e}"),
        });
    }

    pub(super) fn open_project(&mut self, path: PathBuf) {
        let (p, mut warnings) = match Project::load(&path) {
            Ok(loaded) => loaded,
            Err(e) => {
                self.project_message = Some(format!("Couldn't open: {e}"));
                return;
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
    }

    /// Swap in a whole new set and rebuild the engine with it.
    fn replace_set(&mut self, tracks: Vec<TrackUi>, returns: Vec<ReturnUi>, p: &Project) {
        self.tracks = tracks;
        self.returns = returns;
        self.transport.load_from(p);
        self.master_db = p.master_volume_db;
        self.current = 0;
        self.editing_return = None;
        self.selected_clip = None;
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
        // Ctrl+S (Cmd+S on a Mac): save, or ask for a name the first time.
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::S)) {
            match self.project_path.clone() {
                Some(path) => self.save_project(path),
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
            self.open_project(path);
        }

        let mut open = None;
        ui.horizontal_wrapped(|ui| {
            let name = self
                .project_path
                .as_deref()
                .map_or_else(|| "Untitled".to_string(), project::name_of);
            ui.strong(name);
            if ui
                .button("New")
                .on_hover_text("Start an empty set")
                .clicked()
            {
                self.new_project();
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
                    Some(path) => self.save_project(path),
                    None => self.save_as = Some(String::new()),
                }
            }
            if ui.button("Save as…").clicked() {
                self.save_as = Some(String::new());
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
            if let Some(msg) = &self.project_message {
                ui.weak(msg);
            }
        });
        if let Some(path) = open {
            self.open_project(path);
        }
        self.save_as_row(ui);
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
