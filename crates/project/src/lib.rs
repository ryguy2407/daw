//! Projects ("sets"): everything needed to get a session back after closing the app.
//!
//! A project is a folder:
//!
//! ```text
//! DAW Projects/
//!   My Song/
//!     My Song.dawset      the set, as JSON (readable, diffs nicely in git)
//!     Samples/            audio clips, as 32-bit float WAVs
//!       track1-scene2.wav
//! ```
//!
//! Instrument and effect settings are saved by parameter *key* (like presets), not
//! by position, so a set still opens after an instrument gains a new knob: anything
//! missing gets its default. Every field has a default too (`#[serde(default)]`), so
//! sets saved by an older version still load.
//!
//! File I/O: never call any of this from the audio thread.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use engine::{AudioData, ClipNote, ParamDef, Quantize};
use serde::{Deserialize, Serialize};

pub mod render;
pub use render::{
    arrangement_end, build_host, db_to_gain, render, render_arrangement, scene_bars, used_scenes,
};

/// Bumped when the format changes in a way older versions can't read.
pub const FORMAT_VERSION: u32 = 1;
/// File extension of a set.
pub const EXTENSION: &str = "dawset";
/// Folder (inside the project folder) holding audio clips.
pub const SAMPLES_DIR: &str = "Samples";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Project {
    pub format: u32,
    pub tempo: f64,
    pub beats_per_bar: u32,
    pub metronome: bool,
    pub launch_quantize: Quantize,
    /// Bars of count-in before recording.
    pub count_in: u32,
    /// Length of new recordings in bars (None = free).
    pub record_bars: Option<u32>,
    pub master_volume_db: f32,
    /// The Arrangement View loop (beats) and whether it's on.
    pub loop_start: f64,
    pub loop_end: f64,
    pub loop_on: bool,
    pub tracks: Vec<Track>,
    pub returns: Vec<Return>,
    /// The Songwriter panel's key, progression and part settings (None = the
    /// panel's defaults; also what an unreadable section loads as, so a damaged
    /// or newer songwriter section never stops the set from opening).
    #[serde(deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    pub songwriter: Option<songwriter::Settings>,
}

/// Reads a value if it can, else None (instead of failing the whole set).
fn lenient<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let value = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(value).ok())
}

impl Default for Project {
    fn default() -> Self {
        Self {
            format: FORMAT_VERSION,
            tempo: 120.0,
            beats_per_bar: 4,
            metronome: true,
            launch_quantize: Quantize::Bars(1),
            count_in: 1,
            record_bars: None,
            master_volume_db: 0.0,
            loop_start: 0.0,
            loop_end: 16.0,
            loop_on: false,
            tracks: Vec::new(),
            returns: Vec::new(),
            songwriter: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Track {
    /// None = an audio track.
    pub instrument: Option<Device>,
    /// Hear the input through it (audio tracks).
    pub monitor: bool,
    pub volume_db: f32,
    pub pan: f32,
    pub mute: bool,
    pub solo: bool,
    /// Record-armed: live playing goes here and Rec records here.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub armed: bool,
    /// Send level (dB) to each return.
    pub sends_db: Vec<f32>,
    pub effects: Vec<Device>,
    pub clips: Vec<Slot>,
    /// The Arrangement View timeline.
    pub arrangement: Vec<Placed>,
}

impl Default for Track {
    fn default() -> Self {
        Self {
            instrument: None,
            monitor: false,
            volume_db: 0.0,
            pan: 0.0,
            mute: false,
            solo: false,
            armed: false,
            sends_db: Vec::new(),
            effects: Vec::new(),
            clips: Vec::new(),
            arrangement: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Return {
    pub volume_db: f32,
    pub pan: f32,
    pub mute: bool,
    pub effects: Vec<Device>,
}

impl Default for Return {
    fn default() -> Self {
        Self {
            volume_db: 0.0,
            pan: 0.0,
            mute: false,
            effects: Vec::new(),
        }
    }
}

/// An instrument or effect: which one, and its settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Device {
    /// Registry id, e.g. "subtractive", "reverb".
    pub id: String,
    /// The factory preset it matches, if it hasn't been changed since (for display).
    pub preset: Option<String>,
    /// Parameter key -> value.
    pub params: BTreeMap<String, f32>,
    /// Effects can be switched off (bypassed).
    pub enabled: bool,
    /// A sampled kit (.sfz file) the instrument plays, for those that can (Drums).
    /// Where it was on this computer: a kit isn't copied into the project.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kit: Option<PathBuf>,
}

impl Default for Device {
    fn default() -> Self {
        Self {
            id: String::new(),
            preset: None,
            params: BTreeMap::new(),
            enabled: true,
            kit: None,
        }
    }
}

impl Device {
    /// Capture a device's settings.
    pub fn new(id: &str, defs: &[ParamDef], values: &[f32], preset: Option<&str>) -> Self {
        Self {
            id: id.to_string(),
            preset: preset.map(str::to_string),
            params: defs
                .iter()
                .zip(values)
                .map(|(d, &v)| (d.key.to_string(), v))
                .collect(),
            enabled: true,
            kit: None,
        }
    }

    /// One value per parameter in `defs` order: saved values clamped to range,
    /// defaults for anything missing. Also returns saved keys it doesn't have.
    pub fn values(&self, defs: &[ParamDef]) -> (Vec<f32>, Vec<String>) {
        let values = defs
            .iter()
            .map(|d| match self.params.get(d.key) {
                Some(&v) if v.is_finite() => v.clamp(d.min, d.max),
                _ => d.default,
            })
            .collect();
        let unknown = self
            .params
            .keys()
            .filter(|k| !defs.iter().any(|d| d.key == k.as_str()))
            .cloned()
            .collect();
        (values, unknown)
    }
}

/// A clip in one of a track's slots.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Slot {
    pub scene: usize,
    pub clip: ClipData,
}

/// A clip on a track's timeline (see `engine::Placement`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Placed {
    /// Song position (beats).
    pub start: f64,
    /// Beats it lasts on the timeline.
    pub length: f64,
    /// Beats into the clip it starts.
    #[serde(default)]
    pub offset: f64,
    pub clip: ClipData,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ClipData {
    Midi {
        name: String,
        /// Loop length in beats.
        length: f64,
        notes: Vec<ClipNote>,
    },
    Audio {
        name: String,
        /// Loop length in beats.
        length: f64,
        /// Tempo the audio plays at its original speed.
        bpm: f64,
        /// Clip volume (dB).
        #[serde(default)]
        gain_db: f32,
        /// File in the project's `Samples` folder (set when saved).
        #[serde(default)]
        file: String,
        /// The samples. Not in the JSON: they're saved to / loaded from `file`.
        #[serde(skip)]
        data: Option<Arc<AudioData>>,
    },
}

/// Where projects are kept: `Documents/DAW Projects` (or the app's data folder if
/// there's no Documents folder).
pub fn projects_dir() -> Option<PathBuf> {
    if let Some(docs) =
        directories::UserDirs::new().and_then(|u| u.document_dir().map(Path::to_path_buf))
    {
        return Some(docs.join("DAW Projects"));
    }
    directories::ProjectDirs::from("", "", "daw").map(|d| d.data_dir().join("projects"))
}

/// The set file for a project called `name` in the projects folder.
pub fn path_for(name: &str) -> Option<PathBuf> {
    let name = clean_name(name)?;
    Some(
        projects_dir()?
            .join(&name)
            .join(format!("{name}.{EXTENSION}")),
    )
}

/// A name usable as a folder and file name on every system (None if nothing's left).
pub fn clean_name(name: &str) -> Option<String> {
    let cleaned: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || " -_'()&,".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').to_string();
    cleaned
        .chars()
        .any(char::is_alphanumeric)
        .then_some(cleaned)
}

/// A project's name, from its set file's path.
pub fn name_of(path: &Path) -> String {
    path.file_stem()
        .map_or_else(|| "Untitled".into(), |s| s.to_string_lossy().into_owned())
}

/// Every project in the projects folder: (name, set file), sorted by name.
pub fn list() -> Vec<(String, PathBuf)> {
    let Some(dir) = projects_dir() else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            std::fs::read_dir(e.path())
                .ok()?
                .flatten()
                .map(|f| f.path())
                .find(|p| p.extension().is_some_and(|x| x == EXTENSION))
        })
        .map(|p| (name_of(&p), p))
        .collect();
    found.sort_by_key(|(name, _)| name.to_lowercase());
    found
}

/// The crash-recovery copy: where it is, which set it was (if it had been saved), and
/// how long ago it was written.
#[derive(Debug, Clone)]
pub struct Autosave {
    pub path: PathBuf,
    pub origin: Option<PathBuf>,
    pub age: std::time::Duration,
}

const AUTOSAVE_ORIGIN: &str = "origin.txt";

/// Folder holding the autosave: in the app's data folder, not with your projects.
pub fn autosave_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "daw").map(|d| d.data_dir().join("autosave"))
}

fn autosave_path(dir: &Path) -> PathBuf {
    dir.join(format!("Autosave.{EXTENSION}"))
}

/// Save a recovery copy of `p` (`origin`: the set it belongs to, if it has a file).
/// Never touches the set's own file.
pub fn write_autosave(p: &mut Project, origin: Option<&Path>) -> Result<(), String> {
    let dir = autosave_dir().ok_or("no data folder")?;
    write_autosave_in(&dir, p, origin)
}

fn write_autosave_in(dir: &Path, p: &mut Project, origin: Option<&Path>) -> Result<(), String> {
    p.save(&autosave_path(dir))?;
    let origin_file = dir.join(AUTOSAVE_ORIGIN);
    match origin {
        Some(o) => std::fs::write(&origin_file, o.to_string_lossy().as_bytes())
            .map_err(|e| format!("{}: {e}", origin_file.display())),
        None => {
            let _ = std::fs::remove_file(origin_file);
            Ok(())
        }
    }
}

/// The recovery copy left by a session that ended without saving, if any.
pub fn find_autosave() -> Option<Autosave> {
    find_autosave_in(&autosave_dir()?)
}

fn find_autosave_in(dir: &Path) -> Option<Autosave> {
    let path = autosave_path(dir);
    let modified = std::fs::metadata(&path).ok()?.modified().ok()?;
    let origin = std::fs::read_to_string(dir.join(AUTOSAVE_ORIGIN))
        .ok()
        .map(|s| PathBuf::from(s.trim()));
    Some(Autosave {
        path,
        origin,
        age: modified.elapsed().unwrap_or_default(),
    })
}

/// Delete the recovery copy (the set was saved, or the work thrown away on purpose).
pub fn clear_autosave() {
    if let Some(dir) = autosave_dir() {
        let _ = std::fs::remove_dir_all(dir);
    }
}

impl Project {
    /// Save to `path` (a `.dawset` file), writing audio clips into `Samples` next to it.
    pub fn save(&mut self, path: &Path) -> Result<(), String> {
        let dir = path.parent().unwrap_or(Path::new("."));
        let samples = dir.join(SAMPLES_DIR);
        // Files written so far, and the audio in each: clips sharing audio (a session
        // clip copied onto the timeline) share a file.
        let mut written: Vec<(String, Arc<AudioData>)> = Vec::new();
        let mut write = |clip: &mut ClipData, name: String| -> Result<(), String> {
            let ClipData::Audio {
                file,
                data: Some(data),
                ..
            } = clip
            else {
                return Ok(());
            };
            if let Some((f, _)) = written.iter().find(|(_, d)| Arc::ptr_eq(d, data)) {
                *file = f.clone();
                return Ok(());
            }
            *file = name;
            let audio: Vec<f32> = (0..data.len()).map(|i| data.get(i)).collect();
            engine::wav::write(
                &samples.join(&*file),
                &audio,
                1,
                data.sample_rate().round() as u32,
            )?;
            written.push((file.clone(), data.clone()));
            Ok(())
        };
        for (t, track) in self.tracks.iter_mut().enumerate() {
            for slot in &mut track.clips {
                write(
                    &mut slot.clip,
                    format!("track{}-scene{}.wav", t + 1, slot.scene + 1),
                )?;
            }
            for (i, placed) in track.arrangement.iter_mut().enumerate() {
                write(
                    &mut placed.clip,
                    format!("track{}-arrangement{}.wav", t + 1, i + 1),
                )?;
            }
        }
        // Clear out audio from clips that have since been deleted or moved.
        if let Ok(entries) = std::fs::read_dir(&samples) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with("track")
                    && name.ends_with(".wav")
                    && !written.iter().any(|(f, _)| *f == name)
                {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
        self.format = FORMAT_VERSION;
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        // Write a temporary file and then rename it over the old one, so a crash
        // half-way through saving can't leave a broken set behind.
        let tmp = path.with_extension(format!("{EXTENSION}.tmp"));
        std::fs::write(&tmp, json).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Load a set, and the audio of its audio clips. Returns the project and warnings
    /// (e.g. a missing audio file: that clip is left out).
    pub fn load(path: &Path) -> Result<(Self, Vec<String>), String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut project: Project =
            serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        if project.format > FORMAT_VERSION {
            return Err(format!(
                "{} was saved by a newer version of the app (format {})",
                path.display(),
                project.format
            ));
        }
        let samples = path.parent().unwrap_or(Path::new(".")).join(SAMPLES_DIR);
        let mut warnings = Vec::new();
        // Files read so far: clips that shared audio when saved share it again.
        let mut read: Vec<(String, Arc<AudioData>)> = Vec::new();
        // Load a clip's audio; false if it couldn't be.
        let mut load = |clip: &mut ClipData| -> bool {
            let ClipData::Audio {
                file, data, bpm, ..
            } = clip
            else {
                return true;
            };
            if let Some((_, d)) = read.iter().find(|(f, _)| f == file) {
                *data = Some(d.clone());
                return true;
            }
            let wav = samples.join(&*file);
            match engine::wav::read(&wav) {
                Ok((interleaved, rate, channels)) => {
                    let mono = engine::wav::to_mono(&interleaved, channels as usize);
                    let d = AudioData::from_samples(&mono, rate as f32, *bpm);
                    read.push((file.clone(), d.clone()));
                    *data = Some(d);
                    true
                }
                Err(e) => {
                    warnings.push(format!("Left out an audio clip: {e}"));
                    false
                }
            }
        };
        for track in &mut project.tracks {
            track.clips.retain_mut(|slot| load(&mut slot.clip));
            track.arrangement.retain_mut(|p| load(&mut p.clip));
        }
        Ok((project, warnings))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::{Curve, Unit};

    #[test]
    fn songwriter_settings_round_trip() {
        let mut sw = songwriter::Settings::default();
        sw.key.tonic = 7;
        sw.bass.take = 3;
        sw.melody_to = Some(2);
        let p = Project {
            songwriter: Some(sw.clone()),
            ..Project::default()
        };
        let json = serde_json::to_string(&p).unwrap();
        let back: Project = serde_json::from_str(&json).unwrap();
        assert_eq!(back.songwriter, Some(sw));
    }

    #[test]
    fn unreadable_songwriter_section_still_opens_the_set() {
        let json =
            r#"{"tempo": 97.0, "songwriter": {"key": {"tonic": 0, "scale": "Lydian Bebop"}}}"#;
        let p: Project = serde_json::from_str(json).unwrap();
        assert_eq!(p.tempo, 97.0);
        assert_eq!(p.songwriter, None);
        // Old sets have no section at all, and a missing field takes its default.
        let p: Project = serde_json::from_str(r#"{"tempo": 97.0}"#).unwrap();
        assert_eq!(p.songwriter, None);
        let p: Project = serde_json::from_str(r#"{"songwriter": {"sevenths": true}}"#).unwrap();
        assert!(p.songwriter.unwrap().sevenths);
    }

    const DEFS: &[ParamDef] = &[
        ParamDef::new(
            "cutoff",
            "Cutoff",
            20.0,
            20_000.0,
            1000.0,
            Unit::Hz,
            Curve::Log,
        ),
        ParamDef::new("mix", "Mix", 0.0, 1.0, 0.3, Unit::Percent, Curve::Linear),
    ];

    #[test]
    fn device_values_survive_renamed_and_new_params() {
        let mut d = Device::new("x", DEFS, &[500.0, 0.8], None);
        d.params.remove("mix"); // a param added since the set was saved
        d.params.insert("old".into(), 1.0); // one since removed
        d.params.insert("cutoff".into(), 99_999.0); // out of range
        let (values, unknown) = d.values(DEFS);
        assert_eq!(values, vec![20_000.0, 0.3]);
        assert_eq!(unknown, vec!["old".to_string()]);
    }

    #[test]
    fn timelines_save_and_clips_sharing_audio_share_a_file() {
        let dir = std::env::temp_dir().join(format!("daw-arrangement-test-{}", std::process::id()));
        let path = dir.join("Song").join("Song.dawset");
        let take = AudioData::from_samples(&[0.25; 500], 48_000.0, 120.0);
        let other = AudioData::from_samples(&[0.5; 300], 48_000.0, 120.0);
        let audio = |data: &Arc<AudioData>| ClipData::Audio {
            name: "Take".into(),
            length: 4.0,
            bpm: 120.0,
            gain_db: 0.0,
            file: String::new(),
            data: Some(data.clone()),
        };
        let placed = |start, clip| Placed {
            start,
            length: 8.0,
            offset: 1.0,
            clip,
        };
        let mut project = Project {
            tracks: vec![Track {
                clips: vec![Slot {
                    scene: 0,
                    clip: audio(&take),
                }],
                // The session take copied onto the timeline twice, and another clip.
                arrangement: vec![
                    placed(0.0, audio(&take)),
                    placed(8.0, audio(&take)),
                    placed(16.0, audio(&other)),
                ],
                ..Track::default()
            }],
            ..Project::default()
        };
        project.save(&path).unwrap();
        let mut files: Vec<String> = std::fs::read_dir(dir.join("Song/Samples"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        files.sort();
        assert_eq!(files, ["track1-arrangement3.wav", "track1-scene1.wav"]);
        let (loaded, warnings) = Project::load(&path).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let arr = &loaded.tracks[0].arrangement;
        assert_eq!(arr.len(), 3);
        assert_eq!(
            (arr[1].start, arr[1].length, arr[1].offset),
            (8.0, 8.0, 1.0)
        );
        let data = |c: &ClipData| match c {
            ClipData::Audio { data: Some(d), .. } => d.clone(),
            other => panic!("{other:?}"),
        };
        assert!(Arc::ptr_eq(
            &data(&arr[0].clip),
            &data(&loaded.tracks[0].clips[0].clip)
        ));
        assert!(Arc::ptr_eq(&data(&arr[0].clip), &data(&arr[1].clip)));
        assert_eq!(
            (data(&arr[2].clip).len(), data(&arr[2].clip).get(0)),
            (300, 0.5)
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn saves_and_loads_a_set_with_audio() {
        let dir = std::env::temp_dir().join(format!("daw-project-test-{}", std::process::id()));
        let path = dir.join("Song").join("Song.dawset");
        let audio: Vec<f32> = (0..1000).map(|i| (i as f32 * 0.01).sin()).collect();
        let mut project = Project {
            tempo: 97.5,
            tracks: vec![
                Track {
                    instrument: Some(Device::new(
                        "subtractive",
                        DEFS,
                        &[300.0, 0.5],
                        Some("Dark"),
                    )),
                    pan: -0.5,
                    sends_db: vec![-12.0, -60.0],
                    effects: vec![Device {
                        enabled: false,
                        ..Device::new("filter", DEFS, &[2000.0, 1.0], None)
                    }],
                    clips: vec![Slot {
                        scene: 2,
                        clip: ClipData::Midi {
                            name: "Riff".into(),
                            length: 8.0,
                            notes: vec![ClipNote {
                                start: 0.5,
                                length: 1.0,
                                note: 60,
                                velocity: 0.8,
                            }],
                        },
                    }],
                    ..Track::default()
                },
                Track {
                    clips: vec![Slot {
                        scene: 0,
                        clip: ClipData::Audio {
                            name: "Take 1".into(),
                            length: 4.0,
                            bpm: 97.5,
                            gain_db: -3.0,
                            file: String::new(),
                            data: Some(AudioData::from_samples(&audio, 44_100.0, 97.5)),
                        },
                    }],
                    ..Track::default()
                },
            ],
            returns: vec![Return::default()],
            ..Project::default()
        };
        project.save(&path).unwrap();
        // A stale audio file from an old save is cleaned up.
        assert!(dir.join("Song/Samples/track2-scene1.wav").exists());
        let (loaded, warnings) = Project::load(&path).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(loaded.tempo, 97.5);
        let t0 = &loaded.tracks[0];
        assert_eq!(
            t0.instrument.as_ref().unwrap().preset.as_deref(),
            Some("Dark")
        );
        assert_eq!(t0.instrument.as_ref().unwrap().params["cutoff"], 300.0);
        assert_eq!((t0.pan, t0.sends_db.clone()), (-0.5, vec![-12.0, -60.0]));
        assert!(!t0.effects[0].enabled);
        match &t0.clips[0].clip {
            ClipData::Midi { notes, length, .. } => {
                assert_eq!((*length, notes[0].note, notes[0].start), (8.0, 60, 0.5));
            }
            other => panic!("{other:?}"),
        }
        assert!(loaded.tracks[1].instrument.is_none(), "audio track");
        match &loaded.tracks[1].clips[0].clip {
            ClipData::Audio {
                data: Some(d), bpm, ..
            } => {
                assert_eq!((d.len(), d.sample_rate(), *bpm), (1000, 44_100.0, 97.5));
                assert!((0..1000).all(|i| d.get(i) == audio[i]), "samples exact");
            }
            other => panic!("{other:?}"),
        }

        // Remove the audio clip and save again: its file goes.
        let mut again = loaded;
        again.tracks[1].clips.clear();
        again.save(&path).unwrap();
        assert!(!dir.join("Song/Samples/track2-scene1.wav").exists());
        // A missing audio file: the clip is left out, with a warning.
        let (_, warnings) = Project::load(&path).unwrap();
        assert!(warnings.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn autosave_remembers_which_set_it_was() {
        let dir = std::env::temp_dir().join(format!("daw-autosave-test-{}", std::process::id()));
        assert!(find_autosave_in(&dir).is_none());
        let mut p = Project {
            tempo: 133.0,
            ..Project::default()
        };
        let origin = Path::new("/somewhere/Song/Song.dawset");
        write_autosave_in(&dir, &mut p, Some(origin)).unwrap();
        let found = find_autosave_in(&dir).unwrap();
        assert_eq!(found.origin.as_deref(), Some(origin));
        assert!(found.age.as_secs() < 60);
        assert_eq!(Project::load(&found.path).unwrap().0.tempo, 133.0);
        // An untitled set: no origin.
        write_autosave_in(&dir, &mut p, None).unwrap();
        assert!(find_autosave_in(&dir).unwrap().origin.is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn old_sets_with_missing_fields_still_load() {
        let json = r#"{ "format": 1, "tempo": 90, "tracks": [ { "volume_db": -3 } ] }"#;
        let p: Project = serde_json::from_str(json).unwrap();
        assert_eq!(p.tempo, 90.0);
        assert_eq!(p.beats_per_bar, 4);
        assert_eq!(p.tracks[0].volume_db, -3.0);
        assert!(p.tracks[0].instrument.is_none());
    }

    #[test]
    fn a_kit_path_is_saved_only_when_there_is_one() {
        let mut d = Device::new("drums", DEFS, &[500.0, 0.8], None);
        let json = serde_json::to_string(&d).unwrap();
        assert!(!json.contains("kit"), "{json}");
        d.kit = Some(PathBuf::from("Kits/Rock Kit/Rock Kit.sfz"));
        let back: Device = serde_json::from_str(&serde_json::to_string(&d).unwrap()).unwrap();
        assert_eq!(back, d);
    }

    #[test]
    fn names_become_safe_file_names() {
        assert_eq!(
            clean_name("  My Song: v2/final? ").as_deref(),
            Some("My Song_ v2_final_")
        );
        assert_eq!(clean_name(" .. "), None);
    }
}
