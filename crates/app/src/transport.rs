//! The transport bar: play/stop, tempo (with tap tempo), beats per bar, metronome, and
//! where we are (bar.beat). Like the other panels, it keeps its own copy of the
//! settings and only talks to the audio thread through commands.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use eframe::egui;
use engine::transport::{DEFAULT_BPM, MAX_BPM, MIN_BPM};
use engine::{Command, HostShared, Quantize, RecordState};

/// Taps further apart than this start a new tap-tempo count.
const TAP_RESET: Duration = Duration::from_secs(2);
/// How many recent taps to average.
const TAP_KEEP: usize = 6;

/// Choices for when launched clips start.
const QUANTIZE: [(Quantize, &str); 5] = [
    (Quantize::None, "Now"),
    (Quantize::Beats(1), "1 beat"),
    (Quantize::Bars(1), "1 bar"),
    (Quantize::Bars(2), "2 bars"),
    (Quantize::Bars(4), "4 bars"),
];

/// Recording length choices (None = until Record is pressed again).
const REC_LENGTHS: [(Option<u32>, &str); 5] = [
    (None, "Free"),
    (Some(1), "1 bar"),
    (Some(2), "2 bars"),
    (Some(4), "4 bars"),
    (Some(8), "8 bars"),
];

const RECORDING: egui::Color32 = crate::theme::RECORD;

pub struct TransportPanel {
    bpm: f64,
    beats_per_bar: u32,
    metronome: bool,
    quantize: Quantize,
    /// Length for new recordings (None = free).
    pub rec_bars: Option<u32>,
    count_in: u32,
    taps: Vec<Instant>,
    /// Where Play starts (beats): the Arrangement View's start marker.
    pub start: f64,
}

impl TransportPanel {
    pub fn new() -> Self {
        Self {
            bpm: DEFAULT_BPM,
            beats_per_bar: 4,
            metronome: true,
            quantize: Quantize::Bars(1),
            rec_bars: None,
            count_in: 1,
            taps: Vec::new(),
            start: 0.0,
        }
    }

    /// Send all settings to the audio thread (e.g. after the output restarts with a
    /// fresh engine).
    pub fn apply(&self, shared: &HostShared) {
        shared.send(Command::SetTempo(self.bpm));
        shared.send(Command::SetBeatsPerBar(self.beats_per_bar));
        shared.send(Command::SetMetronome(self.metronome));
        shared.send(Command::SetLaunchQuantize(self.quantize));
        shared.send(Command::SetCountIn(self.count_in));
    }

    /// Put these settings into a project being saved.
    pub fn save_to(&self, p: &mut project::Project) {
        p.tempo = self.bpm;
        p.beats_per_bar = self.beats_per_bar;
        p.metronome = self.metronome;
        p.launch_quantize = self.quantize;
        p.count_in = self.count_in;
        p.record_bars = self.rec_bars;
    }

    /// Take the settings from a loaded project (send them with [`apply`](Self::apply)).
    pub fn load_from(&mut self, p: &project::Project) {
        self.bpm = p.tempo.clamp(20.0, 999.0);
        self.beats_per_bar = p.beats_per_bar.clamp(1, 16);
        self.metronome = p.metronome;
        self.quantize = p.launch_quantize;
        self.count_in = p.count_in.min(4);
        self.rec_bars = p.record_bars;
    }

    pub fn beats_per_bar(&self) -> u32 {
        self.beats_per_bar
    }

    pub fn bpm(&self) -> f64 {
        self.bpm
    }

    fn toggle_play(&self, shared: &HostShared) {
        if shared.playing.load(Ordering::Relaxed) {
            shared.send(Command::Stop);
        } else {
            shared.send(Command::PlayFrom(self.start));
        }
    }

    fn tap(&mut self, shared: &HostShared) {
        let now = Instant::now();
        if self.taps.last().is_some_and(|&last| now - last > TAP_RESET) {
            self.taps.clear();
        }
        self.taps.push(now);
        if self.taps.len() > TAP_KEEP {
            self.taps.remove(0);
        }
        if let (Some(first), Some(last)) = (self.taps.first(), self.taps.last())
            && self.taps.len() >= 2
        {
            let per_beat = (*last - *first).as_secs_f64() / (self.taps.len() - 1) as f64;
            self.bpm = (60.0 / per_beat).clamp(MIN_BPM, MAX_BPM).round();
            shared.send(Command::SetTempo(self.bpm));
        }
    }

    /// Draws the bar. Returns true if Record was pressed (the app decides which slot
    /// to record into).
    pub fn ui(&mut self, ui: &mut egui::Ui, shared: &HostShared) -> bool {
        // Space bar = play/stop, F9 = record (unless typing in a text box).
        let typing = ui.ctx().memory(|m| m.focused().is_some());
        if !typing && ui.input(|i| i.key_pressed(egui::Key::Space)) {
            self.toggle_play(shared);
        }
        let mut record = !typing && ui.input(|i| i.key_pressed(egui::Key::F9));

        let playing = shared.playing.load(Ordering::Relaxed);
        let beat = shared.beat.get();
        let rec_state = RecordState::unpack(shared.record_state.load(Ordering::Relaxed));
        let flash = (ui.input(|i| i.time) * 4.0) as i64 % 2 == 0;
        ui.horizontal(|ui| {
            let label = if playing { "■ Stop" } else { "▶ Play" };
            // Green while playing, like Live's play button.
            let play = crate::theme::lit_button(label, playing, crate::theme::PLAY);
            if ui
                .add(play.min_size(egui::vec2(70.0, 0.0)))
                .on_hover_text("Space bar")
                .clicked()
            {
                self.toggle_play(shared);
            }
            // Record: red while recording, flashing while counting in.
            let lit = rec_state.is_some_and(|r| r.started || flash);
            let rec = egui::Button::new(egui::RichText::new("● Rec").color(if lit {
                egui::Color32::WHITE
            } else {
                RECORDING
            }))
            .fill(if lit {
                RECORDING
            } else {
                ui.visuals().widgets.inactive.weak_bg_fill
            });
            if ui
                .add(rec)
                .on_hover_text(
                    "Record MIDI into the selected clip slot (F9). Into a clip that already \
                     has notes, it adds to them (overdub). Press again to finish.",
                )
                .clicked()
            {
                record = true;
            }
            let current = REC_LENGTHS
                .iter()
                .find(|(b, _)| *b == self.rec_bars)
                .map_or("?", |(_, name)| name);
            egui::ComboBox::from_id_salt("rec_length")
                .selected_text(current)
                .width(60.0)
                .show_ui(ui, |ui| {
                    for (bars, name) in REC_LENGTHS {
                        ui.selectable_value(&mut self.rec_bars, bars, name);
                    }
                })
                .response
                .on_hover_text("Length of new recordings (Free = until you press Rec again)");
            let before = self.count_in;
            egui::ComboBox::from_id_salt("count_in")
                .selected_text(match self.count_in {
                    0 => "No count-in".to_string(),
                    n => format!("Count-in {n}"),
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.count_in, 0, "No count-in");
                    ui.selectable_value(&mut self.count_in, 1, "Count-in 1 bar");
                    ui.selectable_value(&mut self.count_in, 2, "Count-in 2 bars");
                })
                .response
                .on_hover_text("Bars of metronome before recording starts from stopped");
            if self.count_in != before {
                shared.send(Command::SetCountIn(self.count_in));
            }

            ui.separator();
            let bpm = ui.add(
                egui::DragValue::new(&mut self.bpm)
                    .range(MIN_BPM..=MAX_BPM)
                    .speed(0.2)
                    .max_decimals(2)
                    .suffix(" BPM"),
            );
            if bpm.changed() {
                shared.send(Command::SetTempo(self.bpm));
            }
            if ui
                .button("Tap")
                .on_hover_text("Click in time to set the tempo")
                .clicked()
            {
                self.tap(shared);
            }

            ui.separator();
            let bpb = ui.add(
                egui::DragValue::new(&mut self.beats_per_bar)
                    .range(1..=16)
                    .suffix(" / bar"),
            );
            if bpb.changed() {
                shared.send(Command::SetBeatsPerBar(self.beats_per_bar));
            }
            if ui.toggle_value(&mut self.metronome, "Metronome").changed() {
                shared.send(Command::SetMetronome(self.metronome));
            }
            let current = QUANTIZE
                .iter()
                .find(|(q, _)| *q == self.quantize)
                .map_or("?", |(_, name)| name);
            egui::ComboBox::from_id_salt("quantize")
                .selected_text(format!("Launch: {current}"))
                .show_ui(ui, |ui| {
                    for (q, name) in QUANTIZE {
                        if ui.selectable_label(self.quantize == q, name).clicked() {
                            self.quantize = q;
                            shared.send(Command::SetLaunchQuantize(q));
                        }
                    }
                })
                .response
                .on_hover_text("When a launched clip or scene starts");

            ui.separator();
            // Bars and beats count from 1, like every DAW. Before bar 1 (negative
            // beats) we're counting in.
            let whole = beat.floor() as i64;
            let per_bar = self.beats_per_bar.max(1) as i64;
            let (bar, in_bar) = (whole.div_euclid(per_bar) + 1, whole.rem_euclid(per_bar));
            if playing && beat < 0.0 {
                ui.colored_label(RECORDING, format!("Count-in {}", in_bar + 1));
            } else {
                ui.monospace(format!("{bar:>3}.{}", in_bar + 1));
            }
            // One light per beat; the current one lit while playing (the first of the
            // bar in a different colour, like the metronome's accent).
            for i in 0..per_bar.min(16) {
                let lit = playing && i == in_bar;
                let colour = match (lit, i) {
                    (true, 0) => crate::theme::ACCENT,
                    (true, _) => crate::theme::PLAY,
                    _ => ui.visuals().widgets.inactive.bg_fill,
                };
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
                ui.painter().circle_filled(rect.center(), 5.0, colour);
            }
        });
        if playing || rec_state.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(16));
        }
        record
    }
}
