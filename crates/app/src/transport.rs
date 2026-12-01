//! The transport bar: play/stop, tempo (with tap tempo), beats per bar, metronome, and
//! where we are (bar.beat). Like the other panels, it keeps its own copy of the
//! settings and only talks to the audio thread through commands.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use eframe::egui;
use engine::transport::{DEFAULT_BPM, MAX_BPM, MIN_BPM};
use engine::{Command, HostShared, Quantize};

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

pub struct TransportPanel {
    bpm: f64,
    beats_per_bar: u32,
    metronome: bool,
    quantize: Quantize,
    taps: Vec<Instant>,
}

impl TransportPanel {
    pub fn new() -> Self {
        Self {
            bpm: DEFAULT_BPM,
            beats_per_bar: 4,
            metronome: true,
            quantize: Quantize::Bars(1),
            taps: Vec::new(),
        }
    }

    /// Send all settings to the audio thread (e.g. after the output restarts with a
    /// fresh engine).
    pub fn apply(&self, shared: &HostShared) {
        shared.send(Command::SetTempo(self.bpm));
        shared.send(Command::SetBeatsPerBar(self.beats_per_bar));
        shared.send(Command::SetMetronome(self.metronome));
        shared.send(Command::SetLaunchQuantize(self.quantize));
    }

    pub fn beats_per_bar(&self) -> u32 {
        self.beats_per_bar
    }

    fn toggle_play(shared: &HostShared) {
        if shared.playing.load(Ordering::Relaxed) {
            shared.send(Command::Stop);
        } else {
            shared.send(Command::Play);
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

    pub fn ui(&mut self, ui: &mut egui::Ui, shared: &HostShared) {
        // Space bar = play/stop (unless typing in a text box).
        let typing = ui.ctx().memory(|m| m.focused().is_some());
        if !typing && ui.input(|i| i.key_pressed(egui::Key::Space)) {
            Self::toggle_play(shared);
        }

        let playing = shared.playing.load(Ordering::Relaxed);
        let beat = shared.beat.get();
        ui.horizontal(|ui| {
            let label = if playing { "■ Stop" } else { "▶ Play" };
            if ui
                .add(egui::Button::new(label).min_size(egui::vec2(70.0, 0.0)))
                .on_hover_text("Space bar")
                .clicked()
            {
                Self::toggle_play(shared);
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
            // Bars and beats count from 1, like every DAW.
            let whole = beat.floor() as u64;
            let per_bar = self.beats_per_bar.max(1) as u64;
            let (bar, in_bar) = (whole / per_bar + 1, whole % per_bar);
            ui.monospace(format!("{bar:>3}.{}", in_bar + 1));
            // One light per beat; the current one lit while playing (the first of the
            // bar in a different colour, like the metronome's accent).
            for i in 0..per_bar.min(16) {
                let lit = playing && i == in_bar;
                let colour = match (lit, i) {
                    (true, 0) => egui::Color32::from_rgb(255, 170, 40),
                    (true, _) => egui::Color32::from_rgb(120, 200, 120),
                    _ => ui.visuals().widgets.inactive.bg_fill,
                };
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
                ui.painter().circle_filled(rect.center(), 5.0, colour);
            }
        });
        if playing {
            ui.ctx().request_repaint_after(Duration::from_millis(16));
        }
    }
}
