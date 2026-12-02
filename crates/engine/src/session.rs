//! Session View playback: each track has a row of clip slots and a [`ClipPlayer`] that
//! plays at most one of them, looping, and switches clips on the beat. MIDI clips
//! become note events for the track's instrument; audio clips are mixed in directly.

use crate::Instrument;
use crate::audio_clip::AudioClip;
use crate::clip::Clip;

/// The clip slots of one track.
pub type Slots = [Option<Box<Clip>>];

/// Clip slots per track (rows in the grid, "scenes").
pub const MAX_SCENES: usize = 16;
/// Most note events one track can make in one block; any more are dropped. A block
/// is at most ~20 ms, so this only matters for absurdly dense clips.
const MAX_EVENTS: usize = 512;

/// When a launched clip starts: straight away, or on the next beat / bar boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Quantize {
    None,
    Beats(u32),
    Bars(u32),
}

impl Quantize {
    pub fn beats(self, beats_per_bar: u32) -> f64 {
        match self {
            Quantize::None => 0.0,
            Quantize::Beats(n) => n as f64,
            Quantize::Bars(n) => (n * beats_per_bar) as f64,
        }
    }

    /// The first boundary at or after `beat`.
    pub fn next(self, beat: f64, beats_per_bar: u32) -> f64 {
        let q = self.beats(beats_per_bar);
        if q <= 0.0 {
            return beat;
        }
        // A hair of tolerance so a launch exactly on a boundary doesn't wait a whole
        // extra bar because of rounding.
        ((beat - 1e-9) / q).ceil() * q
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum NoteEvent {
    On {
        note: u8,
        velocity: f32,
    },
    Off {
        note: u8,
    },
    /// Release every note this player is holding.
    AllOff,
}

impl NoteEvent {
    /// At the same moment, releases go before new notes (so a repeated note
    /// retriggers instead of being cut off).
    fn order(&self) -> u8 {
        match self {
            NoteEvent::AllOff => 0,
            NoteEvent::Off { .. } => 1,
            NoteEvent::On { .. } => 2,
        }
    }
}

/// A fixed-size list of (sample offset, event) for one block. Never allocates.
pub struct EventBuf {
    events: [(usize, NoteEvent); MAX_EVENTS],
    len: usize,
}

impl EventBuf {
    pub fn new() -> Self {
        Self {
            events: [(0, NoteEvent::AllOff); MAX_EVENTS],
            len: 0,
        }
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }

    pub fn push(&mut self, offset: usize, ev: NoteEvent) {
        if self.len < MAX_EVENTS {
            self.events[self.len] = (offset, ev);
            self.len += 1;
        }
    }

    /// Sort into time order. `sort_unstable` sorts in place without allocating.
    pub fn sort(&mut self) {
        self.events[..self.len].sort_unstable_by_key(|(off, ev)| (*off, ev.order()));
    }

    pub fn as_slice(&self) -> &[(usize, NoteEvent)] {
        &self.events[..self.len]
    }
}

impl Default for EventBuf {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Playing {
    slot: usize,
    /// Song position (beats) where the clip's first loop started.
    start: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Pending {
    /// Clip to switch to, or None to stop.
    slot: Option<usize>,
    /// Song position (beats) to switch at.
    at: f64,
}

/// What a track's player is doing, for the UI. Packed into one `u32` so it can be
/// shared through an atomic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ClipState {
    pub playing: Option<usize>,
    /// Some(Some(slot)) = that clip will launch; Some(None) = will stop.
    pub pending: Option<Option<usize>>,
}

impl ClipState {
    pub fn pack(self) -> u32 {
        let playing = self.playing.map_or(0xFF, |s| s as u32);
        let pending = match self.pending {
            None => 0xFF,
            Some(None) => 0xFE,
            Some(Some(s)) => s as u32,
        };
        playing | pending << 8
    }

    pub fn unpack(v: u32) -> Self {
        let playing = match v & 0xFF {
            0xFF => None,
            s => Some(s as usize),
        };
        let pending = match (v >> 8) & 0xFF {
            0xFF => None,
            0xFE => Some(None),
            s => Some(Some(s as usize)),
        };
        Self { playing, pending }
    }
}

/// A track started playing a clip (`slot`) or stopped (None), at song position
/// `beat`. The host reports these on `HostShared::launches`, so the app can write a
/// performance into the Arrangement View.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Launch {
    pub track: usize,
    pub slot: Option<usize>,
    pub beat: f64,
}

/// An audio clip fading out after it stopped or was switched away from.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Fade {
    slot: usize,
    /// Beats from the clip's start (keeps going while it fades).
    pos: f64,
    gain: f32,
}

/// Plays one track's clips. Keeps track of which notes it started, so it can always
/// release them (when the clip stops, switches, or is edited).
#[derive(Debug, Clone)]
pub struct ClipPlayer {
    playing: Option<Playing>,
    pending: Option<Pending>,
    held: [bool; 128],
    /// A switch in the current block: (sample offset, what was playing before it).
    switch: Option<(usize, Option<Playing>)>,
    fade: Option<Fade>,
}

fn audio_clip(clips: &Slots, slot: usize) -> Option<&AudioClip> {
    clips.get(slot)?.as_deref()?.as_audio()
}

impl ClipPlayer {
    pub fn new() -> Self {
        Self {
            playing: None,
            pending: None,
            held: [false; 128],
            switch: None,
            fade: None,
        }
    }

    pub fn state(&self) -> ClipState {
        ClipState {
            playing: self.playing.map(|p| p.slot),
            pending: self.pending.map(|p| p.slot),
        }
    }

    /// Where the playing clip is, in beats from its start (for progress display).
    pub fn position(&self, clips: &Slots, beat: f64) -> Option<f64> {
        let p = self.playing?;
        let clip = clips.get(p.slot)?.as_ref()?;
        Some((beat - p.start).max(0.0).rem_euclid(clip.length()))
    }

    /// Launch clip `slot` (or stop, with None) at song position `at`.
    pub fn launch(&mut self, slot: Option<usize>, at: f64) {
        self.pending = Some(Pending { slot, at });
    }

    /// Stop straight away (e.g. the transport stopped at song position `beat`). Follow
    /// with [`release_all`](Self::release_all) to release the notes. Audio fades out.
    pub fn stop_now(&mut self, beat: f64) {
        if let Some(p) = self.playing.take() {
            self.fade = Some(Fade {
                slot: p.slot,
                pos: beat - p.start,
                gain: 1.0,
            });
        }
        self.pending = None;
        self.switch = None;
    }

    /// The song position jumped by `delta` beats (the loop went round): move the clip's
    /// timing with it, so it plays on without a hiccup.
    pub fn shift(&mut self, delta: f64) {
        if let Some(p) = self.playing.as_mut() {
            p.start += delta;
        }
        if let Some(p) = self.pending.as_mut() {
            p.at += delta;
        }
    }

    /// Nothing playing or fading: no audio to make.
    pub fn is_idle(&self) -> bool {
        self.playing.is_none() && self.fade.is_none() && self.switch.is_none()
    }

    /// Song position of a switch (launch or stop) in the block that [`events`](Self::events)
    /// just made, which started at `b0` with `per_sample` beats per sample.
    pub fn switch_beat(&self, b0: f64, per_sample: f64) -> Option<f64> {
        self.switch
            .map(|(offset, _)| b0 + offset as f64 * per_sample)
    }

    /// Song position where the playing clip's first loop started.
    pub fn playing_start(&self) -> Option<f64> {
        self.playing.map(|p| p.start)
    }

    pub fn is_playing_slot(&self, slot: usize) -> bool {
        self.playing.is_some_and(|p| p.slot == slot)
    }

    /// Release every note this player started.
    pub fn release_all(&mut self, inst: Option<&mut Box<dyn Instrument>>) {
        self.apply(NoteEvent::AllOff, inst);
    }

    /// Play one event on the instrument, keeping track of held notes.
    pub fn apply(&mut self, ev: NoteEvent, inst: Option<&mut Box<dyn Instrument>>) {
        match ev {
            NoteEvent::On { note, velocity } => {
                let n = note as usize & 127;
                if let Some(inst) = inst {
                    if self.held[n] {
                        inst.note_off(note); // overlapping repeat of the same note
                    }
                    inst.note_on(note, velocity);
                }
                self.held[n] = true;
            }
            NoteEvent::Off { note } => {
                let n = note as usize & 127;
                if std::mem::take(&mut self.held[n])
                    && let Some(inst) = inst
                {
                    inst.note_off(note);
                }
            }
            NoteEvent::AllOff => {
                let mut inst = inst;
                for (n, held) in self.held.iter_mut().enumerate() {
                    if std::mem::take(held)
                        && let Some(inst) = inst.as_deref_mut()
                    {
                        inst.note_off(n as u8);
                    }
                }
            }
        }
    }

    /// Note events for one block of `frames` samples starting at song position `b0`
    /// (beats), where each sample is `per_sample` beats long. Unsorted: call
    /// [`EventBuf::sort`] after.
    pub fn events(
        &mut self,
        clips: &Slots,
        b0: f64,
        per_sample: f64,
        frames: usize,
        out: &mut EventBuf,
    ) {
        let b1 = b0 + frames as f64 * per_sample;
        let offset = |t: f64| (((t - b0) / per_sample).round() as usize).min(frames - 1);
        let mut from = b0;
        if let Some(p) = self.pending
            && p.at < b1
        {
            let at = p.at.max(b0);
            self.clip_events(clips, from, at, &offset, out);
            out.push(offset(at), NoteEvent::AllOff);
            let before = self.playing;
            self.playing = p.slot.and_then(|slot| {
                let has_clip = clips.get(slot).is_some_and(|c| c.is_some());
                has_clip.then_some(Playing { slot, start: at })
            });
            self.switch = Some((offset(at), before));
            self.pending = None;
            from = at;
        }
        self.clip_events(clips, from, b1, &offset, out);
    }

    /// Events of the playing clip with times in `[from, to)`.
    fn clip_events(
        &self,
        clips: &Slots,
        from: f64,
        to: f64,
        offset: &impl Fn(f64) -> usize,
        out: &mut EventBuf,
    ) {
        let Some(p) = self.playing else {
            return;
        };
        let Some(clip) = clips
            .get(p.slot)
            .and_then(|c| c.as_deref())
            .and_then(Clip::as_midi)
        else {
            return;
        };
        if to <= from {
            return;
        }
        let len = clip.length;
        // Loop repeats overlapping the window. A note-off can land exactly on the loop
        // end, so look one repeat back too.
        let first = (((from - p.start) / len).floor() as i64 - 1).max(0);
        let last = ((to - p.start) / len).floor() as i64;
        for k in first..=last {
            let base = p.start + k as f64 * len;
            for n in clip.notes() {
                let on = base + n.start;
                if on >= from && on < to {
                    out.push(
                        offset(on),
                        NoteEvent::On {
                            note: n.note,
                            velocity: n.velocity,
                        },
                    );
                }
                let off = base + n.end();
                if off >= from && off < to {
                    out.push(offset(off), NoteEvent::Off { note: n.note });
                }
            }
        }
    }

    /// Add the playing audio clip (if any) to one block of `out`, starting at song
    /// position `b0`. Call after [`events`](Self::events) for the same block, and
    /// every block even while the transport is stopped (so fade-outs finish).
    /// `fade_step` is how much the gain drops per sample when fading out. `mute` =
    /// (slot, until beat): that slot is being recorded, so it stays silent until then.
    #[allow(clippy::too_many_arguments)]
    pub fn render_audio(
        &mut self,
        clips: &Slots,
        b0: f64,
        per_sample: f64,
        transport_playing: bool,
        fade_step: f32,
        mute: Option<(usize, f64)>,
        out: &mut [f32],
    ) {
        let switch = self.switch.take().filter(|_| transport_playing);
        let is_audio = |p: Option<Playing>| p.is_some_and(|p| audio_clip(clips, p.slot).is_some());
        let before = switch.and_then(|(_, b)| b);
        if self.fade.is_none() && !is_audio(self.playing) && !is_audio(before) {
            return;
        }
        for (i, o) in out.iter_mut().enumerate() {
            let beat = b0 + i as f64 * per_sample;
            let mut current = self.playing;
            if let Some((at, before)) = switch {
                if i < at {
                    current = before;
                } else if i == at
                    && let Some(b) = before
                {
                    // Switched away from: fade out from here.
                    self.fade = Some(Fade {
                        slot: b.slot,
                        pos: beat - b.start,
                        gain: 1.0,
                    });
                }
            }
            let mut s = 0.0;
            if transport_playing
                && let Some(p) = current
                && let Some(clip) = audio_clip(clips, p.slot)
                && !mute.is_some_and(|(slot, until)| slot == p.slot && beat < until)
            {
                s += clip.sample_at((beat - p.start).max(0.0).rem_euclid(clip.length));
            }
            if let Some(f) = self.fade.as_mut() {
                if let Some(clip) = audio_clip(clips, f.slot) {
                    s += clip.sample_at(f.pos.rem_euclid(clip.length)) * f.gain;
                }
                f.pos += per_sample;
                f.gain -= fade_step;
                if f.gain <= 0.0 {
                    self.fade = None;
                }
            }
            *o += s;
        }
    }
}

impl Default for ClipPlayer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clip::{ClipNote, MidiClip};

    fn clip(length: f64, notes: &[(f64, f64, u8)]) -> Option<Box<Clip>> {
        let notes = notes
            .iter()
            .map(|&(start, length, note)| ClipNote {
                start,
                length,
                note,
                velocity: 1.0,
            })
            .collect();
        Some(Box::new(MidiClip::new("t", length, notes).into()))
    }

    /// Run the player over `beats` beats in blocks of `block` samples, 1 beat = 100
    /// samples. Returns (sample, event) for everything that happened.
    fn run(
        player: &mut ClipPlayer,
        clips: &Slots,
        start: f64,
        beats: f64,
        block: usize,
    ) -> Vec<(usize, NoteEvent)> {
        let per = 0.01;
        let mut out = EventBuf::new();
        let mut all = Vec::new();
        let total = (beats / per).round() as usize;
        let mut pos = 0;
        while pos < total {
            let frames = block.min(total - pos);
            out.clear();
            player.events(clips, start + pos as f64 * per, per, frames, &mut out);
            out.sort();
            for &(off, ev) in out.as_slice() {
                player.apply(ev, None);
                all.push((pos + off, ev));
            }
            pos += frames;
        }
        all
    }

    fn on(note: u8) -> NoteEvent {
        NoteEvent::On {
            note,
            velocity: 1.0,
        }
    }

    #[test]
    fn quantize_finds_the_next_boundary() {
        let bar = Quantize::Bars(1);
        assert_eq!(bar.next(0.0, 4), 0.0, "on a boundary: now");
        assert_eq!(bar.next(0.1, 4), 4.0);
        assert_eq!(bar.next(7.9, 4), 8.0);
        assert_eq!(
            bar.next(8.0 + 1e-12, 4),
            8.0,
            "rounding noise doesn't wait a bar"
        );
        assert_eq!(Quantize::Bars(1).next(1.0, 3), 3.0, "3/4 bars");
        assert_eq!(Quantize::Beats(1).next(2.5, 4), 3.0);
        assert_eq!(Quantize::None.next(2.5, 4), 2.5);
    }

    #[test]
    fn clip_loops_sample_accurately_in_any_block_size() {
        // 2-beat clip: note 60 at beat 0 for 1 beat, note 62 at 1.5 to the loop end.
        let clips = [clip(2.0, &[(0.0, 1.0, 60), (1.5, 0.5, 62)])];
        for block in [1, 7, 64, 100, 512] {
            let mut p = ClipPlayer::new();
            p.launch(Some(0), 0.0);
            let got = run(&mut p, &clips, 0.0, 4.0, block);
            let want = [
                (0, NoteEvent::AllOff),
                (0, on(60)),
                (100, NoteEvent::Off { note: 60 }),
                (150, on(62)),
                (200, NoteEvent::Off { note: 62 }), // loop end...
                (200, on(60)),                      // ...and straight round again
                (300, NoteEvent::Off { note: 60 }),
                (350, on(62)),
            ];
            assert_eq!(got, want, "block {block}");
        }
    }

    #[test]
    fn launch_waits_for_the_boundary_then_switches_cleanly() {
        let clips = [clip(4.0, &[(0.0, 4.0, 60)]), clip(4.0, &[(0.0, 1.0, 72)])];
        let mut p = ClipPlayer::new();
        p.launch(Some(0), 0.0);
        run(&mut p, &clips, 0.0, 1.5, 64);
        assert_eq!(p.state().playing, Some(0));
        // Asked for clip 1 at beat 1.5; quantised to the bar, it starts at beat 4.
        p.launch(Some(1), Quantize::Bars(1).next(1.5, 4));
        assert_eq!(p.state().pending, Some(Some(1)));
        let got = run(&mut p, &clips, 1.5, 3.0, 64);
        // Beat 4 is 250 samples after 1.5: note 60 released, then 72 starts.
        assert_eq!(got, [(250, NoteEvent::AllOff), (250, on(72))]);
        assert_eq!(
            p.state(),
            ClipState {
                playing: Some(1),
                pending: None
            }
        );
        // Stop at the next bar (beat 8): the 72 (already released at 5) stays off.
        p.launch(None, 8.0);
        let got = run(&mut p, &clips, 4.5, 4.0, 64);
        assert_eq!(
            got,
            [(50, NoteEvent::Off { note: 72 }), (350, NoteEvent::AllOff)]
        );
        assert_eq!(p.state().playing, None);
    }

    #[test]
    fn notes_are_always_released() {
        let clips = [clip(4.0, &[(0.0, 4.0, 60), (0.0, 4.0, 64)])];
        let mut p = ClipPlayer::new();
        p.launch(Some(0), 0.0);
        run(&mut p, &clips, 0.0, 1.0, 64);
        assert!(p.held[60] && p.held[64]);
        p.stop_now(0.0);
        p.release_all(None);
        assert!(!p.held.iter().any(|&h| h));
        // Launching an empty slot just stops.
        p.launch(Some(5), 0.0);
        run(&mut p, &clips, 0.0, 1.0, 64);
        assert_eq!(p.state().playing, None);
    }

    #[test]
    fn state_packs_and_unpacks() {
        for s in [
            ClipState {
                playing: None,
                pending: None,
            },
            ClipState {
                playing: Some(3),
                pending: Some(None),
            },
            ClipState {
                playing: Some(0),
                pending: Some(Some(15)),
            },
        ] {
            assert_eq!(ClipState::unpack(s.pack()), s);
        }
    }

    /// A 1-beat audio clip of constant `level` (1 beat = 100 samples, as in `run`).
    fn audio(level: f32) -> Option<Box<Clip>> {
        // 100 samples a beat at 60 BPM = 100 Hz "sample rate". The fades are 2 ms,
        // under a sample here, so the level is flat.
        let samples = [level; 100];
        let c = AudioClip::from_samples("a", &samples, 100.0, 60.0, 1);
        Some(Box::new(c.into()))
    }

    fn render(player: &mut ClipPlayer, clips: &Slots, beats: f64, block: usize) -> Vec<f32> {
        render_from(player, clips, 0.0, beats, block)
    }

    #[test]
    fn audio_clips_switch_on_the_boundary_with_a_short_crossfade() {
        let clips = [audio(0.5), audio(-0.5)];
        for block in [1, 33, 512] {
            let mut p = ClipPlayer::new();
            p.launch(Some(0), 0.0);
            let mut out = render(&mut p, &clips, 1.5, block);
            p.launch(Some(1), 2.0);
            out.extend(render_from(&mut p, &clips, 1.5, 1.5, block));
            // Clip 0 until beat 2 (sample 200), then 4 samples of crossfade, then clip 1.
            // (At this toy sample rate the 2 ms loop-edge fades are one silent sample
            // where each loop starts: 0, 100, 200.)
            assert_eq!(out[100], 0.0);
            assert!(out[101..200].iter().all(|&s| s == 0.5), "block {block}");
            assert_eq!(out[200], 0.0);
            assert_eq!(out[201], 0.5 * 0.75 - 0.5);
            assert!(out[204..300].iter().all(|&s| s == -0.5), "block {block}");
        }
    }

    fn render_from(
        player: &mut ClipPlayer,
        clips: &Slots,
        from: f64,
        beats: f64,
        block: usize,
    ) -> Vec<f32> {
        let per = 0.01;
        let total = (beats / per).round() as usize;
        let mut out = vec![0.0; total];
        let mut ev = EventBuf::new();
        let mut pos = 0;
        while pos < total {
            let frames = block.min(total - pos);
            ev.clear();
            let b0 = from + pos as f64 * per;
            player.events(clips, b0, per, frames, &mut ev);
            player.render_audio(
                clips,
                b0,
                per,
                true,
                0.25,
                None,
                &mut out[pos..pos + frames],
            );
            pos += frames;
        }
        out
    }

    #[test]
    fn stopping_audio_fades_out_even_with_the_transport_stopped() {
        let clips = [audio(1.0)];
        let mut p = ClipPlayer::new();
        p.launch(Some(0), 0.0);
        render(&mut p, &clips, 0.5, 64);
        p.stop_now(0.5);
        let mut out = [0.0; 8];
        p.render_audio(&clips, 0.5, 0.01, false, 0.25, None, &mut out);
        assert_eq!(out, [1.0, 0.75, 0.5, 0.25, 0.0, 0.0, 0.0, 0.0]);
        assert!(p.is_idle());
    }

    #[test]
    fn a_slot_being_recorded_stays_silent_until_its_end() {
        let clips = [audio(1.0)];
        let mut p = ClipPlayer::new();
        p.launch(Some(0), 0.0);
        let mut ev = EventBuf::new();
        p.events(&clips, 0.0, 0.01, 200, &mut ev);
        let mut out = [0.0; 200];
        p.render_audio(&clips, 0.0, 0.01, true, 0.25, Some((0, 1.0)), &mut out);
        assert!(out[..101].iter().all(|&s| s == 0.0));
        assert!(out[101..].iter().all(|&s| s == 1.0));
    }
}
