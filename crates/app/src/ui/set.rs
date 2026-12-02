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

/// The Export row's choices.
#[derive(Debug, Clone, Copy, Default)]
pub struct ExportForm {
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
            let exporting = self.export_job.is_some();
            if ui
                .add_enabled(!exporting, egui::Button::new("Export…"))
                .on_hover_text("Render scenes to a WAV file")
                .clicked()
            {
                self.export = Some(self.export.unwrap_or_default());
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
            self.open_project(path);
        }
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
        let mut go = false;
        let mut cancel = false;
        ui.horizontal_wrapped(|ui| {
            ui.label("Export:");
            let shown = match form.scene {
                None => "All scenes, in order".to_string(),
                Some(s) => format!("Scene {}", s + 1),
            };
            egui::ComboBox::from_id_salt("export scene")
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut form.scene, None, "All scenes, in order");
                    for &s in &used {
                        ui.selectable_value(&mut form.scene, Some(s), format!("Scene {}", s + 1));
                    }
                });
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
            let ready = !used.is_empty();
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
        let file = match form.scene {
            None => format!("{name}.wav"),
            Some(s) => format!("{name} - scene {}.wav", s + 1),
        };
        let path = dir.join(file);
        let sample_rate = self.sample_rate().map_or(48_000, |r| r.round() as u32);
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let r = project::render(&p, &plan, sample_rate);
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
