//! The few things that differ per operating system live here, behind `#[cfg]`.

use std::path::Path;
use std::process::Command;

/// Open a folder in the system file manager (Explorer, Finder, or the Linux default).
pub fn open_folder(path: &Path) -> Result<(), String> {
    std::fs::create_dir_all(path).map_err(|e| e.to_string())?;

    #[cfg(target_os = "windows")]
    let program = "explorer";
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let program = "xdg-open";

    Command::new(program)
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("couldn't run {program}: {e}"))
}
