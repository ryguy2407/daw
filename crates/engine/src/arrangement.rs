//! Arrangement View playback: each track has a *lane*, a timeline of clips placed at
//! fixed song positions. Unlike the Session View, nothing is launched: whatever lies
//! under the playhead plays.
//!
//! A placed clip ([`Placement`]) shows a stretch of its clip: it starts `offset` beats
//! into the clip and lasts `length` beats on the timeline. If that's longer than the
//! clip's loop, the clip repeats.
//!
//! The UI builds a whole new [`Lane`] after each edit and sends it with
//! `Command::SetLane`; the old one comes back as garbage. So the audio thread never
//! changes a lane, it only reads it.

use crate::audio_clip::FADE_SECONDS;
use crate::clip::Clip;
use crate::session::{EventBuf, NoteEvent};

/// A clip on the timeline.
#[derive(Debug, Clone)]
pub struct Placement {
    /// Song position (beats) where it starts.
    pub start: f64,
    /// How long it lasts on the timeline (beats).
    pub length: f64,
    /// How far into the clip it starts (beats).
    pub offset: f64,
    pub clip: Clip,
}

impl Placement {
    /// A clip placed at `start`, playing it once from its beginning.
    pub fn new(start: f64, clip: Clip) -> Self {
        Self {
            start,
            length: clip.length(),
            offset: 0.0,
            clip,
        }
    }

    pub fn end(&self) -> f64 {
        self.start + self.length
    }

    /// Where in the clip song position `beat` falls (looping the clip).
    pub fn clip_pos(&self, beat: f64) -> f64 {
        let len = self.clip.length();
        if len <= 0.0 {
            return 0.0;
        }
        (self.offset + beat - self.start).rem_euclid(len)
    }
}

/// One track's timeline: placed clips sorted by start.
#[derive(Debug, Clone, Default)]
pub struct Lane {
    placements: Vec<Placement>,
}

impl Lane {
    /// A lane of these clips (sorted by start; empty ones left out).
    pub fn new(mut placements: Vec<Placement>) -> Self {
        placements.retain(|p| p.length > 0.0 && p.clip.length() > 0.0);
        placements.sort_by(|a, b| a.start.total_cmp(&b.start));
        Self { placements }
    }

    pub fn placements(&self) -> &[Placement] {
        &self.placements
    }

    pub fn is_empty(&self) -> bool {
        self.placements.is_empty()
    }

    /// Where the last clip ends (0 for an empty lane).
    pub fn end(&self) -> f64 {
        self.placements
            .iter()
            .map(Placement::end)
            .fold(0.0, f64::max)
    }

    /// Placements overlapping `[from, to)`, and ones ending right on `from` (their
    /// last note-offs are due there).
    fn overlapping(&self, from: f64, to: f64) -> impl Iterator<Item = &Placement> {
        // Sorted by start: everything from here on starts too late.
        let stop = self.placements.partition_point(|p| p.start < to);
        self.placements[..stop]
            .iter()
            .filter(move |p| p.end() >= from)
    }

    /// Note events for one block of `frames` samples from song position `b0`, each
    /// sample `per_sample` beats long. Notes are cut off where their clip ends on the
    /// timeline; a note that started before the playhead arrived isn't played.
    /// Unsorted: call [`EventBuf::sort`] after.
    pub fn events(&self, b0: f64, per_sample: f64, frames: usize, out: &mut EventBuf) {
        let b1 = b0 + frames as f64 * per_sample;
        let offset = |t: f64| (((t - b0) / per_sample).round() as usize).min(frames - 1);
        for p in self.overlapping(b0, b1) {
            let Some(clip) = p.clip.as_midi() else {
                continue;
            };
            let len = clip.length;
            // Song position of the clip's start, for its first (maybe partial) repeat.
            let origin = p.start - p.offset;
            let first = (((b0 - origin) / len).floor() as i64 - 1).max(0);
            let last = ((b1.min(p.end()) - origin) / len).floor() as i64;
            for k in first..=last {
                let base = origin + k as f64 * len;
                for n in clip.notes() {
                    let on = base + n.start;
                    if on < p.start || on >= p.end() {
                        continue;
                    }
                    if on >= b0 && on < b1 {
                        let ev = NoteEvent::On {
                            note: n.note,
                            velocity: n.velocity,
                        };
                        out.push(offset(on), ev);
                    }
                    let off = (base + n.end()).min(p.end());
                    if off >= b0 && off < b1 {
                        out.push(offset(off), NoteEvent::Off { note: n.note });
                    }
                }
            }
        }
    }

    /// Add the lane's audio clips to one block of `out` from song position `b0`. Each placed clip fades in and out over a couple of
    /// milliseconds at its edges, so cuts don't click.
    pub fn render_audio(&self, b0: f64, per_sample: f64, sample_rate: f32, out: &mut [f32]) {
        let b1 = b0 + out.len() as f64 * per_sample;
        // Fade length in beats.
        let fade = FADE_SECONDS * sample_rate as f64 * per_sample;
        for p in self.overlapping(b0, b1) {
            let Some(clip) = p.clip.as_audio() else {
                continue;
            };
            // The samples of this block inside the placement.
            // (Less a hair, so rounding noise can't lose a sample.)
            let sample = |beat: f64| ((beat - b0) / per_sample - 1e-6).ceil().max(0.0) as usize;
            let (first, last) = (sample(p.start), sample(p.end()).min(out.len()));
            for (i, o) in out.iter_mut().enumerate().take(last).skip(first) {
                let beat = b0 + i as f64 * per_sample;
                let edge = ((beat - p.start).min(p.end() - beat) / fade).min(1.0) as f32;
                *o += clip.sample_at(p.clip_pos(beat)) * edge;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_clip::AudioClip;
    use crate::clip::{ClipNote, MidiClip};

    fn midi(length: f64, notes: &[(f64, f64, u8)]) -> Clip {
        let notes = notes
            .iter()
            .map(|&(start, length, note)| ClipNote {
                start,
                length,
                note,
                velocity: 1.0,
            })
            .collect();
        MidiClip::new("t", length, notes).into()
    }

    /// Events over `beats` from `start` in blocks of `block`, 1 beat = 100 samples.
    fn run(lane: &Lane, start: f64, beats: f64, block: usize) -> Vec<(usize, NoteEvent)> {
        let per = 0.01;
        let total = (beats / per).round() as usize;
        let mut out = EventBuf::new();
        let mut all = Vec::new();
        let mut pos = 0;
        while pos < total {
            let frames = block.min(total - pos);
            out.clear();
            lane.events(start + pos as f64 * per, per, frames, &mut out);
            out.sort();
            all.extend(out.as_slice().iter().map(|&(o, ev)| (pos + o, ev)));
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

    fn off(note: u8) -> NoteEvent {
        NoteEvent::Off { note }
    }

    #[test]
    fn placed_clips_play_where_they_are_and_loop_to_fill_their_length() {
        // A 1-beat clip (note 60 for half a beat) placed at beat 2, lasting 2.25 beats:
        // it plays at 2 and 3, then a quarter-beat repeat at 4 cut short at 4.25.
        let mut p = Placement::new(2.0, midi(1.0, &[(0.0, 0.5, 60)]));
        p.length = 2.25;
        let lane = Lane::new(vec![p]);
        for block in [1, 7, 64, 512] {
            let got = run(&lane, 0.0, 6.0, block);
            let want = [
                (200, on(60)),
                (250, off(60)),
                (300, on(60)),
                (350, off(60)),
                (400, on(60)),
                (425, off(60)),
            ];
            assert_eq!(got, want, "block {block}");
        }
    }

    #[test]
    fn offset_starts_part_way_into_the_clip() {
        // Notes at 0 and 1 of a 2-beat clip; placed at beat 4 starting 1 beat in:
        // note 62 at 4, then the loop comes round, note 60 at 5.
        let mut p = Placement::new(4.0, midi(2.0, &[(0.0, 0.5, 60), (1.0, 0.5, 62)]));
        p.offset = 1.0;
        p.length = 2.0;
        assert_eq!(p.clip_pos(4.5), 1.5);
        let lane = Lane::new(vec![p]);
        let got = run(&lane, 3.0, 4.0, 64);
        assert_eq!(
            got,
            [(100, on(62)), (150, off(62)), (200, on(60)), (250, off(60))]
        );
    }

    #[test]
    fn starting_in_the_middle_skips_notes_already_under_way() {
        let lane = Lane::new(vec![Placement::new(0.0, midi(4.0, &[(0.0, 3.0, 60)]))]);
        // Starting at beat 1: the note began at 0, so neither it nor its end plays...
        // (its note-off does come, which does nothing for a note that isn't held).
        let got = run(&lane, 1.0, 3.0, 64);
        assert_eq!(got, [(200, off(60))]);
    }

    #[test]
    fn back_to_back_clips_release_before_the_next_note() {
        let lane = Lane::new(vec![
            Placement::new(0.0, midi(1.0, &[(0.0, 1.0, 60)])),
            Placement::new(1.0, midi(1.0, &[(0.0, 1.0, 60)])),
        ]);
        let got = run(&lane, 0.0, 2.0, 64);
        assert_eq!(got, [(0, on(60)), (100, off(60)), (100, on(60))]);
        assert_eq!(lane.end(), 2.0);
    }

    #[test]
    fn audio_plays_inside_its_placement_with_faded_edges() {
        // 1 beat = 100 samples at 60 BPM and 100 Hz; a 2-beat clip of 1.0s, placed at
        // beat 1 for 1 beat. (The 2 ms fades are under a sample here.)
        let clip = AudioClip::from_samples("a", &[1.0; 200], 100.0, 60.0, 1);
        let mut p = Placement::new(1.0, clip.into());
        p.length = 1.0;
        let lane = Lane::new(vec![p]);
        let mut out = vec![0.0; 300];
        for (i, chunk) in out.chunks_mut(37).enumerate() {
            lane.render_audio(i as f64 * 0.37, 0.01, 100.0, chunk);
        }
        assert!(out[..101].iter().all(|&s| s == 0.0));
        assert!(out[101..200].iter().all(|&s| s == 1.0));
        assert!(out[200..].iter().all(|&s| s == 0.0));
    }
}
