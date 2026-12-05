//! The engine on the audio thread: a set of tracks (each with an instrument and a row
//! of clip slots, MIDI or audio), the transport and the metronome, fed by a lock-free
//! command queue.
//!
//! Any thread (UI, MIDI) can push [`Command`]s; the audio thread applies them at the
//! start of each buffer. Nothing here blocks or allocates on the audio thread.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crossbeam_queue::ArrayQueue;
use dsp::Smoother;

use crate::arrangement::Lane;
use crate::audio_clip::FADE_SECONDS;
use crate::clip::{Clip, ClipNote};
use crate::effect::{Effect, EffectChain};
use crate::input::InputSource;
use crate::mixer::Strip;
use crate::record::{AudioTake, RecordEvent, RecordState, Recorder};
use crate::session::{ClipPlayer, ClipState, EventBuf, Launch, MAX_SCENES, Quantize};
use crate::transport::{Metronome, Transport};
use crate::{AtomicF32, AtomicF64, Instrument, SongPosition};

/// Most tracks the engine can hold. Slots are created up front (empty ones cost
/// nothing), so adding a track never allocates on the audio thread.
pub const MAX_TRACKS: usize = 16;
/// Return tracks (A, B): each has its own effects, fed by every track's send to it.
pub const MAX_RETURNS: usize = 2;
/// Mixer channels: the tracks, then the returns. Commands that take a `track` for
/// volume, pan, mute and effects also accept a return's channel (see
/// [`return_channel`]); [`HostShared::track_peaks`] has one per channel.
pub const MAX_CHANNELS: usize = MAX_TRACKS + MAX_RETURNS;

/// The mixer channel of return `i` (0 = A).
pub const fn return_channel(i: usize) -> usize {
    MAX_TRACKS + i
}

/// A message to the audio thread.
pub enum Command {
    /// Live playing (computer keyboard, MIDI keyboard) goes to the selected track.
    /// A note-off always goes to the track that got the note-on, so switching tracks
    /// while holding a note can't leave it stuck.
    NoteOn {
        note: u8,
        velocity: f32,
    },
    NoteOff {
        note: u8,
    },
    /// A note on a particular track, for auditioning (pressing a note in the piano
    /// roll, a chord pad): never recorded. End it with an ordinary `NoteOff`.
    NoteOnTrack {
        track: usize,
        note: u8,
        velocity: f32,
    },
    /// Sustain pedal down (true) or up (false). While down, released notes keep
    /// sounding until the pedal comes up.
    Sustain(bool),
    /// Which track live playing goes to.
    SelectTrack(usize),
    /// Release every note on every track (they fade out normally).
    AllNotesOff,
    /// Silence every track immediately.
    Panic,
    SetParam {
        track: usize,
        id: usize,
        value: f32,
    },
    /// Put an instrument on a track (None = empty the track). The old one is sent back
    /// on the garbage queue so it's freed on a non-audio thread.
    SetInstrument {
        track: usize,
        instrument: Option<Box<dyn Instrument>>,
    },
    /// Track volume as a linear gain (1.0 = unchanged). Smoothed, so no zipper noise.
    SetTrackVolume {
        track: usize,
        gain: f32,
    },
    SetTrackMute {
        track: usize,
        muted: bool,
    },
    /// -1 = hard left, 0 = centre, 1 = hard right.
    SetTrackPan {
        track: usize,
        pan: f32,
    },
    /// How much of a track goes to return `send` (linear gain, 0 = none). Taken after
    /// the track's volume and pan ("post-fader"), so muting a track mutes its sends.
    SetSend {
        track: usize,
        send: usize,
        gain: f32,
    },
    /// While any track is soloed, only soloed tracks are heard (returns stay on).
    SetTrackSolo {
        track: usize,
        solo: bool,
    },
    /// Master volume as a linear gain.
    SetMasterVolume(f32),
    /// Put an effect into a track's chain at `index` (past the end = at the end),
    /// switched on. If the chain is full it comes back as garbage.
    InsertEffect {
        track: usize,
        index: usize,
        effect: Box<dyn Effect>,
    },
    /// Take an effect out of a track's chain (it comes back as garbage).
    RemoveEffect {
        track: usize,
        index: usize,
    },
    /// Move an effect to another position in its track's chain.
    MoveEffect {
        track: usize,
        from: usize,
        to: usize,
    },
    SetEffectParam {
        track: usize,
        index: usize,
        id: usize,
        value: f32,
    },
    /// Switch an effect on, or off (bypassed).
    SetEffectEnabled {
        track: usize,
        index: usize,
        on: bool,
    },
    /// Put a clip in a slot (None = empty it). The old one comes back as garbage.
    SetClip {
        track: usize,
        slot: usize,
        clip: Option<Box<Clip>>,
    },
    /// Launch a clip at the next quantise boundary (starts the transport if stopped).
    LaunchClip {
        track: usize,
        slot: usize,
    },
    /// Stop a track's clip at the next quantise boundary.
    StopClip {
        track: usize,
    },
    /// Launch row `slot` on every track (tracks with an empty slot there stop).
    LaunchScene(usize),
    /// Stop every track's clip at the next quantise boundary.
    StopAllClips,
    SetLaunchQuantize(Quantize),
    /// Loop the song between two positions (beats), or None for no loop. Playing up to
    /// the end jumps back to the start (not while recording into a clip).
    SetLoop(Option<(f64, f64)>),
    /// Replace a track's Arrangement View timeline (None = empty it). The old one
    /// comes back as garbage.
    SetLane {
        track: usize,
        lane: Option<Box<Lane>>,
    },
    /// Every track goes back to playing its timeline (session clips stop at once).
    /// A track stops following its timeline when one of its session clips starts.
    BackToArrangement,
    /// Stop clips, release notes, remove the instrument and clips from a track, and
    /// put its volume, pan, mute and solo back to their defaults.
    ClearTrack(usize),
    /// Record into a slot. A MIDI clip records live notes: it must come from
    /// `MidiClip::for_recording` (new recording) or `for_overdub` (adding to the clip
    /// already there), so there's room for notes. An audio clip (from
    /// `AudioClip::for_recording`) records the audio input. Starts after the count-in if
    /// stopped, else at the next launch boundary. `bars` = stop by itself after that
    /// many bars (new recordings only).
    Record {
        track: usize,
        slot: usize,
        clip: Box<Clip>,
        overdub: bool,
        bars: Option<u32>,
    },
    /// Finish recording: a new recording ends on the next bar line (and loops from
    /// there); an overdub ends straight away.
    StopRecording,
    /// Bars of count-in before recording, when starting from stopped (0 = none).
    SetCountIn(u32),
    /// How late the audio input arrives (ms): audio recordings are shifted this much
    /// earlier so they line up with the beat.
    SetInputLatency(f32),
    /// Pass the audio input straight through a track (to hear yourself).
    SetTrackMonitor {
        track: usize,
        on: bool,
    },
    /// Replace the audio input (None = no input). The old one comes back as garbage.
    SetInput(Option<InputSource>),
    /// Start the transport from the top.
    Play,
    /// Start (or jump) to a song position in beats. Session clips stop.
    PlayFrom(f64),
    Stop,
    /// Tempo in beats per minute.
    SetTempo(f64),
    SetBeatsPerBar(u32),
    SetMetronome(bool),
}

/// Things the audio thread is done with, sent back to be freed elsewhere (freeing
/// memory on the audio thread isn't allowed).
pub enum Garbage {
    Instrument(Box<dyn Instrument>),
    Effect(Box<dyn Effect>),
    Clip(Box<Clip>),
    Lane(Box<Lane>),
    Input(InputSource),
}

/// Shared state between the host and the rest of the app.
///
/// `ArrayQueue` is a fixed-capacity queue several threads can push to without locks;
/// its memory is allocated once, when it's created.
pub struct HostShared {
    pub commands: ArrayQueue<Command>,
    pub garbage: ArrayQueue<Garbage>,
    /// Sounding voices, all tracks together.
    pub active_voices: AtomicU32,
    /// Sounding voices per track.
    pub track_voices: [AtomicU32; MAX_TRACKS],
    /// Loudest output sample per track, [left, right], since the UI last read it (the
    /// UI resets them), after the track's volume and pan. For level meters.
    /// Indexed by mixer channel: tracks, then returns.
    pub track_peaks: [[AtomicF32; 2]; MAX_CHANNELS],
    /// The same for the master output.
    pub master_peaks: [AtomicF32; 2],
    /// Loudest input sample since the UI last read it (the UI resets it to 0).
    pub input_peak: AtomicF32,
    /// Count of live-input hiccups (ran dry / skipped ahead).
    pub input_glitches: AtomicU32,
    /// Transport state, for display.
    pub playing: AtomicBool,
    /// Position in beats (updated once per buffer).
    pub beat: AtomicF64,
    /// Each track's clip state, packed (see [`ClipState`](crate::session::ClipState)).
    pub clip_states: [AtomicU32; MAX_TRACKS],
    /// How far into its playing clip each track is (beats).
    pub clip_positions: [AtomicF64; MAX_TRACKS],
    /// Whether each track is playing its timeline (false once a session clip took
    /// over, until Back to Arrangement).
    pub following: [AtomicBool; MAX_TRACKS],
    /// Recorded notes and the end of each recording, for the UI to copy.
    pub recorded: ArrayQueue<RecordEvent>,
    /// What the recorder is doing (see [`RecordState::pack`]).
    pub record_state: AtomicU32,
    /// Every clip start and stop, for recording into the Arrangement View. The UI
    /// should empty it regularly (if it fills, new ones are dropped).
    pub launches: ArrayQueue<Launch>,
}

impl HostShared {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            commands: ArrayQueue::new(1024),
            garbage: ArrayQueue::new(256),
            active_voices: AtomicU32::new(0),
            track_voices: std::array::from_fn(|_| AtomicU32::new(0)),
            track_peaks: std::array::from_fn(|_| [AtomicF32::new(0.0), AtomicF32::new(0.0)]),
            master_peaks: [AtomicF32::new(0.0), AtomicF32::new(0.0)],
            input_peak: AtomicF32::new(0.0),
            input_glitches: AtomicU32::new(0),
            playing: AtomicBool::new(false),
            beat: AtomicF64::new(0.0),
            clip_states: std::array::from_fn(|_| AtomicU32::new(ClipState::default().pack())),
            clip_positions: std::array::from_fn(|_| AtomicF64::new(0.0)),
            following: std::array::from_fn(|_| AtomicBool::new(true)),
            recorded: ArrayQueue::new(8192),
            launches: ArrayQueue::new(1024),
            record_state: AtomicU32::new(0),
        })
    }

    /// Queue a command. If the queue is full (audio thread stalled), the command is
    /// dropped rather than blocking the caller.
    pub fn send(&self, cmd: Command) {
        let _ = self.commands.push(cmd);
    }

    /// Free things the audio thread has finished with. Call regularly from the UI.
    pub fn collect_garbage(&self) {
        while self.garbage.pop().is_some() {}
    }
}

/// Most frames rendered in one go; bigger buffers are split up.
const MAX_BLOCK: usize = 1024;
/// Upper bound on commands handled per buffer, so a flood can't stall the audio.
const MAX_COMMANDS_PER_BLOCK: usize = 256;
/// Most beats that can start within one block (999 BPM at 8 kHz is ~2).
const MAX_BEATS_PER_BLOCK: usize = 16;
/// `live_notes` value for "not held".
const NO_TRACK: u8 = u8::MAX;

/// One track: an instrument, its clips, and its mixer settings.
struct Track {
    instrument: Option<Box<dyn Instrument>>,
    clips: [Option<Box<Clip>>; MAX_SCENES],
    player: ClipPlayer,
    /// The Arrangement View timeline.
    lane: Option<Box<Lane>>,
    /// Playing the timeline (not a session clip).
    follow: bool,
    /// The timeline fading out after a stop or jump: (song position it's at, gain).
    lane_fade: Option<(f64, f32)>,
    /// Effects the track's sound goes through, before its volume and pan.
    effects: EffectChain,
    /// Volume, pan, mute, solo.
    strip: Strip,
    /// Gain of the send to each return (gliding).
    sends: [Smoother; MAX_RETURNS],
    /// Pass the audio input through.
    monitor: bool,
}

impl Track {
    fn new(sample_rate: f32) -> Self {
        Self {
            instrument: None,
            clips: std::array::from_fn(|_| None),
            player: ClipPlayer::new(),
            lane: None,
            follow: true,
            lane_fade: None,
            effects: EffectChain::new(sample_rate),
            strip: Strip::new(sample_rate),
            sends: std::array::from_fn(|_| Smoother::new(0.0, SEND_SMOOTH_MS, sample_rate)),
            monitor: false,
        }
    }
}

/// How quickly send changes take effect (ms).
const SEND_SMOOTH_MS: f32 = 5.0;

/// A return track: what the tracks send to it, through its effects, then its own
/// volume and pan.
struct Return {
    effects: EffectChain,
    strip: Strip,
    /// The sends arriving this chunk: [left, right].
    bus: [Vec<f32>; 2],
}

/// The audio-thread side. Create it off the audio thread, then move it into the
/// audio callback.
pub struct Host {
    tracks: Vec<Track>,
    shared: Arc<HostShared>,
    /// One track's output for one chunk (mono, then the left side once it's stereo).
    scratch: Vec<f32>,
    /// The right side of `scratch`.
    scratch_r: Vec<f32>,
    /// One track's clip note events for one chunk.
    events: EventBuf,
    launch_quantize: Quantize,
    /// The clip each track's player was last reported playing (see `report_launches`).
    reported: [Option<usize>; MAX_TRACKS],
    /// The song loop (start, end) in beats.
    loop_region: Option<(f64, f64)>,
    recorder: Option<Recorder>,
    /// Audio being recorded (lives a little past the recorder: see `AudioTake`).
    audio_take: Option<AudioTake>,
    /// Input latency in samples.
    input_latency: usize,
    count_in_bars: u32,
    /// Audio clip fade-out speed (gain per sample).
    fade_step: f32,
    /// All tracks mixed, for one chunk: [left, right].
    mix: [Vec<f32>; 2],
    /// The master channel (its pan is a balance control).
    master: Strip,
    returns: Vec<Return>,
    /// Holds one chunk of input audio, padded with silence if the caller ran short.
    in_scratch: Vec<f32>,
    /// Where live/looped input comes from (render CLI passes input directly instead).
    input: Option<InputSource>,
    /// One chunk read from `input`.
    source_scratch: Vec<f32>,
    sample_rate: f32,
    transport: Transport,
    metronome: Metronome,
    /// Track that live playing goes to.
    selected: usize,
    /// For each note held from a keyboard: the track it was sent to (or NO_TRACK).
    live_notes: [u8; 128],
    pedal_down: bool,
    /// Notes released while the pedal was down, waiting for pedal-up.
    sustained: [bool; 128],
}

impl Host {
    /// A host with `instrument` (if any) on track 0, which is selected.
    pub fn new(
        instrument: Option<Box<dyn Instrument>>,
        shared: Arc<HostShared>,
        sample_rate: f32,
    ) -> Self {
        let mut host = Self {
            tracks: (0..MAX_TRACKS).map(|_| Track::new(sample_rate)).collect(),
            shared,
            scratch: vec![0.0; MAX_BLOCK],
            scratch_r: vec![0.0; MAX_BLOCK],
            events: EventBuf::new(),
            launch_quantize: Quantize::Bars(1),
            reported: [None; MAX_TRACKS],
            loop_region: None,
            recorder: None,
            audio_take: None,
            input_latency: 0,
            count_in_bars: 1,
            fade_step: (1.0 / (FADE_SECONDS * sample_rate as f64)) as f32,
            mix: [vec![0.0; MAX_BLOCK], vec![0.0; MAX_BLOCK]],
            master: Strip::new(sample_rate),
            returns: (0..MAX_RETURNS)
                .map(|_| Return {
                    effects: EffectChain::new(sample_rate),
                    strip: Strip::new(sample_rate),
                    bus: [vec![0.0; MAX_BLOCK], vec![0.0; MAX_BLOCK]],
                })
                .collect(),
            in_scratch: vec![0.0; MAX_BLOCK],
            input: None,
            source_scratch: vec![0.0; MAX_BLOCK],
            sample_rate,
            transport: Transport::new(sample_rate),
            metronome: Metronome::new(sample_rate),
            selected: 0,
            live_notes: [NO_TRACK; 128],
            pedal_down: false,
            sustained: [false; 128],
        };
        if let Some(inst) = instrument {
            host.set_instrument(0, Some(inst));
        }
        host
    }

    /// Put an instrument on a track, returning the old one. Use directly before the
    /// host is handed to the audio thread; afterwards, send [`Command::SetInstrument`].
    pub fn set_instrument(
        &mut self,
        track: usize,
        instrument: Option<Box<dyn Instrument>>,
    ) -> Option<Box<dyn Instrument>> {
        let Some(t) = self.tracks.get_mut(track) else {
            // No such track: hand it straight back, so it's freed off the audio thread.
            return instrument;
        };
        let mut instrument = instrument;
        if let Some(inst) = instrument.as_mut() {
            inst.set_sample_rate(self.sample_rate);
        }
        std::mem::replace(&mut t.instrument, instrument)
    }

    /// Put a clip in a slot, returning the old one. Like [`set_instrument`](Self::set_instrument),
    /// for setting up before the host runs; afterwards send [`Command::SetClip`].
    pub fn set_clip(
        &mut self,
        track: usize,
        slot: usize,
        clip: Option<Box<Clip>>,
    ) -> Option<Box<Clip>> {
        let Some(t) = self.tracks.get_mut(track) else {
            return clip;
        };
        if slot >= MAX_SCENES {
            return clip;
        }
        if t.player.is_playing_slot(slot) {
            // The notes it was holding may not be in the new version: release them.
            // (If the slot is now empty, the player stops.)
            t.player.release_all(t.instrument.as_mut());
            if clip.is_none() {
                t.player.stop_now(self.transport.beat());
            }
        }
        std::mem::replace(&mut t.clips[slot], clip)
    }

    /// Replace a track's timeline, returning the old one. Like [`set_clip`](Self::set_clip),
    /// for setting up; afterwards send [`Command::SetLane`].
    pub fn set_lane(&mut self, track: usize, lane: Option<Box<Lane>>) -> Option<Box<Lane>> {
        let Some(t) = self.tracks.get_mut(track) else {
            return lane;
        };
        if t.follow && t.lane.is_some() {
            // Notes it was holding may not be in the new version.
            t.player.release_all(t.instrument.as_mut());
        }
        std::mem::replace(&mut t.lane, lane)
    }

    /// The playhead is about to stop or jump: release notes from the timelines, and
    /// fade out their audio from where it is.
    fn leave_timelines(&mut self) {
        let beat = self.transport.beat();
        let playing = self.transport.playing();
        for t in &mut self.tracks {
            if t.follow && t.lane.is_some() {
                t.player.release_all(t.instrument.as_mut());
                if playing {
                    t.lane_fade = Some((beat, 1.0));
                }
            }
        }
    }

    /// Launch a clip (None = stop) on a track at the next quantise boundary.
    fn launch(&mut self, track: usize, slot: Option<usize>) {
        if track >= MAX_TRACKS || slot.is_some_and(|s| s >= MAX_SCENES) {
            return;
        }
        if !self.transport.playing() {
            if slot.is_none() {
                return;
            }
            // Like Ableton: launching a clip while stopped starts the song.
            self.transport.play();
        }
        let at = self
            .launch_quantize
            .next(self.transport.beat(), self.transport.beats_per_bar());
        self.tracks[track].player.launch(slot, at);
    }

    /// Start recording (see [`Command::Record`]).
    fn start_recording(
        &mut self,
        track: usize,
        slot: usize,
        mut clip: Box<Clip>,
        overdub: bool,
        bars: Option<u32>,
    ) {
        // One recording at a time: finish any other first.
        self.end_recording_now();
        if track >= MAX_TRACKS || slot >= MAX_SCENES {
            self.throw_away(Garbage::Clip(clip));
            return;
        }
        let per_bar = self.transport.beats_per_bar() as f64;
        let start = if self.transport.playing() {
            self.launch_quantize
                .next(self.transport.beat(), self.transport.beats_per_bar())
        } else {
            self.transport
                .play_from(-(self.count_in_bars as f64) * per_bar);
            0.0
        };
        let audio = matches!(*clip, Clip::Audio(_));
        let overdub = overdub && !audio && self.tracks[track].clips[slot].is_some();
        let end = if overdub {
            None
        } else {
            let length = bars.map(|b| b.max(1) as f64 * per_bar);
            clip.set_length(length.unwrap_or(crate::clip::OPEN_LENGTH));
            length.map(|l| start + l)
        };
        if let Clip::Audio(a) = &*clip {
            // Played back at this tempo, the audio comes out at its original speed.
            a.data.set_bpm(self.transport.bpm());
            a.data.set_len(0);
            self.audio_take = Some(AudioTake::new(track, slot, start, end, self.input_latency));
        }
        if let Some(old) = self.set_clip(track, slot, Some(clip)) {
            self.throw_away(Garbage::Clip(old));
        }
        // The clip plays while it's recorded, so it loops on straight after with no
        // gap. (Audio stays silent until then: see `render_audio`'s `mute`.)
        if !self.tracks[track].player.is_playing_slot(slot) {
            self.tracks[track].player.launch(Some(slot), start);
        }
        self.recorder = Some(Recorder::new(track, slot, start, end, overdub));
    }

    /// The audio take for the same slot as the recorder.
    fn take_for(&mut self, rec_track: usize, rec_slot: usize) -> Option<&mut AudioTake> {
        self.audio_take
            .as_mut()
            .filter(|t| t.track == rec_track && t.slot == rec_slot)
    }

    /// Record button pressed again: see [`Command::StopRecording`].
    fn stop_recording(&mut self) {
        let Some(rec) = self.recorder.as_mut() else {
            return;
        };
        let now = self.transport.beat();
        if rec.overdub || now < rec.start {
            self.end_recording_now();
            return;
        }
        // End on the next bar line, at least one bar in, and keep a fixed length if
        // that's sooner.
        let per_bar = self.transport.beats_per_bar() as f64;
        let mut end = Quantize::Bars(1)
            .next(now, self.transport.beats_per_bar())
            .max(rec.start + per_bar);
        if let Some(fixed) = rec.end {
            end = end.min(fixed);
        }
        rec.end = Some(end);
        let (track, slot, start) = (rec.track, rec.slot, rec.start);
        // Set the loop length now, so playback loops exactly at the end.
        if let Some(clip) = self.tracks[track].clips[slot].as_mut() {
            clip.set_length(end - start);
        }
        if let Some(take) = self.take_for(track, slot) {
            take.end = Some(end);
        }
    }

    /// Finish (or cancel, if it hasn't started) the recording right now.
    fn end_recording_now(&mut self) {
        let Some(rec) = self.recorder.as_ref() else {
            return;
        };
        let now = self.transport.beat();
        if now < rec.start && !rec.overdub {
            // Never started: put things back as they were (an empty slot).
            let (track, slot) = (rec.track, rec.slot);
            self.recorder = None;
            if self.take_for(track, slot).is_some() {
                self.audio_take = None;
            }
            if let Some(old) = self.set_clip(track, slot, None) {
                self.throw_away(Garbage::Clip(old));
            }
            let _ = self.shared.recorded.push(RecordEvent::Ended {
                track,
                slot,
                length: None,
            });
            return;
        }
        let per_bar = self.transport.beats_per_bar() as f64;
        let end = rec.end.unwrap_or_else(|| {
            // Stopped abruptly: round the length up to whole bars.
            Quantize::Bars(1)
                .next(now, self.transport.beats_per_bar())
                .max(rec.start + per_bar)
        });
        self.finish_recording(now.min(end), end);
    }

    /// Close held notes at `at`, fix the clip's length (new recordings end at `end`),
    /// tidy it and tell the UI.
    fn finish_recording(&mut self, at: f64, end: f64) {
        let Some(mut rec) = self.recorder.take() else {
            return;
        };
        let mut closed = [(0u8, 0.0f64, 0.0f64, 0.0f32); 128];
        let mut count = 0;
        rec.close_all(at, |n, on, off, v| {
            closed[count] = (n, on, off, v);
            count += 1;
        });
        for &(note, on, off, velocity) in &closed[..count] {
            self.record_note(&rec, note, on, off, velocity);
        }
        if let Some(take) = self.take_for(rec.track, rec.slot) {
            take.end = Some(end);
        }
        let t = &mut self.tracks[rec.track];
        let Some(clip) = t.clips[rec.slot].as_mut() else {
            return;
        };
        if !rec.overdub {
            clip.set_length(end - rec.start);
        }
        if let Some(midi) = clip.as_midi_mut() {
            midi.tidy();
        }
        let _ = self.shared.recorded.push(RecordEvent::Ended {
            track: rec.track,
            slot: rec.slot,
            length: Some(clip.length()),
        });
    }

    /// Add a played note (song positions `on`..`off`) to the clip being recorded.
    fn record_note(&mut self, rec: &Recorder, note: u8, on: f64, off: f64, velocity: f32) {
        let t = &mut self.tracks[rec.track];
        let Some(clip) = t.clips[rec.slot].as_mut().and_then(|c| c.as_midi_mut()) else {
            return;
        };
        let start = if rec.overdub {
            // Position within the loop as it's playing now.
            let loop_start = t.player.playing_start().unwrap_or(rec.start);
            (on - loop_start).rem_euclid(clip.length)
        } else {
            on - rec.start
        };
        if start >= clip.length {
            return;
        }
        let note = ClipNote {
            start,
            length: (off - on).min(clip.length - start),
            note,
            velocity,
        };
        if clip.push_recorded(note) {
            let _ = self.shared.recorded.push(RecordEvent::Note {
                track: rec.track,
                slot: rec.slot,
                note,
            });
        }
    }

    fn stop_all_clips_now(&mut self) {
        let beat = self.transport.beat();
        for t in &mut self.tracks {
            t.player.stop_now(beat);
            t.player.release_all(t.instrument.as_mut());
        }
    }

    /// A mixer channel's strip: a track's, or a return's (see [`MAX_CHANNELS`]).
    fn strip_mut(&mut self, channel: usize) -> Option<&mut Strip> {
        match channel.checked_sub(MAX_TRACKS) {
            None => self.tracks.get_mut(channel).map(|t| &mut t.strip),
            Some(r) => self.returns.get_mut(r).map(|r| &mut r.strip),
        }
    }

    /// A mixer channel's effects.
    fn chain_mut(&mut self, channel: usize) -> Option<&mut EffectChain> {
        match channel.checked_sub(MAX_TRACKS) {
            None => self.tracks.get_mut(channel).map(|t| &mut t.effects),
            Some(r) => self.returns.get_mut(r).map(|r| &mut r.effects),
        }
    }

    /// Volume of a track or return (`track` is a mixer channel).
    pub fn set_track_volume(&mut self, track: usize, gain: f32) {
        if let Some(s) = self.strip_mut(track)
            && gain.is_finite()
        {
            s.volume = gain.clamp(0.0, 4.0);
        }
        self.update_strips();
    }

    pub fn set_track_mute(&mut self, track: usize, muted: bool) {
        if let Some(s) = self.strip_mut(track) {
            s.muted = muted;
        }
        self.update_strips();
    }

    pub fn set_track_pan(&mut self, track: usize, pan: f32) {
        if let Some(s) = self.strip_mut(track)
            && pan.is_finite()
        {
            s.pan = pan.clamp(-1.0, 1.0);
        }
        self.update_strips();
    }

    /// How much of `track` goes to return `send` (see [`Command::SetSend`]).
    pub fn set_send(&mut self, track: usize, send: usize, gain: f32) {
        if let Some(t) = self.tracks.get_mut(track)
            && let Some(s) = t.sends.get_mut(send)
            && gain.is_finite()
        {
            s.set_target(gain.clamp(0.0, 4.0));
        }
    }

    /// Solo a track (not a return).
    pub fn set_track_solo(&mut self, track: usize, solo: bool) {
        if let Some(t) = self.tracks.get_mut(track) {
            t.strip.solo = solo;
        }
        self.update_strips();
    }

    /// Put an effect into a track's chain (see [`Command::InsertEffect`]); hands it
    /// back if there's no room. For setting up a fresh host; afterwards, send the command.
    pub fn insert_effect(
        &mut self,
        track: usize,
        index: usize,
        effect: Box<dyn Effect>,
    ) -> Result<(), Box<dyn Effect>> {
        match self.chain_mut(track) {
            Some(c) => c.insert(index, effect),
            None => Err(effect),
        }
    }

    /// Set an effect's parameter (setting up a fresh host).
    pub fn set_effect_param(&mut self, track: usize, index: usize, id: usize, value: f32) {
        if let Some(c) = self.chain_mut(track) {
            c.set_param(index, id, value);
        }
    }

    /// Switch an effect on or off straight away (setting up a fresh host).
    pub fn set_effect_enabled(&mut self, track: usize, index: usize, on: bool) {
        if let Some(c) = self.chain_mut(track) {
            c.snap_enabled(index, on);
        }
    }

    pub fn set_master_volume(&mut self, gain: f32) {
        if gain.is_finite() {
            self.master.volume = gain.clamp(0.0, 4.0);
        }
        self.master.update(false);
    }

    fn any_solo(&self) -> bool {
        self.tracks.iter().any(|t| t.strip.solo)
    }

    /// Every track glides to its settings (solo on one track affects all the others).
    fn update_strips(&mut self) {
        let any_solo = self.any_solo();
        for t in &mut self.tracks {
            t.strip.update(any_solo);
        }
        for r in &mut self.returns {
            r.strip.update(false); // returns are never silenced by a solo
        }
    }

    pub fn select_track(&mut self, track: usize) {
        if track < MAX_TRACKS {
            self.selected = track;
        }
    }

    /// Settle every track's volume straight away (no glide), e.g. before starting.
    pub fn snap_volumes(&mut self) {
        let any_solo = self.any_solo();
        for t in &mut self.tracks {
            t.strip.snap(any_solo);
            for s in &mut t.sends {
                s.snap(s.target());
            }
        }
        for r in &mut self.returns {
            r.strip.snap(false);
        }
        self.master.snap(false);
    }

    fn instrument(&mut self, track: usize) -> Option<&mut Box<dyn Instrument>> {
        self.tracks.get_mut(track)?.instrument.as_mut()
    }

    fn live_note_on(&mut self, note: u8, velocity: f32) {
        let beat = self.transport.beat();
        if let Some(rec) = self.recorder.as_mut()
            && rec.track == self.selected
        {
            rec.note_on(note, velocity, beat);
        }
        self.note_on_track(self.selected, note, velocity);
    }

    /// Start a live note on `track` (remembered, so its note-off finds it).
    fn note_on_track(&mut self, track: usize, note: u8, velocity: f32) {
        if track >= MAX_TRACKS {
            return;
        }
        let n = note as usize & 127;
        // Already held on another track (e.g. selected a new track mid-note, then hit
        // the same key again): release it there first.
        let old = self.live_notes[n];
        if old != NO_TRACK
            && old as usize != track
            && let Some(inst) = self.instrument(old as usize)
        {
            inst.note_off(note);
        }
        self.sustained[n] = false;
        self.live_notes[n] = track as u8;
        if let Some(inst) = self.instrument(track) {
            inst.note_on(note, velocity);
        }
    }

    fn live_note_off(&mut self, note: u8) {
        let n = note as usize & 127;
        if self.pedal_down {
            self.sustained[n] = true;
            return;
        }
        let track = match self.live_notes[n] {
            NO_TRACK => self.selected,
            t => t as usize,
        };
        self.live_notes[n] = NO_TRACK;
        if let Some(inst) = self.instrument(track) {
            inst.note_off(note);
        }
    }

    /// Report clips that started or stopped since last time: a start at the song
    /// position its clip started, a stop at `stop_beat`.
    fn report_launches(&mut self, stop_beat: f64) {
        for (t, track) in self.tracks.iter().enumerate() {
            let now = track.player.state().playing;
            if now != self.reported[t] {
                self.reported[t] = now;
                let beat = match now {
                    Some(_) => track.player.playing_start().unwrap_or(stop_beat),
                    None => stop_beat,
                };
                let _ = self.shared.launches.push(Launch {
                    track: t,
                    slot: now,
                    beat,
                });
            }
        }
    }

    fn handle_commands(&mut self) {
        for _ in 0..MAX_COMMANDS_PER_BLOCK {
            let Some(cmd) = self.shared.commands.pop() else {
                break;
            };
            // (Before the command: a jump or stop happens where we were.)
            let beat = self.transport.beat();
            self.handle_command(cmd);
            self.report_launches(beat);
        }
    }

    fn handle_command(&mut self, cmd: Command) {
        {
            match cmd {
                Command::NoteOn { note, velocity } => self.live_note_on(note, velocity),
                Command::NoteOnTrack {
                    track,
                    note,
                    velocity,
                } => self.note_on_track(track, note, velocity),
                Command::NoteOff { note } => {
                    // Recorded notes end when the key comes up, even if the sustain
                    // pedal keeps them sounding.
                    let beat = self.transport.beat();
                    if let Some(mut rec) = self.recorder.take() {
                        if let Some((on, off, v)) = rec.note_off(note, beat) {
                            self.record_note(&rec, note, on, off, v);
                        }
                        self.recorder = Some(rec);
                    }
                    self.live_note_off(note);
                }
                Command::Sustain(down) => {
                    self.pedal_down = down;
                    if !down {
                        for note in 0..128u8 {
                            if std::mem::take(&mut self.sustained[note as usize]) {
                                self.live_note_off(note);
                            }
                        }
                    }
                }
                Command::SelectTrack(track) => self.select_track(track),
                Command::AllNotesOff => {
                    self.sustained = [false; 128];
                    self.live_notes = [NO_TRACK; 128];
                    for t in &mut self.tracks {
                        if let Some(inst) = t.instrument.as_mut() {
                            (0..128).for_each(|n| inst.note_off(n));
                        }
                    }
                }
                Command::Panic => {
                    self.sustained = [false; 128];
                    self.live_notes = [NO_TRACK; 128];
                    for t in &mut self.tracks {
                        if let Some(inst) = t.instrument.as_mut() {
                            inst.reset();
                        }
                        t.effects.reset();
                    }
                    for r in &mut self.returns {
                        r.effects.reset();
                    }
                }
                Command::SetParam { track, id, value } => {
                    if let Some(inst) = self.instrument(track) {
                        inst.set_param(id, value);
                    }
                }
                Command::SetInstrument { track, instrument } => {
                    if let Some(old) = self.set_instrument(track, instrument) {
                        self.throw_away(Garbage::Instrument(old));
                    }
                }
                Command::SetTrackVolume { track, gain } => self.set_track_volume(track, gain),
                Command::SetTrackMute { track, muted } => self.set_track_mute(track, muted),
                Command::SetTrackPan { track, pan } => self.set_track_pan(track, pan),
                Command::SetTrackSolo { track, solo } => self.set_track_solo(track, solo),
                Command::SetSend { track, send, gain } => self.set_send(track, send, gain),
                Command::SetMasterVolume(gain) => self.set_master_volume(gain),
                Command::InsertEffect {
                    track,
                    index,
                    effect,
                } => {
                    if let Err(e) = self.insert_effect(track, index, effect) {
                        self.throw_away(Garbage::Effect(e));
                    }
                }
                Command::RemoveEffect { track, index } => {
                    if let Some(e) = self.chain_mut(track).and_then(|c| c.remove(index)) {
                        self.throw_away(Garbage::Effect(e));
                    }
                }
                Command::MoveEffect { track, from, to } => {
                    if let Some(c) = self.chain_mut(track) {
                        c.move_effect(from, to);
                    }
                }
                Command::SetEffectParam {
                    track,
                    index,
                    id,
                    value,
                } => {
                    if let Some(c) = self.chain_mut(track) {
                        c.set_param(index, id, value);
                    }
                }
                Command::SetEffectEnabled { track, index, on } => {
                    if let Some(c) = self.chain_mut(track) {
                        c.set_enabled(index, on);
                    }
                }
                Command::SetClip { track, slot, clip } => {
                    if let Some(old) = self.set_clip(track, slot, clip) {
                        self.throw_away(Garbage::Clip(old));
                    }
                }
                Command::LaunchClip { track, slot } => self.launch(track, Some(slot)),
                Command::StopClip { track } => self.launch(track, None),
                Command::LaunchScene(slot) if slot < MAX_SCENES => {
                    for track in 0..MAX_TRACKS {
                        let t = &self.tracks[track];
                        if t.clips[slot].is_some() {
                            self.launch(track, Some(slot));
                        } else if t.player.state().playing.is_some() {
                            self.launch(track, None);
                        }
                    }
                }
                Command::LaunchScene(_) => {}
                Command::StopAllClips => {
                    for track in 0..MAX_TRACKS {
                        self.launch(track, None);
                    }
                }
                Command::SetLaunchQuantize(q) => self.launch_quantize = q,
                Command::SetLoop(region) => {
                    self.loop_region = region.filter(|(s, e)| {
                        s.is_finite() && e.is_finite() && *s >= 0.0 && e - s >= 1.0 / 16.0
                    });
                }
                Command::SetLane { track, lane } => {
                    if let Some(old) = self.set_lane(track, lane) {
                        self.throw_away(Garbage::Lane(old));
                    }
                }
                Command::BackToArrangement => {
                    let beat = self.transport.beat();
                    for t in &mut self.tracks {
                        if !t.follow {
                            t.player.stop_now(beat);
                            t.player.release_all(t.instrument.as_mut());
                            t.follow = true;
                        }
                    }
                }
                Command::Record {
                    track,
                    slot,
                    clip,
                    overdub,
                    bars,
                } => self.start_recording(track, slot, clip, overdub, bars),
                Command::StopRecording => self.stop_recording(),
                Command::SetCountIn(bars) => self.count_in_bars = bars.min(4),
                Command::SetInputLatency(ms) => {
                    let samples = ms.clamp(0.0, 500.0) * 0.001 * self.sample_rate;
                    self.input_latency = samples.round() as usize;
                }
                Command::SetTrackMonitor { track, on } => {
                    if let Some(t) = self.tracks.get_mut(track) {
                        t.monitor = on;
                    }
                }
                Command::ClearTrack(track) if track < MAX_TRACKS => {
                    if let Some(old) = self.set_lane(track, None) {
                        self.throw_away(Garbage::Lane(old));
                    }
                    self.tracks[track].follow = true;
                    for slot in 0..MAX_SCENES {
                        if let Some(old) = self.set_clip(track, slot, None) {
                            self.throw_away(Garbage::Clip(old));
                        }
                    }
                    if self.audio_take.as_ref().is_some_and(|t| t.track == track) {
                        self.audio_take = None;
                    }
                    let beat = self.transport.beat();
                    let t = &mut self.tracks[track];
                    t.player.stop_now(beat);
                    t.player.release_all(t.instrument.as_mut());
                    t.monitor = false;
                    let garbage = &self.shared.garbage;
                    t.effects.take_all(|e| {
                        if let Err(e) = garbage.push(Garbage::Effect(e)) {
                            std::mem::forget(e);
                        }
                    });
                    // Back to the mixer defaults (and its solo no longer counts).
                    t.strip = Strip::new(self.sample_rate);
                    for send in &mut t.sends {
                        send.snap(0.0);
                    }
                    self.update_strips();
                    if let Some(old) = self.set_instrument(track, None) {
                        self.throw_away(Garbage::Instrument(old));
                    }
                    for n in self.live_notes.iter_mut() {
                        if *n as usize == track {
                            *n = NO_TRACK;
                        }
                    }
                }
                Command::ClearTrack(_) => {}
                Command::SetInput(new) => {
                    if let Some(old) = std::mem::replace(&mut self.input, new) {
                        self.throw_away(Garbage::Input(old));
                    }
                }
                Command::Play => {
                    self.leave_timelines();
                    self.transport.play();
                }
                Command::PlayFrom(beat) => {
                    self.end_recording_now();
                    self.audio_take = None;
                    self.stop_all_clips_now();
                    self.leave_timelines();
                    self.transport
                        .play_from(if beat.is_finite() { beat.max(0.0) } else { 0.0 });
                }
                Command::Stop => {
                    self.leave_timelines();
                    self.end_recording_now();
                    // Audio recorded so far is kept; the rest of the loop is silent.
                    self.audio_take = None;
                    // Clips first, while the transport still knows where they are
                    // (audio clips fade out from there).
                    self.stop_all_clips_now();
                    self.transport.stop();
                }
                Command::SetTempo(bpm) => {
                    self.transport.set_bpm(bpm);
                    let bpm = self.transport.bpm();
                    for t in &mut self.tracks {
                        t.effects.set_tempo(bpm);
                    }
                    for r in &mut self.returns {
                        r.effects.set_tempo(bpm);
                    }
                }
                Command::SetBeatsPerBar(n) => self.transport.set_beats_per_bar(n),
                Command::SetMetronome(on) => self.metronome.enabled = on,
            }
        }
    }

    fn throw_away(&self, item: Garbage) {
        if let Err(item) = self.shared.garbage.push(item) {
            // Garbage queue full: leak it rather than free memory here.
            std::mem::forget(item);
        }
    }

    /// Fill an interleaved buffer (`channels` samples per frame), with input from the
    /// [`InputSource`] if one is set. Real-time safe.
    pub fn process(&mut self, out: &mut [f32], channels: usize) {
        self.handle_commands();
        if self.input.is_none() {
            self.process_with_input(&[], out, channels);
            return;
        }
        let channels = channels.max(1);
        // Borrow the scratch buffer out of `self` (swapping in an empty Vec doesn't
        // allocate) so we can call our own methods while using it.
        let mut buf = std::mem::take(&mut self.source_scratch);
        for chunk in out.chunks_mut(MAX_BLOCK * channels) {
            let frames = chunk.len() / channels;
            let input = &mut buf[..frames];
            match self.input.as_mut() {
                Some(src) => {
                    if src.fill(input) {
                        self.shared.input_glitches.fetch_add(1, Ordering::Relaxed);
                    }
                }
                None => input.fill(0.0),
            }
            let peak = input.iter().fold(0.0f32, |m, s| m.max(s.abs()));
            if peak > self.shared.input_peak.get() {
                self.shared.input_peak.set(peak);
            }
            self.process_with_input(input, chunk, channels);
        }
        self.source_scratch = buf;
    }

    /// Like [`process`](Self::process), also giving the instruments mono input audio,
    /// one sample per output frame. Pass `&[]` for no input; if `input` is shorter than
    /// the buffer, the rest is treated as silence.
    pub fn process_with_input(&mut self, input: &[f32], out: &mut [f32], channels: usize) {
        self.handle_commands();
        let channels = channels.max(1);
        let total = out.len() / channels;
        let mut pos = 0;
        while pos < total {
            // Chunks of at most MAX_BLOCK, cut short where the loop goes round, so it
            // jumps back on the exact sample.
            let mut frames = (total - pos).min(MAX_BLOCK);
            let to_loop_end = self.frames_to_loop_end();
            if let Some(n) = to_loop_end {
                frames = frames.min(n);
            }
            let part = if input.is_empty() {
                &[][..]
            } else {
                &input[pos.min(input.len())..(pos + frames).min(input.len())]
            };
            let chunk = &mut out[pos * channels..(pos + frames) * channels];
            self.render_chunk(part, !input.is_empty(), chunk, channels);
            pos += frames;
            if to_loop_end == Some(frames) {
                self.loop_back();
            }
        }
        self.publish_state();
    }

    /// Samples until the playhead reaches the end of the loop (None: not looping).
    /// Not while recording into a clip (recordings count in song positions).
    fn frames_to_loop_end(&self) -> Option<usize> {
        let (_, end) = self.loop_region?;
        let beat = self.transport.beat();
        if !self.transport.playing()
            || beat >= end
            || self.recorder.is_some()
            || self.audio_take.is_some()
        {
            return None;
        }
        let per = self.transport.beats_per_sample();
        Some(((end - beat) / per - 1e-9).ceil().max(1.0) as usize)
    }

    /// The playhead reached the loop end: carry on from the loop start. Timeline notes
    /// are released and audio fades; session clips play on as if nothing happened.
    fn loop_back(&mut self) {
        let Some((start, end)) = self.loop_region else {
            return;
        };
        let beat = self.transport.beat();
        self.leave_timelines();
        for t in &mut self.tracks {
            t.player.shift(start - end);
        }
        // (Keeping the fraction of a sample it went past the end.)
        self.transport.play_from(start + (beat - end));
    }

    /// Render one chunk (at most `MAX_BLOCK` frames). `input` is its part of the input
    /// audio (padded with silence if short) if `has_input`.
    fn render_chunk(&mut self, input: &[f32], has_input: bool, chunk: &mut [f32], channels: usize) {
        {
            let frames = chunk.len() / channels;
            // A recording whose end has come: finish it (the clip already loops there).
            // Done first, before the scratch buffers below are borrowed.
            if let Some(end) = self.recorder.as_ref().and_then(|r| r.end)
                && self.transport.beat() >= end
            {
                self.finish_recording(end, end);
            }
            let audio_in: &[f32] = if !has_input {
                &[]
            } else {
                let have = &input[..frames.min(input.len())];
                let buf = &mut self.in_scratch[..frames];
                buf[..have.len()].copy_from_slice(have);
                buf[have.len()..].fill(0.0);
                buf
            };
            let [mix_l, mix_r] = &mut self.mix;
            let (mix_l, mix_r) = (&mut mix_l[..frames], &mut mix_r[..frames]);
            mix_l.fill(0.0);
            mix_r.fill(0.0);
            let playing = self.transport.playing();
            let (b0, per) = (self.transport.beat(), self.transport.beats_per_sample());
            // While a slot is recorded, its audio isn't played (that would echo the
            // input) until the recording's end, where its first loop starts.
            let mute = self
                .audio_take
                .as_ref()
                .map(|t| (t.track, t.slot, t.end.unwrap_or(f64::INFINITY)));
            // Audio being recorded: take this chunk of input.
            if playing && let Some(take) = self.audio_take.as_mut() {
                let done = match self.tracks[take.track].clips[take.slot].as_deref() {
                    Some(Clip::Audio(clip)) => take.write(&clip.data, audio_in, b0, per, frames),
                    _ => true, // the clip was replaced: nothing to record into
                };
                if done {
                    self.audio_take = None;
                }
            }
            for (t, track) in self.tracks.iter_mut().enumerate() {
                // Clip notes in this chunk, each at its exact sample.
                let events = &mut self.events;
                events.clear();
                if playing {
                    track.player.events(&track.clips, b0, per, frames, events);
                    let now = track.player.state().playing;
                    if now != self.reported[t] {
                        // A clip started or stopped in this chunk.
                        self.reported[t] = now;
                        let switched = track.player.switch_beat(b0, per).unwrap_or(b0);
                        let _ = self.shared.launches.push(Launch {
                            track: t,
                            slot: now,
                            beat: track
                                .player
                                .playing_start()
                                .filter(|_| now.is_some())
                                .unwrap_or(switched),
                        });
                    }
                    if track.player.state().playing.is_some() {
                        // A session clip took over from the timeline.
                        track.follow = false;
                    }
                    if track.follow
                        && let Some(lane) = &track.lane
                    {
                        lane.events(b0, per, frames, events);
                    }
                    events.sort();
                }
                let monitor = track.monitor && !audio_in.is_empty();
                let timeline =
                    track.lane.is_some() && (playing && track.follow || track.lane_fade.is_some());
                if track.instrument.is_none()
                    && track.player.is_idle()
                    && !timeline
                    && !monitor
                    && track.effects.is_empty()
                {
                    // Nothing to hear (an empty track, or a stopped audio track). With
                    // effects it carries on: a delay or reverb may still be ringing.
                    for &(_, ev) in events.as_slice() {
                        track.player.apply(ev, None);
                    }
                    continue;
                }
                let buf = &mut self.scratch[..frames];
                if let Some(inst) = track.instrument.as_mut() {
                    // Any clip in a slot or on the timeline.
                    let has_clips = track.clips.iter().any(Option::is_some)
                        || track.lane.as_ref().is_some_and(|lane| !lane.is_empty());
                    let position = |pos: usize| SongPosition {
                        beat: b0 + pos as f64 * per,
                        beats_per_sample: per,
                        playing,
                        has_clips,
                    };
                    // Render up to each event, apply it, carry on: so a note that
                    // starts 300 samples into the chunk really starts there.
                    let mut pos = 0;
                    for &(offset, ev) in events.as_slice() {
                        if offset > pos {
                            let input = if audio_in.is_empty() {
                                &[][..]
                            } else {
                                &audio_in[pos..offset]
                            };
                            inst.set_position(position(pos));
                            inst.process(input, &mut buf[pos..offset]);
                            pos = offset;
                        }
                        track.player.apply(ev, Some(&mut *inst));
                    }
                    if pos < frames {
                        let input = if audio_in.is_empty() {
                            &[][..]
                        } else {
                            &audio_in[pos..]
                        };
                        inst.set_position(position(pos));
                        inst.process(input, &mut buf[pos..]);
                    }
                } else {
                    for &(_, ev) in events.as_slice() {
                        track.player.apply(ev, None);
                    }
                    buf.fill(0.0);
                }
                let track_mute = mute
                    .filter(|&(mt, _, _)| mt == t)
                    .map(|(_, slot, until)| (slot, until));
                track.player.render_audio(
                    &track.clips,
                    b0,
                    per,
                    playing,
                    self.fade_step,
                    track_mute,
                    buf,
                );
                if let Some(lane) = &track.lane {
                    if playing && track.follow {
                        lane.render_audio(b0, per, self.sample_rate, buf);
                    }
                    if let Some((at, gain)) = track.lane_fade.as_mut() {
                        // Fading out after a stop or jump, carrying on from where it was.
                        let tmp = &mut self.scratch_r[..frames];
                        tmp.fill(0.0);
                        lane.render_audio(*at, per, self.sample_rate, tmp);
                        for (b, &x) in buf.iter_mut().zip(tmp.iter()) {
                            *b += x * *gain;
                            *gain = (*gain - self.fade_step).max(0.0);
                        }
                        *at += frames as f64 * per;
                        if *gain <= 0.0 {
                            track.lane_fade = None;
                        }
                    }
                } else {
                    track.lane_fade = None;
                }
                if monitor {
                    for (b, &x) in buf.iter_mut().zip(audio_in) {
                        *b += x;
                    }
                }
                // The mono track becomes a stereo pair, through the effects, then
                // volume and pan.
                let buf_r = &mut self.scratch_r[..frames];
                buf_r.copy_from_slice(buf);
                track.effects.set_position(b0, per, playing);
                track.effects.process(buf, buf_r);
                let peaks = apply_strip(&mut track.strip, buf, buf_r);
                add_into(mix_l, mix_r, buf, buf_r, None);
                raise_meter(&self.shared.track_peaks[t], peaks);
                // Sends: the same (post-fader) sound, to each return.
                for (send, ret) in track.sends.iter_mut().zip(self.returns.iter_mut()) {
                    if send.is_settled() && send.current() == 0.0 {
                        continue;
                    }
                    let [bus_l, bus_r] = &mut ret.bus;
                    add_into(
                        &mut bus_l[..frames],
                        &mut bus_r[..frames],
                        buf,
                        buf_r,
                        Some(send),
                    );
                }
            }
            // Returns: what was sent to each, through its effects, into the mix.
            for (i, ret) in self.returns.iter_mut().enumerate() {
                let [bus_l, bus_r] = &mut ret.bus;
                let (bus_l, bus_r) = (&mut bus_l[..frames], &mut bus_r[..frames]);
                ret.effects.set_position(b0, per, playing);
                ret.effects.process(bus_l, bus_r);
                let peaks = apply_strip(&mut ret.strip, bus_l, bus_r);
                add_into(mix_l, mix_r, bus_l, bus_r, None);
                raise_meter(&self.shared.track_peaks[return_channel(i)], peaks);
                bus_l.fill(0.0);
                bus_r.fill(0.0);
            }
            // The metronome goes into both sides.
            Self::add_clicks(&mut self.transport, &mut self.metronome, mix_l, mix_r);
            let (mut peak_l, mut peak_r) = (0.0f32, 0.0f32);
            for (l, r) in mix_l.iter_mut().zip(mix_r.iter_mut()) {
                let (gl, gr) = self.master.tick();
                *l *= gl;
                *r *= gr;
                peak_l = peak_l.max(l.abs());
                peak_r = peak_r.max(r.abs());
            }
            raise_meter(&self.shared.master_peaks, [peak_l, peak_r]);
            write_frames(chunk, channels, mix_l, mix_r);
        }
    }

    /// Tell the UI where things are (once per buffer).
    fn publish_state(&mut self) {
        let mut total = 0;
        for (t, track) in self.tracks.iter().enumerate() {
            let voices = track.instrument.as_ref().map_or(0, |i| i.active_voices());
            self.shared.track_voices[t].store(voices as u32, Ordering::Relaxed);
            total += voices;
            self.shared.clip_states[t].store(track.player.state().pack(), Ordering::Relaxed);
            let pos = track.player.position(&track.clips, self.transport.beat());
            self.shared.clip_positions[t].set(pos.unwrap_or(0.0));
            self.shared.following[t].store(track.follow, Ordering::Relaxed);
        }
        self.shared
            .active_voices
            .store(total as u32, Ordering::Relaxed);
        self.shared
            .playing
            .store(self.transport.playing(), Ordering::Relaxed);
        let rec = self
            .recorder
            .as_ref()
            .map(|r| r.state(self.transport.beat()));
        self.shared
            .record_state
            .store(RecordState::pack(rec), Ordering::Relaxed);
        self.shared.beat.set(self.transport.beat());
    }

    /// Move the transport on by one block and mix in metronome clicks, each starting on
    /// the exact sample its beat falls on.
    fn add_clicks(
        transport: &mut Transport,
        metronome: &mut Metronome,
        left: &mut [f32],
        right: &mut [f32],
    ) {
        // Collect beat positions in a fixed-size array (no allocation).
        let mut beats = [(0usize, false); MAX_BEATS_PER_BLOCK];
        let mut count = 0;
        let per_bar = transport.beats_per_bar() as i64;
        transport.advance(left.len(), |offset, n| {
            if count < MAX_BEATS_PER_BLOCK {
                beats[count] = (offset, n.rem_euclid(per_bar) == 0);
                count += 1;
            }
        });
        let mut next = 0;
        for (i, (l, r)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
            while next < count && beats[next].0 == i {
                metronome.trigger(beats[next].1);
                next += 1;
            }
            let click = metronome.tick();
            *l += click;
            *r += click;
        }
    }
}

/// Apply a strip's (volume, pan) gains to a stereo buffer, returning its peaks.
fn apply_strip(strip: &mut Strip, left: &mut [f32], right: &mut [f32]) -> [f32; 2] {
    let (mut peak_l, mut peak_r) = (0.0f32, 0.0f32);
    for (l, r) in left.iter_mut().zip(right.iter_mut()) {
        let (gl, gr) = strip.tick();
        *l *= gl;
        *r *= gr;
        peak_l = peak_l.max(l.abs());
        peak_r = peak_r.max(r.abs());
    }
    [peak_l, peak_r]
}

/// Add a stereo buffer into another, times a gliding `gain` if given.
fn add_into(
    to_l: &mut [f32],
    to_r: &mut [f32],
    from_l: &[f32],
    from_r: &[f32],
    mut gain: Option<&mut Smoother>,
) {
    let to = to_l.iter_mut().zip(to_r.iter_mut());
    for ((l, r), (&fl, &fr)) in to.zip(from_l.iter().zip(from_r)) {
        let g = gain.as_mut().map_or(1.0, |s| s.tick());
        *l += fl * g;
        *r += fr * g;
    }
}

/// Raise a [left, right] meter to these peaks (the UI lowers it when it reads it).
fn raise_meter(meter: &[AtomicF32; 2], peaks: [f32; 2]) {
    for (m, p) in meter.iter().zip(peaks) {
        if p > m.get() {
            m.set(p);
        }
    }
}

/// Write the stereo mix into an interleaved buffer: left and right go to the first two
/// channels (any others stay silent); a mono output gets the average of the two.
fn write_frames(out: &mut [f32], channels: usize, left: &[f32], right: &[f32]) {
    let frames = out.chunks_exact_mut(channels).zip(left.iter().zip(right));
    if channels == 1 {
        for (frame, (&l, &r)) in frames {
            frame[0] = 0.5 * (l + r);
        }
    } else {
        for (frame, (&l, &r)) in frames {
            frame[0] = l;
            frame[1] = r;
            frame[2..].fill(0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Placement;
    use crate::{AudioClip, MidiClip, ParamDef};

    /// Minimal instrument for testing: outputs 0.5 while any note is held.
    struct Dummy {
        held: u32,
    }
    impl Instrument for Dummy {
        fn name(&self) -> &str {
            "dummy"
        }
        fn params(&self) -> &'static [ParamDef] {
            &[]
        }
        fn set_sample_rate(&mut self, _: f32) {}
        fn note_on(&mut self, _: u8, _: f32) {
            self.held += 1;
        }
        fn note_off(&mut self, _: u8) {
            self.held = self.held.saturating_sub(1);
        }
        fn set_param(&mut self, _: usize, _: f32) {}
        /// 0.5 while a note is held, plus the input audio (so tests can see it).
        fn process(&mut self, audio_in: &[f32], out: &mut [f32]) {
            assert!(audio_in.is_empty() || audio_in.len() == out.len());
            out.fill(if self.held > 0 { 0.5 } else { 0.0 });
            for (o, i) in out.iter_mut().zip(audio_in) {
                *o += i;
            }
        }
        fn reset(&mut self) {
            self.held = 0;
        }
        fn max_voices(&self) -> usize {
            1
        }
        fn active_voices(&self) -> usize {
            self.held as usize
        }
    }

    #[test]
    fn commands_reach_the_instrument() {
        let shared = HostShared::new();
        let mut host = Host::new(Some(Box::new(Dummy { held: 0 })), shared.clone(), 48_000.0);
        let mut buf = vec![0.0; 2 * 3000]; // bigger than MAX_BLOCK: exercises chunking
        shared.send(Command::NoteOn {
            note: 60,
            velocity: 1.0,
        });
        host.process(&mut buf, 2);
        assert!(buf.iter().all(|&s| s == 0.5));
        assert_eq!(shared.active_voices.load(Ordering::Relaxed), 1);
        shared.send(Command::NoteOff { note: 60 });
        host.process(&mut buf, 2);
        assert!(buf.iter().all(|&s| s == 0.0));
    }

    #[test]
    fn sustain_pedal_holds_notes_until_released() {
        let shared = HostShared::new();
        let mut host = Host::new(Some(Box::new(Dummy { held: 0 })), shared.clone(), 48_000.0);
        let mut buf = [0.0; 64];
        shared.send(Command::Sustain(true));
        shared.send(Command::NoteOn {
            note: 60,
            velocity: 1.0,
        });
        shared.send(Command::NoteOff { note: 60 });
        host.process(&mut buf, 1);
        assert_eq!(buf[0], 0.5, "note should still sound while pedal is down");
        shared.send(Command::Sustain(false));
        host.process(&mut buf, 1);
        assert_eq!(buf[0], 0.0, "pedal up should release it");
    }

    #[test]
    fn input_audio_reaches_the_instrument() {
        let shared = HostShared::new();
        let mut host = Host::new(Some(Box::new(Dummy { held: 0 })), shared, 48_000.0);
        // 3000 frames (several chunks) of stereo output, but only 2500 input samples.
        let input: Vec<f32> = (0..2500).map(|i| i as f32 / 10_000.0).collect();
        let mut buf = vec![9.0; 2 * 3000];
        host.process_with_input(&input, &mut buf, 2);
        for (n, frame) in buf.chunks(2).enumerate() {
            let want = input.get(n).copied().unwrap_or(0.0);
            assert_eq!(frame, [want, want], "frame {n}");
        }
    }

    #[test]
    fn swapped_instrument_comes_back_as_garbage() {
        let shared = HostShared::new();
        let mut host = Host::new(Some(Box::new(Dummy { held: 0 })), shared.clone(), 48_000.0);
        shared.send(Command::SetInstrument {
            track: 0,
            instrument: Some(Box::new(Dummy { held: 0 })),
        });
        host.process(&mut [0.0; 64], 1);
        assert_eq!(shared.garbage.len(), 1);
        shared.collect_garbage();
        assert!(shared.garbage.is_empty());
    }

    #[test]
    fn metronome_clicks_on_the_beat_with_or_without_an_instrument() {
        for inst in [
            None,
            Some(Box::new(Dummy { held: 0 }) as Box<dyn Instrument>),
        ] {
            let shared = HostShared::new();
            let mut host = Host::new(inst, shared.clone(), 48_000.0);
            shared.send(Command::SetTempo(240.0)); // a beat every 12 000 samples
            shared.send(Command::SetMetronome(true));
            shared.send(Command::Play);
            let mut out = vec![0.0f32; 2 * 48_000];
            for block in out.chunks_mut(2 * 300) {
                host.process(block, 2);
            }
            assert!(shared.playing.load(Ordering::Relaxed));
            assert!((shared.beat.get() - 4.0).abs() < 1e-6);
            // Each click starts right on its beat: silent just before, sound just after.
            for beat in 0..4 {
                let at = beat * 12_000;
                if at > 0 {
                    assert_eq!(out[2 * (at - 1)], 0.0, "beat {beat} early");
                }
                let after = &out[2 * at..2 * (at + 100)];
                assert!(after.iter().any(|s| s.abs() > 0.05), "beat {beat} missing");
            }
            shared.send(Command::Stop);
            host.process(&mut out, 2);
            assert!(!shared.playing.load(Ordering::Relaxed));
            assert!(
                out[2 * 12_000..].iter().all(|&s| s == 0.0),
                "no clicks once stopped"
            );
        }
    }

    fn dummy() -> Option<Box<dyn Instrument>> {
        Some(Box::new(Dummy { held: 0 }))
    }

    fn note_on(shared: &HostShared, note: u8) {
        shared.send(Command::NoteOn {
            note,
            velocity: 1.0,
        });
    }

    #[test]
    fn auditions_play_on_their_own_track() {
        let shared = HostShared::new();
        let mut host = Host::new(dummy(), shared.clone(), 48_000.0);
        host.set_instrument(1, dummy());
        host.set_track_pan(0, -1.0); // track 0 hard left, track 1 centre
        host.snap_volumes();
        // Live playing goes to track 0 (selected); the audition to track 1.
        shared.send(Command::NoteOnTrack {
            track: 1,
            note: 64,
            velocity: 1.0,
        });
        let mut buf = [0.0f32; 2 * 64];
        host.process(&mut buf, 2);
        assert!((buf[127] - 0.5).abs() < 1e-5, "right side: track 1 sounds");
        // Its note-off finds it there, even with another track selected.
        shared.send(Command::SelectTrack(0));
        shared.send(Command::NoteOff { note: 64 });
        host.process(&mut buf, 2);
        assert!(buf.iter().all(|&s| s == 0.0));
        // A track that doesn't exist is ignored.
        shared.send(Command::NoteOnTrack {
            track: 99,
            note: 60,
            velocity: 1.0,
        });
        host.process(&mut buf, 2);
        assert!(buf.iter().all(|&s| s == 0.0));
    }

    #[test]
    fn pan_solo_and_master_shape_the_stereo_output() {
        let shared = HostShared::new();
        let mut host = Host::new(dummy(), shared.clone(), 48_000.0);
        host.set_instrument(1, dummy());
        host.set_track_pan(0, -1.0); // track 0 hard left
        host.snap_volumes();
        note_on(&shared, 60);
        shared.send(Command::SelectTrack(1));
        note_on(&shared, 62);
        // Interleaved stereo: [L, R, L, R, ...]; a 3rd channel stays silent.
        let mut buf = [1.0f32; 3 * 64];
        host.process(&mut buf, 3);
        let last = &buf[3 * 63..];
        let side = 0.5 * std::f32::consts::SQRT_2;
        assert!((last[0] - (side + 0.5)).abs() < 1e-5, "left {}", last[0]);
        assert!((last[1] - 0.5).abs() < 1e-5, "right: only track 1");
        assert_eq!(last[2], 0.0);
        assert!(
            shared.track_peaks[0][1].get() < 1e-6,
            "meter: nothing right"
        );

        // Solo track 1: track 0 fades out.
        host.set_track_solo(1, true);
        host.snap_volumes();
        let mut buf = [0.0f32; 2 * 64];
        host.process(&mut buf, 2);
        assert!((buf[126] - 0.5).abs() < 1e-5 && (buf[127] - 0.5).abs() < 1e-5);

        // Master at half: everything halves; a mono output gets the average.
        host.set_master_volume(0.5);
        host.snap_volumes();
        shared.master_peaks[0].set(0.0);
        let mut mono = [0.0f32; 64];
        host.process(&mut mono, 1);
        assert!((mono[63] - 0.25).abs() < 1e-5, "{}", mono[63]);
        assert!((shared.master_peaks[0].get() - 0.25).abs() < 1e-5);
    }

    #[test]
    fn effects_change_their_own_track_before_volume_and_pan() {
        use crate::effect::tests::Gain;
        let shared = HostShared::new();
        let mut host = Host::new(dummy(), shared.clone(), 48_000.0);
        host.set_instrument(1, dummy());
        note_on(&shared, 60);
        shared.send(Command::SelectTrack(1));
        note_on(&shared, 62);
        // Track 1: doubled by one effect, then a second one (switched off).
        let double = Box::new(Gain {
            gain: 2.0,
            label: 0.0,
        });
        host.insert_effect(1, 0, double).ok().unwrap();
        host.insert_effect(1, 1, crate::effect::tests::gain(0.0))
            .ok()
            .unwrap();
        host.set_effect_param(1, 1, 0, 0.0);
        host.set_effect_enabled(1, 1, false);
        let mut buf = [0.0f32; 2 * 64];
        host.process(&mut buf, 2);
        // 0.5 (track 0) + 0.5 * 2 (track 1).
        assert!((buf[126] - 1.5).abs() < 1e-6 && (buf[127] - 1.5).abs() < 1e-6);

        // Switch the silencing effect on: track 1 fades to nothing.
        shared.send(Command::SetEffectEnabled {
            track: 1,
            index: 1,
            on: true,
        });
        let mut buf = vec![0.0f32; 2 * 4800];
        host.process(&mut buf, 2);
        assert!((buf[2 * 4799] - 0.5).abs() < 1e-4, "{}", buf[2 * 4799]);
        // Remove it again: back to doubled.
        shared.send(Command::RemoveEffect { track: 1, index: 1 });
        host.process(&mut buf, 2);
        assert!((buf[2 * 4799] - 1.5).abs() < 1e-6);
        assert!(matches!(shared.garbage.pop(), Some(Garbage::Effect(_))));
    }

    #[test]
    fn sends_reach_returns_after_the_fader() {
        use crate::effect::tests::Gain;
        let shared = HostShared::new();
        let mut host = Host::new(dummy(), shared.clone(), 48_000.0);
        host.set_instrument(1, dummy());
        // Return B doubles whatever reaches it, then is panned hard right.
        let double = Box::new(Gain {
            gain: 2.0,
            label: 0.0,
        });
        host.insert_effect(return_channel(1), 0, double)
            .ok()
            .unwrap();
        host.set_track_pan(return_channel(1), 1.0);
        // Track 0 sends half to B; track 1 sends nothing.
        host.set_send(0, 1, 0.5);
        host.snap_volumes();
        note_on(&shared, 60);
        shared.send(Command::SelectTrack(1));
        note_on(&shared, 62);
        let mut buf = [0.0f32; 2 * 64];
        host.process(&mut buf, 2);
        // Left: both tracks (0.5 + 0.5). Right: same, plus B: 0.5 x 0.5 x 2 x sqrt 2.
        let b = 0.5 * 0.5 * 2.0 * std::f32::consts::SQRT_2;
        assert!((buf[126] - 1.0).abs() < 1e-5, "left {}", buf[126]);
        assert!((buf[127] - (1.0 + b)).abs() < 1e-5, "right {}", buf[127]);
        let meter = &shared.track_peaks[return_channel(1)];
        assert!((meter[1].get() - b).abs() < 1e-5 && meter[0].get() < 1e-6);

        // Soloing track 1 silences track 0, sends included; the return stays on.
        host.set_track_solo(1, true);
        host.snap_volumes();
        host.process(&mut buf, 2);
        assert!((buf[126] - 0.5).abs() < 1e-5 && (buf[127] - 0.5).abs() < 1e-5);
        // Solo track 0 instead: its send comes back.
        host.set_track_solo(1, false);
        host.set_track_solo(0, true);
        host.snap_volumes();
        host.process(&mut buf, 2);
        assert!((buf[127] - (0.5 + b)).abs() < 1e-5, "{}", buf[127]);
    }

    #[test]
    fn effects_hear_the_tempo() {
        use std::sync::Arc;
        /// Reports the tempo it was given through a shared atomic.
        struct TempoSpy(Arc<crate::AtomicF64>);
        impl crate::Effect for TempoSpy {
            fn name(&self) -> &str {
                "spy"
            }
            fn params(&self) -> &'static [ParamDef] {
                &[]
            }
            fn set_sample_rate(&mut self, _: f32) {}
            fn set_tempo(&mut self, bpm: f64) {
                self.0.set(bpm);
            }
            fn set_param(&mut self, _: usize, _: f32) {}
            fn process(&mut self, _: &mut [f32], _: &mut [f32]) {}
            fn reset(&mut self) {}
        }
        let shared = HostShared::new();
        let mut host = Host::new(None, shared.clone(), 48_000.0);
        let seen = Arc::new(crate::AtomicF64::new(0.0));
        shared.send(Command::SetTempo(90.0));
        host.process(&mut [0.0; 64], 2);
        shared.send(Command::InsertEffect {
            track: 2,
            index: 0,
            effect: Box::new(TempoSpy(seen.clone())),
        });
        host.process(&mut [0.0; 64], 2);
        assert_eq!(seen.get(), 90.0, "told the tempo when added");
        shared.send(Command::SetTempo(140.0));
        host.process(&mut [0.0; 64], 2);
        assert_eq!(seen.get(), 140.0, "and when it changes");
    }

    #[test]
    fn instruments_hear_the_song_position_and_whether_the_track_has_clips() {
        use std::sync::{Arc, Mutex};
        /// Keeps the last position it was given.
        struct Spy(Arc<Mutex<Option<SongPosition>>>);
        impl Instrument for Spy {
            fn name(&self) -> &str {
                "spy"
            }
            fn params(&self) -> &'static [ParamDef] {
                &[]
            }
            fn set_sample_rate(&mut self, _: f32) {}
            fn note_on(&mut self, _: u8, _: f32) {}
            fn note_off(&mut self, _: u8) {}
            fn set_param(&mut self, _: usize, _: f32) {}
            fn process(&mut self, _: &[f32], out: &mut [f32]) {
                out.fill(0.0);
            }
            fn reset(&mut self) {}
            fn max_voices(&self) -> usize {
                1
            }
            fn active_voices(&self) -> usize {
                0
            }
            fn set_position(&mut self, p: SongPosition) {
                *self.0.lock().unwrap() = Some(p);
            }
        }
        let seen = Arc::new(Mutex::new(None));
        let shared = HostShared::new();
        let mut host = Host::new(Some(Box::new(Spy(seen.clone()))), shared.clone(), 48_000.0);
        host.process(&mut [0.0; 128], 2);
        let p = seen.lock().unwrap().unwrap();
        assert!(!p.playing && !p.has_clips);
        shared.send(Command::Play);
        host.process(&mut [0.0; 128], 2);
        assert_eq!(seen.lock().unwrap().unwrap().beat, 0.0, "starts on beat 0");
        host.process(&mut [0.0; 128], 2);
        let p = seen.lock().unwrap().unwrap();
        assert!(p.playing && p.beats_per_sample > 0.0);
        assert!(
            (p.beat - 64.0 * p.beats_per_sample).abs() < 1e-12,
            "{}",
            p.beat
        );
        // A clip sitting in a slot (not even playing) counts.
        shared.send(Command::SetClip {
            track: 0,
            slot: 5,
            clip: Some(Box::new(Clip::Midi(crate::MidiClip::new(
                "c",
                4.0,
                Vec::new(),
            )))),
        });
        host.process(&mut [0.0; 128], 2);
        assert!(seen.lock().unwrap().unwrap().has_clips);
        shared.send(Command::SetClip {
            track: 0,
            slot: 5,
            clip: None,
        });
        host.process(&mut [0.0; 128], 2);
        assert!(!seen.lock().unwrap().unwrap().has_clips);
    }

    #[test]
    fn tracks_are_mixed_and_live_notes_go_to_the_selected_track() {
        let shared = HostShared::new();
        let mut host = Host::new(dummy(), shared.clone(), 48_000.0);
        host.set_instrument(3, dummy());
        let mut buf = [0.0f32; 64];
        note_on(&shared, 60);
        host.process(&mut buf, 1);
        assert_eq!(buf[63], 0.5, "track 0 only");
        shared.send(Command::SelectTrack(3));
        note_on(&shared, 64);
        host.process(&mut buf, 1);
        assert_eq!(buf[63], 1.0, "both tracks sounding, mixed");
        assert_eq!(shared.track_voices[0].load(Ordering::Relaxed), 1);
        assert_eq!(shared.track_voices[3].load(Ordering::Relaxed), 1);
        assert_eq!(shared.active_voices.load(Ordering::Relaxed), 2);
        // Releasing note 60 while track 3 is selected still releases it on track 0.
        shared.send(Command::NoteOff { note: 60 });
        host.process(&mut buf, 1);
        assert_eq!(shared.track_voices[0].load(Ordering::Relaxed), 0);
        assert_eq!(shared.track_voices[3].load(Ordering::Relaxed), 1);
    }

    #[test]
    fn sustain_releases_notes_on_the_tracks_that_played_them() {
        let shared = HostShared::new();
        let mut host = Host::new(dummy(), shared.clone(), 48_000.0);
        host.set_instrument(1, dummy());
        let mut buf = [0.0f32; 64];
        shared.send(Command::Sustain(true));
        note_on(&shared, 60);
        shared.send(Command::NoteOff { note: 60 });
        shared.send(Command::SelectTrack(1));
        host.process(&mut buf, 1);
        assert_eq!(
            shared.track_voices[0].load(Ordering::Relaxed),
            1,
            "held by pedal"
        );
        shared.send(Command::Sustain(false));
        host.process(&mut buf, 1);
        assert_eq!(shared.track_voices[0].load(Ordering::Relaxed), 0);
    }

    #[test]
    fn volume_and_mute_glide_without_jumps() {
        let shared = HostShared::new();
        let mut host = Host::new(dummy(), shared.clone(), 48_000.0);
        note_on(&shared, 60);
        shared.send(Command::SetTrackVolume {
            track: 0,
            gain: 0.5,
        });
        let mut buf = vec![0.0f32; 4_800];
        host.process(&mut buf, 1);
        // Glides down from 0.5 (gain 1) to 0.25 (gain 0.5) in small steps.
        let biggest_step = buf
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max);
        assert!(biggest_step < 0.01, "step {biggest_step}");
        assert!((buf[4_799] - 0.25).abs() < 1e-4, "{}", buf[4_799]);
        shared.track_peaks[0][0].set(0.0);
        shared.send(Command::SetTrackMute {
            track: 0,
            muted: true,
        });
        host.process(&mut buf, 1);
        assert!(buf[4_799].abs() < 1e-4, "muted");
        assert!(
            shared.track_peaks[0][0].get() <= 0.25,
            "meter shows the track's level"
        );
        shared.send(Command::SetTrackMute {
            track: 0,
            muted: false,
        });
        host.process(&mut buf, 1);
        assert!(
            (buf[4_799] - 0.25).abs() < 1e-4,
            "unmuted back to its volume"
        );
    }

    #[test]
    fn panic_and_all_notes_off_reach_every_track() {
        let shared = HostShared::new();
        let mut host = Host::new(dummy(), shared.clone(), 48_000.0);
        host.set_instrument(5, dummy());
        let mut buf = [0.0f32; 64];
        note_on(&shared, 60);
        shared.send(Command::SelectTrack(5));
        note_on(&shared, 62);
        shared.send(Command::AllNotesOff);
        host.process(&mut buf, 1);
        assert_eq!(shared.active_voices.load(Ordering::Relaxed), 0);
        note_on(&shared, 62);
        shared.send(Command::Panic);
        host.process(&mut buf, 1);
        assert_eq!(shared.active_voices.load(Ordering::Relaxed), 0);
        // Out-of-range tracks are ignored, not a crash.
        shared.send(Command::SelectTrack(99));
        shared.send(Command::SetParam {
            track: 99,
            id: 0,
            value: 1.0,
        });
        shared.send(Command::SetInstrument {
            track: 99,
            instrument: dummy(),
        });
        host.process(&mut buf, 1);
        assert!(
            matches!(shared.garbage.pop(), Some(Garbage::Instrument(_))),
            "an instrument sent to a missing track is handed back, not freed here"
        );
    }

    fn one_note_clip(start: f64, length: f64) -> Option<Box<Clip>> {
        let note = crate::ClipNote {
            start,
            length,
            note: 60,
            velocity: 1.0,
        };
        Some(Box::new(MidiClip::new("c", 4.0, vec![note]).into()))
    }

    /// First sample index where `out` (mono) changes to `value`, from `from`.
    fn first(out: &[f32], from: usize, value: f32) -> Option<usize> {
        out[from..]
            .iter()
            .position(|&s| s == value)
            .map(|i| i + from)
    }

    #[test]
    fn clip_notes_play_on_their_exact_sample() {
        let shared = HostShared::new();
        let mut host = Host::new(dummy(), shared.clone(), 48_000.0);
        // 120 BPM: a beat is 24 000 samples. Note from beat 1.5 to 2.
        host.set_clip(0, 2, one_note_clip(1.5, 0.5));
        shared.send(Command::LaunchClip { track: 0, slot: 2 });
        let mut out = vec![0.0f32; 4 * 24_000];
        for block in out.chunks_mut(333) {
            host.process(block, 1);
        }
        assert!(
            shared.playing.load(Ordering::Relaxed),
            "launch started the song"
        );
        assert_eq!(first(&out, 0, 0.5), Some(36_000), "note on at beat 1.5");
        assert_eq!(first(&out, 36_000, 0.0), Some(48_000), "note off at beat 2");
        let state = ClipState::unpack(shared.clip_states[0].load(Ordering::Relaxed));
        assert_eq!(state.playing, Some(2));
        assert!(
            (shared.clip_positions[0].get() - 0.0).abs() < 1e-6,
            "looped round"
        );
    }

    #[test]
    fn the_timeline_plays_from_where_play_starts_until_a_session_clip_takes_over() {
        let shared = HostShared::new();
        let mut host = Host::new(dummy(), shared.clone(), 48_000.0);
        // A 1-beat clip (a note for its first half) placed at beat 2, repeating for 2
        // beats: notes at beats 2 and 3. (120 BPM: a beat is 24 000 samples.)
        let note = crate::ClipNote {
            start: 0.0,
            length: 0.5,
            note: 60,
            velocity: 1.0,
        };
        let mut p = Placement::new(2.0, MidiClip::new("c", 1.0, vec![note]).into());
        p.length = 2.0;
        host.set_lane(0, Some(Box::new(Lane::new(vec![p]))));
        // Play from beat 1: beat 2 is a beat later.
        shared.send(Command::PlayFrom(1.0));
        let mut out = vec![0.0f32; 4 * 24_000];
        for block in out.chunks_mut(333) {
            host.process(block, 1);
        }
        assert_eq!(first(&out, 0, 0.5), Some(24_000), "note at beat 2");
        assert_eq!(first(&out, 24_000, 0.0), Some(36_000));
        assert_eq!(first(&out, 36_000, 0.5), Some(48_000), "again at beat 3");
        assert_eq!(first(&out, 48_000, 0.0), Some(60_000));
        assert!(out[60_000..].iter().all(|&s| s == 0.0), "then it ends");
        assert!(shared.following[0].load(Ordering::Relaxed));

        // Back to beat 2, and launch a session clip on the track: it starts on the
        // next bar (beat 4), and from then on the timeline is silent.
        host.set_clip(0, 0, one_note_clip(3.0, 1.0)); // a note on beat 3 of 4
        shared.send(Command::PlayFrom(2.0));
        shared.send(Command::LaunchClip { track: 0, slot: 0 });
        let mut out = vec![0.0f32; 6 * 24_000];
        for block in out.chunks_mut(333) {
            host.process(block, 1);
        }
        assert_eq!(out[100], 0.5, "timeline note at beat 2");
        assert_eq!(
            out[24_100], 0.5,
            "and beat 3, before the session clip starts"
        );
        assert!(
            out[48_000..120_000].iter().all(|&s| s == 0.0),
            "from beat 4 only the session clip plays"
        );
        assert_eq!(out[120_100], 0.5, "its note on beat 7 (its beat 3)");
        assert!(!shared.following[0].load(Ordering::Relaxed));
        // Back to Arrangement: the session clip stops, the timeline plays again.
        shared.send(Command::BackToArrangement);
        shared.send(Command::PlayFrom(2.0));
        let mut out = vec![0.0f32; 24_000];
        host.process(&mut out, 1);
        assert_eq!(out[100], 0.5);
        assert!(shared.following[0].load(Ordering::Relaxed));
        assert_eq!(
            ClipState::unpack(shared.clip_states[0].load(Ordering::Relaxed)).playing,
            None
        );
        // Replacing the timeline while a note sounds releases it; the old one is garbage.
        shared.send(Command::SetLane {
            track: 0,
            lane: None,
        });
        host.process(&mut out[..64], 1);
        assert_eq!(out[63], 0.0);
        assert!(matches!(shared.garbage.pop(), Some(Garbage::Lane(_))));
    }

    fn notes_clip(length: f64, starts: &[f64]) -> MidiClip {
        let notes = starts
            .iter()
            .map(|&start| crate::ClipNote {
                start,
                length: 0.5,
                note: 60,
                velocity: 1.0,
            })
            .collect();
        MidiClip::new("c", length, notes)
    }

    /// Samples where the output goes from silent to sounding.
    fn onsets(out: &[f32]) -> Vec<usize> {
        (0..out.len())
            .filter(|&i| out[i] != 0.0 && (i == 0 || out[i - 1] == 0.0))
            .collect()
    }

    #[test]
    fn the_loop_jumps_back_on_the_exact_sample_and_session_clips_play_on() {
        // Timeline: notes on beats 0 and 3 of a 4-beat clip. Loop the first 2.5 beats:
        // the note on 3 never comes; beat 0's comes round every 2.5 beats (60 000
        // samples at 120 BPM).
        let shared = HostShared::new();
        let mut host = Host::new(dummy(), shared.clone(), 48_000.0);
        let p = Placement::new(0.0, notes_clip(4.0, &[0.0, 3.0]).into());
        host.set_lane(0, Some(Box::new(Lane::new(vec![p]))));
        shared.send(Command::SetLoop(Some((0.0, 2.5))));
        shared.send(Command::PlayFrom(0.0));
        let mut out = vec![0.0f32; 8 * 24_000];
        for block in out.chunks_mut(333) {
            host.process(block, 1);
        }
        assert_eq!(onsets(&out), [0, 60_000, 120_000, 180_000]);

        // A session clip ignores the loop: same sound with or without it.
        let session = |looped: bool| {
            let shared = HostShared::new();
            let mut host = Host::new(dummy(), shared.clone(), 48_000.0);
            host.set_clip(
                0,
                0,
                Some(Box::new(notes_clip(4.0, &[0.0, 1.0, 2.0, 3.0]).into())),
            );
            if looped {
                shared.send(Command::SetLoop(Some((1.0, 2.25))));
            }
            shared.send(Command::LaunchClip { track: 0, slot: 0 });
            let mut out = vec![0.0f32; 8 * 24_000];
            for block in out.chunks_mut(500) {
                host.process(block, 1);
            }
            assert!(shared.beat.get() < 3.0 || !looped, "it did loop");
            out
        };
        assert_eq!(onsets(&session(true)), onsets(&session(false)));
    }

    #[test]
    fn clip_starts_and_stops_are_reported_where_they_happen() {
        let shared = HostShared::new();
        let mut host = Host::new(dummy(), shared.clone(), 48_000.0);
        host.set_clip(0, 0, one_note_clip(0.0, 1.0));
        host.set_clip(0, 1, one_note_clip(0.0, 1.0));
        shared.send(Command::LaunchClip { track: 0, slot: 0 });
        let mut out = vec![0.0f32; 24_000]; // a beat
        for block in out.chunks_mut(333) {
            host.process(block, 1);
        }
        // Launched a beat in: waits for bar 2 (beat 4).
        shared.send(Command::LaunchClip { track: 0, slot: 1 });
        for _ in 0..4 {
            for block in out.chunks_mut(333) {
                host.process(block, 1);
            }
        }
        shared.send(Command::Stop); // at beat 5
        host.process(&mut out[..64], 1);
        let got: Vec<Launch> = std::iter::from_fn(|| shared.launches.pop()).collect();
        let want = [(Some(0), 0.0), (Some(1), 4.0), (None, 5.0)];
        assert_eq!(got.len(), 3, "{got:?}");
        for (g, (slot, beat)) in got.iter().zip(want) {
            assert_eq!((g.track, g.slot), (0, slot));
            assert!((g.beat - beat).abs() < 1e-6, "{got:?}");
        }
    }

    #[test]
    fn scenes_launch_on_the_bar_and_stop_releases_notes() {
        let shared = HostShared::new();
        let mut host = Host::new(dummy(), shared.clone(), 48_000.0);
        host.set_instrument(1, dummy());
        host.set_clip(0, 0, one_note_clip(0.0, 4.0)); // scene 0: track 0 only
        host.set_clip(1, 1, one_note_clip(0.0, 4.0)); // scene 1: track 1 only
        shared.send(Command::LaunchScene(0));
        let mut out = vec![0.0f32; 4 * 24_000];
        host.process(&mut out[..24_000], 1);
        assert_eq!(out[100], 0.5, "track 0 playing");
        // Launch scene 1 a beat into the first bar: it waits for bar 2 (beat 4).
        shared.send(Command::LaunchScene(1));
        for block in out[24_000..].chunks_mut(500) {
            host.process(block, 1);
        }
        assert_eq!(out[90_000], 0.5, "still just track 0 before the bar");
        let mut buf = vec![0.0f32; 1000];
        host.process(&mut buf, 1);
        assert_eq!(
            buf[999], 0.5,
            "track 1 took over at the bar, track 0 stopped"
        );
        assert_eq!(shared.track_voices[0].load(Ordering::Relaxed), 0);
        assert_eq!(shared.track_voices[1].load(Ordering::Relaxed), 1);
        shared.send(Command::Stop);
        host.process(&mut buf, 1);
        assert_eq!(
            shared.active_voices.load(Ordering::Relaxed),
            0,
            "stop releases"
        );
        let state = ClipState::unpack(shared.clip_states[1].load(Ordering::Relaxed));
        assert_eq!(state.playing, None);
    }

    #[test]
    fn clearing_a_track_returns_everything_as_garbage() {
        let shared = HostShared::new();
        let mut host = Host::new(dummy(), shared.clone(), 48_000.0);
        host.set_clip(0, 0, one_note_clip(0.0, 4.0));
        host.set_clip(0, 5, one_note_clip(0.0, 4.0));
        host.insert_effect(0, 0, crate::effect::tests::gain(0.0))
            .ok()
            .unwrap();
        shared.send(Command::LaunchClip { track: 0, slot: 0 });
        host.process(&mut [0.0; 64], 1);
        shared.send(Command::ClearTrack(0));
        let mut buf = [0.0; 64];
        host.process(&mut buf, 1);
        assert!(buf.iter().all(|&s| s == 0.0));
        let (mut clips, mut instruments, mut effects) = (0, 0, 0);
        while let Some(g) = shared.garbage.pop() {
            match g {
                Garbage::Clip(_) => clips += 1,
                Garbage::Instrument(_) => instruments += 1,
                Garbage::Effect(_) => effects += 1,
                Garbage::Input(_) | Garbage::Lane(_) => {}
            }
        }
        assert_eq!((clips, instruments, effects), (2, 1, 1));
    }

    /// Run the host for `beats` beats at 120 BPM (24 000 samples a beat) in 480-sample
    /// blocks; returns the output.
    fn run_beats(host: &mut Host, beats: f64) -> Vec<f32> {
        let mut out = vec![0.0f32; (beats * 24_000.0).round() as usize];
        for block in out.chunks_mut(480) {
            host.process(block, 1);
        }
        out
    }

    fn recorded(shared: &HostShared) -> Vec<RecordEvent> {
        std::iter::from_fn(|| shared.recorded.pop()).collect()
    }

    fn rec_note(start: f64, length: f64, note: u8) -> RecordEvent {
        RecordEvent::Note {
            track: 0,
            slot: 1,
            note: ClipNote {
                start,
                length,
                note,
                velocity: 1.0,
            },
        }
    }

    fn record(shared: &HostShared, overdub: bool, bars: Option<u32>, clip: MidiClip) {
        shared.send(Command::Record {
            track: 0,
            slot: 1,
            clip: Box::new(clip.into()),
            overdub,
            bars,
        });
    }

    #[test]
    fn records_after_the_count_in_then_plays_it_back() {
        let shared = HostShared::new();
        let mut host = Host::new(dummy(), shared.clone(), 48_000.0);
        record(&shared, false, Some(1), MidiClip::for_recording("take"));
        // Count-in: one bar of 4/4 before bar 1. A note played then isn't recorded.
        run_beats(&mut host, 1.0);
        let state = RecordState::unpack(shared.record_state.load(Ordering::Relaxed)).unwrap();
        assert!(!state.started, "counting in");
        note_on(&shared, 50);
        run_beats(&mut host, 1.0);
        shared.send(Command::NoteOff { note: 50 });
        run_beats(&mut host, 2.5); // now at beat 0.5 of bar 1
        note_on(&shared, 60);
        run_beats(&mut host, 1.0);
        shared.send(Command::NoteOff { note: 60 });
        run_beats(&mut host, 2.0);
        note_on(&shared, 64); // at beat 3.5, still held when the bar ends
        let out = run_beats(&mut host, 1.0);
        assert_eq!(
            recorded(&shared),
            [
                rec_note(0.5, 1.0, 60),
                rec_note(3.5, 0.5, 64), // closed at the end
                RecordEvent::Ended {
                    track: 0,
                    slot: 1,
                    length: Some(4.0)
                },
            ]
        );
        assert_eq!(shared.record_state.load(Ordering::Relaxed), 0);
        let _ = out;
        shared.send(Command::NoteOff { note: 64 });
        // We're at beat 4.5, second time round the loop: the clip now plays what was
        // recorded on its own: note 60 at loop beats 0.5-1.5, note 64 at 3.5-4.
        let out = run_beats(&mut host, 4.0);
        assert_eq!(out[100], 0.5, "recorded note 60 plays back");
        assert_eq!(out[24_000 + 100], 0.0, "and stops after a beat");
        assert_eq!(out[72_000 + 100], 0.5, "recorded note 64 plays back");
    }

    #[test]
    fn open_recording_ends_on_the_next_bar_line() {
        let shared = HostShared::new();
        let mut host = Host::new(dummy(), shared.clone(), 48_000.0);
        shared.send(Command::Play);
        run_beats(&mut host, 1.0);
        // Pressed in bar 1: starts at bar 2 (beat 4).
        record(&shared, false, None, MidiClip::for_recording("take"));
        run_beats(&mut host, 3.0);
        note_on(&shared, 60);
        run_beats(&mut host, 1.0);
        shared.send(Command::NoteOff { note: 60 });
        run_beats(&mut host, 4.5); // beat 9.5, in the second bar of recording
        shared.send(Command::StopRecording);
        run_beats(&mut host, 4.0);
        assert_eq!(
            recorded(&shared),
            [
                rec_note(0.0, 1.0, 60),
                RecordEvent::Ended {
                    track: 0,
                    slot: 1,
                    length: Some(8.0) // beat 4 to the bar line at beat 12
                },
            ]
        );
    }

    #[test]
    fn overdub_adds_notes_where_they_fall_in_the_loop() {
        let shared = HostShared::new();
        let mut host = Host::new(dummy(), shared.clone(), 48_000.0);
        let first = ClipNote {
            start: 0.0,
            length: 0.5,
            note: 48,
            velocity: 1.0,
        };
        let clip = MidiClip::new("loop", 4.0, vec![first]);
        host.set_clip(0, 1, Some(Box::new(clip.clone().into())));
        shared.send(Command::LaunchClip { track: 0, slot: 1 });
        run_beats(&mut host, 5.0); // second time round, beat 1
        record(&shared, true, None, clip.for_overdub()); // starts at beat 8
        run_beats(&mut host, 4.0); // beat 9 = loop position 1
        note_on(&shared, 67);
        run_beats(&mut host, 0.5);
        shared.send(Command::NoteOff { note: 67 });
        run_beats(&mut host, 1.0);
        shared.send(Command::StopRecording);
        run_beats(&mut host, 0.1);
        assert_eq!(
            recorded(&shared),
            [
                rec_note(1.0, 0.5, 67),
                RecordEvent::Ended {
                    track: 0,
                    slot: 1,
                    length: Some(4.0)
                },
            ]
        );
        let state = ClipState::unpack(shared.clip_states[0].load(Ordering::Relaxed));
        assert_eq!(state.playing, Some(1), "keeps playing");
    }

    #[test]
    fn stopping_during_the_count_in_cancels() {
        let shared = HostShared::new();
        let mut host = Host::new(dummy(), shared.clone(), 48_000.0);
        record(&shared, false, None, MidiClip::for_recording("take"));
        run_beats(&mut host, 2.0);
        shared.send(Command::Stop);
        run_beats(&mut host, 0.1);
        assert_eq!(
            recorded(&shared),
            [RecordEvent::Ended {
                track: 0,
                slot: 1,
                length: None
            }]
        );
        assert!(host.tracks[0].clips[1].is_none(), "slot emptied again");
        assert!(matches!(shared.garbage.pop(), Some(Garbage::Clip(_))));
    }

    #[test]
    fn input_source_feeds_the_instrument_and_meter() {
        let shared = HostShared::new();
        let mut host = Host::new(Some(Box::new(Dummy { held: 0 })), shared.clone(), 48_000.0);
        shared.send(Command::SetInput(Some(InputSource::looped(vec![
            0.1, -0.3,
        ]))));
        let mut buf = vec![0.0; 2 * 3000];
        host.process(&mut buf, 2);
        for (n, frame) in buf.chunks(2).enumerate() {
            let want = if n % 2 == 0 { 0.1 } else { -0.3 };
            assert_eq!(frame, [want, want], "frame {n}");
        }
        assert_eq!(shared.input_peak.get(), 0.3);
        // Removing it: silence, and the old source comes back to be freed.
        shared.send(Command::SetInput(None));
        host.process(&mut buf, 2);
        assert!(buf.iter().all(|&s| s == 0.0));
        assert!(matches!(shared.garbage.pop(), Some(Garbage::Input(_))));
    }

    /// Test input: a different value on every sample, so misalignment shows.
    fn input_at(n: usize) -> f32 {
        ((n * 7919) % 1000) as f32 / 1000.0 - 0.5
    }

    /// Like `run_beats`, feeding `input_at` from sample `*clock` on.
    fn run_with_input(host: &mut Host, clock: &mut usize, beats: f64) -> Vec<f32> {
        let mut out = vec![0.0f32; (beats * 24_000.0).round() as usize];
        for block in out.chunks_mut(480) {
            let input: Vec<f32> = (*clock..*clock + block.len()).map(input_at).collect();
            *clock += block.len();
            host.process_with_input(&input, block, 1);
        }
        out
    }

    fn record_audio(shared: &HostShared, bars: Option<u32>) -> Arc<crate::AudioData> {
        let clip = AudioClip::for_recording("take", 10.0, 48_000.0);
        let data = clip.data.clone();
        shared.send(Command::Record {
            track: 0,
            slot: 1,
            clip: Box::new(clip.into()),
            overdub: false,
            bars,
        });
        data
    }

    /// Output sample `i` of a loop should be recorded sample `i`, apart from the 2 ms
    /// (96 sample) fades at each end of the loop.
    fn assert_plays_back(out: &[f32], recorded_from: usize, len: usize) {
        for i in (100..len - 100).step_by(37) {
            assert!(
                (out[i] - input_at(recorded_from + i)).abs() < 1e-6,
                "loop sample {i}: {} vs {}",
                out[i],
                input_at(recorded_from + i)
            );
        }
    }

    #[test]
    fn records_audio_after_the_count_in_and_loops_it() {
        let shared = HostShared::new();
        let mut host = Host::new(None, shared.clone(), 48_000.0);
        shared.send(Command::SetMetronome(false));
        let data = record_audio(&shared, Some(1));
        let mut clock = 0;
        // One bar of count-in (samples 0..96 000), then a bar of recording.
        let count_in = run_with_input(&mut host, &mut clock, 4.0);
        let during = run_with_input(&mut host, &mut clock, 4.0);
        assert!(
            count_in.iter().chain(&during).all(|&s| s == 0.0),
            "the input isn't heard (no monitoring) nor echoed by the clip"
        );
        assert_eq!(data.len(), 96_000);
        assert_eq!(data.bpm(), 120.0);
        // Straight on into the first loop, then the second: both play the take.
        let first = run_with_input(&mut host, &mut clock, 4.0);
        assert_eq!(
            recorded(&shared),
            [RecordEvent::Ended {
                track: 0,
                slot: 1,
                length: Some(4.0)
            }]
        );
        let second = run_with_input(&mut host, &mut clock, 4.0);
        assert_plays_back(&first, 96_000, 96_000);
        assert_plays_back(&second, 96_000, 96_000);
        // (Equal but for float rounding in the song position.)
        let diff = first
            .iter()
            .zip(&second)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(diff < 1e-4, "loops differ by {diff}");
    }

    #[test]
    fn audio_recording_allows_for_input_latency() {
        let shared = HostShared::new();
        let mut host = Host::new(None, shared.clone(), 48_000.0);
        shared.send(Command::SetMetronome(false));
        shared.send(Command::SetInputLatency(10.0)); // 480 samples
        shared.send(Command::SetCountIn(0));
        let data = record_audio(&shared, Some(1));
        let mut clock = 0;
        run_with_input(&mut host, &mut clock, 4.0);
        assert_eq!(data.len(), 96_000 - 480, "the last 10 ms are still to come");
        let first = run_with_input(&mut host, &mut clock, 4.0);
        assert_eq!(data.len(), 96_000);
        assert_plays_back(&first, 480, 96_000);
    }

    #[test]
    fn open_audio_recording_ends_on_the_bar_and_monitoring_passes_input() {
        let shared = HostShared::new();
        let mut host = Host::new(None, shared.clone(), 48_000.0);
        shared.send(Command::SetMetronome(false));
        shared.send(Command::SetCountIn(0));
        shared.send(Command::SetTrackMonitor { track: 0, on: true });
        let data = record_audio(&shared, None);
        let mut clock = 0;
        let out = run_with_input(&mut host, &mut clock, 5.0);
        assert_eq!(out[1000], input_at(1000), "monitoring: hear the input");
        shared.send(Command::SetTrackMonitor {
            track: 0,
            on: false,
        });
        shared.send(Command::StopRecording); // in bar 2: ends at beat 8
        run_with_input(&mut host, &mut clock, 3.0);
        assert_eq!(data.len(), 192_000);
        let first = run_with_input(&mut host, &mut clock, 8.0);
        assert_eq!(
            recorded(&shared),
            [RecordEvent::Ended {
                track: 0,
                slot: 1,
                length: Some(8.0)
            }]
        );
        assert_plays_back(&first, 0, 192_000);
        // Stopping the transport fades the clip out rather than cutting it.
        run_with_input(&mut host, &mut clock, 0.5);
        shared.send(Command::Stop);
        let mut tail = [0.0f32; 200];
        host.process(&mut tail, 1);
        assert!(tail[0] != 0.0, "still sounding as it starts to fade");
        assert!(tail[96..].iter().all(|&s| s == 0.0), "silent after 2 ms");
    }
}
