//! The Songwriter panel: pick a key, try chords from a palette of pads (press to hear
//! them on the selected track), build a progression or start from a preset, choose
//! a rhythm and voicing, then "Make clip" writes it into a slot of a track. A
//! bassline and a melody that follow the progression go to other tracks the same
//! way. The
//! theory and generators live in the `songwriter` crate.

use eframe::egui::{self, Color32, CornerRadius, Sense, Stroke, StrokeKind, vec2};
use engine::{Command, HostShared, MidiClip};
use songwriter::bass::{self, BASS_STYLES, BassSettings};
use songwriter::chords::{self, PRESETS, ProgChord, RHYTHMS, Rhythm, STYLES};
use songwriter::melody::{self, MELODY_STYLES, MelodySettings};
use songwriter::theory::{
    Chord, Function, Inversion, KEY_NAMES, Key, QUALITIES, SCALES, Voicing, voice,
};
use songwriter::{MAX_BEATS, MAX_CHORDS, Settings};

use crate::theme;

const PAD: egui::Vec2 = vec2(64.0, 44.0);
/// Pixels per beat in the progression strip.
const BEAT_PX: f32 = 20.0;
const AUDITION_VELOCITY: f32 = 0.7;

pub struct SongwriterPanel {
    key: Key,
    sevenths: bool,
    rhythm: Rhythm,
    voicing: Voicing,
    progression: Vec<ProgChord>,
    /// The progression chord being edited (pads replace it instead of adding).
    selected: Option<usize>,
    /// The preset the progression came from, while unchanged.
    preset: Option<&'static str>,
    /// Notes sounding for an audition, and which pad/chord they belong to.
    sounding: Vec<u8>,
    held: Option<Held>,
    bass: BassSettings,
    melody: MelodySettings,
    /// Which track (engine slot) each part's clip goes to; None = the selected one.
    chords_to: Option<usize>,
    bass_to: Option<usize>,
    melody_to: Option<usize>,
}

/// A track a part can be written to.
pub struct Target {
    pub slot: usize,
    pub label: String,
}

/// A clip made by the panel, for the track with engine slot `slot` (None = the
/// selected track).
pub struct Made {
    pub slot: Option<usize>,
    pub clip: MidiClip,
}

/// What is being auditioned (pressed).
#[derive(Clone, Copy, PartialEq)]
enum Held {
    Pad(Chord),
    Step(usize),
}

impl Default for SongwriterPanel {
    fn default() -> Self {
        let mut panel = Self {
            key: Key::new(0, PRESETS[0].scale),
            sevenths: false,
            rhythm: Rhythm::Quarters,
            voicing: Voicing::default(),
            progression: Vec::new(),
            selected: None,
            preset: None,
            sounding: Vec::new(),
            held: None,
            bass: BassSettings::default(),
            melody: MelodySettings::default(),
            chords_to: None,
            bass_to: None,
            melody_to: None,
        };
        panel.load(Settings::default(), &[]);
        panel
    }
}

impl SongwriterPanel {
    /// The settings to save in a set. `slots` are the set's tracks' engine slots in
    /// track order: part targets are saved as positions in that order.
    pub fn save(&self, slots: &[usize]) -> Settings {
        let position = |to: Option<usize>| to.and_then(|s| slots.iter().position(|&x| x == s));
        Settings {
            key: self.key,
            sevenths: self.sevenths,
            rhythm: self.rhythm,
            voicing: self.voicing,
            progression: self.progression.clone(),
            preset: self.preset.map(str::to_string),
            bass: self.bass,
            melody: self.melody,
            chords_to: position(self.chords_to),
            bass_to: position(self.bass_to),
            melody_to: position(self.melody_to),
        }
    }

    /// Take on settings from a set (`slots` as for `save`). Anything being
    /// auditioned is left to `audition` to release.
    pub fn load(&mut self, s: Settings, slots: &[usize]) {
        let s = s.tidied();
        let slot = |to: Option<usize>| to.and_then(|i| slots.get(i).copied());
        self.key = s.key;
        self.sevenths = s.sevenths;
        self.rhythm = s.rhythm;
        self.voicing = s.voicing;
        self.progression = s.progression;
        self.selected = None;
        self.preset = s
            .preset
            .and_then(|name| PRESETS.iter().find(|p| p.name == name))
            .map(|p| p.name);
        self.bass = s.bass;
        self.melody = s.melody;
        self.chords_to = slot(s.chords_to);
        self.bass_to = slot(s.bass_to);
        self.melody_to = slot(s.melody_to);
    }

    /// The panel. `tracks` are the tracks parts can go to; `selected` names the
    /// selected track (pads play on it). Returns a clip when a "Make" button is
    /// pressed.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        shared: &HostShared,
        tracks: &[Target],
        selected: &Target,
    ) -> Option<Made> {
        let mut made = None;
        let mut held = None;
        self.settings_row(ui);
        ui.add_space(6.0);
        self.palette(ui, &mut held);
        ui.add_space(6.0);
        self.progression_strip(ui, &mut held);
        self.selected_editor(ui);
        ui.add_space(6.0);
        let enabled = !self.progression.is_empty();
        ui.horizontal_wrapped(|ui| {
            ui.add_space(66.0);
            if ui
                .add_enabled(enabled, egui::Button::new("Make chords clip"))
                .on_hover_text(
                    "Write the progression, with this rhythm and voicing, into a clip slot \
                     (the selected scene's, if it's empty)",
                )
                .clicked()
            {
                made = Some(Made {
                    slot: self.chords_to,
                    clip: chords::make_clip(
                        self.key,
                        &self.progression,
                        &self.voicing,
                        self.rhythm,
                    ),
                });
            }
            target_picker(ui, "sw-chords-to", &mut self.chords_to, tracks);
            ui.weak(format!("Pads play on {}.", selected.label));
        });
        ui.add_space(8.0);
        if let Some(m) = self.bass_row(ui, tracks, enabled) {
            made = Some(m);
        }
        ui.add_space(4.0);
        if let Some(m) = self.melody_row(ui, tracks, enabled) {
            made = Some(m);
        }
        self.audition(held, selected.slot, shared);
        made
    }

    /// Bassline: style, movement, octave, take, and its Make button.
    fn bass_row(&mut self, ui: &mut egui::Ui, tracks: &[Target], enabled: bool) -> Option<Made> {
        let mut made = None;
        ui.horizontal_wrapped(|ui| {
            let b = &mut self.bass;
            ui.add_sized(
                vec2(62.0, 20.0),
                egui::Label::new(egui::RichText::new("Bass").weak()),
            );
            egui::ComboBox::from_id_salt("sw-bass-style")
                .selected_text(b.style.name())
                .show_ui(ui, |ui| {
                    for st in BASS_STYLES {
                        ui.selectable_value(&mut b.style, st, st.name())
                            .on_hover_text(st.description());
                    }
                });
            ui.label("Movement:");
            ui.add(
                egui::Slider::new(&mut b.movement, 0.0..=1.0)
                    .show_value(false)
                    .custom_formatter(|v, _| format!("{:.0}%", v * 100.0)),
            )
            .on_hover_text(
                "Left: chord notes only. Right: passing notes, octave jumps and notes \
                 that lead into the next chord",
            );
            let octave = b.low as i32 / 12 - 1;
            if ui.small_button("−").on_hover_text("Octave down").clicked() {
                b.low = b.low.saturating_sub(12).max(16);
            }
            ui.label(format!("from E{octave}"));
            if ui.small_button("+").on_hover_text("Octave up").clicked() {
                b.low = (b.low + 12).min(52);
            }
            ui.label("Take:");
            if ui.small_button("◀").clicked() {
                b.take = b.take.saturating_sub(1);
            }
            ui.label(format!("{}", b.take + 1));
            if ui
                .small_button("▶")
                .on_hover_text("Another take: different choices with the same settings")
                .clicked()
            {
                b.take += 1;
            }
            if ui
                .add_enabled(enabled, egui::Button::new("Make bass clip"))
                .on_hover_text("Write a bassline that follows the progression into a clip slot")
                .clicked()
            {
                made = Some(Made {
                    slot: self.bass_to,
                    clip: bass::make_clip(self.key, &self.progression, &self.bass),
                });
            }
            target_picker(ui, "sw-bass-to", &mut self.bass_to, tracks);
        });
        made
    }

    /// Melody: style, notes (density), leaps, octave, take, and its Make button.
    fn melody_row(&mut self, ui: &mut egui::Ui, tracks: &[Target], enabled: bool) -> Option<Made> {
        let mut made = None;
        ui.horizontal_wrapped(|ui| {
            let m = &mut self.melody;
            ui.add_sized(
                vec2(62.0, 20.0),
                egui::Label::new(egui::RichText::new("Melody").weak()),
            );
            egui::ComboBox::from_id_salt("sw-melody-style")
                .selected_text(m.style.name())
                .show_ui(ui, |ui| {
                    for st in MELODY_STYLES {
                        ui.selectable_value(&mut m.style, st, st.name())
                            .on_hover_text(st.description());
                    }
                });
            ui.label("Notes:");
            ui.add(
                egui::Slider::new(&mut m.density, 0.0..=1.0)
                    .show_value(false)
                    .custom_formatter(|v, _| format!("{:.0}%", v * 100.0)),
            )
            .on_hover_text("Left: few, long notes. Right: busy");
            ui.label("Leaps:");
            ui.add(
                egui::Slider::new(&mut m.leaps, 0.0..=1.0)
                    .show_value(false)
                    .custom_formatter(|v, _| format!("{:.0}%", v * 100.0)),
            )
            .on_hover_text("Left: smooth steps. Right: wide jumps (4ths, 5ths, octaves)");
            if ui.small_button("−").on_hover_text("Octave down").clicked() {
                m.center = m.center.saturating_sub(12).max(48);
            }
            ui.label(format!("around C{}", m.center as i32 / 12 - 1));
            if ui.small_button("+").on_hover_text("Octave up").clicked() {
                m.center = (m.center + 12).min(96);
            }
            ui.label("Take:");
            if ui.small_button("◀").clicked() {
                m.take = m.take.saturating_sub(1);
            }
            ui.label(format!("{}", m.take + 1));
            if ui
                .small_button("▶")
                .on_hover_text("Another take: a different tune with the same settings")
                .clicked()
            {
                m.take += 1;
            }
            if ui
                .add_enabled(enabled, egui::Button::new("Make melody clip"))
                .on_hover_text(
                    "Write a melody over the progression into a clip slot: chord notes \
                     on the strong beats, phrases that repeat and answer",
                )
                .clicked()
            {
                made = Some(Made {
                    slot: self.melody_to,
                    clip: melody::make_clip(self.key, &self.progression, &self.melody),
                });
            }
            target_picker(ui, "sw-melody-to", &mut self.melody_to, tracks);
        });
        made
    }

    fn settings_row(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Key:");
            egui::ComboBox::from_id_salt("sw-key")
                .selected_text(self.key.note_name(self.key.tonic))
                .width(52.0)
                .show_ui(ui, |ui| {
                    for (pc, name) in KEY_NAMES.iter().enumerate() {
                        if ui
                            .selectable_label(self.key.tonic == pc as u8, *name)
                            .clicked()
                        {
                            self.key.tonic = pc as u8;
                        }
                    }
                });
            egui::ComboBox::from_id_salt("sw-scale")
                .selected_text(self.key.scale.name())
                .show_ui(ui, |ui| {
                    for s in SCALES {
                        if ui
                            .selectable_label(self.key.scale == s, s.name())
                            .on_hover_text(s.description())
                            .clicked()
                        {
                            self.key.scale = s;
                        }
                    }
                });
            ui.separator();
            ui.label("Progression:");
            egui::ComboBox::from_id_salt("sw-preset")
                .selected_text(self.preset.unwrap_or("(your own)"))
                .width(190.0)
                .show_ui(ui, |ui| {
                    for style in STYLES {
                        ui.strong(style.name());
                        for p in PRESETS.iter().filter(|p| p.style == style) {
                            if ui
                                .selectable_label(self.preset == Some(p.name), p.name)
                                .on_hover_text(format!("{} ({})", p.description, p.scale.name()))
                                .clicked()
                            {
                                self.load_preset(p);
                            }
                        }
                    }
                });
            ui.separator();
            ui.label("Rhythm:");
            egui::ComboBox::from_id_salt("sw-rhythm")
                .selected_text(self.rhythm.name())
                .show_ui(ui, |ui| {
                    for r in RHYTHMS {
                        ui.selectable_value(&mut self.rhythm, r, r.name());
                    }
                });
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Voicing:");
            let octave = self.voicing.center as i32 / 12 - 1;
            if ui.small_button("−").on_hover_text("Octave down").clicked() {
                self.voicing.center = self.voicing.center.saturating_sub(12).max(36);
            }
            ui.label(format!("around C{octave}"));
            if ui.small_button("+").on_hover_text("Octave up").clicked() {
                self.voicing.center = (self.voicing.center + 12).min(84);
            }
            egui::ComboBox::from_id_salt("sw-inversion")
                .selected_text(match self.voicing.inversion {
                    Inversion::Auto => "Smooth",
                    Inversion::Root => "Root position",
                    Inversion::First => "1st inversion",
                    Inversion::Second => "2nd inversion",
                })
                .show_ui(ui, |ui| {
                    for (inv, label, hint) in [
                        (
                            Inversion::Auto,
                            "Smooth",
                            "Each chord moves as little as possible from the last (voice leading)",
                        ),
                        (
                            Inversion::Root,
                            "Root position",
                            "The chord's name note lowest",
                        ),
                        (Inversion::First, "1st inversion", "The third lowest"),
                        (Inversion::Second, "2nd inversion", "The fifth lowest"),
                    ] {
                        ui.selectable_value(&mut self.voicing.inversion, inv, label)
                            .on_hover_text(hint);
                    }
                });
            let size = vec2(58.0, 20.0);
            theme::toggle(ui, &mut self.voicing.open, "Open", theme::ACCENT, size)
                .on_hover_text("Spread the notes wider (bigger, less muddy)");
            theme::toggle(ui, &mut self.voicing.bass, "+ Bass", theme::ACCENT, size)
                .on_hover_text("Add the root an octave or so below (a left hand)");
            theme::toggle(ui, &mut self.sevenths, "7ths", theme::ACCENT, size)
                .on_hover_text("Show the palette's chords as sevenths");
        });
    }

    fn load_preset(&mut self, p: &'static chords::Preset) {
        self.key.scale = p.scale;
        self.progression = p.progression();
        self.preset = Some(p.name);
        self.selected = None;
    }

    /// The chords in the key, then the borrowed ones.
    fn palette(&mut self, ui: &mut egui::Ui, held: &mut Option<Held>) {
        let key = self.key;
        let rows = [
            ("In key", key.diatonic(self.sevenths).to_vec()),
            ("Borrowed", key.borrowed()),
        ];
        for (label, row) in rows {
            ui.horizontal_wrapped(|ui| {
                ui.add_sized(
                    vec2(62.0, PAD.y),
                    egui::Label::new(egui::RichText::new(label).weak()),
                );
                for chord in row {
                    let resp = chord_pad(ui, key, chord, PAD, false);
                    let resp = resp.on_hover_text(format!(
                        "{} · press to hear, click to {}",
                        chord.quality.description(),
                        if self.selected.is_some() {
                            "replace the selected chord"
                        } else {
                            "add it to the progression"
                        }
                    ));
                    if resp.is_pointer_button_down_on() {
                        *held = Some(Held::Pad(chord));
                    }
                    if resp.clicked() {
                        self.put(chord);
                    }
                }
            });
        }
    }

    /// Add a chord (or replace the selected one).
    fn put(&mut self, chord: Chord) {
        match self.selected {
            Some(i) if i < self.progression.len() => {
                self.progression[i].chord = chord;
                self.selected = None;
            }
            _ if self.progression.len() < MAX_CHORDS => {
                let beats = self.progression.last().map_or(4.0, |c| c.beats);
                self.progression.push(ProgChord { chord, beats });
            }
            _ => return,
        }
        self.preset = None;
    }

    fn progression_strip(&mut self, ui: &mut egui::Ui, held: &mut Option<Held>) {
        ui.horizontal_wrapped(|ui| {
            ui.add_sized(
                vec2(62.0, PAD.y),
                egui::Label::new(egui::RichText::new("Progression").weak()),
            );
            if self.progression.is_empty() {
                ui.weak("Click pads to add chords, or pick a progression.");
            }
            let mut clicked = None;
            for (i, p) in self.progression.iter().enumerate() {
                let size = vec2((p.beats as f32 * BEAT_PX).max(40.0), PAD.y);
                let selected = self.selected == Some(i);
                let resp = chord_pad(ui, self.key, p.chord, size, selected)
                    .on_hover_text(format!("{} beats · click to edit", p.beats));
                if resp.is_pointer_button_down_on() {
                    *held = Some(Held::Step(i));
                }
                if resp.clicked() {
                    clicked = Some(i);
                }
            }
            if let Some(i) = clicked {
                self.selected = if self.selected == Some(i) {
                    None
                } else {
                    Some(i)
                };
            }
            let beats: f64 = self.progression.iter().map(|p| p.beats).sum();
            if !self.progression.is_empty() {
                ui.weak(format!("{:.1} bars", beats / 4.0));
                if ui.small_button("Clear").clicked() {
                    self.progression.clear();
                    self.selected = None;
                    self.preset = None;
                }
            }
        });
    }

    /// Length, type, move and delete for the selected progression chord.
    fn selected_editor(&mut self, ui: &mut egui::Ui) {
        let Some(i) = self.selected.filter(|&i| i < self.progression.len()) else {
            self.selected = None;
            return;
        };
        let key = self.key;
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            ui.add_space(66.0);
            let p = &mut self.progression[i];
            ui.strong(key.chord_name(p.chord));
            ui.label("Beats:");
            if ui.small_button("−").clicked() && p.beats > 1.0 {
                p.beats -= 1.0;
                changed = true;
            }
            ui.label(format!("{}", p.beats));
            if ui.small_button("+").clicked() && p.beats < MAX_BEATS {
                p.beats += 1.0;
                changed = true;
            }
            ui.label("Type:");
            egui::ComboBox::from_id_salt("sw-quality")
                .selected_text(key.chord_name(p.chord))
                .show_ui(ui, |ui| {
                    for q in QUALITIES {
                        let c = Chord::new(p.chord.root, q);
                        if ui
                            .selectable_label(p.chord.quality == q, key.chord_name(c))
                            .on_hover_text(q.description())
                            .clicked()
                        {
                            p.chord.quality = q;
                            changed = true;
                        }
                    }
                });
            if ui.small_button("◀").on_hover_text("Move earlier").clicked() && i > 0 {
                self.progression.swap(i, i - 1);
                self.selected = Some(i - 1);
                changed = true;
            }
            if ui.small_button("▶").on_hover_text("Move later").clicked()
                && i + 1 < self.progression.len()
            {
                self.progression.swap(i, i + 1);
                self.selected = Some(i + 1);
                changed = true;
            }
            if ui.small_button("✕").on_hover_text("Remove").clicked() {
                self.progression.remove(i);
                self.selected = None;
                changed = true;
            }
            ui.weak("Click a pad to replace it");
        });
        if changed {
            self.preset = None;
        }
    }

    /// Start or stop sounding a held pad's chord on the selected track.
    fn audition(&mut self, held: Option<Held>, track: usize, shared: &HostShared) {
        if held == self.held {
            return;
        }
        for &note in &self.sounding {
            shared.send(Command::NoteOff { note });
        }
        self.sounding.clear();
        self.held = held;
        let notes = match held {
            None => return,
            Some(Held::Pad(chord)) => {
                // As it would sound next: led from the progression's last chord.
                let all = chords::voiced(self.key, &self.progression, &self.voicing);
                let prev = all.last().map(|n| {
                    if self.voicing.bass && n.len() > 1 {
                        n[1..].to_vec()
                    } else {
                        n.clone()
                    }
                });
                voice(self.key, chord, prev.as_deref(), &self.voicing)
            }
            Some(Held::Step(i)) => chords::voiced(self.key, &self.progression, &self.voicing)
                .get(i)
                .cloned()
                .unwrap_or_default(),
        };
        for &note in &notes {
            shared.send(Command::NoteOnTrack {
                track,
                note,
                velocity: AUDITION_VELOCITY,
            });
        }
        self.sounding = notes;
    }

    /// Release anything still sounding (e.g. when the panel is hidden).
    pub fn release(&mut self, shared: &HostShared) {
        // (No notes start, so the track doesn't matter.)
        self.audition(None, 0, shared);
    }
}

/// "to: [track]" for a part's Make button. None = whichever track is selected.
fn target_picker(ui: &mut egui::Ui, id: &str, to: &mut Option<usize>, tracks: &[Target]) {
    // A chosen track that has been removed falls back to the selected one.
    if to.is_some_and(|s| tracks.iter().all(|t| t.slot != s)) {
        *to = None;
    }
    ui.label("to");
    let shown = match to {
        None => "Selected track".to_string(),
        Some(s) => tracks
            .iter()
            .find(|t| t.slot == *s)
            .map_or_else(String::new, |t| t.label.clone()),
    };
    egui::ComboBox::from_id_salt(id)
        .selected_text(shown)
        .show_ui(ui, |ui| {
            ui.selectable_value(to, None, "Selected track");
            for t in tracks {
                ui.selectable_value(to, Some(t.slot), &t.label);
            }
        });
}

/// A chord pad: Roman numeral above, chord name below, coloured by function.
fn chord_pad(
    ui: &mut egui::Ui,
    key: Key,
    chord: Chord,
    size: egui::Vec2,
    selected: bool,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let mut fill = chord_fill(key, chord);
        if resp.is_pointer_button_down_on() {
            fill = fill.gamma_multiply(1.4);
        } else if resp.hovered() {
            fill = fill.gamma_multiply(1.15);
        }
        p.rect_filled(rect, CornerRadius::same(4), fill);
        let stroke = if selected {
            Stroke::new(2.0, theme::ACCENT)
        } else {
            Stroke::new(1.0, Color32::from_black_alpha(160))
        };
        p.rect_stroke(rect, CornerRadius::same(4), stroke, StrokeKind::Inside);
        let text = chord_text();
        p.text(
            rect.center_top() + vec2(0.0, 5.0),
            egui::Align2::CENTER_TOP,
            key.numeral(chord),
            egui::FontId::proportional(11.0),
            text.gamma_multiply(0.75),
        );
        p.text(
            rect.center_bottom() - vec2(0.0, 5.0),
            egui::Align2::CENTER_BOTTOM,
            key.chord_name(chord),
            egui::FontId::proportional(15.0),
            text,
        );
    }
    resp
}

/// Pad colours by the chord's job: home (blue), moving away (green), pulling back
/// (orange), borrowed from outside the key (purple). Muted, for dark text-free
/// reading on the dark theme.
fn chord_fill(key: Key, chord: Chord) -> Color32 {
    match key.function(chord) {
        Function::Tonic => Color32::from_rgb(52, 84, 120),
        Function::Subdominant => Color32::from_rgb(56, 100, 66),
        Function::Dominant => Color32::from_rgb(130, 82, 40),
        Function::Borrowed => Color32::from_rgb(96, 64, 120),
    }
}

fn chord_text() -> Color32 {
    Color32::from_gray(235)
}
