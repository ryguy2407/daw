//! Sampled drum kits for instruments that can play them (Drums, Drummer).
//!
//! Kits are SFZ files with their WAVs. Unzip a kit into the kits folder and it shows
//! up in the Kit menu; a kit anywhere else can be dropped on the window. Loading
//! reads every sample into memory, so it runs on a background thread; the track
//! keeps playing its current sound until the kit is ready.
//!
//! Windows: `%APPDATA%\daw\data\kits\`
//! Linux:   `~/.local/share/daw/kits/`
//! macOS:   `~/Library/Application Support/daw/kits/`

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use eframe::egui;
use instruments::kit::{Loaded, SampleKit};

use crate::platform;

/// The folder the Kit menu lists (may not exist yet).
pub fn dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "daw").map(|d| d.data_dir().join("kits"))
}

/// Every .sfz file in `dir`, up to three folders deep (kits usually unzip into
/// their own folder), sorted by path.
pub fn find(dir: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if depth < 3 {
                    walk(&path, depth + 1, out);
                }
            } else if is_sfz(&path) {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, 0, &mut out);
    out.sort();
    out
}

fn is_sfz(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("sfz"))
}

/// A short name for a kit file: "Kit folder / file" when it's inside a folder of
/// the kits folder (kits usually unzip into their own folder), else the file name.
pub fn label(path: &Path, base: Option<&Path>) -> String {
    let stem = path
        .file_stem()
        .map_or_else(|| "Kit".into(), |s| s.to_string_lossy().into_owned());
    let folder = match base.and_then(|b| path.strip_prefix(b).ok()) {
        Some(rel) if rel.components().count() > 1 => rel.components().next(),
        Some(_) => None,
        None => path.parent().and_then(|p| p.components().next_back()),
    }
    .map(|c| c.as_os_str().to_string_lossy().into_owned());
    match folder {
        Some(f) if !f.eq_ignore_ascii_case(&stem) => format!("{f} / {stem}"),
        _ => stem,
    }
}

/// What a kit picker asks for.
pub enum Pick {
    Load(PathBuf),
    /// Back to the modelled kit.
    Modelled,
}

/// One track's kit: which file, the loaded kit, and any load in progress.
#[derive(Default)]
pub struct KitSlot {
    /// The kit file chosen (kept even if it couldn't be loaded, so saving the set
    /// doesn't forget it).
    pub path: Option<PathBuf>,
    pub kit: Option<Arc<SampleKit>>,
    loading: Option<(PathBuf, Receiver<Result<Loaded, String>>)>,
    pub message: Option<String>,
    /// The kits folder's contents, read when the menu opens.
    found: Vec<PathBuf>,
}

impl KitSlot {
    /// Start loading `path` in the background.
    pub fn load(&mut self, path: PathBuf) {
        let (tx, rx) = channel();
        let p = path.clone();
        std::thread::spawn(move || {
            let _ = tx.send(SampleKit::load(&p));
        });
        self.loading = Some((path, rx));
        self.message = None;
    }

    pub fn clear(&mut self) {
        self.path = None;
        self.kit = None;
        self.loading = None;
        self.message = None;
    }

    pub fn is_loading(&self) -> bool {
        self.loading.is_some()
    }

    /// Check on a load in progress. True when the kit changed (the instrument needs
    /// rebuilding).
    pub fn poll(&mut self) -> bool {
        let Some((path, rx)) = &self.loading else {
            return false;
        };
        let result = match rx.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err("kit loading stopped unexpectedly".into()),
        };
        let path = path.clone();
        self.loading = None;
        self.path = Some(path);
        match result {
            Ok(loaded) => {
                let kit = loaded.kit;
                let notes = kit.covers.iter().filter(|&&c| c).count();
                let mut msg = format!(
                    "{} samples on {notes} notes ({:.0} MB)",
                    kit.samples.len(),
                    kit.megabytes()
                );
                if let Some(w) = loaded.warnings.first() {
                    msg += &format!(" · {w}");
                    if loaded.warnings.len() > 1 {
                        msg += &format!(" (+{} more)", loaded.warnings.len() - 1);
                    }
                }
                self.message = Some(msg);
                self.kit = Some(Arc::new(kit));
                true
            }
            Err(e) => {
                self.message = Some(format!("{e} · playing the modelled kit"));
                let changed = self.kit.is_some();
                self.kit = None;
                changed
            }
        }
    }

    /// The Kit row: a menu of the kits folder, plus drop-a-file. Returns what the
    /// user picked.
    pub fn ui(&mut self, ui: &mut egui::Ui, id: usize) -> Option<Pick> {
        let mut pick = None;
        // An .sfz dropped on the window while this kit row is shown.
        let dropped = ui.ctx().input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .find(|p| is_sfz(p))
        });
        if let Some(p) = dropped {
            pick = Some(Pick::Load(p));
        }
        let base = dir();
        ui.horizontal_wrapped(|ui| {
            ui.label("Kit:");
            let shown = match (&self.loading, &self.path) {
                (Some((p, _)), _) => format!("Loading {}…", label(p, base.as_deref())),
                (None, Some(p)) if self.kit.is_some() => label(p, base.as_deref()),
                (None, Some(p)) => format!("{} (not loaded)", label(p, base.as_deref())),
                (None, None) => "Modelled".into(),
            };
            let combo = egui::ComboBox::from_id_salt(("kit", id))
                .selected_text(shown)
                .width(220.0)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(self.path.is_none(), "Modelled")
                        .on_hover_text("The built-in drum models (no samples)")
                        .clicked()
                    {
                        pick = Some(Pick::Modelled);
                    }
                    if !self.found.is_empty() {
                        ui.separator();
                    }
                    for p in &self.found {
                        let selected = self.path.as_ref() == Some(p);
                        if ui
                            .selectable_label(selected, label(p, base.as_deref()))
                            .on_hover_text(p.display().to_string())
                            .clicked()
                        {
                            pick = Some(Pick::Load(p.clone()));
                        }
                    }
                    if self.found.is_empty() {
                        ui.weak("No kits in the kits folder yet");
                    }
                });
            if combo.response.clicked()
                && let Some(d) = &base
            {
                self.found = find(d);
            }
            combo.response.on_hover_text(
                "Sampled kits (.sfz). Unzip kits into the kits folder, or drop an .sfz \
                 file on the window. Drums the kit doesn't have use the models.",
            );
            if ui
                .button("Kits folder")
                .on_hover_text("Open the folder the Kit menu lists")
                .clicked()
                && let Some(d) = &base
                && let Err(e) = platform::open_folder(d)
            {
                self.message = Some(format!("{e} ({})", d.display()));
            }
            if self.is_loading() {
                ui.spinner();
            }
        });
        if let Some(m) = &self.message {
            ui.weak(m);
        }
        pick
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_kits_in_their_folders_and_names_them() {
        let dir = std::env::temp_dir().join(format!("daw-kits-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Rock Kit/sfz")).unwrap();
        std::fs::write(dir.join("Rock Kit/sfz/Rock Kit.sfz"), "").unwrap();
        std::fs::write(dir.join("Rock Kit/sfz/Dry.SFZ"), "").unwrap();
        std::fs::write(dir.join("Loose.sfz"), "").unwrap();
        std::fs::write(dir.join("notes.txt"), "").unwrap();
        let found = find(&dir);
        let names: Vec<_> = found.iter().map(|p| label(p, Some(&dir))).collect();
        assert_eq!(names, ["Loose", "Rock Kit / Dry", "Rock Kit"]);
        // Outside the kits folder: named with its own folder.
        assert_eq!(
            label(Path::new("/x/Jazz/Brushes.sfz"), Some(&dir)),
            "Jazz / Brushes"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
