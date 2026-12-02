//! Grid controllers (Akai APC Mini, Novation Launchpad): their 8x8 pads mirror the clip
//! grid (column = track, row = scene). Pressing a pad launches that clip, the side
//! buttons launch scenes, and the pad lights show what's playing.
//!
//! A controller talks MIDI both ways: pressing a pad sends a note-on, and the computer
//! sends note-ons back to light the pads (the velocity picks the colour). Each model
//! numbers its pads differently, so this file holds a small table per model. The
//! Launchpads also need a SysEx message ("system exclusive": a manufacturer-specific
//! message) to switch them into *programmer mode*, where every pad is ours to light.
//!
//! The protocol part (`Model`, `decode`, `encode`) is plain functions, unit-tested
//! below; `Controller` is the live connection.

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver};

use eframe::egui;
use midir::{Ignore, MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};

/// Pads per side of the grid.
pub const GRID: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Model {
    ApcMini,
    ApcMiniMk2,
    LaunchpadMiniMk3,
    LaunchpadX,
    LaunchpadProMk3,
}

impl Model {
    /// Recognise a controller from its MIDI port name. Some devices have two ports
    /// (e.g. Launchpads have a "DAW" one and a "MIDI" one); only the right one matches.
    pub fn detect(port_name: &str) -> Option<Self> {
        let n = port_name.to_lowercase();
        // Windows names a device's second port "MIDIIN2 (...)" / "MIDIOUT2 (...)".
        if n.contains("midiin2") || n.contains("midiout2") || n.contains("daw") {
            return None;
        }
        if n.contains("apc mini") || n.contains("apc_mini") {
            if n.contains("notes") {
                return None; // the mk2's second port, for its note mode
            }
            return Some(if n.contains("mk2") {
                Model::ApcMiniMk2
            } else {
                Model::ApcMini
            });
        }
        let launchpad = |short: &str, long: &str| n.contains(short) || n.contains(long);
        if launchpad("lpminimk3", "launchpad mini mk3") {
            Some(Model::LaunchpadMiniMk3)
        } else if launchpad("lpx", "launchpad x") {
            Some(Model::LaunchpadX)
        } else if launchpad("lppromk3", "launchpad pro mk3") {
            Some(Model::LaunchpadProMk3)
        } else {
            None
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Model::ApcMini => "APC Mini",
            Model::ApcMiniMk2 => "APC Mini mk2",
            Model::LaunchpadMiniMk3 => "Launchpad Mini MK3",
            Model::LaunchpadX => "Launchpad X",
            Model::LaunchpadProMk3 => "Launchpad Pro MK3",
        }
    }

    fn is_launchpad(self) -> bool {
        matches!(
            self,
            Model::LaunchpadMiniMk3 | Model::LaunchpadX | Model::LaunchpadProMk3
        )
    }

    /// SysEx to switch programmer mode on (true) or off.
    fn programmer_mode(self, on: bool) -> Option<[u8; 9]> {
        let id = match self {
            Model::LaunchpadX => 0x0C,
            Model::LaunchpadMiniMk3 => 0x0D,
            Model::LaunchpadProMk3 => 0x0E,
            Model::ApcMini | Model::ApcMiniMk2 => return None,
        };
        // F0 = start of SysEx, 00 20 29 = Novation, 02 id = device, 0E = mode, F7 = end.
        Some([0xF0, 0x00, 0x20, 0x29, 0x02, id, 0x0E, on as u8, 0xF7])
    }
}

/// Something pressed on the controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// A grid pad: column `track`, row `scene` (0 = top).
    Pad { track: usize, scene: usize },
    /// A scene launch button (right-hand column).
    Scene(usize),
    /// A track's stop button (APC: the row under the grid; Launchpad: the top row).
    StopTrack(usize),
    /// A fader moved (APC): 0..=127.
    Fader { track: usize, value: u8 },
}

/// A light on the controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Spot {
    Pad { track: usize, scene: usize },
    Scene(usize),
    Stop(usize),
}

/// What a light should show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Light {
    Off,
    /// Holds a MIDI clip (stopped).
    Midi,
    /// Holds an audio clip (stopped).
    Audio,
    Playing,
    /// Waiting for the bar to launch (or stop): flashes.
    Queued,
    Recording,
    /// Waiting to record (count-in): flashes.
    RecordQueued,
    /// A button that's simply lit (scene with clips, track playing).
    On,
    /// A button flashing (stop pending).
    Blink,
}

/// Turn a MIDI message from the controller into an action (presses only; releases
/// and anything else are ignored).
pub fn decode(model: Model, msg: &[u8]) -> Option<Action> {
    let (&status, data) = msg.split_first()?;
    let (n, value) = (*data.first()? as usize, *data.get(1)?);
    let kind = status & 0xF0;
    if model.is_launchpad() {
        // Programmer mode: pads are notes 11..88 (row 1 = bottom, column 1 = left);
        // the right-hand column is CC 19, 29 ... 89; the top row is CC 91..98.
        let (row, col) = (n / 10, n % 10);
        return match kind {
            0x90 if value > 0 && (1..=8).contains(&row) && (1..=8).contains(&col) => {
                Some(Action::Pad {
                    track: col - 1,
                    scene: 8 - row,
                })
            }
            0xB0 if value > 0 && (1..=8).contains(&row) && col == 9 => Some(Action::Scene(8 - row)),
            0xB0 if value > 0 && (91..=98).contains(&n) => Some(Action::StopTrack(n - 91)),
            _ => None,
        };
    }
    // APC Mini: pads are notes 0..63 from the bottom-left; faders are CC 48..55.
    let (stop, scene) = match model {
        Model::ApcMiniMk2 => (100, 112),
        _ => (64, 82),
    };
    match kind {
        0x90 if value > 0 && n < 64 => Some(Action::Pad {
            track: n % 8,
            scene: 7 - n / 8,
        }),
        0x90 if value > 0 && (stop..stop + 8).contains(&n) => Some(Action::StopTrack(n - stop)),
        0x90 if value > 0 && (scene..scene + 8).contains(&n) => Some(Action::Scene(n - scene)),
        0xB0 if (48..56).contains(&n) => Some(Action::Fader {
            track: n - 48,
            value,
        }),
        _ => None,
    }
}

/// MIDI messages that set one light (one or two messages; unused ones are empty).
pub fn encode(model: Model, spot: Spot, light: Light) -> [Option<[u8; 3]>; 2] {
    match model {
        Model::ApcMini => {
            // One message; the velocity picks the colour: 1 green, 3 red, 5 yellow,
            // and one more makes it blink. Side buttons have one colour: 1 on, 2 blink.
            let note = match spot {
                Spot::Pad { track, scene } => (7 - scene) * 8 + track,
                Spot::Stop(t) => 64 + t,
                Spot::Scene(s) => 82 + s,
            } as u8;
            let vel = match (spot, light) {
                (_, Light::Off) => 0,
                (Spot::Pad { .. }, Light::Midi | Light::Audio) => 5,
                (Spot::Pad { .. }, Light::Playing | Light::On) => 1,
                (Spot::Pad { .. }, Light::Queued | Light::Blink) => 2,
                (Spot::Pad { .. }, Light::Recording) => 3,
                (Spot::Pad { .. }, Light::RecordQueued) => 4,
                (_, Light::Queued | Light::Blink | Light::RecordQueued) => 2,
                (_, _) => 1,
            };
            [Some([0x90, note, vel]), None]
        }
        Model::ApcMiniMk2 => match spot {
            Spot::Pad { track, scene } => {
                // Colour from the palette in the velocity; the channel picks the
                // behaviour: 6 = full brightness, 14 = blinking.
                let note = ((7 - scene) * 8 + track) as u8;
                let (colour, blink) = colour(light);
                let status = if blink { 0x9E } else { 0x96 };
                [Some([status, note, colour]), None]
            }
            Spot::Stop(t) => [Some([0x90, 100 + t as u8, button(light)]), None],
            Spot::Scene(s) => [Some([0x90, 112 + s as u8, button(light)]), None],
        },
        _ => {
            // Launchpad programmer mode. Channel 1 sets a colour; channel 2 flashes
            // between that and another colour, so a flash is "off" then "flash colour".
            let (colour, blink) = colour(light);
            let (status, number) = match spot {
                Spot::Pad { track, scene } => (0x90, (8 - scene) * 10 + track + 1),
                Spot::Scene(s) => (0xB0, (8 - s) * 10 + 9),
                Spot::Stop(t) => (0xB0, 91 + t),
            };
            let number = number as u8;
            if blink {
                [
                    Some([status, number, 0]),
                    Some([status + 1, number, colour]),
                ]
            } else {
                [Some([status, number, colour]), None]
            }
        }
    }
}

/// (Palette colour, flashing) for the RGB controllers. The Launchpads and the APC
/// Mini mk2 share these palette numbers.
fn colour(light: Light) -> (u8, bool) {
    const RED: u8 = 5;
    const ORANGE: u8 = 9;
    const GREEN: u8 = 21;
    const BLUE: u8 = 45;
    const WHITE: u8 = 3;
    match light {
        Light::Off => (0, false),
        Light::Midi => (BLUE, false),
        Light::Audio => (ORANGE, false),
        Light::Playing => (GREEN, false),
        Light::Queued => (GREEN, true),
        Light::Recording => (RED, false),
        Light::RecordQueued => (RED, true),
        Light::On => (WHITE, false),
        Light::Blink => (RED, true),
    }
}

/// Single-colour buttons: 0 off, 1 on, 2 blink.
fn button(light: Light) -> u8 {
    match light {
        Light::Off => 0,
        Light::Queued | Light::RecordQueued | Light::Blink => 2,
        _ => 1,
    }
}

/// MIDI input port names that look like a supported controller.
pub fn list() -> Result<Vec<String>, String> {
    let input = MidiInput::new("daw-controller").map_err(|e| e.to_string())?;
    Ok(input
        .ports()
        .iter()
        .filter_map(|p| input.port_name(p).ok())
        .filter(|name| Model::detect(name).is_some())
        .collect())
}

/// A connected controller. Dropping it turns its lights off and lets it go.
pub struct Controller {
    pub model: Model,
    _input: MidiInputConnection<()>,
    output: MidiOutputConnection,
    actions: Receiver<Action>,
    /// What each light was last set to, so only changes are sent.
    lights: HashMap<Spot, Light>,
}

impl Controller {
    /// Connect to the controller on input port `port_name` (and its matching output).
    /// Each press wakes the UI (`ctx`) so it's handled straight away.
    pub fn connect(port_name: &str, ctx: egui::Context) -> Result<Self, String> {
        let model = Model::detect(port_name)
            .ok_or_else(|| format!("'{port_name}' isn't a supported controller"))?;
        let mut input = MidiInput::new("daw-controller").map_err(|e| e.to_string())?;
        input.ignore(Ignore::All);
        let in_port = input
            .ports()
            .into_iter()
            .find(|p| input.port_name(p).ok().as_deref() == Some(port_name))
            .ok_or_else(|| format!("MIDI port '{port_name}' not found"))?;
        let output = MidiOutput::new("daw-controller").map_err(|e| e.to_string())?;
        // The output usually has the same name; otherwise take any of the same model.
        let out_ports = output.ports();
        let name_of = |p| output.port_name(p).unwrap_or_default();
        let out_port = out_ports
            .iter()
            .find(|p| name_of(p) == port_name)
            .or_else(|| {
                out_ports
                    .iter()
                    .find(|p| Model::detect(&name_of(p)) == Some(model))
            })
            .ok_or("its MIDI output (for the lights) wasn't found")?
            .clone();
        let mut output = output
            .connect(&out_port, "daw-controller-out")
            .map_err(|e| e.to_string())?;
        if let Some(sysex) = model.programmer_mode(true) {
            output.send(&sysex).map_err(|e| e.to_string())?;
        }
        // midir calls this on its own thread; pass presses to the UI through a channel
        // (a queue between threads) and wake it up.
        let (tx, actions) = mpsc::channel();
        let input = input
            .connect(
                &in_port,
                "daw-controller-in",
                move |_t, msg, _| {
                    if let Some(action) = decode(model, msg) {
                        let _ = tx.send(action);
                        ctx.request_repaint();
                    }
                },
                (),
            )
            .map_err(|e| e.to_string())?;
        let mut c = Self {
            model,
            _input: input,
            output,
            actions,
            lights: HashMap::new(),
        };
        c.all_off();
        Ok(c)
    }

    /// Presses since last time.
    pub fn actions(&self) -> Vec<Action> {
        self.actions.try_iter().collect()
    }

    /// Set a light (sent only if it changed).
    pub fn set(&mut self, spot: Spot, light: Light) {
        if self.lights.get(&spot) == Some(&light) {
            return;
        }
        self.lights.insert(spot, light);
        for msg in encode(self.model, spot, light).into_iter().flatten() {
            let _ = self.output.send(&msg);
        }
    }

    fn all_off(&mut self) {
        for i in 0..GRID {
            for scene in 0..GRID {
                self.lights.remove(&Spot::Pad { track: i, scene });
                self.set(Spot::Pad { track: i, scene }, Light::Off);
            }
            for spot in [Spot::Scene(i), Spot::Stop(i)] {
                self.lights.remove(&spot);
                self.set(spot, Light::Off);
            }
        }
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        self.all_off();
        if let Some(sysex) = self.model.programmer_mode(false) {
            let _ = self.output.send(&sysex);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_controllers_by_port_name() {
        let cases = [
            ("APC MINI", Some(Model::ApcMini)),
            ("APC MINI:APC MINI MIDI 1 28:0", Some(Model::ApcMini)),
            ("APC mini mk2", Some(Model::ApcMiniMk2)),
            ("APC mini mk2 Control", Some(Model::ApcMiniMk2)),
            ("APC mini mk2 Notes", None),
            ("MIDIIN2 (APC mini mk2)", None),
            ("LPMiniMK3 MIDI", Some(Model::LaunchpadMiniMk3)),
            (
                "Launchpad Mini MK3:Launchpad Mini MK3 LPMiniMK3 MIDI 24:1",
                Some(Model::LaunchpadMiniMk3),
            ),
            ("LPMiniMK3 DAW", None),
            ("MIDIIN2 (LPMiniMK3 MIDI)", None),
            ("LPX MIDI", Some(Model::LaunchpadX)),
            ("LPProMK3 MIDI", Some(Model::LaunchpadProMk3)),
            ("Arturia KeyStep 37", None),
        ];
        for (name, want) in cases {
            assert_eq!(Model::detect(name), want, "{name}");
        }
    }

    #[test]
    fn apc_pads_buttons_and_faders() {
        let m = Model::ApcMini;
        // Note 56 = top-left, 7 = bottom-right.
        assert_eq!(
            decode(m, &[0x90, 56, 127]),
            Some(Action::Pad { track: 0, scene: 0 })
        );
        assert_eq!(
            decode(m, &[0x90, 7, 127]),
            Some(Action::Pad { track: 7, scene: 7 })
        );
        assert_eq!(decode(m, &[0x90, 7, 0]), None, "release");
        assert_eq!(decode(m, &[0x80, 7, 0]), None, "release");
        assert_eq!(decode(m, &[0x90, 66, 127]), Some(Action::StopTrack(2)));
        assert_eq!(decode(m, &[0x90, 82, 127]), Some(Action::Scene(0)));
        assert_eq!(
            decode(m, &[0xB0, 49, 100]),
            Some(Action::Fader {
                track: 1,
                value: 100
            })
        );
        let mk2 = Model::ApcMiniMk2;
        assert_eq!(decode(mk2, &[0x90, 101, 127]), Some(Action::StopTrack(1)));
        assert_eq!(decode(mk2, &[0x90, 119, 127]), Some(Action::Scene(7)));
    }

    #[test]
    fn launchpad_programmer_mode_layout() {
        let m = Model::LaunchpadMiniMk3;
        assert_eq!(
            decode(m, &[0x90, 81, 127]),
            Some(Action::Pad { track: 0, scene: 0 })
        );
        assert_eq!(
            decode(m, &[0x90, 18, 100]),
            Some(Action::Pad { track: 7, scene: 7 })
        );
        assert_eq!(decode(m, &[0xB0, 89, 127]), Some(Action::Scene(0)));
        assert_eq!(decode(m, &[0xB0, 19, 127]), Some(Action::Scene(7)));
        assert_eq!(decode(m, &[0xB0, 19, 0]), None, "release");
        assert_eq!(decode(m, &[0xB0, 93, 127]), Some(Action::StopTrack(2)));
        assert_eq!(decode(m, &[0xA0, 81, 50]), None, "pressure");
        assert_eq!(
            m.programmer_mode(true),
            Some([0xF0, 0, 0x20, 0x29, 2, 0x0D, 0x0E, 1, 0xF7])
        );
    }

    #[test]
    fn lights_encode_per_model() {
        let top_left = Spot::Pad { track: 0, scene: 0 };
        assert_eq!(
            encode(Model::ApcMini, top_left, Light::Playing),
            [Some([0x90, 56, 1]), None]
        );
        assert_eq!(
            encode(Model::ApcMini, Spot::Scene(1), Light::On),
            [Some([0x90, 83, 1]), None]
        );
        assert_eq!(
            encode(Model::ApcMiniMk2, top_left, Light::Queued),
            [Some([0x9E, 56, 21]), None]
        );
        assert_eq!(
            encode(Model::LaunchpadX, top_left, Light::Midi),
            [Some([0x90, 81, 45]), None]
        );
        // Flashing: off on channel 1, then the flash colour on channel 2.
        assert_eq!(
            encode(Model::LaunchpadX, Spot::Scene(0), Light::Blink),
            [Some([0xB0, 89, 0]), Some([0xB1, 89, 5])]
        );
        // Every spot decodes back to itself (pads) on every model.
        for m in [
            Model::ApcMini,
            Model::ApcMiniMk2,
            Model::LaunchpadMiniMk3,
            Model::LaunchpadX,
            Model::LaunchpadProMk3,
        ] {
            for track in 0..GRID {
                for scene in 0..GRID {
                    let [Some([_, n, _]), _] = encode(m, Spot::Pad { track, scene }, Light::Midi)
                    else {
                        panic!()
                    };
                    assert_eq!(
                        decode(m, &[0x90, n, 127]),
                        Some(Action::Pad { track, scene })
                    );
                }
            }
        }
    }
}
