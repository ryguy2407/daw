//! Wiring a grid controller (see `crate::controller`) to the Session View: presses
//! become the same actions as clicks in the grid, and each frame the pad lights are
//! updated to match it.

use std::sync::atomic::Ordering;

use eframe::egui;
use engine::{Clip, ClipState, Command, RecordState};

use super::DawApp;
use crate::controller::{self, Action, Controller, GRID, Light, Spot};
use crate::track::{self, SCENES};

impl DawApp {
    pub(super) fn refresh_controllers(&mut self) {
        // If MIDI itself is unavailable, the MIDI row above already says so.
        self.controller_ports = controller::list().unwrap_or_default();
    }

    pub(super) fn connect_controller(&mut self, port: Option<String>, ctx: &egui::Context) {
        self.controller = None; // let the old one go first (its lights go off)
        self.controller_error = None;
        if let Some(port) = &port {
            match Controller::connect(port, ctx.clone()) {
                Ok(c) => self.controller = Some(c),
                Err(e) => self.controller_error = Some(e),
            }
        }
        self.controller_selected = port;
    }

    /// The "Controller:" row in the setup section.
    pub(super) fn controller_row(&mut self, ui: &mut egui::Ui) {
        let mut chosen = None;
        ui.horizontal(|ui| {
            ui.label("Controller:");
            let current = self.controller_selected.as_deref().unwrap_or("None");
            egui::ComboBox::from_id_salt("controller")
                .selected_text(current)
                .width(260.0)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(self.controller_selected.is_none(), "None")
                        .clicked()
                    {
                        chosen = Some(None);
                    }
                    for port in &self.controller_ports {
                        let selected = self.controller_selected.as_ref() == Some(port);
                        if ui.selectable_label(selected, port).clicked() {
                            chosen = Some(Some(port.clone()));
                        }
                    }
                });
            if ui.button("Refresh").clicked() {
                self.refresh_controllers();
            }
            match &self.controller {
                Some(c) => ui.weak(format!("{}: pads launch clips", c.model.name())),
                None if self.controller_ports.is_empty() => {
                    ui.weak("none found (APC Mini / mk2, Launchpad Mini MK3 / X / Pro MK3)")
                }
                None => ui.weak(""),
            };
        });
        if let Some(port) = chosen {
            self.connect_controller(port, ui.ctx());
        }
        if let Some(e) = &self.controller_error {
            ui.colored_label(ui.visuals().warn_fg_color, e);
        }
    }

    /// Handle presses and update the lights. Call every frame.
    pub(super) fn update_controller(&mut self) {
        let Some(actions) = self.controller.as_ref().map(Controller::actions) else {
            return;
        };
        for action in actions {
            self.controller_action(action);
        }
        self.update_lights();
    }

    fn controller_action(&mut self, action: Action) {
        match action {
            Action::Pad { track: i, scene } if i < self.tracks.len() && scene < SCENES => {
                let slot = self.tracks[i].slot;
                self.selected_clip = Some((slot, scene));
                if i != self.current {
                    self.select_track(i);
                }
                // Like Ableton: a clip launches; an empty pad stops the track.
                let cmd = if self.tracks[i].clips[scene].is_some() {
                    Command::LaunchClip {
                        track: slot,
                        slot: scene,
                    }
                } else {
                    Command::StopClip { track: slot }
                };
                self.shared.send(cmd);
            }
            Action::Scene(scene) if scene < SCENES => {
                self.shared.send(Command::LaunchScene(scene));
            }
            Action::StopTrack(i) if i < self.tracks.len() => {
                let slot = self.tracks[i].slot;
                self.shared.send(Command::StopClip { track: slot });
            }
            Action::Fader { track: i, value } if i < self.tracks.len() => {
                let t = &mut self.tracks[i];
                t.volume_db = fader_db(value);
                self.shared.send(Command::SetTrackVolume {
                    track: t.slot,
                    gain: t.gain(),
                });
            }
            _ => {}
        }
    }

    fn update_lights(&mut self) {
        let rec = RecordState::unpack(self.shared.record_state.load(Ordering::Relaxed));
        let Some(c) = self.controller.as_mut() else {
            return;
        };
        for i in 0..GRID {
            let t = self.tracks.get(i);
            let state = t.map(|t| {
                ClipState::unpack(self.shared.clip_states[t.slot].load(Ordering::Relaxed))
            });
            for scene in 0..GRID {
                let light = match (t, state) {
                    (Some(t), Some(state)) if scene < SCENES => {
                        let recording = rec.filter(|r| r.track == t.slot && r.slot == scene);
                        match (&t.clips[scene], recording) {
                            (_, Some(r)) if r.started => Light::Recording,
                            (_, Some(_)) => Light::RecordQueued,
                            (None, _) => Light::Off,
                            (Some(_), _) if state.pending == Some(Some(scene)) => Light::Queued,
                            (Some(_), _) if state.playing == Some(scene) => Light::Playing,
                            (Some(Clip::Midi(_)), _) => Light::Midi,
                            (Some(Clip::Audio(_)), _) => Light::Audio,
                        }
                    }
                    _ => Light::Off,
                };
                c.set(Spot::Pad { track: i, scene }, light);
            }
            let stop = match state {
                Some(s) if s.pending == Some(None) && s.playing.is_some() => Light::Blink,
                Some(s) if s.playing.is_some() => Light::On,
                _ => Light::Off,
            };
            c.set(Spot::Stop(i), stop);
            let any = i < SCENES && self.tracks.iter().any(|t| t.clips[i].is_some());
            c.set(Spot::Scene(i), if any { Light::On } else { Light::Off });
        }
    }
}

/// Fader position (0..=127) to track volume: bottom = silent, top = +6 dB, about
/// three-quarters up = 0 dB.
fn fader_db(value: u8) -> f32 {
    if value == 0 {
        return track::MIN_DB;
    }
    let x = value as f32 / 127.0;
    (track::MAX_DB + 40.0 * x.log10()).max(track::MIN_DB)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fader_covers_silent_to_plus_six() {
        assert_eq!(fader_db(0), track::MIN_DB);
        assert!((fader_db(127) - 6.0).abs() < 1e-4);
        let zero_db = (0..=127u8)
            .min_by(|&a, &b| fader_db(a).abs().total_cmp(&fader_db(b).abs()))
            .unwrap();
        assert!((85..=95).contains(&zero_db), "0 dB at {zero_db}");
        assert!((1..=127).all(|v| fader_db(v) >= fader_db(v - 1)));
    }
}
