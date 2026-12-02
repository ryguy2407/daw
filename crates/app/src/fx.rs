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
    /// The effects section of the track editor. With no audio device open
    /// (`sample_rate` None) only the UI's copy changes; it's sent when one opens.
    pub fn effects_ui(&mut self, ui: &mut egui::Ui, shared: &HostShared, sample_rate: Option<f32>) {
        let mut action = None;
        let count = self.effects.len();
        let (track, live) = (self.slot, sample_rate.is_some());
        for (i, fx) in self.effects.iter_mut().enumerate() {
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
            egui::ComboBox::from_id_salt(("add fx", self.slot))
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
            self.apply_effect_action(a, shared, sample_rate);
        }
    }

    fn apply_effect_action(
        &mut self,
        action: Action,
        shared: &HostShared,
        sample_rate: Option<f32>,
    ) {
        let track = self.slot;
        let live = sample_rate.is_some();
        match action {
            Action::Add(info) => {
                let fx = EffectUi::new(info);
                let index = self.effects.len();
                if let Some(sr) = sample_rate {
                    shared.send(Command::InsertEffect {
                        track,
                        index,
                        effect: fx.build(sr),
                    });
                }
                self.effects.push(fx);
            }
            Action::Toggle(i) => {
                if live {
                    let on = self.effects[i].enabled;
                    shared.send(Command::SetEffectEnabled {
                        track,
                        index: i,
                        on,
                    });
                }
            }
            Action::Remove(i) => {
                self.effects.remove(i);
                if live {
                    shared.send(Command::RemoveEffect { track, index: i });
                }
            }
            Action::Move(from, to) => {
                let fx = self.effects.remove(from);
                self.effects.insert(to, fx);
                if live {
                    shared.send(Command::MoveEffect { track, from, to });
                }
            }
            Action::Preset(i, p) => {
                let fx = &mut self.effects[i];
                let values = &mut fx.values;
                preset_values(fx.info.params, &fx.info.presets[p], |id, v| values[id] = v);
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
}
