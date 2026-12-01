//! The engine on the audio thread: a set of tracks (each with an instrument), the
//! transport and the metronome, fed by a lock-free command queue.
//!
//! Any thread (UI, MIDI) can push [`Command`]s; the audio thread applies them at the
//! start of each buffer. Nothing here blocks or allocates on the audio thread.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crossbeam_queue::ArrayQueue;
use dsp::Smoother;

use crate::input::InputSource;
use crate::transport::{Metronome, Transport};
use crate::{AtomicF32, AtomicF64, Instrument};

/// Most tracks the engine can hold. Slots are created up front (empty ones cost
/// nothing), so adding a track never allocates on the audio thread.
pub const MAX_TRACKS: usize = 16;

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
    /// Replace the audio input (None = no input). The old one comes back as garbage.
    SetInput(Option<InputSource>),
    /// Start the transport from the top.
    Play,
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
    /// Loudest output sample per track since the UI last read it (the UI resets them),
    /// after the track's volume. For level meters.
    pub track_peaks: [AtomicF32; MAX_TRACKS],
    /// Loudest input sample since the UI last read it (the UI resets it to 0).
    pub input_peak: AtomicF32,
    /// Count of live-input hiccups (ran dry / skipped ahead).
    pub input_glitches: AtomicU32,
    /// Transport state, for display.
    pub playing: AtomicBool,
    /// Position in beats (updated once per buffer).
    pub beat: AtomicF64,
}

impl HostShared {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            commands: ArrayQueue::new(1024),
            garbage: ArrayQueue::new(64),
            active_voices: AtomicU32::new(0),
            track_voices: std::array::from_fn(|_| AtomicU32::new(0)),
            track_peaks: std::array::from_fn(|_| AtomicF32::new(0.0)),
            input_peak: AtomicF32::new(0.0),
            input_glitches: AtomicU32::new(0),
            playing: AtomicBool::new(false),
            beat: AtomicF64::new(0.0),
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
/// How quickly volume and mute changes take effect (ms).
const VOLUME_SMOOTH_MS: f32 = 5.0;
/// `live_notes` value for "not held".
const NO_TRACK: u8 = u8::MAX;

/// One track: an instrument plus its volume and mute.
struct Track {
    instrument: Option<Box<dyn Instrument>>,
    volume: f32,
    muted: bool,
    /// The gain actually applied, gliding towards `volume` (or 0 when muted).
    gain: Smoother,
}

impl Track {
    fn new(sample_rate: f32) -> Self {
        Self {
            instrument: None,
            volume: 1.0,
            muted: false,
            gain: Smoother::new(1.0, VOLUME_SMOOTH_MS, sample_rate),
        }
    }

    fn update_gain(&mut self) {
        self.gain
            .set_target(if self.muted { 0.0 } else { self.volume });
    }
}

/// The audio-thread side. Create it off the audio thread, then move it into the
/// audio callback.
pub struct Host {
    tracks: Vec<Track>,
    shared: Arc<HostShared>,
    /// One track's output for one chunk.
    scratch: Vec<f32>,
    /// All tracks mixed, for one chunk.
    mix: Vec<f32>,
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
            mix: vec![0.0; MAX_BLOCK],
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

    pub fn set_track_volume(&mut self, track: usize, gain: f32) {
        if let Some(t) = self.tracks.get_mut(track)
            && gain.is_finite()
        {
            t.volume = gain.clamp(0.0, 4.0);
            t.update_gain();
        }
    }

    pub fn set_track_mute(&mut self, track: usize, muted: bool) {
        if let Some(t) = self.tracks.get_mut(track) {
            t.muted = muted;
            t.update_gain();
        }
    }

    pub fn select_track(&mut self, track: usize) {
        if track < MAX_TRACKS {
            self.selected = track;
        }
    }

    /// Settle every track's volume straight away (no glide), e.g. before starting.
    pub fn snap_volumes(&mut self) {
        for t in &mut self.tracks {
            let target = if t.muted { 0.0 } else { t.volume };
            t.gain.snap(target);
        }
    }

    fn instrument(&mut self, track: usize) -> Option<&mut Box<dyn Instrument>> {
        self.tracks.get_mut(track)?.instrument.as_mut()
    }

    fn live_note_on(&mut self, note: u8, velocity: f32) {
        let n = note as usize & 127;
        // Already held on another track (e.g. selected a new track mid-note, then hit
        // the same key again): release it there first.
        let old = self.live_notes[n];
        if old != NO_TRACK
            && old as usize != self.selected
            && let Some(inst) = self.instrument(old as usize)
        {
            inst.note_off(note);
        }
        self.sustained[n] = false;
        self.live_notes[n] = self.selected as u8;
        let selected = self.selected;
        if let Some(inst) = self.instrument(selected) {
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

    fn handle_commands(&mut self) {
        for _ in 0..MAX_COMMANDS_PER_BLOCK {
            let Some(cmd) = self.shared.commands.pop() else {
                break;
            };
            match cmd {
                Command::NoteOn { note, velocity } => self.live_note_on(note, velocity),
                Command::NoteOff { note } => self.live_note_off(note),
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
                Command::SetInput(new) => {
                    if let Some(old) = std::mem::replace(&mut self.input, new) {
                        self.throw_away(Garbage::Input(old));
                    }
                }
                Command::Play => self.transport.play(),
                Command::Stop => self.transport.stop(),
                Command::SetTempo(bpm) => self.transport.set_bpm(bpm),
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
        for (i, chunk) in out.chunks_mut(MAX_BLOCK * channels).enumerate() {
            let frames = chunk.len() / channels;
            let audio_in: &[f32] = if input.is_empty() {
                &[]
            } else {
                let start = (i * MAX_BLOCK).min(input.len());
                let have = &input[start..(start + frames).min(input.len())];
                let buf = &mut self.in_scratch[..frames];
                buf[..have.len()].copy_from_slice(have);
                buf[have.len()..].fill(0.0);
                buf
            };
            let mix = &mut self.mix[..frames];
            mix.fill(0.0);
            for (t, track) in self.tracks.iter_mut().enumerate() {
                let Some(inst) = track.instrument.as_mut() else {
                    continue;
                };
                let buf = &mut self.scratch[..frames];
                inst.process(audio_in, buf);
                let mut peak = 0.0f32;
                for (m, &s) in mix.iter_mut().zip(buf.iter()) {
                    let s = s * track.gain.tick();
                    peak = peak.max(s.abs());
                    *m += s;
                }
                let meter = &self.shared.track_peaks[t];
                if peak > meter.get() {
                    meter.set(peak);
                }
            }
            Self::add_clicks(&mut self.transport, &mut self.metronome, mix);
            for (frame, &s) in chunk.chunks_exact_mut(channels).zip(mix.iter()) {
                frame.fill(s);
            }
        }
        let mut total = 0;
        for (t, track) in self.tracks.iter().enumerate() {
            let voices = track.instrument.as_ref().map_or(0, |i| i.active_voices());
            self.shared.track_voices[t].store(voices as u32, Ordering::Relaxed);
            total += voices;
        }
        self.shared
            .active_voices
            .store(total as u32, Ordering::Relaxed);
        self.shared
            .playing
            .store(self.transport.playing(), Ordering::Relaxed);
        self.shared.beat.set(self.transport.beat());
    }

    /// Move the transport on by one block and mix in metronome clicks, each starting on
    /// the exact sample its beat falls on.
    fn add_clicks(transport: &mut Transport, metronome: &mut Metronome, mono: &mut [f32]) {
        // Collect beat positions in a fixed-size array (no allocation).
        let mut beats = [(0usize, false); MAX_BEATS_PER_BLOCK];
        let mut count = 0;
        let per_bar = transport.beats_per_bar() as u64;
        transport.advance(mono.len(), |offset, n| {
            if count < MAX_BEATS_PER_BLOCK {
                beats[count] = (offset, n % per_bar == 0);
                count += 1;
            }
        });
        let mut next = 0;
        for (i, s) in mono.iter_mut().enumerate() {
            while next < count && beats[next].0 == i {
                metronome.trigger(beats[next].1);
                next += 1;
            }
            *s += metronome.tick();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ParamDef;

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
        shared.track_peaks[0].set(0.0);
        shared.send(Command::SetTrackMute {
            track: 0,
            muted: true,
        });
        host.process(&mut buf, 1);
        assert!(buf[4_799].abs() < 1e-4, "muted");
        assert!(
            shared.track_peaks[0].get() <= 0.25,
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
}
