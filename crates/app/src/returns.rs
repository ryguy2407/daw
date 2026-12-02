//! Return tracks (A, B): shared effects, like one reverb for the whole band. Each track
//! sends some of its sound to them (the A/B values under the track); what a return
//! receives goes through its effects (fully wet) and into the mix at its own volume.

use effects::EffectInfo;
use eframe::egui;
use engine::{Host, HostShared, MAX_RETURNS, return_channel};

use crate::fx::{EffectUi, chain_ui, make_wet};
use crate::meter::Meter;

pub struct ReturnUi {
    /// 0 = A, 1 = B.
    pub index: usize,
    pub effects: Vec<EffectUi>,
    pub volume_db: f32,
    pub pan: f32,
    pub muted: bool,
    pub meter: Meter,
}

/// "A", "B", ...
pub fn letter(index: usize) -> char {
    (b'A' + index as u8) as char
}

impl ReturnUi {
    /// A return holding one effect with one of its presets, fully wet.
    pub fn new(index: usize, info: &'static EffectInfo, preset: &str) -> Self {
        let mut fx = EffectUi::with_preset(info, preset);
        make_wet(&mut fx);
        Self {
            index,
            effects: vec![fx],
            volume_db: 0.0,
            pan: 0.0,
            muted: false,
            meter: Meter::default(),
        }
    }

    /// The default returns: A = reverb, B = delay (like Ableton's default set).
    pub fn defaults() -> Vec<Self> {
        let find = |id| effects::find(id).expect("built-in effect");
        let all = [
            Self::new(0, find("reverb"), "Hall"),
            Self::new(1, find("delay"), "Dotted Eighth"),
        ];
        all.into_iter().take(MAX_RETURNS).collect()
    }

    pub fn to_file(&self) -> project::Return {
        project::Return {
            volume_db: self.volume_db,
            pan: self.pan,
            mute: self.muted,
            effects: self.effects.iter().map(EffectUi::to_device).collect(),
        }
    }

    /// From a loaded project; problems (e.g. an unknown effect) go into `warnings`.
    pub fn from_file(index: usize, r: &project::Return, warnings: &mut Vec<String>) -> Self {
        let effects = r
            .effects
            .iter()
            .filter_map(|d| EffectUi::from_device(d).map_err(|e| warnings.push(e)).ok())
            .collect();
        Self {
            index,
            effects,
            volume_db: r.volume_db,
            pan: r.pan,
            muted: r.mute,
            meter: Meter::default(),
        }
    }

    /// Its mixer channel in the engine.
    pub fn channel(&self) -> usize {
        return_channel(self.index)
    }

    /// "A Reverb", or "A Return" while it has no effects.
    pub fn name(&self) -> String {
        let what = self.effects.first().map_or("Return", |fx| fx.info.name);
        format!("{} {what}", letter(self.index))
    }

    pub fn gain(&self) -> f32 {
        crate::track::db_to_gain(self.volume_db)
    }

    /// Put it on a fresh host, before it starts.
    pub fn set_up(&self, host: &mut Host, sample_rate: f32) {
        let ch = self.channel();
        host.set_track_volume(ch, self.gain());
        host.set_track_pan(ch, self.pan);
        host.set_track_mute(ch, self.muted);
        for (i, fx) in self.effects.iter().enumerate() {
            let _ = host.insert_effect(ch, i, fx.build(sample_rate));
            host.set_effect_enabled(ch, i, fx.enabled);
        }
    }

    pub fn read_meter(&mut self, shared: &HostShared, now: f64) {
        self.meter.update(&shared.track_peaks[self.channel()], now);
    }

    /// The editor shown when the return is selected: its effects.
    pub fn editor_ui(&mut self, ui: &mut egui::Ui, shared: &HostShared, sample_rate: Option<f32>) {
        ui.strong(format!("Return {}", letter(self.index)));
        ui.weak(
            "Tracks send sound here with their A/B values. Effects on a return are fully \
             wet: the dry sound is already heard through the tracks.",
        );
        ui.add_space(4.0);
        chain_ui(
            ui,
            self.channel(),
            &mut self.effects,
            true,
            shared,
            sample_rate,
        );
    }
}
