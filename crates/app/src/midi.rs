//! MIDI keyboard input (midir). Incoming messages become engine commands.

use std::sync::Arc;

use engine::{Command, HostShared};
use midir::{Ignore, MidiInput, MidiInputConnection};

/// Names of the available MIDI input ports.
pub fn list_inputs() -> Result<Vec<String>, String> {
    let input = MidiInput::new("daw").map_err(|e| e.to_string())?;
    Ok(input
        .ports()
        .iter()
        .filter_map(|p| input.port_name(p).ok())
        .collect())
}

/// An open MIDI input. Dropping it disconnects.
pub struct MidiConnection {
    _conn: MidiInputConnection<()>,
}

pub fn connect(port_name: &str, shared: Arc<HostShared>) -> Result<MidiConnection, String> {
    let mut input = MidiInput::new("daw").map_err(|e| e.to_string())?;
    // Skip sysex, clock and active-sensing messages; we only want notes and controls.
    input.ignore(Ignore::All);
    let port = input
        .ports()
        .into_iter()
        .find(|p| input.port_name(p).ok().as_deref() == Some(port_name))
        .ok_or_else(|| format!("MIDI port '{port_name}' not found"))?;
    // midir calls this closure on its own thread for every incoming message.
    let conn = input
        .connect(
            &port,
            "daw-in",
            move |_timestamp, msg, _| {
                if let Some(cmd) = parse(msg) {
                    shared.send(cmd);
                }
            },
            (),
        )
        .map_err(|e| e.to_string())?;
    Ok(MidiConnection { _conn: conn })
}

/// Turn raw MIDI bytes into a command. Channel is ignored (we listen on all of them).
///
/// A MIDI message is a status byte (high nibble = message type, low nibble = channel)
/// followed by data bytes 0..=127.
pub fn parse(msg: &[u8]) -> Option<Command> {
    let (&status, data) = msg.split_first()?;
    let d0 = *data.first()?;
    let d1 = data.get(1).copied().unwrap_or(0);
    match status & 0xF0 {
        // Note on with velocity 0 is how many keyboards send note off.
        0x90 if d1 > 0 => Some(Command::NoteOn {
            note: d0 & 0x7F,
            velocity: (d1 & 0x7F) as f32 / 127.0,
        }),
        0x80 | 0x90 => Some(Command::NoteOff { note: d0 & 0x7F }),
        0xB0 => match d0 {
            64 => Some(Command::Sustain(d1 >= 64)),
            120 => Some(Command::Panic),       // All Sound Off
            123 => Some(Command::AllNotesOff), // All Notes Off
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_notes_and_pedal() {
        assert!(matches!(
            parse(&[0x90, 60, 127]),
            Some(Command::NoteOn { note: 60, velocity }) if velocity == 1.0
        ));
        assert!(matches!(
            parse(&[0x93, 60, 0]),
            Some(Command::NoteOff { note: 60 })
        ));
        assert!(matches!(
            parse(&[0x80, 61, 40]),
            Some(Command::NoteOff { note: 61 })
        ));
        assert!(matches!(
            parse(&[0xB0, 64, 127]),
            Some(Command::Sustain(true))
        ));
        assert!(matches!(
            parse(&[0xB0, 64, 0]),
            Some(Command::Sustain(false))
        ));
        assert!(parse(&[0xE0, 0, 64]).is_none()); // pitch bend: not handled yet
        assert!(parse(&[]).is_none());
    }
}
