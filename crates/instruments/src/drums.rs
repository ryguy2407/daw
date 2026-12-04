//! Drums: a modelled acoustic drum kit on the General MIDI drum notes
//! (36 kick, 38 snare, 42 closed hi-hat...), so any MIDI clip or keyboard plays it.
//!
//! Every drum is synthesised, no samples:
//! * **Heads** (kick, snare, toms, side stick, ride bell) are *modal*: a stick or
//!   beater push ([`Mallet`]) sets off a handful of [`Resonator`]s, one per way the
//!   head vibrates. A round drum head's modes aren't a harmonic series (1, 1.59,
//!   2.14, 2.30...), which is why drums sound like drums and not notes. Harder hits
//!   have a shorter contact, which rings the higher modes more: brighter. Hard hits
//!   also stretch the head, so the pitch starts a little high and settles.
//! * **Snare wires**: noise, shaped by filters, following the head.
//! * **Hi-hat and cymbals**: noise (the "wash") plus a cluster of metallic,
//!   unrelated-frequency resonators. Cymbals start bright and get darker as they ring.
//!   The closed and pedal hi-hat choke (cut off) a ringing open hi-hat, like a foot
//!   closing the hats.
//! * **Variation**: no two hits are identical (tiny random changes in level, contact
//!   and pitch), so repeated notes don't sound like a machine gun.

use dsp::{DcBlocker, Decay, Mallet, Noise, Resonator, Svf, SvfCoeffs};
use engine::{Curve, Instrument, ParamDef, Preset, Unit};

use crate::InstrumentInfo;
use crate::common::{db_to_gain, p};

pub const INFO: InstrumentInfo = InstrumentInfo {
    id: "drums",
    name: "Drums",
    description: "Modelled acoustic drum kit on the General MIDI drum notes",
    create: |sr| Box::new(Drums::new(sr)),
    presets: PRESETS,
    uses_input: false,
    drums: true,
};

const KICK_TUNE: usize = 0;
const KICK_DECAY: usize = 1;
const KICK_CLICK: usize = 2;
const KICK_LEVEL: usize = 3;
const SNARE_TUNE: usize = 4;
const SNARE_DECAY: usize = 5;
const SNARE_WIRES: usize = 6;
const SNARE_LEVEL: usize = 7;
const TOM_TUNE: usize = 8;
const TOM_DECAY: usize = 9;
const TOM_LEVEL: usize = 10;
const HAT_TONE: usize = 11;
const HAT_OPEN: usize = 12;
const HAT_LEVEL: usize = 13;
const CRASH_DECAY: usize = 14;
const RIDE_DECAY: usize = 15;
const CYMBAL_TONE: usize = 16;
const CYMBAL_LEVEL: usize = 17;
const DYNAMICS: usize = 18;
const VARIATION: usize = 19;
const VOLUME: usize = 20;

static PARAMS: &[ParamDef] = &[
    p(
        "kick_tune",
        "Kick Tune",
        35.0,
        90.0,
        52.0,
        Unit::Hz,
        Curve::Log,
    ),
    p(
        "kick_decay",
        "Kick Decay",
        100.0,
        1500.0,
        380.0,
        Unit::Ms,
        Curve::Log,
    ),
    // Felt beater (0) to hard plastic beater with a click (1).
    p(
        "kick_click",
        "Kick Click",
        0.0,
        1.0,
        0.5,
        Unit::Percent,
        Curve::Linear,
    ),
    p(
        "kick_level",
        "Kick",
        -60.0,
        6.0,
        0.0,
        Unit::Db,
        Curve::Linear,
    ),
    p(
        "snare_tune",
        "Snare Tune",
        130.0,
        300.0,
        190.0,
        Unit::Hz,
        Curve::Log,
    ),
    p(
        "snare_decay",
        "Snare Decay",
        60.0,
        600.0,
        230.0,
        Unit::Ms,
        Curve::Log,
    ),
    p(
        "snare_wires",
        "Snare Wires",
        0.0,
        1.0,
        0.6,
        Unit::Percent,
        Curve::Linear,
    ),
    p(
        "snare_level",
        "Snare",
        -60.0,
        6.0,
        0.0,
        Unit::Db,
        Curve::Linear,
    ),
    // The middle tom's pitch; the floor tom is lower, the high tom higher.
    p(
        "tom_tune",
        "Tom Tune",
        70.0,
        200.0,
        117.0,
        Unit::Hz,
        Curve::Log,
    ),
    p(
        "tom_decay",
        "Tom Decay",
        150.0,
        2500.0,
        700.0,
        Unit::Ms,
        Curve::Log,
    ),
    p(
        "tom_level",
        "Toms",
        -60.0,
        6.0,
        0.0,
        Unit::Db,
        Curve::Linear,
    ),
    p(
        "hat_tone",
        "Hat Tone",
        0.0,
        1.0,
        0.5,
        Unit::Percent,
        Curve::Linear,
    ),
    p(
        "hat_open",
        "Open Hat",
        150.0,
        2500.0,
        800.0,
        Unit::Ms,
        Curve::Log,
    ),
    p(
        "hat_level",
        "Hi-hat",
        -60.0,
        6.0,
        0.0,
        Unit::Db,
        Curve::Linear,
    ),
    p(
        "crash_decay",
        "Crash Decay",
        500.0,
        6000.0,
        2400.0,
        Unit::Ms,
        Curve::Log,
    ),
    p(
        "ride_decay",
        "Ride Decay",
        500.0,
        6000.0,
        2600.0,
        Unit::Ms,
        Curve::Log,
    ),
    p(
        "cymbal_tone",
        "Cymbal Tone",
        0.0,
        1.0,
        0.5,
        Unit::Percent,
        Curve::Linear,
    ),
    p(
        "cymbal_level",
        "Cymbals",
        -60.0,
        6.0,
        0.0,
        Unit::Db,
        Curve::Linear,
    ),
    // How much softer soft hits are (0 = every hit the same level).
    p(
        "dynamics",
        "Dynamics",
        0.0,
        1.0,
        0.8,
        Unit::Percent,
        Curve::Linear,
    ),
    p(
        "variation",
        "Variation",
        0.0,
        1.0,
        0.35,
        Unit::Percent,
        Curve::Linear,
    ),
    p("volume", "Volume", -60.0, 6.0, 0.0, Unit::Db, Curve::Linear),
];

const PRESETS: &[Preset] = &[
    Preset {
        name: "Studio Rock",
        values: &[],
    },
    // Lower, longer, bigger: a kit in a large live room.
    Preset {
        name: "Big Room",
        values: &[
            ("kick_tune", 46.0),
            ("kick_decay", 650.0),
            ("kick_click", 0.3),
            ("snare_tune", 165.0),
            ("snare_decay", 380.0),
            ("snare_wires", 0.7),
            ("tom_tune", 100.0),
            ("tom_decay", 1300.0),
            ("hat_tone", 0.4),
            ("hat_open", 1100.0),
            ("crash_decay", 3500.0),
            ("ride_decay", 3500.0),
            ("cymbal_tone", 0.4),
        ],
    },
    // Short and punchy, damped heads.
    Preset {
        name: "Tight & Dry",
        values: &[
            ("kick_tune", 60.0),
            ("kick_decay", 220.0),
            ("kick_click", 0.8),
            ("snare_tune", 230.0),
            ("snare_decay", 140.0),
            ("snare_wires", 0.45),
            ("tom_tune", 140.0),
            ("tom_decay", 400.0),
            ("hat_tone", 0.65),
            ("hat_open", 450.0),
            ("crash_decay", 1500.0),
            ("ride_decay", 1800.0),
            ("cymbal_tone", 0.65),
        ],
    },
    // Higher-tuned, darker cymbals, more dynamic and looser.
    Preset {
        name: "Vintage 60s",
        values: &[
            ("kick_tune", 58.0),
            ("kick_decay", 300.0),
            ("kick_click", 0.2),
            ("snare_tune", 210.0),
            ("snare_decay", 260.0),
            ("snare_wires", 0.8),
            ("tom_tune", 150.0),
            ("tom_decay", 600.0),
            ("hat_tone", 0.3),
            ("hat_open", 900.0),
            ("crash_decay", 2800.0),
            ("cymbal_tone", 0.3),
            ("dynamics", 0.9),
            ("variation", 0.5),
        ],
    },
    // Small, high-tuned kick and toms, loose snare, long ride.
    Preset {
        name: "Jazz",
        values: &[
            ("kick_tune", 68.0),
            ("kick_decay", 600.0),
            ("kick_click", 0.15),
            ("snare_tune", 240.0),
            ("snare_decay", 300.0),
            ("snare_wires", 0.35),
            ("tom_tune", 170.0),
            ("tom_decay", 1000.0),
            ("hat_tone", 0.45),
            ("ride_decay", 4000.0),
            ("cymbal_tone", 0.55),
            ("crash_decay", 3000.0),
        ],
    },
];

/// Overall level, so a full beat peaks a few dB below full scale.
const OUT_GAIN: f32 = 0.22;
/// How loud each drum is against the others at full velocity, like a balanced kit:
/// kick and snare lead, toms a bit below, hats and ride well below.
const KICK_GAIN: f32 = 1.4;
const SNARE_GAIN: f32 = 1.0;
const TOM_GAIN: f32 = 0.8;
const CLOSED_GAIN: f32 = 0.45;
const PEDAL_GAIN: f32 = 0.35;
const OPEN_GAIN: f32 = 0.25;
const CRASH_GAIN: f32 = 0.5;
const RIDE_GAIN: f32 = 0.3;
const BELL_GAIN: f32 = 0.25;
/// A piece quieter than this (and not being struck) has finished.
const SILENT: f32 = 1e-5;
/// Pitch bends are re-applied to the resonators every this many samples.
const RETUNE_EVERY: u32 = 16;

/// The modes of a round drum head, as multiples of the lowest.
const HEAD_RATIOS: [f32; 8] = [1.0, 1.59, 2.14, 2.30, 2.65, 2.92, 3.16, 3.50];

const MAX_MODES: usize = 8;

/// A struck, ringing object made of a few modes: a drum head, a wood block, a bell.
#[derive(Default)]
struct Modal {
    modes: [Resonator; MAX_MODES],
    count: usize,
    ratios: [f32; MAX_MODES],
    gains: [f32; MAX_MODES],
    /// Each mode's ringing time as a share of the whole drum's.
    decays: [f32; MAX_MODES],
    mallet: Mallet,
    freq: f32,
    t60: f32,
    /// How far above its pitch the head is (0.05 = 5 %), falling back to 0.
    bend: f32,
    bend_coef: f32,
    since_retune: u32,
    active: bool,
}

impl Modal {
    fn new(ratios: &[f32], gains: &[f32], decays: &[f32]) -> Self {
        let mut m = Self {
            count: ratios.len().min(MAX_MODES),
            ..Default::default()
        };
        let n = m.count;
        m.ratios[..n].copy_from_slice(&ratios[..n]);
        m.gains[..n].copy_from_slice(&gains[..n]);
        m.decays[..n].copy_from_slice(&decays[..n]);
        m
    }

    fn retune(&mut self, sr: f32) {
        let f = self.freq * (1.0 + self.bend);
        for k in 0..self.count {
            self.modes[k].set(f * self.ratios[k], self.t60 * self.decays[k], sr);
        }
    }

    /// Strike with `level` push for `contact_ms`, the head pitched `freq` and ringing
    /// for `t60` ms, starting `bend` (e.g. 0.05 = 5 %) sharp and settling in `bend_ms`.
    #[allow(clippy::too_many_arguments)]
    fn strike(
        &mut self,
        level: f32,
        contact_ms: f32,
        freq: f32,
        t60: f32,
        bend: f32,
        bend_ms: f32,
        sr: f32,
    ) {
        self.freq = freq;
        self.t60 = t60;
        self.bend = self.bend.max(bend);
        self.bend_coef = (-1.0 / (bend_ms.max(0.1) * 0.001 * sr)).exp();
        self.retune(sr);
        self.since_retune = 0;
        self.mallet.strike(level, contact_ms, sr);
        self.active = true;
    }

    #[inline]
    fn tick(&mut self, sr: f32) -> f32 {
        if self.bend > 1e-4 {
            self.bend *= self.bend_coef;
            self.since_retune += 1;
            if self.since_retune >= RETUNE_EVERY {
                self.since_retune = 0;
                self.retune(sr);
            }
        }
        let push = self.mallet.tick();
        let mut out = 0.0;
        for k in 0..self.count {
            out += self.modes[k].tick(push * self.gains[k]);
        }
        out
    }

    fn level(&self) -> f32 {
        self.modes[..self.count]
            .iter()
            .map(Resonator::amplitude)
            .fold(0.0, f32::max)
    }

    fn update_active(&mut self) {
        if self.active && !self.mallet.is_active() && self.level() < SILENT {
            self.reset();
        }
    }

    fn reset(&mut self) {
        for m in &mut self.modes {
            m.reset();
        }
        self.mallet.reset();
        self.bend = 0.0;
        self.active = false;
    }
}

/// How hard a resonator rings when driven by steady noise grows as its decay gets
/// longer; this scales the drive so it's about the same whatever the decay.
fn noise_drive(t60_ms: f32, sr: f32) -> f32 {
    let samples = (t60_ms * 0.001 * sr).max(1.0);
    let r = 0.001f32.powf(1.0 / samples);
    (1.0 - r * r).sqrt()
}

/// Kick drum: a big, low head (pitch drops fast after the hit) and the beater's click.
struct Kick {
    head: Modal,
    click: Decay,
    click_filter: Svf,
    click_coeffs: SvfCoeffs,
    noise: Noise,
}

impl Kick {
    fn new() -> Self {
        Self {
            head: Modal::new(
                &[1.0, 1.59, 2.14, 2.65],
                &[1.0, 0.3, 0.15, 0.08],
                &[1.0, 0.5, 0.35, 0.25],
            ),
            click: Decay::new(),
            click_filter: Svf::new(),
            click_coeffs: SvfCoeffs::default(),
            noise: Noise::new(11),
        }
    }

    fn tick(&mut self, sr: f32) -> f32 {
        let click = self.click.tick();
        let mut out = self.head.tick(sr);
        if click > 0.0 {
            let n = self.noise.tick() * click;
            out += self.click_filter.tick(n, &self.click_coeffs).1;
        }
        out
    }

    fn active(&self) -> bool {
        self.head.active || self.click.level() > 0.0
    }
}

/// Snare: a medium head plus the wires under it (bright noise that follows the hit).
struct Snare {
    head: Modal,
    wires: Decay,
    crack: Decay,
    low_cut: Svf,
    high_cut: Svf,
    low_coeffs: SvfCoeffs,
    high_coeffs: SvfCoeffs,
    noise: Noise,
}

impl Snare {
    fn new() -> Self {
        Self {
            head: Modal::new(
                &HEAD_RATIOS,
                &[1.0, 0.6, 0.5, 0.4, 0.35, 0.3, 0.25, 0.2],
                &[1.0, 0.8, 0.7, 0.6, 0.55, 0.5, 0.45, 0.4],
            ),
            wires: Decay::new(),
            crack: Decay::new(),
            low_cut: Svf::new(),
            high_cut: Svf::new(),
            low_coeffs: SvfCoeffs::default(),
            high_coeffs: SvfCoeffs::default(),
            noise: Noise::new(23),
        }
    }

    fn tick(&mut self, sr: f32) -> f32 {
        let mut out = self.head.tick(sr);
        let env = self.wires.tick() + self.crack.tick();
        if env > 0.0 {
            let n = self.noise.tick() * env;
            let n = self.low_cut.tick_all(n, &self.low_coeffs).high;
            out += self.high_cut.tick(n, &self.high_coeffs).0;
        }
        out
    }

    fn active(&self) -> bool {
        self.head.active || self.wires.level() > 0.0 || self.crack.level() > 0.0
    }
}

/// Number of metallic modes in a hi-hat.
const HAT_MODES: usize = 6;
const HAT_FREQS: [f32; HAT_MODES] = [3150.0, 4370.0, 5230.0, 6890.0, 8130.0, 10470.0];
const HAT_MODE_MS: f32 = 30.0;

/// Hi-hat: noise and a few metallic tones. One envelope for all three ways of
/// playing it, so a closed hit after an open one chokes it.
struct HiHat {
    env: Decay,
    stick: Decay,
    modes: [Resonator; HAT_MODES],
    drive: f32,
    low_cut: Svf,
    high_cut: Svf,
    low_coeffs: SvfCoeffs,
    high_coeffs: SvfCoeffs,
    noise: Noise,
}

impl HiHat {
    fn new() -> Self {
        Self {
            env: Decay::new(),
            stick: Decay::new(),
            modes: Default::default(),
            drive: 0.0,
            low_cut: Svf::new(),
            high_cut: Svf::new(),
            low_coeffs: SvfCoeffs::default(),
            high_coeffs: SvfCoeffs::default(),
            noise: Noise::new(37),
        }
    }

    fn set_tone(&mut self, tone: f32, sr: f32) {
        let scale = 0.8 + 0.4 * tone;
        for (m, f) in self.modes.iter_mut().zip(HAT_FREQS) {
            m.set(f * scale, HAT_MODE_MS, sr);
        }
        self.drive = noise_drive(HAT_MODE_MS, sr);
        let k = SvfCoeffs::k_for_resonance(0.0);
        self.low_coeffs = SvfCoeffs::new((5000.0 + 3000.0 * tone).min(0.45 * sr), k, sr);
        self.high_coeffs = SvfCoeffs::new((10_000.0 + 6000.0 * tone).min(0.45 * sr), k, sr);
    }

    fn tick(&mut self) -> f32 {
        let env = self.env.tick() + self.stick.tick();
        if env == 0.0 {
            return 0.0;
        }
        let n = self.noise.tick() * env;
        let mut metal = 0.0;
        for m in &mut self.modes {
            metal += m.tick(n * self.drive);
        }
        let wash = self.low_cut.tick_all(n, &self.low_coeffs).high;
        let wash = self.high_cut.tick(wash, &self.high_coeffs).0;
        0.7 * wash + 1.2 * metal
    }

    fn active(&self) -> bool {
        self.env.level() > 0.0 || self.stick.level() > 0.0
    }
}

const CYMBAL_MODES: usize = 12;

/// Crash or ride: a ringing cluster of metallic modes, a noise wash, and a bright
/// burst at the start. Gets darker as it rings.
struct Cymbal {
    modes: [Resonator; CYMBAL_MODES],
    freqs: [f32; CYMBAL_MODES],
    gains: [f32; CYMBAL_MODES],
    mallet: Mallet,
    wash: Decay,
    burst: Decay,
    /// How loud the wash is against the modes (crash: lots; ride: little).
    wash_level: f32,
    burst_ms: f32,
    low_cut_hz: f32,
    low_cut: Svf,
    high_cut: Svf,
    low_coeffs: SvfCoeffs,
    high_coeffs: SvfCoeffs,
    /// Darkest and brightest high cut (Hz).
    dark: f32,
    bright: f32,
    since_filter: u32,
    drive: f32,
    noise: Noise,
    active: bool,
}

impl Cymbal {
    /// Modes spread (unevenly, like a real cymbal's) from `low` to `high` Hz.
    fn new(
        low: f32,
        high: f32,
        wash_level: f32,
        burst_ms: f32,
        low_cut_hz: f32,
        seed: u32,
    ) -> Self {
        // Fixed uneven spacing (so the modes don't line up into a chord).
        const JITTER: [f32; CYMBAL_MODES] = [
            0.0, 0.37, -0.21, 0.44, -0.33, 0.12, -0.41, 0.28, -0.08, 0.39, -0.26, 0.17,
        ];
        let mut freqs = [0.0; CYMBAL_MODES];
        let mut gains = [0.0; CYMBAL_MODES];
        let ratio = (high / low).ln() / (CYMBAL_MODES - 1) as f32;
        for k in 0..CYMBAL_MODES {
            freqs[k] = low * ((k as f32 + 0.5 * JITTER[k]) * ratio).exp();
            gains[k] = 0.5 / (1.0 + 0.3 * k as f32);
        }
        Self {
            modes: Default::default(),
            freqs,
            gains,
            mallet: Mallet::new(),
            wash: Decay::new(),
            burst: Decay::new(),
            wash_level,
            burst_ms,
            low_cut_hz,
            low_cut: Svf::new(),
            high_cut: Svf::new(),
            low_coeffs: SvfCoeffs::default(),
            high_coeffs: SvfCoeffs::default(),
            dark: 6000.0,
            bright: 15_000.0,
            since_filter: 0,
            drive: 0.0,
            noise: Noise::new(seed),
            active: false,
        }
    }

    fn strike(&mut self, level: f32, t60: f32, tone: f32, contact_ms: f32, sr: f32) {
        for k in 0..CYMBAL_MODES {
            // Higher modes die sooner.
            let t = t60 * (1.0 - 0.6 * k as f32 / CYMBAL_MODES as f32);
            self.modes[k].set(self.freqs[k] * (0.85 + 0.3 * tone), t, sr);
        }
        self.drive = noise_drive(t60 * 0.5, sr) * 4.0;
        self.dark = (3500.0 + 5000.0 * tone).min(0.45 * sr);
        self.bright = (11_000.0 + 6000.0 * tone).min(0.45 * sr);
        let k = SvfCoeffs::k_for_resonance(0.0);
        self.low_coeffs = SvfCoeffs::new(self.low_cut_hz, k, sr);
        self.wash.set_time(t60, sr);
        self.burst.set_time(self.burst_ms, sr);
        self.wash.hit(level * self.wash_level);
        self.burst.hit(level);
        self.mallet.strike(level, contact_ms, sr);
        self.since_filter = u32::MAX;
        self.active = true;
    }

    fn tick(&mut self, sr: f32) -> f32 {
        let wash = self.wash.tick();
        let burst = self.burst.tick();
        // Bright while the burst lasts and the wash is loud, darker as it fades.
        self.since_filter = self.since_filter.wrapping_add(1);
        if self.since_filter >= 32 {
            self.since_filter = 0;
            let brightness = (burst * 2.0 + wash * 3.0).min(1.0);
            let cutoff = self.dark + (self.bright - self.dark) * brightness;
            self.high_coeffs = SvfCoeffs::new(cutoff, SvfCoeffs::k_for_resonance(0.0), sr);
        }
        let n = self.noise.tick();
        let push = self.mallet.tick();
        let mut metal = 0.0;
        let drive = push + n * burst * self.drive;
        for k in 0..CYMBAL_MODES {
            metal += self.modes[k].tick(drive * self.gains[k]);
        }
        let noise = n * (wash + burst * 0.5);
        let noise = self.low_cut.tick_all(noise, &self.low_coeffs).high;
        let noise = self.high_cut.tick(noise, &self.high_coeffs).0;
        noise + metal
    }

    fn update_active(&mut self) {
        if self.active
            && !self.mallet.is_active()
            && self.wash.level() == 0.0
            && self.burst.level() == 0.0
            && self.modes.iter().all(|m| m.amplitude() < SILENT)
        {
            self.reset();
        }
    }

    fn reset(&mut self) {
        for m in &mut self.modes {
            m.reset();
        }
        self.mallet.reset();
        self.wash.reset();
        self.burst.reset();
        self.active = false;
    }
}

/// What a MIDI note plays.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Piece {
    Kick,
    Snare,
    SideStick,
    FloorTom,
    MidTom,
    HighTom,
    Hat(HatHitKey),
    Crash,
    Ride,
    Bell,
}

/// The three ways of playing the hi-hat.
#[derive(Clone, Copy, PartialEq, Debug)]
enum HatHitKey {
    Closed,
    Pedal,
    Open,
}

/// The General MIDI drum map (the notes every drum MIDI file uses).
fn piece_for(note: u8) -> Option<Piece> {
    Some(match note {
        35 | 36 => Piece::Kick,
        37 => Piece::SideStick,
        38 | 40 => Piece::Snare,
        41 | 43 => Piece::FloorTom,
        45 | 47 => Piece::MidTom,
        48 | 50 => Piece::HighTom,
        42 => Piece::Hat(HatHitKey::Closed),
        44 => Piece::Hat(HatHitKey::Pedal),
        46 => Piece::Hat(HatHitKey::Open),
        49 | 52 | 55 | 57 => Piece::Crash,
        51 | 59 => Piece::Ride,
        53 => Piece::Bell,
        _ => return None,
    })
}

/// Group levels change smoothly across a block, so moving a level knob doesn't click.
#[derive(Clone, Copy)]
struct Ramp {
    current: f32,
    target: f32,
}

impl Ramp {
    fn new(v: f32) -> Self {
        Self {
            current: v,
            target: v,
        }
    }
}

const GROUPS: usize = 5;
const G_KICK: usize = 0;
const G_SNARE: usize = 1;
const G_TOMS: usize = 2;
const G_HAT: usize = 3;
const G_CYMBALS: usize = 4;

pub struct Drums {
    sample_rate: f32,
    values: [f32; 21],
    kick: Kick,
    snare: Snare,
    side_stick: Modal,
    toms: [Modal; 3],
    hat: HiHat,
    crash: Cymbal,
    ride: Cymbal,
    bell: Modal,
    levels: [Ramp; GROUPS],
    volume: Ramp,
    dice: Noise,
    /// Every hit pushes the heads one way first, so a busy beat drifts above zero:
    /// this takes that out (speakers can't play it, and it wastes headroom).
    dc: DcBlocker,
    /// Samples until the next check for finished pieces.
    check: u32,
}

impl Drums {
    pub fn new(sample_rate: f32) -> Self {
        let tom = || {
            Modal::new(
                &HEAD_RATIOS[..5],
                &[1.0, 0.5, 0.3, 0.2, 0.15],
                &[1.0, 0.6, 0.45, 0.4, 0.35],
            )
        };
        let mut d = Self {
            sample_rate,
            values: [0.0; 21],
            kick: Kick::new(),
            snare: Snare::new(),
            side_stick: Modal::new(&[1.0, 2.1, 3.7], &[1.0, 0.7, 0.5], &[1.0, 0.6, 0.4]),
            toms: [tom(), tom(), tom()],
            hat: HiHat::new(),
            crash: Cymbal::new(420.0, 8800.0, 1.0, 120.0, 350.0, 51),
            ride: Cymbal::new(1900.0, 9000.0, 0.3, 35.0, 1500.0, 53),
            bell: Modal::new(
                &[1.0, 1.84, 2.69, 3.95, 5.32],
                &[1.0, 0.8, 0.6, 0.4, 0.3],
                &[1.0, 0.8, 0.7, 0.5, 0.4],
            ),
            levels: [Ramp::new(1.0); GROUPS],
            volume: Ramp::new(1.0),
            dice: Noise::new(97),
            dc: DcBlocker::new(sample_rate),
            check: 0,
        };
        for (i, p) in PARAMS.iter().enumerate() {
            d.set_param(i, p.default);
        }
        for r in d.levels.iter_mut().chain([&mut d.volume]) {
            r.current = r.target;
        }
        d.set_sample_rate(sample_rate);
        d
    }

    /// 1 ± `amount` × Variation, at random: each hit a little different.
    fn vary(&mut self, amount: f32) -> f32 {
        1.0 + amount * self.values[VARIATION] * self.dice.tick()
    }

    fn update_filters(&mut self) {
        let sr = self.sample_rate;
        let k = SvfCoeffs::k_for_resonance(0.0);
        self.kick.click_coeffs = SvfCoeffs::new(3500.0, SvfCoeffs::k_for_resonance(0.3), sr);
        self.snare.low_coeffs = SvfCoeffs::new(1500.0, k, sr);
        self.hat.set_tone(self.values[HAT_TONE], sr);
    }

    fn hit(&mut self, piece: Piece, velocity: f32) {
        let sr = self.sample_rate;
        let v = &self.values;
        let dynamics = v[DYNAMICS];
        // Soft hits quieter (and, through the contact time, darker).
        let level = ((1.0 - dynamics) + dynamics * velocity.powf(1.7)) * self.vary(0.12);
        let hard = velocity.clamp(0.0, 1.0);
        let contact = self.vary(0.1);
        let pitch = self.vary(0.006);
        let v = &self.values;
        match piece {
            Piece::Kick => {
                let click = v[KICK_CLICK];
                let level = level * KICK_GAIN;
                self.kick.head.strike(
                    level,
                    (3.0 - 2.0 * click) * (1.2 - 0.4 * hard) * contact,
                    v[KICK_TUNE] * pitch,
                    v[KICK_DECAY],
                    0.25 + 0.5 * hard,
                    18.0,
                    sr,
                );
                self.kick.click.set_time(12.0, sr);
                self.kick.click.hit(level * click * 0.35);
            }
            Piece::Snare => {
                let wires = v[SNARE_WIRES];
                let decay = v[SNARE_DECAY];
                let level = level * SNARE_GAIN;
                self.snare.head.strike(
                    level,
                    (0.9 - 0.4 * hard) * contact,
                    v[SNARE_TUNE] * pitch,
                    decay,
                    0.02 * hard,
                    25.0,
                    sr,
                );
                self.snare.wires.set_time(decay * 1.2, sr);
                self.snare.wires.hit(level * wires * 0.5);
                self.snare.crack.set_time(10.0, sr);
                self.snare.crack.hit(level * 0.2);
                // Harder hits: brighter wires.
                self.snare.high_coeffs = SvfCoeffs::new(
                    (5000.0 + 5000.0 * hard).min(0.45 * sr),
                    SvfCoeffs::k_for_resonance(0.0),
                    sr,
                );
            }
            Piece::SideStick => {
                self.side_stick
                    .strike(level, 0.25 * contact, 480.0 * pitch, 70.0, 0.0, 1.0, sr);
                // The head rings a little too, without much wire.
                self.snare.head.strike(
                    level * 0.25,
                    0.8,
                    v[SNARE_TUNE] * pitch,
                    v[SNARE_DECAY] * 0.6,
                    0.0,
                    1.0,
                    sr,
                );
            }
            Piece::FloorTom | Piece::MidTom | Piece::HighTom => {
                let (i, ratio, length) = match piece {
                    Piece::FloorTom => (0, 0.7, 1.3),
                    Piece::MidTom => (1, 1.0, 1.0),
                    _ => (2, 1.33, 0.8),
                };
                self.toms[i].strike(
                    level * TOM_GAIN,
                    (1.4 - 0.6 * hard) * contact,
                    v[TOM_TUNE] * ratio * pitch,
                    v[TOM_DECAY] * length,
                    0.02 + 0.06 * hard,
                    50.0,
                    sr,
                );
            }
            Piece::Hat(kind) => {
                let tone = v[HAT_TONE];
                let (t60, gain) = match kind {
                    HatHitKey::Closed => (60.0 + 60.0 * tone, CLOSED_GAIN),
                    HatHitKey::Pedal => (40.0, PEDAL_GAIN),
                    HatHitKey::Open => (v[HAT_OPEN], OPEN_GAIN),
                };
                // Closing the hats cuts off a ringing open hat (it keeps whichever
                // level is louder, with the new, shorter decay).
                self.hat.env.set_time(t60, sr);
                self.hat.env.hit(level * gain);
                self.hat.stick.set_time(6.0, sr);
                if kind != HatHitKey::Pedal {
                    self.hat.stick.hit(level * gain * 0.7);
                }
            }
            Piece::Crash => {
                self.crash.strike(
                    level * CRASH_GAIN,
                    v[CRASH_DECAY],
                    v[CYMBAL_TONE],
                    0.4 * contact,
                    sr,
                );
            }
            Piece::Ride => {
                self.ride.strike(
                    level * RIDE_GAIN,
                    v[RIDE_DECAY],
                    v[CYMBAL_TONE],
                    0.25 * contact,
                    sr,
                );
            }
            Piece::Bell => {
                self.bell.strike(
                    level * BELL_GAIN,
                    0.3 * contact,
                    (620.0 + 160.0 * v[CYMBAL_TONE]) * pitch,
                    v[RIDE_DECAY] * 0.9,
                    0.0,
                    1.0,
                    sr,
                );
                self.ride.strike(
                    level * RIDE_GAIN * 0.3,
                    v[RIDE_DECAY],
                    v[CYMBAL_TONE],
                    0.3,
                    sr,
                );
            }
        }
    }

    fn update_active(&mut self) {
        self.kick.head.update_active();
        self.snare.head.update_active();
        self.side_stick.update_active();
        for t in &mut self.toms {
            t.update_active();
        }
        self.crash.update_active();
        self.ride.update_active();
        self.bell.update_active();
    }
}

impl Instrument for Drums {
    fn name(&self) -> &str {
        INFO.name
    }

    fn params(&self) -> &'static [ParamDef] {
        PARAMS
    }

    fn set_sample_rate(&mut self, sr: f32) {
        self.sample_rate = sr;
        self.dc.set_sample_rate(sr);
        self.update_filters();
        self.reset();
    }

    fn note_on(&mut self, note: u8, velocity: f32) {
        if let Some(piece) = piece_for(note) {
            self.hit(piece, velocity.clamp(0.0, 1.0));
        }
    }

    /// Drums ring on after the stick has left: note-offs do nothing.
    fn note_off(&mut self, _note: u8) {}

    fn set_param(&mut self, id: usize, value: f32) {
        let Some(slot) = self.values.get_mut(id) else {
            return;
        };
        *slot = value;
        let group = match id {
            KICK_LEVEL => Some(G_KICK),
            SNARE_LEVEL => Some(G_SNARE),
            TOM_LEVEL => Some(G_TOMS),
            HAT_LEVEL => Some(G_HAT),
            CYMBAL_LEVEL => Some(G_CYMBALS),
            _ => None,
        };
        if let Some(g) = group {
            self.levels[g].target = db_to_gain(value);
        }
        match id {
            VOLUME => self.volume.target = db_to_gain(value),
            HAT_TONE => self.update_filters(),
            _ => {}
        }
    }

    fn process(&mut self, _audio_in: &[f32], out: &mut [f32]) {
        out.fill(0.0);
        let n = out.len();
        if n == 0 {
            return;
        }
        let sr = self.sample_rate;
        let step = 1.0 / n as f32;
        // Each piece adds itself into `out` at its group's level, ramping from the
        // old level to the new over the block.
        fn add(out: &mut [f32], ramp: Ramp, step: f32, mut f: impl FnMut() -> f32) {
            let d = (ramp.target - ramp.current) * step;
            let mut g = ramp.current;
            for x in out.iter_mut() {
                g += d;
                *x += f() * g;
            }
        }
        let [kick_l, snare_l, toms_l, hat_l, cym_l] = self.levels;
        if self.kick.active() {
            add(out, kick_l, step, || self.kick.tick(sr));
        }
        if self.snare.active() {
            add(out, snare_l, step, || self.snare.tick(sr));
        }
        if self.side_stick.active {
            add(out, snare_l, step, || self.side_stick.tick(sr));
        }
        for tom in &mut self.toms {
            if tom.active {
                add(out, toms_l, step, || tom.tick(sr));
            }
        }
        if self.hat.active() {
            add(out, hat_l, step, || self.hat.tick());
        }
        if self.crash.active {
            add(out, cym_l, step, || self.crash.tick(sr));
        }
        if self.ride.active {
            add(out, cym_l, step, || self.ride.tick(sr));
        }
        if self.bell.active {
            add(out, cym_l, step, || self.bell.tick(sr));
        }
        let vol = self.volume;
        let d = (vol.target - vol.current) * step;
        let mut g = vol.current;
        for x in out.iter_mut() {
            g += d;
            *x = self.dc.tick(*x) * g * OUT_GAIN;
        }
        for r in self.levels.iter_mut().chain([&mut self.volume]) {
            r.current = r.target;
        }
        self.check += n as u32;
        if self.check >= 256 {
            self.check = 0;
            self.update_active();
        }
    }

    fn reset(&mut self) {
        self.kick.head.reset();
        self.kick.click.reset();
        self.snare.head.reset();
        self.snare.wires.reset();
        self.snare.crack.reset();
        self.side_stick.reset();
        for t in &mut self.toms {
            t.reset();
        }
        self.hat.env.reset();
        self.hat.stick.reset();
        for m in &mut self.hat.modes {
            m.reset();
        }
        self.crash.reset();
        self.ride.reset();
        self.bell.reset();
        self.dc.reset();
    }

    fn max_voices(&self) -> usize {
        // One per piece.
        10
    }

    fn active_voices(&self) -> usize {
        [
            self.kick.active(),
            self.snare.active(),
            self.side_stick.active,
            self.toms[0].active,
            self.toms[1].active,
            self.toms[2].active,
            self.hat.active(),
            self.crash.active,
            self.ride.active,
            self.bell.active,
        ]
        .iter()
        .filter(|&&a| a)
        .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f32 = 48_000.0;

    fn render(d: &mut Drums, samples: usize) -> Vec<f32> {
        let mut out = vec![0.0; samples];
        for chunk in out.chunks_mut(256) {
            d.process(&[], chunk);
        }
        out
    }

    fn peak(x: &[f32]) -> f32 {
        x.iter().fold(0.0f32, |m, s| m.max(s.abs()))
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|s| s * s).sum::<f32>() / x.len() as f32).sqrt()
    }

    #[test]
    fn general_midi_map() {
        assert_eq!(piece_for(36), Some(Piece::Kick));
        assert_eq!(piece_for(38), Some(Piece::Snare));
        assert_eq!(piece_for(42), Some(Piece::Hat(HatHitKey::Closed)));
        assert_eq!(piece_for(46), Some(Piece::Hat(HatHitKey::Open)));
        assert_eq!(piece_for(49), Some(Piece::Crash));
        assert_eq!(piece_for(51), Some(Piece::Ride));
        assert_eq!(piece_for(60), None);
    }

    #[test]
    fn every_piece_sounds_and_stops() {
        for note in [36, 37, 38, 41, 45, 48, 42, 44, 46, 49, 51, 53] {
            let mut d = Drums::new(SR);
            d.note_on(note, 1.0);
            let out = render(&mut d, 48_000 * 8);
            let p = peak(&out);
            assert!(p > 0.02 && p < 1.0, "note {note}: peak {p}");
            assert!(out.iter().all(|s| s.is_finite()));
            assert_eq!(d.active_voices(), 0, "note {note} still ringing");
        }
    }

    #[test]
    fn soft_hits_are_quieter() {
        for note in [36, 38, 42] {
            let loud = {
                let mut d = Drums::new(SR);
                d.note_on(note, 1.0);
                rms(&render(&mut d, 4800))
            };
            let soft = {
                let mut d = Drums::new(SR);
                d.note_on(note, 0.25);
                rms(&render(&mut d, 4800))
            };
            assert!(soft < 0.4 * loud, "note {note}: {soft} vs {loud}");
        }
    }

    #[test]
    fn closed_hat_chokes_the_open_one() {
        let tail = |choke: bool| {
            let mut d = Drums::new(SR);
            d.set_param(VARIATION, 0.0);
            d.note_on(46, 1.0);
            render(&mut d, 4800);
            if choke {
                d.note_on(44, 0.3);
            }
            let out = render(&mut d, 24_000);
            rms(&out[12_000..])
        };
        assert!(tail(true) < 0.01 * tail(false));
    }

    #[test]
    fn kick_rings_at_its_tuning() {
        // After the pitch drop, the kick's lowest mode is at Kick Tune: count zero
        // crossings between 100 and 300 ms.
        let mut d = Drums::new(SR);
        d.set_param(VARIATION, 0.0);
        d.set_param(KICK_TUNE, 60.0);
        d.set_param(KICK_DECAY, 1500.0);
        d.note_on(36, 1.0);
        let out = render(&mut d, 15_000);
        let ups = out[4800..14_400]
            .windows(2)
            .filter(|w| w[0] < 0.0 && w[1] >= 0.0)
            .count();
        // 0.2 s at 60 Hz = 12 cycles (the faint higher modes don't add crossings).
        assert!((11..=13).contains(&ups), "{ups} cycles");
    }
}
