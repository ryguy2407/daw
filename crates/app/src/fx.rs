//! A track's effect chain in the UI: the effects listed top to bottom in the order the
//! sound goes through them, each with an on/off switch, preset menu, knobs (generated
//! from its parameters, like instruments'), and buttons to move or remove it.

use effects::{EFFECTS, EffectInfo};
use eframe::egui;
use engine::{Command, Effect, HostShared, MAX_EFFECTS, preset_values};

use crate::knob::knob;
use crate::track::TrackUi;

/// One effect on a track (the UI's copy of its settings).
pub struct EffectUi {
    pub info: &'static EffectInfo,
    pub values: Vec<f32>,
    pub enabled: bool,
    /// The factory preset it matches (None once a knob has moved).
    preset: Option<usize>,
}

impl EffectUi {
    pub fn new(info: &'static EffectInfo) -> Self {
        Self {
            info,
            values: info.params.iter().map(|p| p.default).collect(),
            enabled: true,
            preset: None,
        }
    }

    /// With one of its factory presets (by name; defaults if there's no such preset).
    pub fn with_preset(info: &'static EffectInfo, name: &str) -> Self {
        let mut fx = Self::new(info);
        if let Some(p) = info.presets.iter().position(|p| p.name == name) {
            let values = &mut fx.values;
            preset_values(info.params, &info.presets[p], |id, v| values[id] = v);
            fx.preset = Some(p);
        }
        fx
    }

    /// For saving in a project.
    pub fn to_device(&self) -> project::Device {
        let preset = self.preset.map(|p| self.info.presets[p].name);
        project::Device {
            enabled: self.enabled,
            ..project::Device::new(self.info.id, self.info.params, &self.values, preset)
        }
    }

    /// From a loaded project. Errors if the effect doesn't exist (any more).
    pub fn from_device(d: &project::Device) -> Result<Self, String> {
        let info =
            effects::find(&d.id).ok_or_else(|| format!("Unknown effect '{}' left out", d.id))?;
        let (values, _) = d.values(info.params);
        Ok(Self {
            info,
            values,
            enabled: d.enabled,
            preset: d
                .preset
                .as_deref()
                .and_then(|name| info.presets.iter().position(|p| p.name == name)),
        })
    }

    /// A new instance with these settings, to hand to the engine.
    pub fn build(&self, sample_rate: f32) -> Box<dyn Effect> {
        let mut fx = (self.info.create)(sample_rate);
        for (id, &v) in self.values.iter().enumerate() {
            fx.set_param(id, v);
        }
        fx
    }
}

/// What was clicked, applied after drawing (the list can't change while it's drawn).
enum Action {
    Add(&'static EffectInfo),
    Toggle(usize),
    Remove(usize),
    Move(usize, usize),
    Preset(usize, usize),
}

impl TrackUi {
    /// The effects section of the track editor.
    pub fn effects_ui(&mut self, ui: &mut egui::Ui, shared: &HostShared, sample_rate: Option<f32>) {
        chain_ui(ui, self.slot, &mut self.effects, false, shared, sample_rate);
    }
}

/// Make an effect fully wet (its "mix" parameter, if it has one, at 100 %), as effects
/// on a return track should be: the dry sound is already heard through the tracks.
pub fn make_wet(fx: &mut EffectUi) {
    if let Some(i) = fx.info.params.iter().position(|p| p.key == "mix") {
        fx.values[i] = 1.0;
    }
}

/// The effect chain of mixer channel `channel` (a track or a return). `wet`: a
/// return's chain (new effects and presets are made fully wet). With no audio device
/// open (`sample_rate` None) only the UI's copy changes; it's sent when one opens.
pub fn chain_ui(
    ui: &mut egui::Ui,
    channel: usize,
    effects: &mut Vec<EffectUi>,
    wet: bool,
    shared: &HostShared,
    sample_rate: Option<f32>,
) {
    let mut action = None;
    let count = effects.len();
    let (track, live) = (channel, sample_rate.is_some());
    for (i, fx) in effects.iter_mut().enumerate() {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.horizontal(|ui| {
                let label = if fx.enabled { "On" } else { "Off" };
                if ui
                    .toggle_value(&mut fx.enabled, label)
                    .on_hover_text("Switch this effect on or off")
                    .changed()
                {
                    action = Some(Action::Toggle(i));
                }
                ui.strong(fx.info.name).on_hover_text(fx.info.description);
                let shown = fx.preset.map_or("(custom)", |p| fx.info.presets[p].name);
                egui::ComboBox::from_id_salt(("fx preset", track, i))
                    .selected_text(shown)
                    .show_ui(ui, |ui| {
                        for (p, preset) in fx.info.presets.iter().enumerate() {
                            if ui
                                .selectable_label(fx.preset == Some(p), preset.name)
                                .clicked()
                            {
                                action = Some(Action::Preset(i, p));
                            }
                        }
                    });
                if ui
                    .add_enabled(i > 0, egui::Button::new("▲"))
                    .on_hover_text("Move earlier in the chain")
                    .clicked()
                {
                    action = Some(Action::Move(i, i - 1));
                }
                if ui
                    .add_enabled(i + 1 < count, egui::Button::new("▼"))
                    .on_hover_text("Move later in the chain")
                    .clicked()
                {
                    action = Some(Action::Move(i, i + 1));
                }
                if ui.button("✕").on_hover_text("Remove this effect").clicked() {
                    action = Some(Action::Remove(i));
                }
            });
            ui.horizontal_wrapped(|ui| {
                for (id, def) in fx.info.params.iter().enumerate() {
                    if knob(ui, def, &mut fx.values[id]) {
                        if live {
                            shared.send(Command::SetEffectParam {
                                track,
                                index: i,
                                id,
                                value: fx.values[id],
                            });
                        }
                        fx.preset = None;
                    }
                }
            });
        });
    }
    if count < MAX_EFFECTS {
        egui::ComboBox::from_id_salt(("add fx", channel))
            .selected_text("+ Effect")
            .show_ui(ui, |ui| {
                for info in EFFECTS {
                    if ui
                        .selectable_label(false, info.name)
                        .on_hover_text(info.description)
                        .clicked()
                    {
                        action = Some(Action::Add(info));
                    }
                }
            });
    }
    if let Some(a) = action {
        apply_action(a, channel, effects, wet, shared, sample_rate);
    }
}

fn apply_action(
    action: Action,
    track: usize,
    effects: &mut Vec<EffectUi>,
    wet: bool,
    shared: &HostShared,
    sample_rate: Option<f32>,
) {
    let live = sample_rate.is_some();
    match action {
        Action::Add(info) => {
            let mut fx = EffectUi::new(info);
            if wet {
                make_wet(&mut fx);
            }
            let index = effects.len();
            if let Some(sr) = sample_rate {
                shared.send(Command::InsertEffect {
                    track,
                    index,
                    effect: fx.build(sr),
                });
            }
            effects.push(fx);
        }
        Action::Toggle(i) => {
            if live {
                let on = effects[i].enabled;
                shared.send(Command::SetEffectEnabled {
                    track,
                    index: i,
                    on,
                });
            }
        }
        Action::Remove(i) => {
            effects.remove(i);
            if live {
                shared.send(Command::RemoveEffect { track, index: i });
            }
        }
        Action::Move(from, to) => {
            let fx = effects.remove(from);
            effects.insert(to, fx);
            if live {
                shared.send(Command::MoveEffect { track, from, to });
            }
        }
        Action::Preset(i, p) => {
            let fx = &mut effects[i];
            let values = &mut fx.values;
            preset_values(fx.info.params, &fx.info.presets[p], |id, v| values[id] = v);
            if wet {
                make_wet(fx);
            }
            fx.preset = Some(p);
            if live {
                for (id, &value) in fx.values.iter().enumerate() {
                    shared.send(Command::SetEffectParam {
                        track,
                        index: i,
                        id,
                        value,
                    });
                }
            }
        }
    }
}
