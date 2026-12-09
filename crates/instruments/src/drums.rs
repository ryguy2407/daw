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
use engine::{ClipNote, Curve, Instrument, MidiClip, ParamDef, Preset, SongPosition, Unit};

use std::sync::Arc;

use crate::InstrumentInfo;
use crate::common::{db_to_gain, p};
use crate::groove::{self, Bar, Groove, STYLE_LABELS, Style};
use crate::kit::{KitPlayer, SampleKit};

pub const INFO: InstrumentInfo = InstrumentInfo {
    id: "drums",
    name: "Drums",
    description: "Modelled acoustic drum kit on the General MIDI drum notes",
    create: |sr| Box::new(Drums::new(sr, false)),
    presets: PRESETS,
    uses_input: false,
    drums: true,
    make_clip: None,
    xy_pad: None,
    create_with_kit: Some(|sr, kit| Box::new(Drums::with_kit(sr, false, Some(kit)))),
};

/// The same kit with a drummer: it plays a beat by itself while the song plays
/// (Style, Density, Complexity...), and "Make clip" writes that beat into a clip.
/// Once its track has clips, they're in charge (it stops playing by itself).
pub const DRUMMER_INFO: InstrumentInfo = InstrumentInfo {
    id: "drummer",
    name: "Drummer",
    description: "Drum kit that plays its own beat in time with the song: style, \
                  density, complexity, fills",
    create: |sr| Box::new(Drums::new(sr, true)),
    presets: DRUMMER_PRESETS,
    uses_input: false,
    drums: true,
    make_clip: Some(make_clip),
    // Like a session drummer: how much they play, and how adventurous it is.
    xy_pad: Some(crate::XyPad {
        x: "density",
        y: "complexity",
        x_ends: ("Sparse", "Dense"),
        y_ends: ("Simple", "Complex"),
        beside: &["style", "fills", "humanize", "swing", "keep_time", "take"],
    }),
    create_with_kit: Some(|sr, kit| Box::new(Drums::with_kit(sr, true, Some(kit)))),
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
const KIT_COUNT: usize = 21;
// The Drummer's beat dials come after the kit's.
const STYLE: usize = 21;
const DENSITY: usize = 22;
const COMPLEXITY: usize = 23;
const FILLS: usize = 24;
const HUMANIZE: usize = 25;
const SWING: usize = 26;
const KEEP_TIME: usize = 27;
const TAKE: usize = 28;
const ALL_COUNT: usize = 29;

const TAKE_LABELS: &[&str] = &["1", "2", "3", "4", "5", "6", "7", "8"];

const GROOVE_PARAMS: [ParamDef; ALL_COUNT - KIT_COUNT] = [
    p(
        "style",
        "Style",
        0.0,
        (STYLE_LABELS.len() - 1) as f32,
        0.0,
        Unit::Choice(STYLE_LABELS),
        Curve::Linear,
    ),
    // Sparse (0) to dense (1).
    p(
        "density",
        "Density",
        0.0,
        1.0,
        0.5,
        Unit::Percent,
        Curve::Linear,
    ),
    // Simple (0) to complex (1).
    p(
        "complexity",
        "Complexity",
        0.0,
        1.0,
        0.3,
        Unit::Percent,
        Curve::Linear,
    ),
    // None, every 8 bars (up to 50 %), every 4 bars (above).
    p(
        "fills",
        "Fills",
        0.0,
        1.0,
        0.5,
        Unit::Percent,
        Curve::Linear,
    ),
    p(
        "humanize",
        "Humanize",
        0.0,
        1.0,
        0.5,
        Unit::Percent,
        Curve::Linear,
    ),
    p(
        "swing",
        "Swing",
        0.0,
        1.0,
        0.0,
        Unit::Percent,
        Curve::Linear,
    ),
    p(
        "keep_time",
        "Keep Time",
        0.0,
        1.0,
        0.0,
        Unit::Choice(&["Hi-hat", "Ride"]),
        Curve::Linear,
    ),
    p(
        "take",
        "Take",
        0.0,
        7.0,
        0.0,
        Unit::Choice(TAKE_LABELS),
        Curve::Linear,
    ),
];

/// The kit's knobs followed by the beat's (built at compile time, so there's one
/// copy of each).
const fn joined() -> [ParamDef; ALL_COUNT] {
    let mut all = [KIT[0]; ALL_COUNT];
    let mut i = 0;
    while i < KIT_COUNT {
        all[i] = KIT[i];
        i += 1;
    }
    while i < ALL_COUNT {
        all[i] = GROOVE_PARAMS[i - KIT_COUNT];
        i += 1;
    }
    all
}

static KIT_PARAMS: [ParamDef; KIT_COUNT] = KIT;
static DRUMMER_PARAMS: [ParamDef; ALL_COUNT] = joined();

const KIT: [ParamDef; KIT_COUNT] = [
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
    // Late-70s bedroom recording: towel on the snare, felt on the kick, dark
    // cymbals; dry, short and soft-edged.
    Preset {
        name: "Bedroom Pop",
        values: &[
            ("kick_tune", 56.0),
            ("kick_decay", 220.0),
            ("kick_click", 0.1),
            ("snare_tune", 190.0),
            ("snare_decay", 110.0),
            ("snare_wires", 0.3),
            ("tom_tune", 110.0),
            ("tom_decay", 380.0),
            ("hat_tone", 0.2),
            ("hat_open", 350.0),
            ("hat_level", -3.0),
            ("crash_decay", 1800.0),
            ("ride_decay", 2200.0),
            ("cymbal_tone", 0.2),
            ("cymbal_level", -4.0),
            ("dynamics", 0.6),
        ],
    },
];

/// The Drummer's presets: a kit sound and a groove together.
const DRUMMER_PRESETS: &[Preset] = &[
    // Straight 8ths, kick on 1 and 3, the odd fill.
    Preset {
        name: "Rock Steady",
        values: &[("density", 0.5), ("complexity", 0.25), ("fills", 0.4)],
    },
    // 16th hats and a busier kick, fills every 4 bars, in a big room.
    Preset {
        name: "Driving Rock",
        values: &[
            ("density", 0.85),
            ("complexity", 0.4),
            ("fills", 0.7),
            ("kick_tune", 46.0),
            ("kick_decay", 650.0),
            ("kick_click", 0.3),
            ("snare_tune", 165.0),
            ("snare_decay", 380.0),
            ("snare_wires", 0.7),
            ("tom_tune", 100.0),
            ("tom_decay", 1300.0),
            ("hat_tone", 0.4),
            ("crash_decay", 3500.0),
            ("cymbal_tone", 0.4),
        ],
    },
    // Half time: quarter hats, snare on 3, big and slow.
    Preset {
        name: "Half-Time Ballad",
        values: &[
            ("density", 0.1),
            ("complexity", 0.2),
            ("fills", 0.3),
            ("kick_tune", 46.0),
            ("kick_decay", 650.0),
            ("snare_tune", 165.0),
            ("snare_decay", 380.0),
            ("tom_tune", 100.0),
            ("tom_decay", 1300.0),
            ("crash_decay", 3500.0),
        ],
    },
    // Tight kit, ghost notes and open hats.
    Preset {
        name: "Pop Groove",
        values: &[
            ("density", 0.65),
            ("complexity", 0.6),
            ("fills", 0.5),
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
        ],
    },
    // Time on the ride, a 60s kit.
    Preset {
        name: "Ride Rock",
        values: &[
            ("density", 0.55),
            ("complexity", 0.4),
            ("keep_time", 1.0),
            ("kick_tune", 58.0),
            ("kick_decay", 300.0),
            ("snare_tune", 210.0),
            ("snare_wires", 0.8),
            ("tom_tune", 150.0),
            ("cymbal_tone", 0.3),
            ("ride_decay", 3500.0),
        ],
    },
    // Lazy straight 8ths with a little swing and a loose feel, hardly any fills,
    // on the dampened bedroom kit.
    Preset {
        name: "Bedroom Pop",
        values: &[
            ("density", 0.45),
            ("complexity", 0.15),
            ("fills", 0.15),
            ("humanize", 0.75),
            ("swing", 0.2),
            ("kick_tune", 56.0),
            ("kick_decay", 220.0),
            ("kick_click", 0.1),
            ("snare_tune", 190.0),
            ("snare_decay", 110.0),
            ("snare_wires", 0.3),
            ("tom_tune", 110.0),
            ("tom_decay", 380.0),
            ("hat_tone", 0.2),
            ("hat_open", 350.0),
            ("hat_level", -3.0),
            ("crash_decay", 1800.0),
            ("ride_decay", 2200.0),
            ("cymbal_tone", 0.2),
            ("cymbal_level", -4.0),
            ("dynamics", 0.6),
        ],
    },
];

/// How many bars "Make clip" writes: a whole phrase (fills come every 4 or 8 bars),
/// so the clip loops round with its fill and crash in place.
const CLIP_BARS: u32 = 8;

/// The beat settings in a full set of Drummer parameter values.
fn groove_from(values: &[f32]) -> Groove {
    let v = |i: usize| {
        values
            .get(i)
            .copied()
            .unwrap_or(GROOVE_PARAMS[i - KIT_COUNT].default)
    };
    Groove {
        style: Style::from_index(v(STYLE).round().max(0.0) as usize),
        density: v(DENSITY),
        complexity: v(COMPLEXITY),
        fills: v(FILLS),
        humanize: v(HUMANIZE),
        swing: v(SWING),
        ride: v(KEEP_TIME) >= 0.5,
        take: v(TAKE).round().max(0.0) as u32,
    }
}

/// "Make clip": the beat the Drummer would play for [`CLIP_BARS`] bars, as a clip.
fn make_clip(values: &[f32]) -> MidiClip {
    let g = groove_from(values);
    let mut bar = Bar::new();
    let mut notes = Vec::new();
    for b in 0..CLIP_BARS {
        groove::generate(&g, b, &mut bar);
        notes.extend(bar.hits().iter().map(|h| ClipNote {
            start: b as f64 * groove::BEATS + h.beat,
            length: 0.25,
            note: h.note,
            velocity: h.velocity,
        }));
    }
    MidiClip::new("Drummer", CLIP_BARS as f64 * groove::BEATS, notes)
}

/// Most hits one `process` call can start (a long block over a bar line).
const MAX_PENDING: usize = 2 * groove::MAX_HITS;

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
/// Sampled sounds on notes outside the General MIDI kit: no level knob.
const G_OTHER: usize = 5;

/// A sampled kit's level. Kits' samples are usually normalised near full scale;
/// this puts a typical kit about level with the modelled one (and leaves room for
/// several hits at once).
const KIT_GAIN: f32 = 0.3;

fn group_for(piece: Option<Piece>) -> usize {
    match piece {
        Some(Piece::Kick) => G_KICK,
        Some(Piece::Snare | Piece::SideStick) => G_SNARE,
        Some(Piece::FloorTom | Piece::MidTom | Piece::HighTom) => G_TOMS,
        Some(Piece::Hat(_)) => G_HAT,
        Some(Piece::Crash | Piece::Ride | Piece::Bell) => G_CYMBALS,
        None => G_OTHER,
    }
}

pub struct Drums {
    sample_rate: f32,
    params: &'static [ParamDef],
    values: [f32; ALL_COUNT],
    /// Plays the beat by itself (the Drummer).
    drummer: bool,
    groove: Groove,
    /// The bar the generator made last, and which bar it is.
    bar: Bar,
    bar_index: Option<u32>,
    /// From the host, for the next `process` call.
    position: Option<SongPosition>,
    /// Where the last `process` call ended (beats), so a hit on the line between
    /// two calls plays exactly once.
    done_until: f64,
    /// This call's hits: (sample offset, note, velocity), in order.
    pending: [(usize, u8, f32); MAX_PENDING],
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
    /// A sampled kit: plays the notes it has; the modelled pieces play the rest.
    kit: Option<KitPlayer>,
}

impl Drums {
    pub fn new(sample_rate: f32, drummer: bool) -> Self {
        Self::with_kit(sample_rate, drummer, None)
    }

    /// Optionally playing a sampled kit (the modelled kit fills in what it lacks).
    pub fn with_kit(sample_rate: f32, drummer: bool, kit: Option<Arc<SampleKit>>) -> Self {
        let tom = || {
            Modal::new(
                &HEAD_RATIOS[..5],
                &[1.0, 0.5, 0.3, 0.2, 0.15],
                &[1.0, 0.6, 0.45, 0.4, 0.35],
            )
        };
        let params: &'static [ParamDef] = if drummer {
            &DRUMMER_PARAMS
        } else {
            &KIT_PARAMS
        };
        let mut d = Self {
            sample_rate,
            params,
            values: [0.0; ALL_COUNT],
            drummer,
            groove: Groove::default(),
            bar: Bar::new(),
            bar_index: None,
            position: None,
            done_until: f64::NEG_INFINITY,
            pending: [(0, 0, 0.0); MAX_PENDING],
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
            kit: kit.map(KitPlayer::new),
        };
        for (i, p) in params.iter().enumerate() {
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

    /// Render the kit (whatever is ringing) into `out`, overwriting it.
    fn render(&mut self, out: &mut [f32]) {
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
        if let Some(kit) = &mut self.kit {
            let ramp = |r: Ramp| (r.current, r.target);
            let gains = [
                ramp(kick_l),
                ramp(snare_l),
                ramp(toms_l),
                ramp(hat_l),
                ramp(cym_l),
                (1.0, 1.0),
            ];
            // (Divided by OUT_GAIN: that's the modelled kit's headroom, applied below.)
            kit.render(out, &gains, KIT_GAIN / OUT_GAIN);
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

    /// The Drummer: put the hits that fall in the next `n` samples into `pending`
    /// (sample offset, note, velocity), in order. Returns how many. None while the
    /// song is stopped or the track has clips.
    fn collect_hits(&mut self, n: usize) -> usize {
        let Some(pos) = self.position.take() else {
            return 0;
        };
        if !self.drummer || !pos.playing || pos.has_clips || n == 0 {
            self.done_until = f64::NEG_INFINITY;
            return 0;
        }
        let per = pos.beats_per_sample.max(1e-12);
        let start = pos.beat;
        let end = start + n as f64 * per;
        // Carry on exactly from the last call (rounding could otherwise play a hit
        // on the line twice or not at all); after a jump, start here.
        let from = if (start - self.done_until).abs() < per {
            self.done_until
        } else {
            start
        };
        self.done_until = end;
        // A hit plays on its nearest sample: this block takes the hits within half a
        // sample of its own samples (the same whatever the block sizes).
        let (lo, hi) = (from - 0.5 * per, end - 0.5 * per);
        let mut count = 0;
        let first = (lo / groove::BEATS).floor().max(0.0) as u32;
        let last = (hi / groove::BEATS).floor();
        if last < 0.0 {
            return 0; // count-in
        }
        for bar in first..=last as u32 {
            if self.bar_index != Some(bar) {
                groove::generate(&self.groove, bar, &mut self.bar);
                self.bar_index = Some(bar);
            }
            let bar_start = bar as f64 * groove::BEATS;
            for h in self.bar.hits() {
                let beat = bar_start + h.beat;
                if beat >= lo && beat < hi && count < MAX_PENDING {
                    let offset =
                        (((beat - start) / per + 0.5).floor().max(0.0) as usize).min(n - 1);
                    self.pending[count] = (offset, h.note, h.velocity);
                    count += 1;
                }
            }
        }
        count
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
        self.params
    }

    fn set_sample_rate(&mut self, sr: f32) {
        self.sample_rate = sr;
        self.dc.set_sample_rate(sr);
        self.update_filters();
        self.reset();
    }

    fn note_on(&mut self, note: u8, velocity: f32) {
        let velocity = velocity.clamp(0.0, 1.0);
        let piece = piece_for(note);
        if let Some(kit) = &mut self.kit
            && kit.covers(note)
        {
            kit.hit(note, velocity, self.sample_rate, group_for(piece));
        } else if let Some(piece) = piece {
            self.hit(piece, velocity);
        }
    }

    /// Drums ring on after the stick has left: note-offs do nothing.
    fn note_off(&mut self, _note: u8) {}

    fn set_param(&mut self, id: usize, value: f32) {
        if id >= self.params.len() {
            return;
        }
        self.values[id] = value;
        if id >= KIT_COUNT {
            // A beat dial: the next hits come from the new settings.
            self.groove = groove_from(&self.values);
            self.bar_index = None;
            return;
        }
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

    fn set_position(&mut self, position: SongPosition) {
        self.position = Some(position);
    }

    fn process(&mut self, _audio_in: &[f32], out: &mut [f32]) {
        // The drummer's hits in this block, each started at its own sample.
        let count = self.collect_hits(out.len());
        let mut pos = 0;
        for k in 0..count {
            let (offset, note, velocity) = self.pending[k];
            if offset > pos {
                self.render(&mut out[pos..offset]);
                pos = offset;
            }
            self.note_on(note, velocity);
        }
        self.render(&mut out[pos..]);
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
        if let Some(kit) = &mut self.kit {
            kit.reset();
        }
    }

    fn max_voices(&self) -> usize {
        // One per piece, plus the sampled kit's.
        10 + self.kit.as_ref().map_or(0, |_| crate::kit::KIT_VOICES)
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
            + self.kit.as_ref().map_or(0, KitPlayer::active_voices)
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

    /// 120 BPM at 48 kHz.
    const PER: f64 = 2.0 / 48_000.0;

    /// The Drummer playing from `start` (beat) in blocks of `block`, `samples` long.
    fn drummer(values: &[(usize, f32)], start: f64, block: usize, samples: usize) -> Vec<f32> {
        let mut d = Drums::new(SR, true);
        for &(id, v) in values {
            d.set_param(id, v);
        }
        let mut out = vec![0.0; samples];
        let mut done = 0;
        for chunk in out.chunks_mut(block) {
            d.set_position(SongPosition {
                beat: start + done as f64 * PER,
                beats_per_sample: PER,
                playing: true,
                has_clips: false,
            });
            d.process(&[], chunk);
            done += chunk.len();
        }
        out
    }

    #[test]
    fn the_drummer_plays_exactly_what_make_clip_writes() {
        let settings = [
            (DENSITY, 0.8),
            (COMPLEXITY, 0.7),
            (FILLS, 1.0),
            (HUMANIZE, 1.0),
        ];
        let samples = (8.0 / PER) as usize; // 2 bars
        let live = drummer(&settings, 0.0, 256, samples);

        // The same kit, with the clip's notes played at their exact samples.
        let mut values = [0.0f32; ALL_COUNT];
        for (i, p) in DRUMMER_PARAMS.iter().enumerate() {
            values[i] = p.default;
        }
        for &(id, v) in &settings {
            values[id] = v;
        }
        let clip = make_clip(&values);
        let mut kit = Drums::new(SR, false);
        let mut out = vec![0.0f32; samples];
        let mut pos = 0;
        for n in clip.notes() {
            let at = ((n.start / PER).round() as usize).min(samples);
            if at > pos {
                kit.process(&[], &mut out[pos..at]);
                pos = at;
            }
            if at < samples {
                kit.note_on(n.note, n.velocity);
            }
        }
        kit.process(&[], &mut out[pos..]);
        assert!(peak(&live) > 0.05);
        let diff = live
            .iter()
            .zip(&out)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(diff < 1e-3, "differs by {diff}");
        assert_eq!(clip.length, 32.0);
    }

    #[test]
    fn block_size_doesnt_change_the_beat() {
        // Hits on the line between two blocks must play once, whatever the blocks.
        let samples = (8.0 / PER) as usize;
        let a = drummer(&[(DENSITY, 1.0)], 0.0, 256, samples);
        let b = drummer(&[(DENSITY, 1.0)], 0.0, 100, samples);
        let c = drummer(&[(DENSITY, 1.0)], 0.0, 1, 24_000);
        // (Tiny differences are rounding; a doubled or missing hit would be > 0.01.)
        let diff = a
            .iter()
            .zip(&b)
            .map(|(x, y)| (x - y).abs())
            .fold(0.0, f32::max);
        assert!(diff < 1e-4, "{diff}");
        let diff = a
            .iter()
            .zip(&c)
            .map(|(x, y)| (x - y).abs())
            .fold(0.0, f32::max);
        assert!(diff < 1e-4, "{diff}");
    }

    #[test]
    fn the_drummer_is_quiet_when_it_should_be() {
        let mut d = Drums::new(SR, true);
        let mut out = vec![0.0; 48_000];
        for (playing, has_clips) in [(false, false), (true, true)] {
            for chunk in out.chunks_mut(512) {
                d.set_position(SongPosition {
                    beat: 0.0,
                    beats_per_sample: PER,
                    playing,
                    has_clips,
                });
                d.process(&[], chunk);
            }
            assert_eq!(peak(&out), 0.0, "playing {playing}, clip {has_clips}");
        }
        // Count-in (negative beats): nothing until beat 0.
        let mut out = drummer(&[], -4.0, 512, (4.0 / PER) as usize - 600);
        assert_eq!(peak(&out), 0.0);
        // The plain kit never plays by itself.
        let mut kit = Drums::new(SR, false);
        kit.set_position(SongPosition {
            beat: 0.0,
            beats_per_sample: PER,
            playing: true,
            has_clips: false,
        });
        kit.process(&[], &mut out);
        assert_eq!(peak(&out), 0.0);
    }

    #[test]
    fn a_sampled_kit_plays_its_notes_and_the_model_plays_the_rest() {
        use crate::kit::{KitRegion, KitSample};
        let region = KitRegion {
            sample: 0,
            start: 0,
            end: 4800,
            lokey: 36,
            hikey: 36,
            lovel: 1,
            hivel: 127,
            seq_length: 1,
            seq_position: 1,
            lorand: 0.0,
            hirand: 1.0,
            group: 0,
            off_by: None,
            off_fast: true,
            gain: 1.0,
            veltrack: 0.0,
            semitones: 0.0,
            keycenter: 36,
            keytrack: 0.0,
        };
        let mut covers = [false; 128];
        covers[36] = true;
        let kit = Arc::new(SampleKit {
            name: "test".into(),
            path: Default::default(),
            samples: vec![KitSample {
                data: vec![0.5; 4800].into_boxed_slice(),
                rate: SR,
            }],
            regions: vec![region],
            covers,
        });
        let mut d = Drums::with_kit(SR, false, Some(kit));
        d.note_on(36, 1.0);
        assert!(!d.kick.active(), "the kit's kick plays, not the model's");
        let out = render(&mut d, 2400);
        // A constant sample through the DC blocker: starts at its level.
        assert!((out[1] - 0.5 * KIT_GAIN).abs() < 0.01, "{}", out[1]);
        d.note_on(38, 1.0);
        assert!(d.snare.active(), "no snare in the kit: the model plays it");
        assert_eq!(d.active_voices(), 2);
        d.reset();
        assert_eq!(d.active_voices(), 0);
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
            let mut d = Drums::new(SR, false);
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
                let mut d = Drums::new(SR, false);
                d.note_on(note, 1.0);
                rms(&render(&mut d, 4800))
            };
            let soft = {
                let mut d = Drums::new(SR, false);
                d.note_on(note, 0.25);
                rms(&render(&mut d, 4800))
            };
            assert!(soft < 0.4 * loud, "note {note}: {soft} vs {loud}");
        }
    }

    #[test]
    fn closed_hat_chokes_the_open_one() {
        let tail = |choke: bool| {
            let mut d = Drums::new(SR, false);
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
        let mut d = Drums::new(SR, false);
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
