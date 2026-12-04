//! Reading SFZ files: the subset that sampled drum kits use.
//!
//! SFZ is a plain-text format for sampled instruments. Lines like
//! `<region> sample=snare/hit_v3.wav key=38 lovel=96 hivel=127` say which recording
//! plays for which note and velocity. Settings are inherited downwards: `<global>`
//! applies to everything, `<master>` and `<group>` to the regions after them, and a
//! `<region>` adds its own. Kits also use `#define $NAME value` (text substitution)
//! and `#include "file.sfz"` (to split big mappings into files).
//!
//! Supported: sample, key / lokey / hikey / pitch_keycenter / pitch_keytrack,
//! lovel / hivel, seq_length / seq_position (round robin), lorand / hirand (random
//! alternatives), group / off_by / off_mode (choke: a closed hi-hat cutting off an
//! open one), volume, amplitude, amp_veltrack, tune, transpose, offset, end, and
//! `<control>` default_path / note_offset. Anything else is reported and ignored.

use std::collections::BTreeSet;

/// One sample mapping, with everything it inherited filled in.
#[derive(Debug, Clone, PartialEq)]
pub struct Region {
    /// Path as written in the file (with `default_path` in front), `/` separators.
    pub sample: String,
    pub lokey: u8,
    pub hikey: u8,
    pub keycenter: u8,
    /// Pitch change per key away from `keycenter`, in cents (drums: usually 0).
    pub keytrack: f32,
    pub lovel: u8,
    pub hivel: u8,
    /// Round robin: of every `seq_length` hits on a key, this region plays the
    /// `seq_position`-th (1-based).
    pub seq_length: u32,
    pub seq_position: u32,
    /// Plays when a random number 0..1 falls in `lorand..hirand`.
    pub lorand: f32,
    pub hirand: f32,
    pub group: i64,
    /// Stops (chokes) when a region of this group starts.
    pub off_by: Option<i64>,
    /// Choke fast (a few ms) rather than with a short release.
    pub off_fast: bool,
    pub volume_db: f32,
    /// `amplitude`, as a fraction (the file says percent).
    pub amplitude: f32,
    /// How much velocity changes the level, 0..1 (the file says percent).
    pub veltrack: f32,
    pub tune_cents: f32,
    pub transpose: i32,
    /// First and (optional) last sample frame to play.
    pub offset: u64,
    pub end: Option<u64>,
}

impl Default for Region {
    fn default() -> Self {
        Self {
            sample: String::new(),
            lokey: 0,
            hikey: 127,
            keycenter: 60,
            keytrack: 100.0,
            lovel: 1,
            hivel: 127,
            seq_length: 1,
            seq_position: 1,
            lorand: 0.0,
            hirand: 1.0,
            group: 0,
            off_by: None,
            off_fast: true,
            volume_db: 0.0,
            amplitude: 1.0,
            veltrack: 1.0,
            tune_cents: 0.0,
            transpose: 0,
            offset: 0,
            end: None,
        }
    }
}

/// What was read: the regions, plus things worth telling the user.
#[derive(Debug, Default)]
pub struct Parsed {
    pub regions: Vec<Region>,
    pub warnings: Vec<String>,
}

/// Opcodes that drum kits use but that don't change what we play (envelopes we
/// don't need for one-shots, panning on a mono instrument...): ignored quietly.
const QUIET: &[&str] = &[
    "pan",
    "position",
    "width",
    "loop_mode",
    "trigger",
    "ampeg_attack",
    "ampeg_hold",
    "ampeg_decay",
    "ampeg_sustain",
    "ampeg_release",
    "ampeg_delay",
    "polyphony",
    "note_polyphony",
    "output",
    "label_cc",
    "sw_label",
    "group_label",
    "master_label",
    "global_label",
    "region_label",
    "octave_offset",
    "pitch_random",
    "amp_random",
    "seq",
];

#[derive(Clone, Copy, PartialEq)]
enum Header {
    None,
    Control,
    Global,
    Master,
    Group,
    Region,
    /// `<curve>`, `<effect>`, `<midi>`...: opcodes skipped.
    Other,
}

/// Read SFZ `text`. `include(path)` returns the text of an `#include`d file.
pub fn parse(
    text: &str,
    include: &mut dyn FnMut(&str) -> Result<String, String>,
) -> Result<Parsed, String> {
    let mut defines: Vec<(String, String)> = Vec::new();
    let mut source = String::new();
    expand(text, include, &mut defines, &mut source, 0)?;

    let mut parsed = Parsed::default();
    let mut ignored: BTreeSet<String> = BTreeSet::new();
    let mut header = Header::None;
    // Opcodes at each level (later ones win).
    let mut control: Vec<(String, String)> = Vec::new();
    let mut global: Vec<(String, String)> = Vec::new();
    let mut master: Vec<(String, String)> = Vec::new();
    let mut group: Vec<(String, String)> = Vec::new();
    let mut region: Option<Vec<(String, String)>> = None;

    let finish_region = |region: &mut Option<Vec<(String, String)>>,
                         control: &[(String, String)],
                         levels: [&[(String, String)]; 3],
                         parsed: &mut Parsed,
                         ignored: &mut BTreeSet<String>| {
        let Some(own) = region.take() else { return };
        let all = levels.iter().flat_map(|l| l.iter()).chain(own.iter());
        match build_region(all, control, ignored) {
            Ok(Some(r)) => parsed.regions.push(r),
            Ok(None) => {}
            Err(e) => parsed.warnings.push(e),
        }
    };

    for item in tokens(&source) {
        match item {
            Token::Header(name) => {
                finish_region(
                    &mut region,
                    &control,
                    [&global, &master, &group],
                    &mut parsed,
                    &mut ignored,
                );
                header = match name.as_str() {
                    "control" => Header::Control,
                    "global" => {
                        global.clear();
                        master.clear();
                        group.clear();
                        Header::Global
                    }
                    "master" => {
                        master.clear();
                        group.clear();
                        Header::Master
                    }
                    "group" => {
                        group.clear();
                        Header::Group
                    }
                    "region" => {
                        region = Some(Vec::new());
                        Header::Region
                    }
                    _ => Header::Other,
                };
            }
            Token::Opcode(key, value) => {
                let pair = (key, value);
                match header {
                    Header::Control => control.push(pair),
                    Header::Global => global.push(pair),
                    Header::Master => master.push(pair),
                    Header::Group => group.push(pair),
                    Header::Region => {
                        if let Some(r) = region.as_mut() {
                            r.push(pair);
                        }
                    }
                    Header::None | Header::Other => {}
                }
            }
        }
    }
    finish_region(
        &mut region,
        &control,
        [&global, &master, &group],
        &mut parsed,
        &mut ignored,
    );
    if !ignored.is_empty() {
        let list: Vec<_> = ignored.into_iter().collect();
        parsed.warnings.push(format!(
            "Ignored settings this player doesn't use: {}",
            list.join(", ")
        ));
    }
    Ok(parsed)
}

/// Strip comments, follow `#include`s and apply `#define`s, into `out`.
fn expand(
    text: &str,
    include: &mut dyn FnMut(&str) -> Result<String, String>,
    defines: &mut Vec<(String, String)>,
    out: &mut String,
    depth: usize,
) -> Result<(), String> {
    if depth > 16 {
        return Err("#include nested too deeply (does a file include itself?)".into());
    }
    let text = strip_block_comments(text);
    for line in text.lines() {
        let line = match line.find("//") {
            Some(i) => &line[..i],
            None => line,
        };
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("#define") {
            let mut parts = rest.split_whitespace();
            if let (Some(name), Some(value)) = (parts.next(), parts.next()) {
                defines.retain(|(n, _)| n != name);
                defines.push((name.to_string(), value.to_string()));
                // Longest names first, so $KICK2 isn't replaced as $KICK + "2".
                defines.sort_by_key(|(n, _)| std::cmp::Reverse(n.len()));
            }
            continue;
        }
        let line = substitute(line, defines);
        if let Some(rest) = line.trim().strip_prefix("#include") {
            let name = rest.trim().trim_matches('"');
            let included = include(name)?;
            expand(&included, include, defines, out, depth + 1)?;
            continue;
        }
        out.push_str(&line);
        out.push('\n');
    }
    Ok(())
}

fn strip_block_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        match rest[start + 2..].find("*/") {
            Some(end) => rest = &rest[start + 2 + end + 2..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

fn substitute(line: &str, defines: &[(String, String)]) -> String {
    let mut line = line.to_string();
    if line.contains('$') {
        for (name, value) in defines {
            line = line.replace(name.as_str(), value);
        }
    }
    line
}

enum Token {
    Header(String),
    Opcode(String, String),
}

/// Headers and `key=value` pairs. A value runs until the next opcode or header, so
/// sample paths may contain spaces.
fn tokens(source: &str) -> Vec<Token> {
    let mut out = Vec::new();
    for line in source.lines() {
        let mut rest = line;
        while !rest.trim().is_empty() {
            let r = rest.trim_start();
            if let Some(after) = r.strip_prefix('<') {
                let end = after.find('>').unwrap_or(after.len());
                out.push(Token::Header(after[..end].trim().to_lowercase()));
                rest = after.get(end + 1..).unwrap_or("");
                continue;
            }
            // An opcode: name '=' value.
            let Some(eq) = r.find('=') else { break };
            let key = r[..eq].trim().to_lowercase();
            let after = &r[eq + 1..];
            let end = next_item(after);
            out.push(Token::Opcode(key, after[..end].trim().to_string()));
            rest = &after[end..];
        }
    }
    out
}

/// Where the next opcode (` name=`) or header (`<`) starts in `s`, else its end.
fn next_item(s: &str) -> usize {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            return i;
        }
        if bytes[i].is_ascii_whitespace() {
            // Whitespace, then an identifier, then '=': the next opcode.
            let mut j = i;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            let start = j;
            while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                j += 1;
            }
            if j > start && j < bytes.len() && bytes[j] == b'=' {
                return i;
            }
            if j < bytes.len() && bytes[j] == b'<' {
                return i;
            }
            i = j.max(i + 1);
            continue;
        }
        i += 1;
    }
    bytes.len()
}

/// A note as a number (36) or name (c2, f#3, eb4; c4 = 60).
pub fn parse_note(s: &str) -> Option<u8> {
    let s = s.trim();
    if let Ok(n) = s.parse::<i32>() {
        return u8::try_from(n).ok().filter(|&n| n <= 127);
    }
    let lower = s.to_lowercase();
    let mut chars = lower.chars().peekable();
    let base = match chars.next()? {
        'c' => 0,
        'd' => 2,
        'e' => 4,
        'f' => 5,
        'g' => 7,
        'a' => 9,
        'b' => 11,
        _ => return None,
    };
    let mut pc = base;
    match chars.peek() {
        Some('#') => {
            pc += 1;
            chars.next();
        }
        Some('b') => {
            pc -= 1;
            chars.next();
        }
        _ => {}
    }
    let octave: i32 = chars.collect::<String>().parse().ok()?;
    let n = (octave + 1) * 12 + pc;
    u8::try_from(n).ok().filter(|&n| n <= 127)
}

fn build_region<'a>(
    opcodes: impl Iterator<Item = &'a (String, String)>,
    control: &[(String, String)],
    ignored: &mut BTreeSet<String>,
) -> Result<Option<Region>, String> {
    let mut r = Region::default();
    let mut default_path = String::new();
    let mut note_offset = 0i32;
    for (k, v) in control {
        match k.as_str() {
            "default_path" => default_path = v.replace('\\', "/"),
            "note_offset" => note_offset = v.parse().unwrap_or(0),
            _ => {
                ignored.insert(k.clone());
            }
        }
    }
    let mut sample = None;
    let mut keycenter_set = false;
    let note = |v: &str| -> Result<u8, String> {
        parse_note(v)
            .map(|n| (n as i32 + note_offset).clamp(0, 127) as u8)
            .ok_or_else(|| format!("not a note: {v}"))
    };
    let num = |v: &str| -> Result<f32, String> {
        v.parse::<f32>().map_err(|_| format!("not a number: {v}"))
    };
    for (k, v) in opcodes {
        match k.as_str() {
            "sample" => sample = Some(v.replace('\\', "/")),
            "key" => {
                let n = note(v)?;
                r.lokey = n;
                r.hikey = n;
                if !keycenter_set {
                    r.keycenter = n;
                }
            }
            "lokey" => r.lokey = note(v)?,
            "hikey" => r.hikey = note(v)?,
            "pitch_keycenter" => {
                r.keycenter = note(v)?;
                keycenter_set = true;
            }
            "pitch_keytrack" => r.keytrack = num(v)?,
            "lovel" => r.lovel = num(v)?.clamp(0.0, 127.0) as u8,
            "hivel" => r.hivel = num(v)?.clamp(0.0, 127.0) as u8,
            "seq_length" => r.seq_length = num(v)?.max(1.0) as u32,
            "seq_position" => r.seq_position = num(v)?.max(1.0) as u32,
            "lorand" => r.lorand = num(v)?,
            "hirand" => r.hirand = num(v)?,
            "group" => r.group = num(v)? as i64,
            "off_by" => r.off_by = Some(num(v)? as i64),
            "off_mode" => r.off_fast = !v.eq_ignore_ascii_case("normal"),
            "volume" => r.volume_db = num(v)?,
            "amplitude" => r.amplitude = num(v)? / 100.0,
            "amp_veltrack" => r.veltrack = (num(v)? / 100.0).clamp(-1.0, 1.0),
            "tune" => r.tune_cents = num(v)?,
            "transpose" => r.transpose = num(v)? as i32,
            "offset" => r.offset = num(v)?.max(0.0) as u64,
            "end" => r.end = Some(num(v)?.max(0.0) as u64),
            other if QUIET.contains(&other) => {}
            other => {
                ignored.insert(other.to_string());
            }
        }
    }
    let Some(sample) = sample else {
        return Ok(None); // e.g. a region using a built-in sine: nothing to play
    };
    if sample.starts_with('*') {
        return Ok(None); // generators (*sine, *noise...)
    }
    r.sample = format!("{default_path}{sample}");
    Ok(Some(r))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Parsed {
        parse(text, &mut |name| Err(format!("no {name}"))).unwrap()
    }

    #[test]
    fn notes_by_number_and_name() {
        assert_eq!(parse_note("36"), Some(36));
        assert_eq!(parse_note("c4"), Some(60));
        assert_eq!(parse_note("C1"), Some(24));
        assert_eq!(parse_note("f#2"), Some(42));
        assert_eq!(parse_note("eb4"), Some(63));
        assert_eq!(parse_note("c-1"), Some(0));
        assert_eq!(parse_note("h2"), None);
        assert_eq!(parse_note("200"), None);
    }

    #[test]
    fn regions_inherit_from_global_and_group() {
        let p = read(
            "<control> default_path=Samples\\
             <global> amp_veltrack=50 volume=-3
             <group> key=38 seq_length=2
             <region> sample=snare/rr1 soft.wav hivel=63 seq_position=1
             <region> sample=snare\\rr2 soft.wav hivel=63 seq_position=2 volume=-1
             <group> key=c2
             <region> sample=kick.wav lovel=64",
        );
        assert_eq!(p.regions.len(), 3);
        let a = &p.regions[0];
        assert_eq!(
            a.sample, "Samples/snare/rr1 soft.wav",
            "spaces and default_path"
        );
        assert_eq!((a.lokey, a.hikey, a.keycenter), (38, 38, 38));
        assert_eq!((a.lovel, a.hivel), (1, 63));
        assert_eq!((a.seq_length, a.seq_position), (2, 1));
        assert_eq!(a.veltrack, 0.5);
        assert_eq!(a.volume_db, -3.0);
        let b = &p.regions[1];
        assert_eq!(b.sample, "Samples/snare/rr2 soft.wav", "backslashes");
        assert_eq!(b.volume_db, -1.0, "the region's own setting wins");
        let c = &p.regions[2];
        assert_eq!(
            (c.lokey, c.seq_length, c.lovel),
            (36, 1, 64),
            "new group resets"
        );
    }

    #[test]
    fn comments_defines_and_includes() {
        let mut include = |name: &str| match name {
            "hats.sfz" => Ok("<region> sample=$HAT.wav key=$HATKEY group=1 // closed\n".into()),
            _ => Err(format!("no {name}")),
        };
        let p = parse(
            "/* a kit\n spread over lines */\n#define $HATKEY 42\n#define $HAT hh_closed\n\
             #include \"hats.sfz\"\n<region> sample=open.wav key=46 off_by=1 off_mode=normal",
            &mut include,
        )
        .unwrap();
        assert_eq!(p.regions.len(), 2);
        assert_eq!(p.regions[0].sample, "hh_closed.wav");
        assert_eq!((p.regions[0].lokey, p.regions[0].group), (42, 1));
        assert_eq!(p.regions[1].off_by, Some(1));
        assert!(!p.regions[1].off_fast);
        let missing = parse("#include \"nope.sfz\"", &mut include);
        assert!(missing.is_err());
    }

    #[test]
    fn unknown_settings_are_reported_once() {
        let p = read(
            "<region> sample=a.wav key=36 fil_type=lpf_2p cutoff=500 pan=20\n\
             <region> sample=b.wav key=38 cutoff=900",
        );
        assert_eq!(p.regions.len(), 2);
        assert_eq!(p.warnings.len(), 1);
        assert!(p.warnings[0].contains("cutoff") && p.warnings[0].contains("fil_type"));
        assert!(!p.warnings[0].contains("pan"), "pan is ignored quietly");
    }

    #[test]
    fn bad_values_skip_the_region_with_a_warning() {
        let p = read("<region> sample=a.wav key=zz\n<region> sample=b.wav key=40");
        assert_eq!(p.regions.len(), 1);
        assert_eq!(p.warnings.len(), 1);
    }
}
