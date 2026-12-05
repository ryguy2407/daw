//! Music theory: keys and scales, chords, their names and Roman numerals, and
//! voicing (which actual notes play a chord, moving smoothly from the last one).
//!
//! Chords are stored relative to the key (root = semitones above the tonic), so
//! changing the key transposes everything and a progression like I–V–vi–IV works in
//! any key.

/// A scale (or mode): which of the 12 notes above the tonic belong to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Scale {
    Major,
    /// Natural minor (Aeolian).
    Minor,
    /// Minor with a raised 7th: the major V chord that pulls home (i–iv–V–i).
    HarmonicMinor,
    /// Minor with a raised 6th: the bright major IV (folk, Celtic, "Scarborough Fair").
    Dorian,
    /// Major with a flat 7th: the bVII chord of rock and folk (I–bVII–IV).
    Mixolydian,
    /// Minor with a flat 2nd: dark, Spanish-sounding (the bII chord).
    Phrygian,
    /// Phrygian with a major 3rd: the flamenco / spaghetti-western scale.
    PhrygianDominant,
}

pub const SCALES: [Scale; 7] = [
    Scale::Major,
    Scale::Minor,
    Scale::HarmonicMinor,
    Scale::Dorian,
    Scale::Mixolydian,
    Scale::Phrygian,
    Scale::PhrygianDominant,
];

impl Scale {
    pub fn steps(self) -> [u8; 7] {
        match self {
            Scale::Major => [0, 2, 4, 5, 7, 9, 11],
            Scale::Minor => [0, 2, 3, 5, 7, 8, 10],
            Scale::HarmonicMinor => [0, 2, 3, 5, 7, 8, 11],
            Scale::Dorian => [0, 2, 3, 5, 7, 9, 10],
            Scale::Mixolydian => [0, 2, 4, 5, 7, 9, 10],
            Scale::Phrygian => [0, 1, 3, 5, 7, 8, 10],
            Scale::PhrygianDominant => [0, 1, 4, 5, 7, 8, 10],
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Scale::Major => "Major",
            Scale::Minor => "Minor",
            Scale::HarmonicMinor => "Harmonic minor",
            Scale::Dorian => "Dorian",
            Scale::Mixolydian => "Mixolydian",
            Scale::Phrygian => "Phrygian",
            Scale::PhrygianDominant => "Phrygian dominant",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Scale::Major => "Bright, happy, home",
            Scale::Minor => "Sad, serious, epic",
            Scale::HarmonicMinor => "Minor with a strong pull home (major V)",
            Scale::Dorian => "Minor but hopeful (major IV): folk, soul",
            Scale::Mixolydian => "Major with a bluesy flat 7 (bVII): rock, folk",
            Scale::Phrygian => "Dark minor with a flat 2: Spanish, metal",
            Scale::PhrygianDominant => "Flamenco / spaghetti western",
        }
    }

    /// A minor-sounding scale (minor 3rd), for picking flats or sharps and naming.
    pub fn is_minor(self) -> bool {
        self.steps()[2] == 3
    }

    /// Semitones from this mode's tonic down to its relative major's (C major for A
    /// minor): decides flats or sharps.
    fn to_relative_major(self) -> u8 {
        match self {
            Scale::Major => 0,
            Scale::Minor | Scale::HarmonicMinor => 3,
            Scale::Dorian => 10,
            Scale::Mixolydian => 5,
            Scale::Phrygian | Scale::PhrygianDominant => 8,
        }
    }

    pub fn contains(self, semis: u8) -> bool {
        self.steps().contains(&(semis % 12))
    }
}

const SHARP_NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];
const FLAT_NAMES: [&str; 12] = [
    "C", "Db", "D", "Eb", "E", "F", "Gb", "G", "Ab", "A", "Bb", "B",
];

/// The 12 key names for a picker (as most people write them).
pub const KEY_NAMES: [&str; 12] = [
    "C", "Db", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B",
];

/// A key: tonic pitch class (0 = C .. 11 = B) and scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Key {
    pub tonic: u8,
    pub scale: Scale,
}

impl Key {
    pub fn new(tonic: u8, scale: Scale) -> Self {
        Self {
            tonic: tonic % 12,
            scale,
        }
    }

    /// Flats for keys whose signature has flats (F, Bb, Eb... and D minor etc.).
    fn uses_flats(self) -> bool {
        let major = (self.tonic + self.scale.to_relative_major()) % 12;
        matches!(major, 1 | 3 | 5 | 8 | 10)
    }

    /// The name of a pitch class (0..11, absolute) as spelled in this key.
    pub fn note_name(self, pitch_class: u8) -> &'static str {
        let pc = (pitch_class % 12) as usize;
        if self.uses_flats() {
            FLAT_NAMES[pc]
        } else {
            SHARP_NAMES[pc]
        }
    }

    /// e.g. "A minor".
    pub fn name(self) -> String {
        format!(
            "{} {}",
            self.note_name(self.tonic),
            self.scale.name().to_lowercase()
        )
    }

    /// The triads (or sevenths) built on each degree of the scale, by stacking
    /// every other scale note.
    pub fn diatonic(self, sevenths: bool) -> [Chord; 7] {
        let s = self.scale.steps();
        std::array::from_fn(|d| {
            let note = |k: usize| {
                let i = d + k;
                s[i % 7] + if i >= 7 { 12 } else { 0 }
            };
            let root = s[d];
            let third = note(2) - root;
            let fifth = note(4) - root;
            let seventh = note(6) - root;
            let quality = match (third, fifth, sevenths.then_some(seventh)) {
                (4, 7, None) => Quality::Major,
                (3, 7, None) => Quality::Minor,
                (3, 6, None) => Quality::Dim,
                (4, 8, None) => Quality::Aug,
                (4, 7, Some(11)) => Quality::Maj7,
                (4, 7, Some(10)) => Quality::Dom7,
                (3, 7, Some(10)) => Quality::Min7,
                (3, 6, Some(10)) => Quality::HalfDim7,
                (3, 6, Some(9)) => Quality::Dim7,
                (3, 7, Some(11)) => Quality::MinMaj7,
                (4, 8, Some(_)) => Quality::Aug,
                _ => Quality::Major,
            };
            Chord::new(root, quality)
        })
    }

    /// Popular chords from outside the scale that still sound at home in it
    /// ("borrowed" from the parallel major/minor, or secondary dominants).
    pub fn borrowed(self) -> Vec<Chord> {
        use Quality::*;
        let list: &[(u8, Quality)] = if self.scale.is_minor() {
            &[
                (7, Major), // V: the harmonic minor pull home
                (5, Major), // IV: Dorian colour
                (1, Major), // bII: Phrygian / Neapolitan
                (0, Major), // I: Picardy third (a major ending)
                (7, Dom7),  // V7
                (2, Major), // II: brighter (Dorian / secondary dominant)
            ]
        } else {
            &[
                (10, Major), // bVII: rock, Mixolydian
                (5, Minor),  // iv: the sad minor four
                (8, Major),  // bVI: epic, from minor
                (3, Major),  // bIII
                (2, Major),  // II: V of V
                (4, Major),  // III: V of vi
            ]
        };
        list.iter()
            .map(|&(root, q)| Chord::new(root, q))
            .filter(|c| !self.diatonic(false).contains(c) && !self.diatonic(true).contains(c))
            .collect()
    }

    /// A chord's name in this key, e.g. "Am7", "Bb", "F#dim". Chords from outside
    /// the scale are spelled like their numeral (bVII in C is Bb, not A#).
    pub fn chord_name(self, chord: Chord) -> String {
        let root = ((self.tonic + chord.root) % 12) as usize;
        let name = match self.degree(chord.root).0 {
            "b" => FLAT_NAMES[root],
            "#" => SHARP_NAMES[root],
            _ => self.note_name(root as u8),
        };
        format!("{name}{}", chord.quality.suffix())
    }

    /// Which degree (0..7) a root is on, with "b"/"#" if it's not on one. Counted
    /// along the plain major scale (or natural minor, for minor-sounding modes), as
    /// musicians write it: C in D Mixolydian is bVII, and in A minor G is VII. The
    /// tritone is #IV rather than bV.
    fn degree(self, root: u8) -> (&'static str, usize) {
        let reference = if self.scale.is_minor() {
            Scale::Minor
        } else {
            Scale::Major
        };
        let steps = reference.steps();
        let r = root % 12;
        let find = |pc: u8| steps.iter().position(|&s| s == pc % 12);
        if let Some(d) = find(r) {
            return ("", d);
        }
        let flat = find(r + 1);
        let sharp = find(r + 11);
        match (flat, sharp) {
            (Some(4), Some(d)) => ("#", d),
            (Some(d), _) => ("b", d),
            (None, Some(d)) => ("#", d),
            (None, None) => ("", 0),
        }
    }

    /// A chord's Roman numeral in this key, e.g. "vi", "bVII", "V7", "ii°" (see
    /// `degree` for how modes count).
    pub fn numeral(self, chord: Chord) -> String {
        const NUMERALS: [&str; 7] = ["I", "II", "III", "IV", "V", "VI", "VII"];
        let (accidental, degree) = self.degree(chord.root);
        let numeral = if chord.quality.is_minor() {
            NUMERALS[degree].to_lowercase()
        } else {
            NUMERALS[degree].to_string()
        };
        format!("{accidental}{numeral}{}", chord.quality.numeral_suffix())
    }
}

/// The job a chord does in a key, roughly: home, moving away, pulling back home,
/// or colour from outside the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Function {
    /// I, iii, vi (i, III, VI in minor): restful.
    Tonic,
    /// ii, IV: moving away.
    Subdominant,
    /// V, vii: tension that wants to go home.
    Dominant,
    /// Has notes outside the scale.
    Borrowed,
}

impl Key {
    /// Every note of the chord is in the scale.
    pub fn fits(self, chord: Chord) -> bool {
        chord
            .quality
            .intervals()
            .iter()
            .all(|&i| self.scale.contains(chord.root + i))
    }

    /// What job the chord does here (see [`Function`]).
    pub fn function(self, chord: Chord) -> Function {
        if !self.fits(chord) {
            return Function::Borrowed;
        }
        match self.degree(chord.root) {
            (_, 0 | 2 | 5) => Function::Tonic,
            (_, 1 | 3) => Function::Subdominant,
            _ => Function::Dominant,
        }
    }
}

/// What kind of chord: which intervals sit on the root.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Quality {
    Major,
    Minor,
    Dim,
    Aug,
    Sus2,
    Sus4,
    /// Root and fifth (and octave): rock guitar.
    Power,
    Dom7,
    Maj7,
    Min7,
    HalfDim7,
    Dim7,
    MinMaj7,
    Add9,
    MinAdd9,
    Six,
}

/// The qualities offered when changing a chord, in menu order.
pub const QUALITIES: [Quality; 16] = [
    Quality::Major,
    Quality::Minor,
    Quality::Power,
    Quality::Sus2,
    Quality::Sus4,
    Quality::Add9,
    Quality::MinAdd9,
    Quality::Six,
    Quality::Dom7,
    Quality::Maj7,
    Quality::Min7,
    Quality::Dim,
    Quality::HalfDim7,
    Quality::Dim7,
    Quality::Aug,
    Quality::MinMaj7,
];

impl Quality {
    /// Semitones above the root.
    pub fn intervals(self) -> &'static [u8] {
        match self {
            Quality::Major => &[0, 4, 7],
            Quality::Minor => &[0, 3, 7],
            Quality::Dim => &[0, 3, 6],
            Quality::Aug => &[0, 4, 8],
            Quality::Sus2 => &[0, 2, 7],
            Quality::Sus4 => &[0, 5, 7],
            Quality::Power => &[0, 7, 12],
            Quality::Dom7 => &[0, 4, 7, 10],
            Quality::Maj7 => &[0, 4, 7, 11],
            Quality::Min7 => &[0, 3, 7, 10],
            Quality::HalfDim7 => &[0, 3, 6, 10],
            Quality::Dim7 => &[0, 3, 6, 9],
            Quality::MinMaj7 => &[0, 3, 7, 11],
            Quality::Add9 => &[0, 4, 7, 14],
            Quality::MinAdd9 => &[0, 3, 7, 14],
            Quality::Six => &[0, 4, 7, 9],
        }
    }

    /// Minor third (written in lower case as a numeral).
    pub fn is_minor(self) -> bool {
        matches!(
            self,
            Quality::Minor
                | Quality::Dim
                | Quality::Min7
                | Quality::HalfDim7
                | Quality::Dim7
                | Quality::MinMaj7
                | Quality::MinAdd9
        )
    }

    /// After the note name: "m", "7", "sus4"...
    pub fn suffix(self) -> &'static str {
        match self {
            Quality::Major => "",
            Quality::Minor => "m",
            Quality::Dim => "dim",
            Quality::Aug => "aug",
            Quality::Sus2 => "sus2",
            Quality::Sus4 => "sus4",
            Quality::Power => "5",
            Quality::Dom7 => "7",
            Quality::Maj7 => "maj7",
            Quality::Min7 => "m7",
            Quality::HalfDim7 => "m7b5",
            Quality::Dim7 => "dim7",
            Quality::MinMaj7 => "m(maj7)",
            Quality::Add9 => "add9",
            Quality::MinAdd9 => "m(add9)",
            Quality::Six => "6",
        }
    }

    /// After a Roman numeral (the case already says major/minor).
    fn numeral_suffix(self) -> &'static str {
        match self {
            Quality::Major | Quality::Minor => "",
            Quality::Dim => "°",
            Quality::Aug => "+",
            Quality::Min7 => "7",
            Quality::HalfDim7 => "ø7",
            Quality::Dim7 => "°7",
            other => other.suffix(),
        }
    }

    /// A short description for the menu.
    pub fn description(self) -> &'static str {
        match self {
            Quality::Major => "Major",
            Quality::Minor => "Minor",
            Quality::Dim => "Diminished: tense",
            Quality::Aug => "Augmented: dreamy, unsettled",
            Quality::Sus2 => "Suspended 2nd: open, airy",
            Quality::Sus4 => "Suspended 4th: wants to resolve",
            Quality::Power => "Power chord: root + fifth (rock)",
            Quality::Dom7 => "Dominant 7th: bluesy, pulls onward",
            Quality::Maj7 => "Major 7th: soft, wistful",
            Quality::Min7 => "Minor 7th: mellow",
            Quality::HalfDim7 => "Half-diminished 7th",
            Quality::Dim7 => "Diminished 7th: dramatic",
            Quality::MinMaj7 => "Minor-major 7th: film noir",
            Quality::Add9 => "Add 9: shimmering",
            Quality::MinAdd9 => "Minor add 9: bittersweet",
            Quality::Six => "6th: sweet, retro",
        }
    }
}

/// A chord relative to a key: root in semitones above the tonic, plus quality.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Chord {
    pub root: u8,
    pub quality: Quality,
}

impl Chord {
    pub const fn new(root: u8, quality: Quality) -> Self {
        Self {
            root: root % 12,
            quality,
        }
    }
}

/// Which chord note is lowest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Inversion {
    /// Whichever moves least from the last chord (smooth "voice leading").
    Auto,
    Root,
    First,
    Second,
}

/// How a chord's notes are laid out.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Voicing {
    /// MIDI note the chord sits around (60 = middle C).
    pub center: u8,
    /// Spread the notes over more than an octave (sounds bigger, less muddy).
    pub open: bool,
    /// Add the root an octave or so below (a left hand / bass note).
    pub bass: bool,
    pub inversion: Inversion,
}

impl Default for Voicing {
    fn default() -> Self {
        Self {
            center: 60,
            open: false,
            bass: false,
            inversion: Inversion::Auto,
        }
    }
}

/// The MIDI notes for `chord` in `key`, low to high. With `previous` (the last
/// chord's notes), Auto picks the inversion that moves the fewest semitones.
pub fn voice(key: Key, chord: Chord, previous: Option<&[u8]>, v: &Voicing) -> Vec<u8> {
    let root_pc = (key.tonic + chord.root) % 12;
    let intervals = chord.quality.intervals();
    // Power chords stay in root position (that's what makes them power chords).
    let power = chord.quality == Quality::Power;
    // The chord tones above the root within an octave, in order (a 9th counts as
    // a 2nd for building inversions, then goes back on top).
    let mut tones: Vec<u8> = intervals.iter().map(|&i| i % 12).collect();
    tones.dedup();
    let center = v.center.clamp(24, 108) as i32;

    let mut best: Option<(f32, Vec<u8>)> = None;
    let inversions = if power { 1 } else { tones.len() };
    for inv in 0..inversions {
        let wanted = match v.inversion {
            Inversion::Auto => true,
            Inversion::Root => inv == 0,
            Inversion::First => inv == 1 % inversions,
            Inversion::Second => inv == 2 % inversions,
        };
        if !wanted && !power {
            continue;
        }
        for octave in -2..=2 {
            let base = center - 12 + octave * 12;
            let lowest = base - base.rem_euclid(12) + root_pc as i32;
            let mut notes = stack(lowest, intervals, inv, power);
            if v.open {
                open_up(&mut notes);
            }
            if notes.iter().any(|&n| !(12..=120).contains(&n)) {
                continue;
            }
            let mean = notes.iter().sum::<i32>() as f32 / notes.len() as f32;
            let off_center = (mean - center as f32).abs();
            let score = match previous.filter(|p| !p.is_empty()) {
                Some(prev) if v.inversion == Inversion::Auto => {
                    movement(&notes, prev) + 0.3 * off_center
                }
                // The first chord: root position unless asked otherwise.
                _ => off_center + if inv == 0 { 0.0 } else { 4.0 },
            };
            if best.as_ref().is_none_or(|(s, _)| score < *s) {
                best = Some((score, notes.iter().map(|&n| n as u8).collect()));
            }
        }
    }
    let mut notes = best.map(|b| b.1).unwrap_or_default();
    if v.bass
        && let Some(&low) = notes.first()
    {
        // The root, at least a fifth below the chord.
        let mut b = low as i32 - 7;
        while b.rem_euclid(12) != root_pc as i32 {
            b -= 1;
        }
        if b >= 12 {
            notes.insert(0, b as u8);
        }
    }
    notes
}

/// Chord notes from `lowest` (the root's pitch) in inversion `inv`: tones rotated
/// so the inv-th is lowest, each stacked above the last. Extensions (9ths) on top.
fn stack(lowest_root: i32, intervals: &[u8], inv: usize, power: bool) -> Vec<i32> {
    if power {
        return intervals.iter().map(|&i| lowest_root + i as i32).collect();
    }
    let core: Vec<i32> = intervals
        .iter()
        .filter(|&&i| i < 12)
        .map(|&i| i as i32)
        .collect();
    let ext: Vec<i32> = intervals
        .iter()
        .filter(|&&i| i >= 12)
        .map(|&i| i as i32)
        .collect();
    let n = core.len();
    let mut notes = Vec::with_capacity(intervals.len());
    let mut last = i32::MIN;
    for k in 0..n {
        let i = core[(inv + k) % n];
        let mut note = lowest_root + i;
        while note <= last {
            note += 12;
        }
        notes.push(note);
        last = note;
    }
    for i in ext {
        let mut note = lowest_root + i;
        while note <= last {
            note += 12;
        }
        notes.push(note);
        last = note;
    }
    notes
}

/// Spread a close chord: the second note from the top goes down an octave (a
/// "drop 2"); for three notes, the middle one goes up an octave.
fn open_up(notes: &mut [i32]) {
    match notes.len() {
        3 => notes[1] += 12,
        n if n >= 4 => notes[n - 2] -= 12,
        _ => {}
    }
    notes.sort_unstable();
}

/// How far the voices move from `prev` to `next` (semitones): each new note to the
/// nearest old one, plus each old note to the nearest new one.
fn movement(next: &[i32], prev: &[u8]) -> f32 {
    let nearest = |n: i32, set: &mut dyn Iterator<Item = i32>| {
        set.map(|p| (n - p).abs()).min().unwrap_or(0) as f32
    };
    let a: f32 = next
        .iter()
        .map(|&n| nearest(n, &mut prev.iter().map(|&p| p as i32)))
        .sum();
    let b: f32 = prev
        .iter()
        .map(|&p| nearest(p as i32, &mut next.iter().copied()))
        .sum();
    (a + b) * 0.5
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(key: Key, chords: &[Chord]) -> Vec<String> {
        chords.iter().map(|&c| key.chord_name(c)).collect()
    }

    #[test]
    fn diatonic_chords() {
        let c = Key::new(0, Scale::Major);
        assert_eq!(
            names(c, &c.diatonic(false)),
            ["C", "Dm", "Em", "F", "G", "Am", "Bdim"]
        );
        assert_eq!(
            names(c, &c.diatonic(true)),
            ["Cmaj7", "Dm7", "Em7", "Fmaj7", "G7", "Am7", "Bm7b5"]
        );
        let a = Key::new(9, Scale::Minor);
        assert_eq!(
            names(a, &a.diatonic(false)),
            ["Am", "Bdim", "C", "Dm", "Em", "F", "G"]
        );
        let harmonic = Key::new(9, Scale::HarmonicMinor);
        assert_eq!(harmonic.chord_name(harmonic.diatonic(false)[4]), "E");
        let d_dorian = Key::new(2, Scale::Dorian);
        assert_eq!(d_dorian.chord_name(d_dorian.diatonic(false)[3]), "G");
        let e_spanish = Key::new(4, Scale::PhrygianDominant);
        assert_eq!(
            names(e_spanish, &e_spanish.diatonic(false)[..3]),
            ["E", "F", "G#dim"]
        );
    }

    #[test]
    fn flats_and_sharps_follow_the_key() {
        assert_eq!(Key::new(5, Scale::Major).note_name(10), "Bb");
        assert_eq!(Key::new(2, Scale::Minor).note_name(10), "Bb", "D minor");
        assert_eq!(Key::new(7, Scale::Major).note_name(6), "F#");
        assert_eq!(Key::new(4, Scale::Minor).note_name(6), "F#", "E minor");
        assert_eq!(Key::new(10, Scale::Major).name(), "Bb major");
    }

    #[test]
    fn roman_numerals() {
        let c = Key::new(0, Scale::Major);
        let n = |k: Key, root, q| k.numeral(Chord::new(root, q));
        assert_eq!(n(c, 9, Quality::Minor), "vi");
        assert_eq!(n(c, 10, Quality::Major), "bVII");
        assert_eq!(n(c, 7, Quality::Dom7), "V7");
        assert_eq!(n(c, 11, Quality::Dim), "vii°");
        assert_eq!(n(c, 5, Quality::Minor), "iv");
        let a = Key::new(9, Scale::Minor);
        assert_eq!(
            n(a, 10, Quality::Major),
            "VII",
            "G in A minor is in the scale"
        );
        assert_eq!(n(a, 8, Quality::Major), "VI");
        assert_eq!(n(a, 1, Quality::Major), "bII");
        assert_eq!(n(c, 6, Quality::Major), "#IV");
        assert_eq!(
            n(Key::new(2, Scale::Mixolydian), 10, Quality::Major),
            "bVII"
        );
        assert_eq!(n(Key::new(2, Scale::Dorian), 5, Quality::Major), "IV");
        let e_spanish = Key::new(4, Scale::PhrygianDominant);
        assert_eq!(n(e_spanish, 1, Quality::Major), "bII");
        assert_eq!(n(e_spanish, 3, Quality::Major), "bIII");
    }

    #[test]
    fn borrowed_chords_are_outside_the_scale() {
        let c = Key::new(0, Scale::Major);
        let b = names(c, &c.borrowed());
        assert_eq!(b, ["Bb", "Fm", "Ab", "Eb", "D", "E"]);
        let a = Key::new(9, Scale::Minor);
        assert_eq!(names(a, &a.borrowed()), ["E", "D", "Bb", "A", "E7", "B"]);
    }

    #[test]
    fn chord_functions() {
        let c = Key::new(0, Scale::Major);
        let f = |root, q| c.function(Chord::new(root, q));
        assert_eq!(f(0, Quality::Major), Function::Tonic);
        assert_eq!(f(9, Quality::Minor), Function::Tonic);
        assert_eq!(f(5, Quality::Major), Function::Subdominant);
        assert_eq!(f(7, Quality::Dom7), Function::Dominant);
        assert_eq!(f(10, Quality::Major), Function::Borrowed);
        assert_eq!(
            f(2, Quality::Major),
            Function::Borrowed,
            "D major has an F#"
        );
        let a = Key::new(9, Scale::Minor);
        assert_eq!(
            a.function(Chord::new(7, Quality::Major)),
            Function::Borrowed
        );
        let harmonic = Key::new(9, Scale::HarmonicMinor);
        assert_eq!(
            harmonic.function(Chord::new(7, Quality::Major)),
            Function::Dominant
        );
    }

    #[test]
    fn voice_leading_moves_smoothly() {
        let c = Key::new(0, Scale::Major);
        let v = Voicing::default();
        let first = voice(c, Chord::new(0, Quality::Major), None, &v);
        assert_eq!(first, [60, 64, 67], "root position near middle C");
        let mut prev = first;
        // I - IV - V - vi - IV - I: each voice moves about a step at most (F to G
        // share no notes, so that change moves ~2 semitones per voice), and the
        // chords don't wander up or down the keyboard.
        for (root, q) in [
            (5, Quality::Major),
            (7, Quality::Major),
            (9, Quality::Minor),
            (5, Quality::Major),
            (0, Quality::Major),
        ] {
            let next = voice(c, Chord::new(root, q), Some(&prev), &v);
            let moved = movement(&next.iter().map(|&n| n as i32).collect::<Vec<_>>(), &prev);
            assert!(moved <= 6.0, "{prev:?} -> {next:?} moved {moved}");
            assert!(next.iter().all(|&n| (52..=72).contains(&n)), "{next:?}");
            // Root position would jump: C (60 64 67) to F (65 69 72) moves 15.
            prev = next;
        }
    }

    #[test]
    fn inversions_spread_bass_and_power_chords() {
        let c = Key::new(0, Scale::Major);
        let chord = Chord::new(0, Quality::Major);
        let with = |f: fn(&mut Voicing)| {
            let mut v = Voicing::default();
            f(&mut v);
            voice(c, chord, None, &v)
        };
        assert_eq!(
            with(|v| v.inversion = Inversion::First)[0] % 12,
            4,
            "E lowest"
        );
        assert_eq!(
            with(|v| v.inversion = Inversion::Second)[0] % 12,
            7,
            "G lowest"
        );
        let open = with(|v| v.open = true);
        assert_eq!(open.len(), 3);
        assert!(
            open[2] - open[0] > 12,
            "spread over more than an octave: {open:?}"
        );
        let bass = with(|v| v.bass = true);
        assert_eq!(bass.len(), 4);
        assert_eq!(bass[0] % 12, 0);
        assert!(bass[1] - bass[0] >= 7);
        let power = voice(c, Chord::new(4, Quality::Power), None, &Voicing::default());
        assert_eq!(power.iter().map(|n| n % 12).collect::<Vec<_>>(), [4, 11, 4]);
        // A 9th goes on top.
        let add9 = voice(c, Chord::new(0, Quality::Add9), None, &Voicing::default());
        assert_eq!(*add9.last().unwrap() % 12, 2);
        assert!(add9.windows(2).all(|w| w[0] < w[1]));
    }
}
