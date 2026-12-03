# DAW

A personal, Ableton Live–style DAW written in Rust. See `CLAUDE.md` for the design.

## Workspace

| Crate | What it is |
|---|---|
| `crates/dsp` | Reusable DSP building blocks (oscillators, smoothers, …) |
| `crates/engine` | Audio engine: no UI or device code |
| `crates/app` | The `daw` program: egui window + cpal audio output |
| `crates/render-cli` | The `render` program: offline rendering to WAV + automatic checks |
| `crates/instruments` | Built-in instruments + registry |
| `crates/project` | Saving and loading sets (`.dawset` JSON + `Samples/` WAVs) |
| `crates/effects` | Built-in effects (filter, distortion, bitcrush, delay, reverb) + registry |

## Linux / WSL (Ubuntu)

Install Rust with [rustup](https://rustup.rs), then the system packages:

```bash
sudo apt install -y build-essential pkg-config libasound2-dev
```

**WSL only:** ALSA has no route to WSLg's PulseAudio server by default, so the app
reports "device not available". Fix it once with:

```bash
sudo apt install -y libasound2-plugins
printf 'pcm.!default pulse\nctl.!default pulse\n' > ~/.asoundrc
```

`libEGL`/`MESA`/`ZINK` warnings when the window opens under WSLg are harmless.

## Windows (native, for live playing)

1. Install [Git for Windows](https://git-scm.com/download/win) and Rust via
   [rustup-init.exe](https://rustup.rs). Accept its offer to install the Visual Studio
   C++ Build Tools (Rust's default Windows toolchain needs Microsoft's linker).
2. In PowerShell, clone somewhere outside OneDrive:
   ```powershell
   git clone https://github.com/ryguy2407/daw.git C:\dev\daw
   cd C:\dev\daw
   ```
3. Run it:
   ```powershell
   cargo run --release -p app
   ```
4. To get new changes made from WSL: `git pull`, then run again.

## Arch / Omarchy (later)

```bash
sudo pacman -S --needed base-devel pkgconf alsa-lib rustup
rustup default stable
```

PipeWire provides the ALSA default device, so no extra audio setup is needed.

## Commands

```bash
cargo run -p app                          # the DAW window (debug: checks for audio-thread allocations)
cargo run --release -p app                # optimised build
cargo run -p render-cli -- tone --freq 440 --volume -12 --seconds 2 --out renders/tone.wav
cargo run -p render-cli -- list                                  # instruments, params, presets
cargo run --release -p render-cli -- instrument subtractive --preset all --out renders/subtractive
cargo run --release -p render-cli -- instrument subtractive --preset Pluck --midi riff.mid --out renders/riff.wav
cargo run --release -p render-cli -- instrument epiano --preset all --out renders/epiano
cargo run -p render-cli -- demo-midi --out renders/demo.mid          # the demo pattern as a .mid
cargo run -p render-cli -- test-voice --out renders/voice.wav        # synthetic voice + voice.mid chords
cargo run --release -p render-cli -- instrument vocoder --preset all --input renders/voice.wav --midi renders/voice.mid --out renders/vocoder
cargo run --release -p render-cli -- instrument <id> --input voice.wav --out renders/robot.wav  # WAV as "mic" input
cargo run -p render-cli -- metronome --bpm 120 --bars 4 --out renders/metronome.wav   # transport + click timing check
cargo run --release -p render-cli -- session --metronome --out renders/session.wav    # scripted clips + scenes
cargo run --release -p render-cli -- effect filter --preset all --out renders/fx-filter   # + dry.wav to compare
cargo run --release -p render-cli -- effect bitcrush --preset "Broken Toy" --input renders/voice.wav --out renders/toy.wav
cargo run -p render-cli -- check renders/tone.wav
cargo run -p app --example list_devices   # diagnose audio devices (outputs, then records 1 s from the mic)
cargo test -p app -- --ignored --nocapture  # live mic -> engine test (needs a mic)
cargo fmt --all && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```

## Electric Piano

A modelled tine/reed electric piano (`epiano`), with its knobs in four groups:

- **Mallet**: *Stiffness* (soft felt → hard), *Force* (how much harder playing makes it
  louder and brighter), *Mallet Noise*.
- **Fork**: *Tine Decay*, *Bell* (the glassy overtone in the attack), *Tone Bar* and *Tone
  Decay* (the long, pure tail). Low notes ring longer than high ones.
- **Damper**: *Release* (how fast the felt stops a note), *Damper Noise*.
- **Pickup**: *Tine* (magnetic) or *Reed* (electrostatic, more nasal); *Symmetry* (off-centre
  = bark, 0 = hollow octave sound), *Distance* (far = cleaner), *Drive* (how hard the tine
  swings into the pickup: loud notes get dirty first).
- **Output**: *Tone* (low-pass), *Tremolo*, *Trem Rate*, *Volume*.

Presets: Classic Tine, Barking Tine, Mellow Ballad, Glass Tine, Reed Pop, Reed Grit. Play it with
velocity: soft notes are round and clean, hard ones bark.

## Audio input (vocoder)

The **Input** row picks what the vocoder hears:

- **A mic / audio interface**: live. Its sample rate is converted to the output's if they
  differ, and stereo inputs are mixed to mono.
- **WAV file (loop)**: type a path and press Load, or drop a `.wav` on the window. No mic
  needed, so it works in WSL too: try `renders/voice.wav` from `render test-voice`.

The level meter should peak around -12 to -6 dB when you sing; adjust the vocoder's Input
Gain knob if not. Live input adds ~10 ms of delay by default, and more if the mic delivers
audio in uneven bursts (it adapts automatically). "Input hiccups" counts short gaps.
WSL's mic is very bursty, so expect some there. Use the native Windows build for playing.

## Transport

The bar at the top: **Play/Stop** (or the space bar; play always starts from bar 1), tempo
(drag the number, or click **Tap** in time), beats per bar, and the **Metronome** (accent on
beat 1). The lights show the current beat.

## Session View (clips)

The grid has a column per track and a row per **scene**:

- Click an empty slot, then **New MIDI clip** (an empty bar to draw in), **Add example** (Bass,
  Chords, Arpeggio, Melody; they fit together) or **Load** a `.mid` / `.wav` file (or drop a
  `.mid` file on the window) to put a clip there.
- Click a clip to launch it. It starts on the next bar (change this with **Launch:** in the top bar)
  and loops. Green = playing, flashing = about to start.
- **■** under a track stops it; a scene's **▶** launches that whole row; **■ All** stops everything.
- Launching a clip while stopped starts the song from bar 1. **Stop** (or space) stops all clips.

**Recording:** click a slot, then **● Rec** (or F9) and play. From stopped you get a count-in
(set with **Count-in**); while playing it starts on the next bar. With length **Free**, press Rec
again to finish: the clip ends on the next bar line and loops straight away. Pick 1/2/4/8 bars to
have it stop by itself. Recording into a clip that has notes adds to it (overdub) as it loops.
Use **Quantize** in the clip panel to tighten the timing.

**Audio clips:** set a track's instrument to **Audio track**, pick your mic or interface under
**Setup → Input**, select a slot and press **● Rec**. Count-in, Free/fixed length and the bar-line
ending work as for MIDI; the take loops straight on (orange clips are audio). **Monitor** on the
audio track lets you hear yourself through the app (leave it off if your interface monitors
directly). If takes sound late against the beat, raise **Recording offset** under Input. You can
also **Load** (or type the path of) a `.wav` into an empty slot. Audio clips follow the tempo like a
record: faster tempo = faster and higher.

Select an audio clip to set its **Gain** (dB) and **Tempo**: the tempo at which it plays at its
original speed (it's set to the song tempo when recorded or loaded). **×2** / **÷2** fix a
double- or half-time guess, and **Fit** sets the tempo so the whole recording fills the loop
exactly: load a 2-bar drum loop, set **Length** to 2 bars, click **Fit**, and it plays in time
with the song.

Try it in WSL without hearing it: `render session --metronome --out renders/session.wav` (stereo,
with the tracks panned), and
`render audio-loop --input renders/voice.wav --out renders/audio-loop.wav` (records two bars of
the test voice over a bass line, then loops them).

**Grid controllers:** plug in an **APC Mini** (mk1 or mk2) or a **Launchpad Mini MK3 / X / Pro MK3**
and it's picked up automatically (or choose it under **Setup → Controller**). The 8x8 pads are the
first 8 tracks × 8 scenes: press a pad to launch that clip (an empty pad stops the track), the
right-hand buttons launch scenes, and the stop buttons (APC: under the grid; Launchpad: top row)
stop a track. On the APC the faders set track volume. Pads light up like the grid on screen:
blue/yellow = MIDI clip, orange = audio clip, green = playing, flashing = waiting for the bar, red
= recording.

### Editing MIDI clips (the piano roll)

Select a MIDI clip and its notes appear under the grid:

- **Click** an empty spot to add a note one grid step long (keep holding and drag right to make
  it longer). New notes copy the velocity of the last note you touched.
- **Drag** a note to move it (sideways in time, up and down in pitch); **drag its right end**
  to make it longer or shorter.
- **Double-click** or **right-click** a note, or press **Delete**, to remove it (Delete removes
  every selected note).
- **Select several notes**: **Shift**-drag on an empty spot to draw a box, **Shift**-click a
  note to add it to (or take it out of) the selection, **Ctrl+A** for all, **Esc** for none.
  Dragging any selected note moves them all; dragging an end resizes them all.
- **Velocity** (how hard each note is played): the bars under the notes. Drag one up or down;
  with several notes selected, they all change together.
- Notes snap to the **Grid** (1/4 … 1/32); hold **Alt** to place them freely.
- You hear each note as you place or move it (on the clip's track).
- Mouse wheel scrolls up and down, **Shift**+wheel sideways, **Ctrl**+wheel zooms in on time.
- **Length** sets the loop length in bars; the name box renames the clip.
- **Undo / redo** any clip edit with **Ctrl+Z** / **Ctrl+Shift+Z** (or **Ctrl+Y**), or ↶ ↷ in
  the clip panel: notes, velocity, quantize, length, name, deleting or adding a clip.

## Clip and Device (the bottom area)

Below the grid (or the timeline) is one area that shows either the **Clip** (piano roll, or the
audio clip's settings) or the **Device** (the selected track's instrument and effects, or a
return's effects). Switch with the **Clip | Device** buttons or **Shift+Tab**. Clicking a clip
shows Clip; clicking a track or return name shows Device.

## Arrangement View (the timeline)

**Session** / **Arrangement** above the grid (or **Tab**) switches views. The Arrangement View
lays a song out left to right: a lane per track, a ruler of bar numbers on top.

- **Add scene at the end: 1 2 3…** copies a scene's clips onto the end of the song, all as long
  as its longest clip: click 1, 1, 2, 3, 2 to sketch a song form from your scenes.
- **Right-click** a lane to insert one of that track's clips there (or an empty MIDI clip). Each
  one on the timeline is its own copy: editing the session clip doesn't change it.
- **Drag** a clip to move it (also onto another track of the same kind); drag its **right edge**
  to shorten it or to lengthen it (it loops: thin lines show where it repeats); drag its **left
  edge** to trim the start. A clip dropped over others makes room for itself, like Ableton.
- Clips snap to the grid lines (finer as you zoom in); hold **Alt** for no snap.
  **Ctrl+D** duplicates the selected clip, **Del** deletes it, **Ctrl+Z** undoes.
- **Ctrl**+wheel zooms, **Shift**+wheel scrolls. Click the ruler (or an empty spot) to set where
  **Play** starts: the yellow marker. While playing, that jumps there.
- Launching a session clip takes its track off the timeline (the lane turns grey) until you click
  **Back to Arrangement**, as in Ableton.
- **Export…** offers **Arrangement**: the whole timeline from the start to its last clip.
- **Click a clip** on the timeline to edit it underneath: its notes in the piano roll, its name,
  and its **Loop** length. These belong to that copy only.
- **⟲ Loop**: drag along the top strip of the ruler to mark a stretch (or **Ctrl+L** to loop the
  selected clip); while it's on, playing reaches the end and jumps back to its start. Session
  clips play on regardless.
- **● Record to Arrangement**: click it (it starts playing from the marker), then launch scenes
  and clips (here or in the Session View, or from a grid controller): what plays is written onto
  the timeline, exactly where it started and stopped. Click it again or Stop to finish (one
  Ctrl+Z undoes it all), then **Back to Arrangement** to hear it back.

## Tracks

Each track column has its own instrument. Click a track's name to select it: the computer
keyboard and MIDI keyboard play the selected track, and its instrument and knobs show below.
Under each track: a stereo level meter (left bar above right; the white line holds the
recent peak; the tick marks 0 dB; the little light on the right turns red if it ever went
over 0 dB, click it to clear; hover for exact levels), the volume in dB and the pan (**50L** … **C** … **50R**;
drag them, double-click to reset), the **track on/off** button with the track's number
(yellow = on, grey = muted, as in Live), **S** for solo (blue when on; only soloed tracks are
heard; Ctrl-click solos just that one), and the sends **A** and **B** (how much goes to each return
track; drag up from "off", double-click for off). **Master** under the scenes sets the overall
volume.

**Return tracks** (the columns after the tracks): shared effects, such as one reverb for the
whole band. **A** starts with a hall reverb and **B** with a dotted-eighth delay, both fully
wet. Sends are taken after the track's volume and pan, so muting a track also mutes what it
sends; soloing a track keeps the returns playing. Click a return's name to edit its effects;
it has its own volume, pan and mute. **✕**
removes a track, and **+ Track** adds one (up to 16). **Panic** silences every track.

## Effects

Under the selected track's instrument, **+ Effect** adds an effect to the end of its chain. The
sound goes through the effects top to bottom, then the track's volume and pan. Each effect has
**On/Off** (bypass), a preset menu, its knobs, **▲ ▼** to change the order and **✕** to remove it.
Up to 8 per track; audio tracks and return tracks have them too (on a return, effects are set
fully wet).

- **Filter:** low-, high- or band-pass, 12 or 24 dB slope, resonance, and an LFO that sweeps
  the cutoff, at a rate in Hz or in time with the song (**LFO Sync**: 1/16 … 4 bars); Spread
  offsets the right side for a moving stereo sweep. Presets: Dark, Thin, Telephone, Wobble,
  Slow Sweep.
- **Distortion:** Soft (tube-like), Hard (clipping), Fold (wavefolder) or Fuzz, with Drive,
  Tone and Mix. Level-matched, so Drive changes the character rather than the volume; Output
  trims it. Presets: Warm Drive, Fuzz Box, Hard Clip, Wavefolder, Parallel Crunch.
- **Bitcrush:** fewer bits and a lower sample rate. Presets: 8-bit Console, Lo-fi Sampler,
  Broken Toy, Subtle Grit.
- **Delay:** echoes in time with the song (**Sync** on: 1/32 … 1 bar, T = triplet, D = dotted)
  or in ms, with Feedback, Low/High Cut on the echoes (each repeat gets thinner and darker) and
  Stereo or Ping-pong. Presets: Eighth Echo, Dotted Eighth, Ping-Pong, Slapback, Canyon Echo,
  Dub Space.
- **Reverb:** Size, Decay (time to fade by 60 dB), Pre-delay, Damping (how fast the highs die
  away), Low Cut, Width. Presets: Small Room, Plate, Hall, Cathedral, Ambient Wash.

`render effect <id>` plays the demo pattern (or `--input` audio) through an effect, keeps going
until any echoes or reverb tail have died away, and also writes the dry version to compare.

## Projects

The row at the very top: **New**, **Open** (lists your projects), **Save** (Ctrl+S; asks for a
name the first time), **Save as…** and **Folder** (shows the projects folder). You can also
drop a `.dawset` file on the window to open it. A `*` after the name means there are unsaved
changes; **New**, **Open** and closing the window ask whether to save them first.

Every 2 minutes, unsaved work is also copied to an autosave in the app's data folder (never over
your own file). If the app closes without saving (a crash, a power cut), next time it offers to
**Recover** that copy.

**Export…** renders the arrangement or scenes to a stereo WAV (32-bit float) in the project's
`Exports` folder: the Arrangement View timeline, one scene, or every scene that has clips, one
after another (a quick song sketch). **Bars** is
how long each scene plays (**Auto**: its longest clip). Each scene starts on a bar line, the
metronome is left out, and echoes and reverb ring out at the end. **Show** opens the folder.
In WSL: `render demo-project --out renders/projects` writes a demo set, and
`render project renders/projects/Demo/Demo.dawset --out demo.wav [--scene 2] [--bars 4]`
(or `--arrangement`) exports a set and checks it.

A project is a folder in `Documents/DAW Projects/<name>/`: `<name>.dawset` holds the set as
readable JSON (tempo, tracks, instruments and their settings, mixer, effects, returns, MIDI
clips), and `Samples/` holds audio clips as WAV files. Settings are saved by name, so a set
still opens after an instrument gains a new knob (it gets its default).

## Presets

Save sounds with **Save preset…** in the app. They're JSON files in your user data folder
(**Open presets folder** shows it):

- Windows: `%APPDATA%\daw\data\presets\<instrument>\`
- Linux: `~/.local/share/daw/presets/<instrument>/`
- macOS: `~/Library/Application Support/daw/presets/<instrument>/`

To share a sound, send the `.json` file; the receiver drops it into the same folder and presses
**Reload**. Render one with `render instrument subtractive --preset path/to/file.json --out x.wav`.

## MIDI files

`--midi file.mid` plays any standard MIDI file (format 0, 1 or 2) instead of the demo pattern.
All tracks and channels are merged onto the one instrument; the file's tempo changes are
followed; the sustain pedal (CC64) works. Export a riff from any DAW or notation app
(MuseScore, Ableton, Reaper…) as `.mid` and drop it in the repo or `renders/`.

`--input file.wav` feeds a recording into the instrument's audio input, standing in for the mic
(for the vocoder). Any WAV works: stereo is mixed to mono, other sample rates are converted.

The vocoder's **Follow Voice** presets (Auto Robot, Power Chip, Smooth Talker) take their pitch
from the voice itself, so they ignore notes: `--input speech.wav` alone is enough.

Rendered WAVs go in `renders/` (git-ignored). From Windows, open them via
`\\wsl$\Ubuntu\home\<user>\projects\daw\renders`, or run `explorer.exe renders` in WSL.
