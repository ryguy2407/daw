//! User presets: JSON files in the per-user data folder, one subfolder per instrument.
//!
//! Windows: `%APPDATA%\daw\data\presets\<instrument>\`
//! Linux:   `~/.local/share/daw/presets/<instrument>/`
//! macOS:   `~/Library/Application Support/daw/presets/<instrument>/`

use std::path::{Path, PathBuf};

use engine::PresetFile;
use engine::preset_file::file_name_for;

/// A preset loaded from disk.
pub struct UserPreset {
    pub name: String,
    pub path: PathBuf,
    pub file: PresetFile,
}

/// Folder holding this instrument's user presets (may not exist yet).
pub fn dir(instrument_id: &str) -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "daw")
        .map(|d| d.data_dir().join("presets").join(instrument_id))
}

/// All readable presets for an instrument, sorted by name, plus errors for files that
/// couldn't be read (so one broken file doesn't hide the rest).
pub fn list(instrument_id: &str) -> (Vec<UserPreset>, Vec<String>) {
    let mut presets = Vec::new();
    let mut errors = Vec::new();
    let Some(dir) = dir(instrument_id) else {
        return (presets, vec!["Couldn't find a user data folder".into()]);
    };
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return (presets, errors); // folder doesn't exist yet: no presets saved
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        match PresetFile::load(&path) {
            Ok(file) if file.instrument == instrument_id => presets.push(UserPreset {
                name: file.name.clone(),
                path,
                file,
            }),
            Ok(file) => errors.push(format!(
                "{}: made for '{}', not '{instrument_id}'",
                path.display(),
                file.instrument
            )),
            Err(e) => errors.push(e),
        }
    }
    presets.sort_by_key(|p| p.name.to_lowercase());
    (presets, errors)
}

/// Where a preset with this name would be saved, or None if the name is unusable.
pub fn path_for(instrument_id: &str, name: &str) -> Option<PathBuf> {
    Some(dir(instrument_id)?.join(file_name_for(name)?))
}

pub fn save(path: &Path, file: &PresetFile) -> Result<(), String> {
    file.save(path)
}
