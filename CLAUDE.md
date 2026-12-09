# CLAUDE.md — Project context

## What this is

A personal, Ableton Live–style DAW written in Rust from scratch. It is not a full Live replacement. It is a lean, hackable music tool I can use on my own and with my band to sketch song ideas, and grow over time.

The heart of the project is **custom instruments and effects designed by describing them in plain English**, for example:
- "A vocoder that turns my voice into an 8-bit video game sound"
- "An FM synth that easily makes spaghetti western sounds (whistle, twangy baritone guitar, mission bell)"

Claude Code writes each instrument as a self-contained module that plugs into the app with minimal glue.

## About me (the developer)

- Background: PHP/Laravel web developer and a trained musician (music degree).
- **New to Rust and to audio DSP.** When introducing a Rust concept (ownership, lifetimes, traits, `Arc`, channels, etc.) or a DSP concept (filters, envelopes, FM, vocoding), give a short plain-English explanation. Don't over-explain things I've already seen in this project.
- Prefer small, working steps I can run and hear over large untested changes.

## Platforms

- **Now:** Development happens in **WSL (Ubuntu) on Windows**. Claude Code, builds, tests and offline renders all run in WSL.
  - Keep the repo in the WSL filesystem (e.g. `~/projects/daw`), NOT under `/mnt/c/...`, which is slow.
  - Audio and MIDI inside WSL are unreliable: WSLg audio has high latency, and USB MIDI devices and the mic aren't passed through by default. **Don't depend on live audio/MIDI in WSL.** Use the render CLI to produce WAV files I can open from Windows (e.g. via `\\wsl$\` or `explorer.exe .`).
  - **Live playing** (MIDI keyboard, mic input, low latency) uses a native Windows build from a second clone of the repo on the Windows side, kept in sync with `git pull`. When a feature needs live testing, tell me to pull and run it on Windows.
  - Linux system packages needed for building (e.g. `build-essential`, `pkg-config`, `libasound2-dev`, plus whatever `eframe` needs on Wayland/X11): tell me the exact `apt install` command when a new one is required.
- **Soon:** Linux running Omarchy (Arch Linux, Hyprland/Wayland, PipeWire audio), either dual-booted or on a separate laptop. There, live audio and MIDI should work natively.
- **Later / nice to have:** macOS; possibly Raspberry Pi 5 (ARM64 Linux). Don't do anything that rules out ARM.

### Cross-platform rules
- Never hard-code paths or separators. Use `PathBuf` and the `directories` crate for config, presets and projects.
- Use only cross-platform crates for audio, MIDI and UI. Isolate any platform-specific code behind `#[cfg(...)]` in one module.
- The UI must work on Wayland and behave well when resized (Hyprland is a tiling window manager).
- GitHub Actions CI builds on `windows-latest`, `ubuntu-latest` and `macos-latest` on every push. Keep it green.

## Tech stack

| Concern | Choice |
|---|---|
| Language | Rust (stable), Cargo workspace |
| Audio I/O | `cpal` (WASAPI on Windows, ALSA/PipeWire on Linux, CoreAudio on macOS) |
| MIDI | `midir` |
| UI | `egui` / `eframe` (immediate mode, Wayland-capable) |
| Audio file I/O | `hound` (WAV write/read); `symphonia` later for other formats |
| Thread communication | lock-free ring buffers / queues (e.g. `rtrb` or `ringbuf`), `crossbeam` channels off the audio thread |
| Real-time safety check | `assert_no_alloc` in debug builds |
| Serialization | `serde` + `serde_json` (or `ron`) for presets and projects |
| Optional DSP language | Faust (can generate Rust). Consider it for complex DSP, not required |

No third-party plugin hosting (VST3/CLAP) for now. Instruments and effects are built into the app. Revisit CLAP hosting much later, if ever.

## Suggested workspace layout

```
/crates
  /engine        # audio graph, transport, clips, mixer, no UI code
  /instruments   # one file/module per instrument + registry
  /effects       # one file/module per effect + registry
  /dsp           # shared building blocks: oscillators, envelopes, filters, LFOs
  /app           # egui UI, device selection, wiring
  /songwriter    # music theory + chord/bass/melody generators (pure, no UI)
  /render-cli    # offline renderer for testing (see below)
/presets         # saved instrument/effect presets (JSON/RON)
```

Adjust as needed, but keep **engine and UI separate**, and keep the DSP building blocks reusable.

### Current state (Arrangement View, milestone 8: steps 1–3 done)
Songwriter plan (agreed 2026-12, user: a Songwriter panel that writes clips onto tracks (not self-playing
instruments); styles Pop/Rock, Cinematic/Western, Folk; chords first): (1) theory core + (2) chords ✅
(3) bassline generator ✅ (4) melody generator ✅. The plan is done. Saved in sets: `songwriter::Settings`
(serde; key, sevenths, rhythm, voicing, progression, preset name, bass, melody, part targets as track
positions; `tidied` clamps on load; `MAX_CHORDS`, `MAX_BEATS`) in `Project.songwriter: Option<_>`, read
leniently (unreadable → None → panel defaults, the set still opens); panel `save(slots)`/`load(s, slots)`
from `to_project`/`replace_set` (New = defaults); songwriter changes count as unsaved changes.
`songwriter` crate: `theory` (`Scale` (Major, Minor, HarmonicMinor, Dorian, Mixolydian, Phrygian,
PhrygianDominant; `steps`, `is_minor`), `Key{tonic pc, scale}` (`diatonic(sevenths)` by stacking thirds,
`borrowed()` (common outside chords per major/minor), `chord_name` (flats/sharps from the key signature;
out-of-scale roots spelled like their numeral), `numeral` (degrees counted on plain major / natural minor,
so bVII in Mixolydian; tritone = #IV), `fits`, `function` → `Function::{Tonic, Subdominant, Dominant,
Borrowed}`), `Quality` (16, `intervals` (9ths as 14), `suffix`, `description`), `Chord{root rel. tonic,
quality}`, `Voicing{center, open (drop-2 / spread triad), bass (root ≥ a 5th below), inversion: Auto
(least movement from the previous chord, `movement` = nearest-note distances both ways, + 0.3·off-centre;
first chord prefers root position) | Root | First | Second}`, `voice(key, chord, prev, &v)`; power
chords stay root position) and `chords` (`ProgChord{chord, beats}`, `Style`, `PRESETS` (20, each with
its scale), `Rhythm` (Held, Halves, Quarters, Eighths, Pushed 3+3+2, Strum (rolled downs, top-3 ups,
`ROLL` 0.025 beat), ArpUp, ArpUpDown, FolkPick (alternating bass + upper notes), OomPah), one-bar
`pattern`s repeated and cut at each chord's end; `voiced` (leads from the last chord without its added
bass), `make_clip(key, prog, voicing, rhythm)` → `MidiClip` named "C-G-Am-F") and `bass`
(`BassStyle` ×8 (Roots, RockEighths, RootFifth, Octaves, PopPush, Walking, Gallop, Arpeggio) as one-bar
`Hit{at, length, velocity, Role::{Root, Third, Fifth, Octave, Passing}}` patterns; `BassSettings{style,
movement 0..1, low (default 28 = E1), take}`; `roots` = each root nearest the last within low..=low+14;
`approach` = scale step (≤ 2) beside the next root, chromatic if that would repeat the root or the walk's
last note, from the side the line is on; `walk` (beats 2–3: far = scale steps toward the next root, near
= chord tones up / third + step above root down); movement = off-beat roots → fifth/octave, last note
before a change → approach, sparse styles get an eighth pick-up; dice = splitmix of (take, chord, hit);
the last chord leads back into the first; a pick-up never repeats the note before it (re-striking
clicked; a root a semitone below the next comes from the other side); clip "Bass C-G-Am-F") and
`melody` (`MelodyStyle` ×5 (PopHook, Lyrical, Western, Folk, Riff) → private `Feel{weights per eighth,
sixteenths, pentatonic, leap chance + size, repeat, form [Part; 4], register, span, legato, max_hold}`;
`MelodySettings{style, density, leaps, center (72 = C5), take}`; `Part::{A, B, Variation (A, last 2
notes fresh), Cadence (≤ 3 notes in the first half, then a long one + 0.5/1 beat breath)}`, 4-bar
forms (A B A Cad; Pop A A B Cad; Riff A A A Var), the clip's last bar is form[3]; rhythm dice seeded per
part so repeats share rhythm; onset if dice < weight·(0.35 + 1.1·density); pitches: strong (beats 1/3,
≥ 0.95 beat, chord change, ending) = chord tones (`chord_tones`, power = root+5th), weak = `local_scale`
(key scale, pentatonic drops 4/7 or 2/6 when the 2nd is a whole tone; scale notes a semitone from an
out-of-key chord tone make way for it); a part's first appearance records its shape (first note + scale
steps, `steps_between`), repeats replay it with `move_steps` then snap (`nearest`): a sequence; free
notes: direction pulled to the centre + phrase lean, leaps then a step back, repeats on weak notes; the
last note = key note if the chord has it, else the chord root; a note held into a chord it doesn't fit
is cut and resolves to that chord's nearest tone; clip "Melody C-G-Am-F"). Tests: monophonic, in range,
notes in key or chord, strong = chord tones, A repeats its rhythm, ends home, density/takes. Tests: root on every change, range,
chord tones only at 0 movement, walking lands within 2 semitones, takes repeat/differ.
Drum machine plan (agreed 2026-12, user: both sound sources, both beat routes, Rock/Pop style first):
(1) synthesised kit `drums` on General MIDI notes ✅ (2) beat generator `instruments::groove`: style + Density
(sparse→dense) × Complexity (simple→complex), accents, ghost notes, fills, humanised timing/velocity ✅ (3) "Drummer" instrument plays
the beat in time with the transport + "Make clip" ✅ (4) generic X/Y pad (Density × Complexity) ✅ (5) sample kits ✅ (SFZ, decided
2026-12, user: SFZ rather than a folder naming rule; the Kit picker sits on Drums and Drummer). The drum
machine plan is done.
Arrangement plan: (1) engine lanes + PlayFrom + Back to Arrangement, project save/load/export,
`render project --arrangement` ✅ (2) app Arrangement View: Session/Arrangement switch (Tab), ruler +
start marker, lanes, move/trim/loop/duplicate/delete clips, right-click insert, "Add scene at the end",
Export → Arrangement, undo ✅ (3) edit timeline clips in the piano roll, loop region, record a
session performance into the arrangement ✅.
Step 3: `placement_editor` (name, Loop length, piano roll keyed `(slot, SCENES + index)`; lane edits
can merge like clip edits: `edit_lanes_merging`); Delete/Ctrl+D act on the timeline only if it was
clicked last (`ArrangementView.focused`, clicking it clears the roll's selection). Engine loop:
`Command::SetLoop(Option<(start, end)>)`; `process_with_input` cuts chunks at the loop end
(`frames_to_loop_end`, not while recording a clip) and `loop_back` (leave_timelines, session players
`shift(-len)` so they play on, `play_from(start + overshoot)`); chunk body is `render_chunk`, then
`publish_state`. Project `loop_start/loop_end/loop_on`. Ruler top strip (`LOOP_H`): drag edges/
body/new (`LoopDrag`), Ctrl+L. Launch reporting: `HostShared.launches: ArrayQueue<Launch{track,
slot, beat}>` pushed whenever a player's playing slot changes (exact start = `playing_start`, stop =
`switch_beat` or the beat before the command); the UI drains it every frame (`poll_launches`).
Record to Arrangement: `Recording{open, done, started}`; PlayFrom(marker) if stopped, loop off
while recording; finishes on click or transport stop → `place` each segment, one `edit_lanes`.
Decided (2026-12, user): a launched session clip takes only its own track off the timeline (Ableton's
way); other tracks keep playing the arrangement. Tab is taken in `raw_input_hook` (before egui's focus
navigation) to switch views; Shift+Tab likewise flips the bottom area (`DawApp.detail: Detail::{Clip,
Device}`, `detail_switch`; default Device): Clip = `clip_panel` (session) or `placement_editor`
(arrangement), Device = selected track/return `editor_ui`. Clicking a clip/inserting/undo → Clip;
clicking a track or return name → Device.
Engine `arrangement.rs`: `Placement{start, length, offset, clip}` (clip loops to fill `length`;
`clip_pos`), `Lane` (sorted placements; `events` = notes starting inside a placement, offs cut at its
end, notes already under way skipped; `render_audio` with 2 ms edge fades). Host `Track{lane, follow,
lane_fade}`: the timeline plays while `follow`; a session clip actually starting sets `follow=false`
(`HostShared.following` for the UI) until `Command::BackToArrangement` (stops session clips);
`Command::SetLane{track, lane}` (old → `Garbage::Lane`), `Command::PlayFrom(beat)` (stops session
clips/recording, jumps); Stop/Play/PlayFrom call `leave_timelines` (release notes, fade audio out
via `lane_fade`). Project `Track.arrangement: Vec<Placed{start,length,offset,clip}>`; audio files
shared by `Arc::ptr_eq` on save (`trackN-arrangementK.wav` for new ones), shared again on load;
`render::lane`, `Placed::{to,from}_placement`, `arrangement_end`, `render_arrangement` (shares
`run` with `render`). App: `TrackUi.arrangement` + `set_arrangement`; `ui/arrangement.rs`
(`ArrangementView{shown, marker, px_per_beat, view_start, selected (slot, index), drag, menu}`;
pure `trim_start`, `clear_range`, `place` (makes room like Ableton), `grid_for` zoom, `hit`; all
tested); history `Change::{Clip, Lanes(Vec<(slot, before, after)>)}` + `edit_lanes` (one undo step
for multi-track edits); `TransportPanel.start` (Play = `PlayFrom(start)`); Export form `arrangement`.
Clip View plan: (1) piano roll: add/move/resize/delete notes, grid snap, audition, scroll/zoom ✅ (2) velocity
lane, multi-select (box, Shift-click), undo/redo (Ctrl+Z / Ctrl+Shift+Z), rename clips ✅ (3) audio clip settings:
gain, original tempo, loop length ✅. `AudioClip` has `gain` (linear) and `tempo: Option<f64>` (per clip, so undo
works; None = `AudioData::bpm`), `AudioClip::new`, `tempo()`, `samples_per_beat()` (playback uses these),
`tempo_to_fit()` (length·60/seconds); project `ClipData::Audio{bpm (effective), gain_db}`; clip panel: Gain,
Tempo, ×2, ÷2, Fit; waveform scaled by gain.
Agreed order (2026-12): milestone 7 (projects: save/load, export), then a **Clip View** editor (piano roll:
draw/move/resize/delete notes, velocity, loop length; audio clip settings), then the Arrangement View.
Milestone 7 plan: (1) save/load sets ✅ (2) export a scene to WAV (app) + `render project` (CLI) ✅
(3) unsaved-changes warning + autosave ✅. Milestone 7 is done; next: the Clip View editor.
Milestone 5 (Session View) is done; grid controllers are untested on hardware so far.
Milestone 6 plan: (1) stereo mixer: pan, solo, master ✅ (2) `Effect` trait + per-track effect chain +
filter, distortion/bitcrush + `render effect` ✅ (3) delay + reverb, tempo sync for delay and filter LFO ✅ (4) sends/returns (2 return tracks) ✅
(5) mixer polish: peak hold, clip lights ✅. Milestone 6 is done.

- `dsp`: `SineOsc`, `BlepOsc` (PolyBLEP saw/square), `Adsr` (smoothstep S-curve attack — a linear attack's corner
  at the top ticked audibly; exp decay/release timed to -60 dB; every stage starts from the current level),
  `Svf` (Cytomic TPT `lowpass` + unity-peak `bandpass` + `highpass`; `tick(x, &SvfCoeffs)` for fixed filters,
  `tick_all` → `SvfOut{low,band,high}`, `SvfCoeffs::k_for_resonance`; state flushed
  to 0 below 1e-15 — denormals made the always-running vocoder bank 15x slower), `Shaper` + `Shape`
  (Soft tanh / Hard clip / Fold sine / Fuzz biased tanh, first-order ADAA anti-aliasing computed in f64), `EnvFollower`, `Bitcrusher`
  (bits + sample-and-hold rate), `BlepOsc` also does `Waveform::Pulse(width)` (DC-centred), `Smoother` (exp, `set_time`), `Glide` (linear,
  arrives exactly on time: portamento), `FmOperator` (phase-mod sine + averaged feedback), `Noise` (xorshift
  white), `DcBlocker` (10 Hz one-pole HP; FM at integer ratios makes DC), `PitchDetector` (YIN on a
  low-passed, decimated ~12 kHz copy; fixed buffers; estimate every ~5 ms; `None` for silence/noise),
  `Click` (1 ms fade-in sine blip, metronome), `hit::{Decay, Mallet}` (exp decay-only envelope, `hit` keeps the louder level, `set_time` changes the fall at once = choke; raised-cosine stick push with fixed total push so short contact = brighter), `Resonator` (modal: decaying rotating phasor,
  `set(freq, t60)`, `set_decay` keeps the level, exact `amplitude()`, flushed when silent), `Scale` (12-bit note mask) + `Quantizer` (snap to scale with hysteresis), `StreamResampler` (live linear
  rate conversion), `midi_to_hz`/`hz_to_midi`.
- `engine`: `Instrument` trait (+ `max_voices`, `active_voices`, `set_position(SongPosition{beat,
  beats_per_sample, playing, has_clips})` default no-op: the host calls it before every instrument
  `process` piece; `has_clips` = any clip in the track's slots or a non-empty lane), `ParamDef` (key/name/range/`Unit`/`Curve`,
  `ParamDef::new` const), `Preset` (key→value pairs, unspecified = default), `apply_preset`, `preset_values`;
  `effect`: `Effect` trait (stereo in place: `process(left, right)`, params/set_param/reset, `set_tempo(bpm)` default
  no-op — chain calls it on insert and on `SetTempo`; `set_position(beat, beats_per_sample, playing)` default no-op — the host calls `EffectChain::set_position` before each track/return `process`, the chain passes it to every effect per 1024-frame block (only lasts that call); `set_sample_rate` may run on the audio thread so it must not
  allocate: buffers are sized at creation), `apply_effect_preset`,
  `EffectChain` (fixed `[Option<Slot>; MAX_EFFECTS=8]` filled from the front: insert/remove/move by rotating, no
  alloc; bypass crossfades ~10 ms via a wet `Smoother`, settled-off effects aren't run). Each host track: mono
  instrument+clips+monitor → copied to L/R → `effects.process` → strip (volume/pan). Commands `InsertEffect/
  RemoveEffect/MoveEffect/SetEffectParam/SetEffectEnabled`, `Garbage::Effect`; `ClearTrack` empties the chain,
  Panic resets effects; tracks with effects are never skipped as idle (tails); `Host::insert_effect/
  set_effect_param/set_effect_enabled` for setting up; `ParamDef::{to_normalized,from_normalized,format}`;
  `host::Host` (audio-thread side: `MAX_TRACKS` (16) pre-made track slots, each an optional `Box<dyn Instrument>` +
  smoothed volume/mute, summed into a mono mix; drains `Command`s from `HostShared.commands`
  (crossbeam `ArrayQueue`, multi-producer: UI + MIDI). Track-specific commands carry `track` (slot index);
  live `NoteOn/NoteOff/Sustain` go to the selected track (`SelectTrack`; the app sends the armed track, else the
  selected one), `NoteOnTrack{track, ..}` = audition on a given track (never recorded; piano rolls, Songwriter pads),
  and each note-off goes to the track that
  got its note-on (`live_notes`), so switching tracks never sticks notes. `set_instrument/set_track_volume/...`
  methods set up a fresh Host before it starts. Per-track `track_peaks`/`track_voices` atomics. Handles sustain
  pedal, sends swapped-out instruments (incl. ones sent to a nonexistent track) and inputs back on
  `HostShared.garbage` (`Garbage` enum) to be freed by the UI; the mix is **stereo**: `mixer::Strip` per track
  (volume, pan (equal-power `pan_gains`, centre = unity, hard side +3 dB), mute, solo → two smoothed gains;
  any solo silences unsoloed tracks; `ClearTrack` resets it) + master `Strip`; `SetTrackPan/SetTrackSolo/
  SetMasterVolume`; `track_peaks[t] = [L, R]`, `master_peaks`; output L/R to channels 0/1 (others silent),
  mono device gets (L+R)/2; metronome goes into both sides before the master; **returns**: `MAX_RETURNS` (2)
  `Return{effects, strip, bus}`; mixer channels = tracks then returns (`MAX_CHANNELS`, `return_channel(i)`) so
  `SetTrackVolume/Pan/Mute` + effect commands + `track_peaks` take either (`strip_mut`/`chain_mut`); solo is
  tracks only and never silences returns; `SetSend{track, send, gain}` → per-track `sends` smoothers, post-fader
  (taken after `apply_strip`), skipped while settled at 0; per chunk: tracks → buses, then each return's chain →
  strip → mix; Panic/tempo reach return chains; optional `InputSource` set by `Command::SetInput`:
  `Live` (rtrb ring buffer from a mic thread, adaptive jitter buffer: safety level doubles when dry, unused delay
  trimmed with a crossfade every 0.5 s, relaxes every 10 s) or `Loop` (WAV in memory); `input_peak`/`input_glitches`
  atomics for the UI); `clip::MidiClip` (name, loop length in beats, notes
  `ClipNote{start,length,note,velocity}` tidied by `new`: sorted, cut at the loop end; `from_midi_file` (midly,
  merged tracks, length rounded up to bars); `examples()` = 4-bar Bass/Chords/Arpeggio/Melody in A minor);
  `session` (`MAX_SCENES` 16 slots per track; `ClipPlayer` per track turns the playing clip into
  sample-accurate `NoteEvent`s per block into a fixed `EventBuf` (sorted in place: offs before ons), loops,
  switches/stops at `Quantize::next` boundary with an `AllOff`, tracks its own held notes so it always releases
  them; `ClipState` packed into `HostShared.clip_states`, `clip_positions`). Host renders each track's
  instrument in pieces split at its events. Commands `SetClip/LaunchClip/StopClip/LaunchScene/StopAllClips/
  SetLaunchQuantize/ClearTrack`; launching while stopped starts the transport; Stop stops all clips;
  `record` (MIDI recording on the audio thread: UI sends `Command::Record{track, slot, clip, overdub, bars}`
  with a clip from `MidiClip::for_recording` / `for_overdub` (room for `RECORD_CAPACITY` notes, so
  `push_recorded` never allocates; open length = `OPEN_LENGTH`); the clip sits in its slot and plays while
  recording, so it loops on with no gap. `Recorder` captures live notes on the recording track (selected track)
  at block-start beat; starts after `SetCountIn` bars (transport `play_from(-n bars)`, negative beats) or at
  the next launch boundary; fixed `bars` or `StopRecording` (ends on the next bar line; overdub ends at once);
  transport Stop finishes (or cancels during count-in → slot emptied). Notes + `Ended{length}` go to the UI on
  `HostShared.recorded` so its copy matches (`clip.tidy()` both sides, in-place, no alloc);
  `record_state` atomic). `MidiClip::quantized(grid)` snaps starts.
  Slots hold `clip::Clip` = `Midi(MidiClip)` | `Audio(AudioClip)`. `audio_clip`: `AudioData` (mono samples as
  `Box<[AtomicF32]>` + `len` (Release/Acquire) + sample rate + recorded `bpm`), shared via `Arc` by UI and
  engine: UI allocates it (`AudioClip::for_recording(name, seconds, sr)`: fixed length gets what it needs,
  Free gets `FREE_RECORD_SECONDS` = 120), audio thread writes, UI draws `peaks()`. Playback follows song
  position ("Re-Pitch": tempo change = speed + pitch change), linear interpolation, 2 ms `FADE_SECONDS`
  at loop ends; `ClipPlayer::render_audio` crossfades switches / fades out stops (`Fade`, even with the
  transport stopped) and mutes a slot being recorded until its end (no echo), so the take loops on with
  no gap. `record::AudioTake` writes input from `start`, skipping `SetInputLatency(ms)` samples and running
  that much past the end. Tracks with no instrument are audio tracks; `SetTrackMonitor` adds input to a
  track. Garbage `Clip(Box<Clip>)` (dropping the last `Arc` happens on the UI thread).
  `transport::Transport` (tempo, beats/bar, play from top/stop; counts whole samples
  since the last tempo change and announces beats strictly in order via `advance(frames, on_beat(offset, n))`,
  so beats are sample-accurate and never drift/skip/double) + `Metronome`, owned by the Host (runs even with no
  instrument; `Command::{Play, Stop, SetTempo, SetBeatsPerBar, SetMetronome}`; `HostShared.{playing, beat}`
  for display; `AtomicF64`); `wav` (read/`read_mono` WAVs, shared by CLI and app); `preset_file::PresetFile` (JSON: format, instrument, name, params
  key→value; load clamps, fills defaults, reports unknown keys); `AtomicF32`; `TestTone` + `ToneParams` (used by `render tone`).
- `effects`: registry `EFFECTS: &[EffectInfo]` (id, name, description, `create`, `params` (same as the effect's,
  so the UI needn't build one), presets); new effect = new file with `pub const INFO` + one entry. `filter`
  (LP/HP/BP, 12/24 dB (2 SVFs, first flat), resonance, LFO rate/depth (±3 oct)/spread; cutoff smoothed in
  octaves, coeffs every 16 samples), `distortion` (Shaper + DC blocker + Butterworth tone LP; **level-matched**:
  200 ms power followers in/out, gain = sqrt ratio clamped 0.01..4, + floor so silence = 1; mix, output),
  `bitcrush` (dsp `Bitcrusher` per side, bits/rate/mix), `delay` (circular buffers, 4 s max, time from `sync.rs`
  note divisions × tempo or ms, glides 80 ms on change (tape-like pitch bend, no clicks), feedback through
  Butterworth low/high cut + tanh, ping-pong = mono in → left, crossed feedback), `reverb` (low cut → pre-delay →
  4 integer Schroeder all-pass diffusers per side → 8-line FDN, Householder mix, per-line gain from RT60
  (`10^(-3·len/decay)`), one-pole damping (flushed), ±0.25 ms wobble updated every 32 samples, Size scales lengths
  0.4–2x (smoothed), L/R from different line sums + width; ~0.65% of a core). Filter has `lfo_sync` (Free, 1/16 …
  4 bars). Delay/line reads wrap with comparisons, not `%` (halved reverb CPU). Tests: presets valid, finite at
  any block size, silence in → a whole quiet second within 40 s; delay echo timing/feedback/ping-pong; reverb
  RT60, density, width. `glitch` (beat repeater: each Interval rolls Chance → glitch on the line or a random
  1/16 / 1/8 in it; first slice passes live while recorded into a fixed capture buffer, then repeats until
  Length (≥ 2 slices); per repeat dice: Variation (slice ÷2/÷4, ≥ 1/32), Reverse, Pitch (×0.5/×2 by wrapping
  read speed), Echo (slice → ping-pong echo line with damping, tempo-synced); Decay per repeat; 2 ms edge
  fades on both the repeat and its source window; Insert (dry crossfades out) / Mix; dice = `Noise` seeded by
  Take, so renders repeat; host beat when playing, else its own beat from the tempo).
- `project`: `Project` (serde, `#[serde(default)]` everywhere so old sets load; `FORMAT_VERSION` 1; tempo,
  beats/bar, metronome, launch quantize, count-in, record bars, master dB, `tracks: Vec<Track>` (instrument:
  `Option<Device>` (None = audio track), monitor, volume/pan/mute/solo, sends_db, effects, `clips: Vec<Slot{scene,
  clip}>`), `returns`), `Device{id, preset name, params key→value, enabled, kit: Option<PathBuf> (absolute, where the
  .sfz was on this computer; not copied into the set; omitted when None)}` (`Device::new(id, defs, values,
  preset)`, `values(defs)` clamps + defaults + unknown keys), `ClipData` (`Midi{name,length,notes}` |
  `Audio{name,length,bpm,file, #[serde(skip)] data}`). A project = folder `projects_dir()` (Documents/DAW
  Projects, else data dir) `/<name>/<name>.dawset` + `Samples/trackN-sceneM.wav` (mono float). `save` writes
  WAVs, deletes stale `track*.wav`, writes JSON to `.tmp` then renames; `load` reads WAVs (missing → warning,
  clip left out); `list()`, `path_for(name)`, `clean_name`, `name_of`. Autosave:
  `write_autosave(p, origin)` → data dir `autosave/Autosave.dawset` + `origin.txt`, `find_autosave()` →
  `Autosave{path, origin, age}`, `clear_autosave()`. `render.rs`: `ClipData::to_clip/from_clip`
  (shared with the app), `build_host(p, sr)` (fresh Host from a set + warnings; tempo/bpb as queued commands),
  `scene_bars` (longest clip, whole bars), `used_scenes`, `render(p, &[(scene, bars)], sr)` → stereo `Rendered`
  (metronome off, quantize 1 bar, each scene launched `min(1 beat, half a bar)` before its bar line, stop all
  before the end, ring out until 1 s < -80 dB (≥0.5 s, ≤30 s); loop under `assert_no_alloc`). engine: `ClipNote`/`Quantize` derive serde;
  `wav::write` (moved from render-cli).
- `instruments`: registry `INSTRUMENTS: &[InstrumentInfo]` (id, name, description, `create`, presets).
  New instrument = new file with `pub const INFO` + `mod x;` + one entry. `subtractive`: 8 voices,
  2 detuned osc → SVF with filter env → amp ADSR; voice steal = retrigger in place (phase/filter/level continuous;
  velocity is a per-voice `Smoother` (`VELOCITY_MS` 3) set_target on a sounding voice, snap on a fresh one —
  a softer re-strike of a ringing note stepped the level = click; `fm` does the same).
  `fm` ("FM Western"): 2-op FM (ratio, index + index env whose attack follows amp attack so stolen voices
  don't click, mod feedback), octave, pitch-bend env, glide, shared LFO → delayed vibrato + tremolo, breath
  (noise → band-pass at pitch), DC blocker on the mix. Presets: Whistle, Baritone Twang, Tremolo Twang,
  Mission Bell, Desert Harmonica. `vocoder` ("8-bit Vocoder", `uses_input`): voice → 8/16/24 log-spaced
  bands (2 cascaded band-passes each, 120 Hz–7 kHz) → `EnvFollower`s scale the same bands of a poly pulse/saw
  carrier (+ noise for sibilants, following the loudest note's envelope) → DC blocker → `Bitcrusher`; formant
  shift moves carrier bands. Follow Voice mode: `PitchDetector` → `Quantizer` (Free/Chromatic/Major/
  Minor/pentatonics + key) → `Glide` (Retune ms) → pulse osc + harmony notes; keys ignored, carrier gated
  with a 200 ms hang. Presets Auto Robot, Power Chip, Smooth Talker. Live input: app `input.rs` row (mic or looped
  WAV, drag-and-drop, level meter). Later: drift compensation (adjust resample ratio from buffer level) instead
  of trims/gaps; WSL's mic is very bursty (~1 gap per 10 s there). `InstrumentInfo.uses_input` makes the CLI demand `--input` and the app show a
  hint. `common.rs`: `p()` ParamDef shorthand, `db_to_gain`, `pick_voice`
  (same note → free → quietest releasing → oldest), shared by all instruments.
  `epiano` ("Electric Piano", 16 voices): modal model. Mallet = raised-cosine force pulse
  (contact 4..0.3 ms by Stiffness, shorter for harder hits/treble) into three `dsp::Resonator`s
  (tine + tone bar at the pitch, bell at 7.1×, decays halve every 18 semitones up; key up = all
  damped to Release) → `Pickup` curve (Tine: Lorentzian magnet field 1/(1+((u-offset)/gap)²);
  Reed: capacitor gap/(gap-x), tanh-limited to 90 % of the gap), normalised by the RMS of a
  medium swing so knobs change tone more than level; velocity → size (vel^(2·Force)) so hard
  notes bark; mallet/damper noise via band-passed `Noise`; shared DC blocker, Tone LP, tremolo.
  Same note = re-strike the ringing tine; stealing a different note fades it 3 ms first
  (`pending`). Presets Classic Tine, Barking Tine, Mellow Ballad, Glass Tine, Reed Pop, Reed Grit.
  `drums` ("Drums", `InstrumentInfo.drums = true`): GM map (`piece_for`: 35/36 kick, 37 side stick,
  38/40 snare, 41/43 floor, 45/47 mid, 48/50 high tom, 42/44/46 closed/pedal/open hat, 49/52/55/57 crash,
  51/59 ride, 53 bell); note-offs ignored. `Modal` (≤ 8 `Resonator`s struck by a `Mallet`, round-head mode
  ratios `HEAD_RATIOS`, pitch `bend` settling, retuned every 16 samples) for kick (+ filtered click), snare
  (+ wires/crack noise through HP 1.5 kHz + velocity LP), side stick, 3 toms, ride bell; `HiHat` (one
  `Decay` for all three hits = choke, noise HP/LP wash + 6 noise-driven metallic resonators); `Cymbal`
  (12 jittered log-spaced modes, wash + burst noise, high cut darkening as it rings). Per-hit Variation
  (level/contact/pitch jitter), Dynamics curve, per-piece balance consts (`KICK_GAIN`…), group levels
  ramped per block, `OUT_GAIN` 0.22 (beat peaks ≈ -3 dBFS). Only active pieces are rendered. Presets Studio
  Rock, Big Room, Tight & Dry, Vintage 60s, Jazz, Bedroom Pop (dampened, dark). **Drummer** (`DRUMMER_INFO`, `Drums::new(sr, true)`):
  params = `KIT` (21) + `GROOVE_PARAMS` (style, density, complexity, fills, humanize, swing, keep_time,
  take; ids 21..28) joined by a `const fn`; plays `groove::generate` bars itself while `playing &&
  !has_clips` (decided 2026-12, user: once a Drummer track has clips they're in charge, so stopping a
  clip = silence; delete them all to hand back) (`collect_hits`: each block takes hits within half a sample of its samples, from
  `done_until` so block edges never double/miss; hits at their nearest sample; bar cached, regenerated
  when a beat dial changes; 4/4 from beat 0, nothing at negative beats); `make_clip(values)` = 8 bars
  (`CLIP_BARS`) as a `MidiClip` "Drummer". Presets Rock Steady, Driving Rock, Half-Time Ballad, Pop
  Groove, Ride Rock, Bedroom Pop (lazy swung 8ths on the dampened kit). `InstrumentInfo.make_clip: Option<fn(&[f32]) -> MidiClip>` (`plays_itself()`).
  `InstrumentInfo.xy_pad: Option<XyPad{x, y (param keys), x_ends, y_ends (labels), beside (keys of knobs
  shown next to it)}>` (test: keys exist, no repeats); Drummer: density × complexity, beside = the other
  beat dials.
  Free sampled kits: `tools/kits/bedroom_tape.sh [kits dir]` downloads AVL Drumkits Red Zeppelin + Black
  Pearl (CC-BY-SA 3.0, bandshed.net) into the kits folder and builds "Bedroom Tape" from them (ffmpeg: slowed
  3 %, EQ, low-pass, shortened decays, tanh; SFZ by `bedroom_tape_sfz.py`, `<global> volume=7`); samples
  are never committed.
  Sampled kits: `sfz` (pub, parser: `<control>` default_path/note_offset, `<global>/<master>/<group>/
  <region>` inheritance, `#define`, `#include`, comments, values with spaces; sample, key/lokey/hikey/
  pitch_keycenter/pitch_keytrack, lovel/hivel, seq_length/seq_position, lorand/hirand, group/off_by/
  off_mode, volume, amplitude, amp_veltrack, tune, transpose, offset, end; unknown opcodes reported once,
  harmless ones (`QUIET`) not) and `kit` (pub: `SampleKit::load(path)` → `Loaded{kit, warnings}` (WAV only,
  mixed to mono, own rate; missing samples skip their regions), `covers[128]`, `megabytes`; `KitPlayer`
  (real-time: fixed `KIT_VOICES` 48, per-key round-robin counter, `Noise` for lorand, choke fades 5 ms
  fast / 60 ms normal, only voices started before this hit; stealing fades the oldest 2 ms, reuses the
  most faded; linear interpolation at sample rate ratio × tuning; `render(out, gains[(start,end)], scale)`
  ramps a level knob per voice). `InstrumentInfo.create_with_kit: Option<CreateWithKit>` + `uses_kits()`
  + `build(sr, Option<&Arc<SampleKit>>)` (use `build` wherever an instrument may have a kit). `Drums::
  with_kit`: a kit plays the notes it covers (level knob by `group_for(piece)`, `G_OTHER` = none),
  modelled pieces play the rest; `KIT_GAIN` 0.3 (÷ `OUT_GAIN`) puts a normalised kit level with the
  models. Kit swap = a fresh instrument (`SetInstrument`); old one freed on the UI thread.
  `groove` (pub, beat generator): `Groove{style, density, complexity, fills, humanize, swing, ride, take}`,
  `generate(&g, bar, &mut Bar)` fills a fixed `Bar` (`MAX_HITS` 96, `Hit{beat 0..4, note, velocity}`, sorted
  with `sort_unstable_by` = no alloc, audio-thread safe; `render groove` proves it under `assert_no_alloc`).
  Per-16th style weights (`ROCK_KICK`, `ROCK_GHOST`) vs a density threshold; complexity scales off-beat
  weights, adds jitter, ghosts, open hats (step 14/6); beats 1 & 3 kick never moved. Dice = splitmix hash
  of (take, bar, lane, step): any bar generated alone, same every time; simple grooves reuse bar 0's dice
  (repeat), complex ones get per-bar dice. Phrases 8 bars (4 if fills > 0.5): last bar fills (1 or 2 beats,
  8ths/16ths down the toms, crescendo), crash on each phrase's beat 1. Density < 0.15 = half time. Swing
  delays odd 16ths (1 = triplet); humanize = late-only offsets ≤ 0.012 beat + velocity wobble. Only Rock/Pop
  so far (`STYLE_LABELS`).
  Factory presets live in code; user presets are JSON files (see app `presets.rs`).
- `app` (binary `daw`): `audio.rs` wraps cpal (`AudioOutput::start(device, make_host)`, `AudioInput::start(device,
  out_rate)` → mono at the output rate into an rtrb ring; `#[ignore]` hardware test pulls a real mic through a Host); lists devices with the host
  default always first (ALSA in WSL omits it); stream errors split into fatal vs glitch counters. `midi.rs` (midir;
  note on/off, CC64 sustain, CC120/123), `knob.rs` (knob widget from `ParamDef`), `keys.rs` (Ableton-style QWERTY
  playing, Z/X octave), `presets.rs` (user presets in `directories` data dir `presets/<instrument>/*.json`),
  `platform.rs` (all `#[cfg]` OS-specific code, e.g. open folder), `transport.rs` (top bar: play/stop + space,
  BPM drag + tap tempo, beats/bar, metronome, bar.beat + beat lights; re-sent with `apply` when a new Host starts), `track.rs` (`TrackUi`: one track's instrument, preset/knob values,
  clips (`SCENES` = 8 shown), volume dB, pan, mute, solo (Ctrl-click = exclusive), effects (`fx.rs`: `EffectUi` (info, values,
  enabled, preset) shown under the instrument (`editor_ui` = `instrument_ui` + `effects_ui`), On/Off, preset,
  knobs, ▲▼ ✕, + Effect; commands only sent while a device is open, `set_up` rebuilds the chain; `chain_ui` is
  shared by tracks and returns, `make_wet` sets "mix" to 100% on returns), sends A/B (dB, off =
  `MIN_DB`), `returns.rs` (`ReturnUi`: default A = Reverb Hall, B = Delay Dotted Eighth, fully wet; return
  columns after the tracks with meter/volume/pan/mute; clicking the name sets `editing_return` and the editor
  shows its chain), `meter.rs` (`Meter`: upright stereo bars on the faders' scale (`mixer::db_to_pos`) falling 24 dB/s (time-based), 1.5 s peak-hold
  line, latching clip light (>1.0) on top cleared by click, 0 dB tick, hover text; `is_active` → ~30 fps redraw;
  used by tracks, returns, master), `mixer.rs` (Live-style strip widgets: `fader` (vertical, `TAPER` table:
  0 dB at 0.8, +6 top, bottom off; Shift fine, double-click 0 dB), `mini_knob`, `pan_knob` (bipolar arc,
  "25L"), `send_knob` (fader scale up to 0 dB); `db_to_pos`/`pos_to_db` tested). Strip under each track:
  send knobs + pan knob, [n] activator / S / ● arm, `fader_strip` (fader + meter + dB box); returns: pan,
  activator, fader; master fader in the scene column. Arm (`TrackUi.armed`, saved as `Track.armed`, one
  at most, `arm_track`): live playing + Rec go to the armed track whatever is selected (`play_index`,
  `send_play_target`); none armed = the selected track, its ● shown dim (Live's auto-arm), stereo meter
  (`read_peaks`, `meter`, `volume_box` helpers; master volume + meter under the scene column); `set_up` rebuilds it all on a new Host), `ui.rs`
  (collapsible device/MIDI/input setup, then the grid, clip panel and selected track's editor) with child
  module `ui/session.rs` (clip grid: track columns of painted clip cells (green = playing + progress, flashing =
  pending), ■ stop per track, scene ▶ column + ■ All; clip panel: add example / load or drop .mid into the
  selected slot, length in bars, delete, piano-roll preview with playhead), `transport.rs` also has the launch
  quantise picker,
  ● Rec (F9) + record length (Free/1/2/4/8 bars) + count-in, shows "Count-in n" during it; the grid shows the
  recording slot red (flashing while waiting); clip panel has Quantize (1/4..1/32); `TrackUi.audio` (instrument
  picker's "Audio track": no instrument, Monitor toggle, `send_settings`) — Rec on an audio track records the
  input into the selected empty slot (else first empty); audio clips orange, `wave_preview`; Load takes .mid or
  .wav; input panel has "Recording offset" (ms); `controller.rs` (grid controllers: `Model::detect(port name)`
  for APC Mini / mk2, Launchpad Mini MK3 / X / Pro MK3 (programmer mode via SysEx; skips DAW/MIDIIN2 ports),
  pure `decode(msg) -> Action{Pad,Scene,StopTrack,Fader}` and `encode(spot, Light) -> MIDI` tables, unit-tested;
  `Controller` = midir in+out, presses go through an mpsc channel + `ctx.request_repaint()`, lights sent only
  when changed, all off + leave programmer mode on drop) with `ui/controller.rs` (Setup row, auto-connects the
  first one found; keyboard auto-connect skips controllers; pad = launch / empty pad = stop track; APC faders →
  volume via `fader_db`; `update_lights` each frame: first 8 tracks × 8 scenes);
  "Make clip" (shown when `InstrumentInfo.make_clip` is set; `editor_ui` returns the clip →
  `place_made_clip`: selected empty slot of that track, else its first empty one; undoable; switches to
  Clip view), session grid: right-click a clip → Delete; Delete/Backspace deletes the selected clip when
  the grid was clicked last (`DawApp.grid_focused`, set on press inside the grid's scroll area, which also
  clears the roll's note selection), `toggle_record` picks the selected slot (or the track's first empty), `apply_recorded` mirrors engine notes, `ui/set.rs` (Project row above the transport: name, New, Open ▾ (`project::list`),
  Save (Ctrl+S), Save as… (name box, warns on overwrite), Folder, message; drop a .dawset to open; `to_project`
  via `TrackUi::to_file/from_file`, `EffectUi::to_device/from_device`, `ReturnUi::to_file/from_file`,
  `TransportPanel::save_to/load_from`; Export… row (`ExportForm`: scene or all used in order, bars 0 = Auto) →
  `project::render` on a background thread (mpsc result + repaint) → `<project dir or projects_dir/Untitled>/
  Exports/<name>[ - scene N].wav`, message with peak (warns over 0 dB), Show button; open/new = `replace_set` → `restart_engine` (reopens the device, so
  `set_up` builds a fresh Host); recordings in progress aren't saved; `takes` continues from "Take n"; unsaved changes: `snapshot()` = set
  JSON without samples vs `saved_snapshot` (checked every 1 s → `dirty`, `*` after the name); New/Open/drop/
  window close go through `request(Pending)` → `egui::Modal` "Save changes?" (Save (name box if untitled) / Don't
  save / Cancel); close via `close_requested` + `CancelClose`, then `allow_close` + `ViewportCommand::Close`;
  autosave every 120 s if changed, on a thread (`autosave_job`, joined before clearing), never while a recovery
  offer is open; `mark_clean` (save/open/new) clears the autosave; clean quit clears it; startup
  `find_autosave` → recovery row (Recover = load, path = origin, dirty; Discard = clear)),
  `piano_roll.rs` (`PianoRoll` in `DawApp.roll`: view (start/beats, top note, 12 px rows, 38 px keyboard),
  pure helpers `hit` (body/end, end zone ≤ half the note), `snap_delta`, `resized`, `moved` (unit-tested); press =
  grab (Move/Resize) or create (floor-snapped, grid long, then Resize drag); edits a `working` clone, `tidy` +
  `Output::commit` on release (→ `set_clip`); double/right-click or Delete removes (not the note the first click
  of a double-click made); `Output::audition` → live NoteOn/Off on the selected track; wheel/Shift/Ctrl
  scroll/zoom, consumed so the page doesn't scroll; Alt = no snap; selection `Vec<ClipNote>` by value (`group_of`
  finds indices, duplicates handled); `Drag::{Move, Resize, Select (Shift-drag box, adds to `before`), Velocity}`
  act on the whole selection (`move_group` clamps the group's deltas so it keeps its shape, `resize_group`,
  `in_box`; all unit-tested); Shift-click toggles; Ctrl+A / Esc / Delete; velocity lane (52 px under the roll,
  grab the nearest bar ≤ 5 px, preferring selected; vertical drag = relative change)), clip panel: Grid combo,
  name box, ↶ ↷; `ui/history.rs` (`History`: every clip-panel edit goes through `DawApp::edit_clip(i, scene,
  clip, mergeable)` recording before/after (Arc-shared audio, cheap), max 100, mergeable edits to the same slot
  within 600 ms join (Length drag, typing a name); undo/redo re-select the slot; Ctrl+Z, Ctrl+Shift+Z / Ctrl+Y
  (not while typing); cleared when a set is opened/new; recordings aren't undoable), `Clip::set_name`,
  New MIDI clip (1 bar, empty), `MidiClip::notes_mut`, `clip::MIN_NOTE` public, `screenshot.rs`
  (`DAW_SCREENSHOT=x.ppm cargo run -p app` saves the window after 2 s and quits: use it to check UI changes;
  `DAW_OPEN=x.dawset` opens a set first; `DAW_WINDOW_SIZE=1000x1150` for a taller window; `DAW_DETAIL=songwriter` opens that tab).
  `songwriter.rs` (`SongwriterPanel` in `DawApp.songwriter`, third bottom tab `Detail::Songwriter`:
  key/scale/progression preset (grouped by style; sets the scale)/rhythm, voicing (octave, Smooth/
  inversions, Open, + Bass, 7ths palette); pads (`chord_pad`: numeral + name, coloured by `Function`)
  for in-key and borrowed chords: pressing auditions live NoteOn/Off on the selected track (`audition`
  diffs the held pad each frame; `release` when the tab isn't shown), click adds (or replaces the
  selected step); progression strip (width ∝ beats, click selects) + editor (beats ±, type, ◀ ▶ ✕);
  Bass row: style, Movement slider, octave ("from E1"), Take ◀ ▶, Make bass clip; Melody row: style,
  Notes, Leaps, octave ("around C5"), Take, Make melody clip. Each part has a
  `target_picker` ("to: Selected track | Track N (instrument)", `chords_to`/`bass_to`/`melody_to` engine slots,
  removed → selected) and returns `Made{slot, clip}` → `place_made_clip`, which uses the selected
  scene when this track's slot there is empty (so chords then bass line up in one scene)). `xy_pad.rs`
  (pad widget: click/drag sets both params via `from_normalized`, up = high, double-click = defaults,
  guides + accent dot, ends labelled; pure `to_unit`/`to_point` tested); `track.rs` draws an instrument's
  pad + `beside` knobs (rows of 3) first, then its other knobs. `kits.rs` (`KitSlot` per track: `path`
  (kept if loading failed, so saving keeps it), `kit`, background `load` (thread + mpsc), `poll` each
  frame (`TrackUi::poll_kit` → `send_instrument`), Kit row: "Modelled" + .sfz files in the data dir
  `kits/` folder (3 levels deep, `label` = top folder / file), Kits folder button, drop an .sfz on the
  window; Drums ↔ Drummer keeps the kit). `project::render::load_kit` loads a set's kits once each
  (missing → warning, modelled kit). `theme.rs`: Live-like dark look (`apply` at startup: charcoal
  panels, two-tone grey buttons with dark outlines; orange `ACCENT` = on/selected via `selection`, `TRACK_ON`
  yellow activator (track number, = not muted), `SOLO` blue "S", `RECORD` red, `PLAY` green; `toggle`,
  `lit_button`, `SELECTED_SURFACE` for the selected track column/lane header). Use theme colours for new UI. UI keeps its own copy
  of param values and only talks to the audio thread via `Command`s. MIDI events apply at buffer start (not
  sample-accurate yet). `examples/list_devices.rs` diagnoses audio setups.
- `render-cli` (binary `render`): `render project x.dawset --arrangement` exports the timeline (the demo set has one); `render tone …`, `render instrument <id> [--preset name|file.json|all] [--midi file.mid]
  [--input file.wav] [--transpose n]` (`--input` = mono audio_in via `Host::process_with_input`, resampled by
  `input.rs`, padded to full length; demo pattern or MIDI file via `midly`, merged tracks, tempo map, CC64; `song.rs` turns both into
  timed `Event`s; plays through the real `engine::Host` (an instrument that `plays_itself` gets the transport running 8 bars via `RenderOptions.play`, then Stop, instead of a demo pattern), splitting blocks at events = sample-accurate; CPU per voice,
  "ends silent" check), `render session [--bpm --metronome]` (`session.rs`: 4 tracks of example
  clips, panned, sends to returns A (Hall reverb) and B (delay), 3 scenes launched just before bar lines,
  stop all; **stereo** WAV, prints L/R balance), `render effect <id> [--preset P|all] [--midi] [--input wav]` (`effect.rs`: demo pattern on the
  subtractive synth (or input on an audio track) through the effect on track 0, stereo; also writes `-dry.wav`
  / `dry.wav`; keeps rendering (≤30 s extra) until 1 s below -80 dB so tails ring out; prints level change,
  CPU of the effect alone, runs checks; CI renders all presets),
  `render demo-project --out dir` / `render project x.dawset [--scene N --bars B]` (`set.rs`: the session demo
  as a saved set; export via `project::render` + checks; CI saves, reloads and exports it),
  `render audio-loop --input v.wav` (`audio_loop.rs`:
  records 2 bars of input into an audio clip over the Bass clip, checks the take equals the input sample for
  sample, loops it 3x), `render metronome [--bpm --beats-per-bar --bars]` (clicks through the Host in odd block sizes, checks each click
  lands within half a sample of its beat), `render groove [--density --complexity --fills --humanize --swing --ride --take --bars --tempo --preset] [--grid] --out` (`groove.rs`: generated beat on the Drums kit + .mid + text drum notation of bar 1 and the first fill; `--grid` = 3×3 sparse/medium/dense × simple/medium/complex), `render demo-midi --out x.mid`, `render demo-kit --out dir` (`kit.rs`: the modelled Drums
sampled into `Demo Kit.sfz` + `samples/*.wav`, 24-bit stereo 44.1 kHz, 3 velocity layers × 2 round robins,
hat choke; exercises the whole kit path), `render instrument drums|drummer --kit x.sfz`, `render chords [--preset P|all --key --scale --rhythm
--instrument --sound --center --open --bass --repeats --tempo] [--bassline STYLE --movement --take
--bass-instrument --bass-sound (default subtractive "Fat Bass")] [--melody STYLE --density --leaps
--melody-center --melody-instrument --melody-sound (default fm "Whistle"); --take is shared] --out`
(with a bassline/melody also `<out>-bass.wav` / `<out>-melody.wav` + `<out>-mix.wav` of all parts,
all checked; CI renders every bass and melody style) (`chords.rs`: prints chords,
numerals and voicings, writes .mid + WAV via `render_instrument`; CI renders all presets), drum instruments (`InstrumentInfo.drums`) get `pattern::drum_demo()` (rock beat + fill, ride + ghost notes, side stick, then each drum soft/hard) instead of the melodic demo, `render test-voice --out v.wav` (formant-synthesised sung + spoken syllables
  with known pitches, plus `v.mid` chords; `voice.rs`), `render list`,
  `render check file.wav`; writes 32-bit float
  WAV, reads it back, checks silence/NaN/clipping/DC/clicks (`clicks.rs`: second-difference spikes 4x sharper than
  anything within ±50 ms, so saw/square edges pass); exits 1 on failure. Render loop runs under
  `assert_no_alloc` in debug builds (CI runs it on all three OSes).
- Using cpal 0.18: device name is `device.to_string()`, ids via `device.id()`, errors are `cpal::Error` with `.kind()`.
- WSL audio needs `libasound2-plugins` + `~/.asoundrc` routing default→pulse (see README).

## Core architecture: making new instruments easy

The single most important design goal: **adding a new instrument should mean writing one new file plus one line in a registry. No UI code, no engine changes.**

### Instrument interface (starting point, refine as needed)

```rust
pub trait Instrument: Send {
    fn name(&self) -> &str;
    fn params(&self) -> &[ParamDef];            // id, name, min, max, default, unit/curve
    fn set_sample_rate(&mut self, sr: f32);
    fn note_on(&mut self, note: u8, velocity: f32);
    fn note_off(&mut self, note: u8);
    fn set_param(&mut self, id: usize, value: f32);
    fn process(&mut self, audio_in: &[f32], out: &mut [f32]); // audio_in lets vocoders etc. use live input
    fn reset(&mut self);
}
```

Effects follow a similar `Effect` trait (params plus `process(in, out)`).

### Rules that make this work
- **Auto-generated UI:** the app builds knobs/sliders for any instrument from `params()`. Instruments never contain UI code.
- **Registry:** instruments and effects register themselves in a single list (name → constructor).
- **Presets:** parameter values save to and load from files, so good sounds can be kept and shared with the band.
- **Polyphony and voice limits:** each instrument declares or enforces a max voice count. Be mindful of CPU, since this should eventually run on modest hardware.
- **Parameter smoothing:** smooth parameter changes to avoid zipper noise and clicks.

## Real-time audio rules (non-negotiable)

Code that runs on the audio thread (the `cpal` callback and everything `process()` calls) must **never**:
- allocate or free memory (no `Vec::push` that can grow, no `Box::new`, no `String` formatting)
- lock a mutex or wait on anything
- do file or network I/O
- print or log (use a lock-free queue to send messages out instead)
- touch UI state directly

Pre-allocate everything up front. Communicate with the UI via lock-free queues and atomics. Enable `assert_no_alloc` in debug builds to catch violations. Avoid producing NaN/denormals, and flush denormals where relevant.

## Testing: Claude can't hear, so render to files

Build a **render CLI** early:

```
render --instrument fm_western --preset whistle --midi riff.mid --out test.wav
render --instrument vocoder_8bit --input voice.wav --out robot.wav
```

For every new instrument or effect, Claude should:
1. Render a short test WAV (a few notes or a scale; for vocoders, a test input file).
2. Automatically check: not silent, no NaN/inf, no hard clipping (peak below 0 dBFS), no DC offset, no clicks at note on/off.
3. Report the CPU cost (e.g. time to render N seconds vs real time, per voice).
4. Tell me which file to listen to and what to listen for.

I listen and give feedback ("more twang, less buzz"), then Claude iterates. Unit-test DSP building blocks (oscillator frequency, envelope timing, filter response) where practical.

## Milestones

1. **Hello audio:** Rust app opens a window, lists and selects audio output devices, plays a test tone. Include a headless way to render the tone to a WAV, so it can be verified in WSL. Confirm the native Windows build works too. CI builds on all three OSes.
2. **First instrument:** `Instrument` trait, registry, one simple subtractive synth (osc → filter → amp envelope), playable from a MIDI keyboard, with auto-generated knobs.
3. **Render CLI:** offline WAV rendering plus automatic checks (see Testing).
4. **First custom instruments:** an FM synth with spaghetti western presets, and an 8-bit vocoder (band-split vocoder with a pulse/square carrier, optional pitch quantise and bitcrush) using live mic input.
5. **Session View (the Live-style core):** clip grid, record MIDI/audio loops into clip slots, launch clips and scenes, quantised launch synced to tempo, metronome. Support grid controllers (Launchpad / APC Mini style) for launching.
6. **Mixer and effects:** per-track volume/pan/mute/solo, sends/returns, metering, an `Effect` trait with a few basics (delay, reverb, filter, distortion/bitcrush).
7. **Projects:** save/load sets, export to WAV.
8. **Later:** Arrangement View, audio warping/time-stretch, CLAP hosting, Raspberry Pi build.

Session View comes before Arrangement View: the main use is sketching ideas with the band.

## How I'll ask for new instruments

I'll describe a sound in musical, non-technical terms. When I do:
1. Briefly propose the synthesis approach (e.g. "2-operator FM with a pitch-bend envelope for the whistle") and the parameter list, then build it unless I've asked to discuss first.
2. Reuse `/crates/dsp` building blocks, and add new reusable blocks there rather than inside the instrument.
3. Include 3–6 musically useful presets that match my description.
4. Run the render tests and report as described above.

## Working conventions

- Small commits with clear messages. Keep `main` building on all platforms.
- Run `cargo fmt`, `cargo clippy` and `cargo test` before declaring work done.
- Explain any new crate before adding it (what it does, why it's needed).
- If a request conflicts with the real-time rules or the cross-platform rules, say so and suggest an alternative.
- Keep this file up to date as the architecture evolves.
