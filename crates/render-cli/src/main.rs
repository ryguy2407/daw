//! Offline renderer: produces WAV files so sounds can be checked without live audio.
//!
//!     cargo run -p render-cli -- tone --freq 440 --out tone.wav
//!     cargo run -p render-cli -- instrument subtractive --preset "Fat Bass" --out bass.wav
//!     cargo run -p render-cli -- instrument subtractive --midi riff.mid --out riff.wav
//!     cargo run -p render-cli -- demo-midi --out demo.mid
//!     cargo run -p render-cli -- test-voice --out voice.wav     (also writes voice.mid)
//!     cargo run -p render-cli -- instrument vocoder --input voice.wav --midi voice.mid --out robot.wav
//!     cargo run -p render-cli -- audio-loop --input voice.wav --out loop.wav
//!     cargo run -p render-cli -- effect filter --preset Wobble --out wobble.wav
//!     cargo run -p render-cli -- demo-project --out renders/projects
//!     cargo run -p render-cli -- project renders/projects/Demo/Demo.dawset --out demo.wav
//!     cargo run -p render-cli -- project renders/projects/Demo/Demo.dawset --arrangement --out song.wav
//!     cargo run -p render-cli -- list
//!     cargo run -p render-cli -- check some.wav

mod analysis;
mod audio_loop;
mod chords;
mod clicks;
mod effect;
mod groove;
mod kit;
mod pattern;
mod session;
mod set;
mod song;
mod voice;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use analysis::Report;
use clap::{Parser, Subcommand};
use engine::{Host, HostShared, PresetFile, TestTone, ToneParams, Unit, apply_preset};
use instruments::{INSTRUMENTS, InstrumentInfo};
use song::{Event, Song};

// Same allocation checker as the app: rendering runs the exact code the audio thread
// runs, so if it allocates, debug renders abort here too and we catch it in WSL/CI.
#[cfg(debug_assertions)]
#[global_allocator]
static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;

/// Same block size a sound card typically asks for, so we exercise the same code path.
const BLOCK: usize = 512;

#[derive(Parser)]
#[command(name = "render", about = "Render instruments and effects to WAV files")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Render the sine test tone (fades in, holds, fades out).
    Tone {
        /// Frequency in Hz.
        #[arg(long, default_value_t = 440.0)]
        freq: f32,
        /// Volume in dB (0 = full scale).
        #[arg(long, default_value_t = -12.0, allow_negative_numbers = true)]
        volume: f32,
        /// Length in seconds.
        #[arg(long, default_value_t = 2.0)]
        seconds: f32,
        #[arg(long, default_value_t = 48_000)]
        sample_rate: u32,
        /// Output WAV file.
        #[arg(long, short)]
        out: PathBuf,
    },
    /// Render an instrument playing a MIDI file, or the built-in demo pattern.
    Instrument {
        /// Instrument id (see `render list`).
        id: String,
        /// Preset name, a saved preset .json file, or "all" to render every built-in
        /// preset into the --out directory.
        /// Without it, the instrument's default settings are used.
        #[arg(long, short)]
        preset: Option<String>,
        /// Play this MIDI file (.mid) instead of the demo pattern. All tracks and
        /// channels are merged; the file's own tempo is used.
        #[arg(long, short)]
        midi: Option<PathBuf>,
        /// Feed this WAV into the instrument's audio input, as if it were the mic (for
        /// vocoders etc.). Mixed to mono and converted to --sample-rate if needed. The
        /// render lasts until both the notes and the input have finished.
        #[arg(long, short)]
        input: Option<PathBuf>,
        /// Shift the notes up or down in semitones (e.g. -24 for bass sounds).
        #[arg(long, default_value_t = 0, allow_negative_numbers = true)]
        transpose: i32,
        /// Play this sampled kit (.sfz), for instruments that can (drums, drummer).
        #[arg(long, short)]
        kit: Option<PathBuf>,
        /// Tempo of the demo pattern in BPM [default: 120].
        #[arg(long)]
        tempo: Option<f64>,
        /// Silence after the last note, for the release to finish.
        #[arg(long, default_value_t = 2.5)]
        tail: f64,
        #[arg(long, default_value_t = 48_000)]
        sample_rate: u32,
        /// Output WAV file (or directory, with --preset all).
        #[arg(long, short)]
        out: PathBuf,
    },
    /// The beat generator on the Drums kit: a WAV plus the same beat as a .mid file.
    /// With --grid, nine beats from sparse to dense and simple to complex.
    Groove {
        /// Sparse (0) to dense (1).
        #[arg(long, default_value_t = 0.5)]
        density: f32,
        /// Simple (0) to complex (1).
        #[arg(long, default_value_t = 0.3)]
        complexity: f32,
        /// No fills (0), a fill every 8 bars (up to 0.5), every 4 bars (above).
        #[arg(long, default_value_t = 0.5)]
        fills: f32,
        /// Tiny timing and velocity differences, like a person (0..1).
        #[arg(long, default_value_t = 0.5)]
        humanize: f32,
        /// Push the off-beat 16ths late (1 = triplet shuffle).
        #[arg(long, default_value_t = 0.0)]
        swing: f32,
        /// Keep time on the ride instead of the hi-hat.
        #[arg(long)]
        ride: bool,
        /// Another take gives different choices with the same settings.
        #[arg(long, default_value_t = 0)]
        take: u32,
        #[arg(long, default_value_t = 8)]
        bars: u32,
        #[arg(long, default_value_t = 120.0)]
        tempo: f64,
        /// Drums preset.
        #[arg(long, short)]
        preset: Option<String>,
        /// Render the 3x3 grid of density x complexity into the --out directory.
        #[arg(long)]
        grid: bool,
        #[arg(long, default_value_t = 48_000)]
        sample_rate: u32,
        /// Output WAV file (or directory, with --grid).
        #[arg(long, short)]
        out: PathBuf,
    },
    /// Play the demo pattern (subtractive synth), a MIDI file or an input WAV through
    /// an effect. Also writes the sound without the effect (`<out>-dry.wav`).
    Effect {
        /// Effect id (see `render list`).
        id: String,
        /// Preset name, or "all" to render every preset into the --out directory.
        #[arg(long, short)]
        preset: Option<String>,
        /// Play this MIDI file instead of the demo pattern.
        #[arg(long, short)]
        midi: Option<PathBuf>,
        /// Put this WAV through the effect instead of the synth.
        #[arg(long, short)]
        input: Option<PathBuf>,
        /// Shift the notes up or down in semitones.
        #[arg(long, default_value_t = 0, allow_negative_numbers = true)]
        transpose: i32,
        /// Silence after the end, for the sound (and effect) to ring out.
        #[arg(long, default_value_t = 2.5)]
        tail: f64,
        #[arg(long, default_value_t = 48_000)]
        sample_rate: u32,
        /// Output WAV file (or directory, with --preset all).
        #[arg(long, short)]
        out: PathBuf,
    },
    /// Export scenes of a saved set (.dawset) to a WAV, like the app's Export, and
    /// check it.
    Project {
        /// The set file.
        file: PathBuf,
        /// Scene to play (from 1). Without it: every scene with clips, in order.
        #[arg(long, short)]
        scene: Option<usize>,
        /// Bars per scene [default: each scene's longest clip].
        #[arg(long, short)]
        bars: Option<u32>,
        /// Export the Arrangement View timeline instead of scenes.
        #[arg(long, short, conflicts_with_all = ["scene", "bars"])]
        arrangement: bool,
        #[arg(long, default_value_t = 48_000)]
        sample_rate: u32,
        /// Output .wav file.
        #[arg(long, short)]
        out: PathBuf,
    },
    /// Write the `session` demo (4 tracks, 3 scenes, reverb and delay returns) as a
    /// set to open in the app.
    DemoProject {
        /// Folder to put the Demo project folder in.
        #[arg(long, short)]
        out: PathBuf,
    },
    /// Write the demo pattern as a MIDI file, to open in other music software or
    /// use as a starting point for your own test riffs.
    DemoMidi {
        #[arg(long, default_value_t = 120.0)]
        tempo: f64,
        #[arg(long, default_value_t = 0, allow_negative_numbers = true)]
        transpose: i32,
        /// Output .mid file.
        #[arg(long, short)]
        out: PathBuf,
    },
    /// Write a synthetic test voice (sung and spoken syllables) as a WAV, plus a .mid
    /// next to it with chords to play under it. For testing vocoders.
    TestVoice {
        #[arg(long, default_value_t = 48_000)]
        sample_rate: u32,
        /// Output .wav file.
        #[arg(long, short)]
        out: PathBuf,
    },
    /// Render the metronome clicking through the engine's transport, and check every
    /// click lands on its beat.
    Metronome {
        #[arg(long, default_value_t = 120.0)]
        bpm: f64,
        #[arg(long, default_value_t = 4)]
        beats_per_bar: u32,
        #[arg(long, default_value_t = 4)]
        bars: u32,
        #[arg(long, default_value_t = 48_000)]
        sample_rate: u32,
        /// Output .wav file.
        #[arg(long, short)]
        out: PathBuf,
    },
    /// Render a short scripted Session View performance: four tracks of example clips,
    /// three scenes launched just before the bar line (so they switch on the bar).
    Session {
        #[arg(long, default_value_t = 120.0)]
        bpm: f64,
        /// Mix in the metronome.
        #[arg(long)]
        metronome: bool,
        #[arg(long, default_value_t = 48_000)]
        sample_rate: u32,
        /// Output .wav file.
        #[arg(long, short)]
        out: PathBuf,
    },
    /// Record two bars of an input WAV into an audio clip over a bass line, then loop
    /// it, and check the recording matches the input sample for sample.
    AudioLoop {
        /// The audio to record (e.g. from `test-voice`).
        #[arg(long)]
        input: PathBuf,
        #[arg(long, default_value_t = 120.0)]
        bpm: f64,
        #[arg(long, default_value_t = 48_000)]
        sample_rate: u32,
        /// Output .wav file.
        #[arg(long, short)]
        out: PathBuf,
    },
    /// A Songwriter chord progression played on an instrument, plus a .mid file.
    /// `--preset all` renders every progression into the --out directory.
    Chords {
        /// Progression (start of its name is enough, e.g. "andalusian"), or "all".
        #[arg(long, short, default_value = "I–V–vi–IV")]
        preset: String,
        /// Key (tonic), e.g. C, F#, Bb.
        #[arg(long, short, default_value = "C")]
        key: String,
        /// Scale [default: the progression's own], e.g. minor, dorian.
        #[arg(long)]
        scale: Option<String>,
        /// Rhythm (part of its name), e.g. held, strum, arpeggio, fingerpicking.
        #[arg(long, short, default_value = "quarters")]
        rhythm: String,
        /// Instrument to play it on.
        #[arg(long, short, default_value = "epiano")]
        instrument: String,
        /// That instrument's preset.
        #[arg(long)]
        sound: Option<String>,
        /// MIDI note the chords sit around (60 = middle C).
        #[arg(long, default_value_t = 60)]
        center: u8,
        /// Spread voicing.
        #[arg(long)]
        open: bool,
        /// Add the root below each chord.
        #[arg(long)]
        bass: bool,
        /// How many times to play the progression.
        #[arg(long, default_value_t = 2)]
        repeats: u32,
        /// Also a bassline in this style (part of its name: roots, rock, fifth,
        /// octaves, push, walking, gallop, arpeggio): writes <out>-bass.wav and
        /// <out>-mix.wav.
        #[arg(long)]
        bassline: Option<String>,
        /// Bassline movement: 0 = chord notes only .. 1 = lots of passing notes.
        #[arg(long, default_value_t = 0.4)]
        movement: f32,
        /// Bassline take (another take, other choices).
        #[arg(long, default_value_t = 0)]
        take: u32,
        /// Instrument and preset for the bassline.
        #[arg(long, default_value = "subtractive")]
        bass_instrument: String,
        #[arg(long, default_value = "Fat Bass")]
        bass_sound: String,
        /// Also a melody in this style (part of its name: pop, lyrical, western,
        /// folk, riff): writes <out>-melody.wav and <out>-mix.wav. Uses --take too.
        #[arg(long)]
        melody: Option<String>,
        /// Melody notes: 0 = few, long notes .. 1 = busy.
        #[arg(long, default_value_t = 0.5)]
        density: f32,
        /// Melody leaps: 0 = smooth steps .. 1 = many wide leaps.
        #[arg(long, default_value_t = 0.3)]
        leaps: f32,
        /// MIDI note in the middle of the melody's range (72 = C5).
        #[arg(long, default_value_t = 72)]
        melody_center: u8,
        /// Instrument and preset for the melody.
        #[arg(long, default_value = "fm")]
        melody_instrument: String,
        #[arg(long, default_value = "Whistle")]
        melody_sound: String,
        #[arg(long, default_value_t = 100.0)]
        tempo: f64,
        #[arg(long, default_value_t = 48_000)]
        sample_rate: u32,
        /// Output WAV file (or directory, with --preset all).
        #[arg(long, short)]
        out: PathBuf,
    },
    /// Write a small sampled drum kit (.sfz + WAVs) made from the modelled Drums,
    /// for testing `--kit` and the app's Kit picker.
    DemoKit {
        /// Output directory.
        #[arg(long, short)]
        out: PathBuf,
    },
    /// List instruments, their parameters and presets.
    List,
    /// Analyse an existing WAV file with the same automatic checks.
    Check {
        file: PathBuf,
        /// Also check that the last 100 ms is silent.
        #[arg(long)]
        expect_silent_end: bool,
    },
}

fn main() -> ExitCode {
    let result = match Cli::parse().command {
        Command::Tone {
            freq,
            volume,
            seconds,
            sample_rate,
            out,
        } => render_tone(freq, volume, seconds, sample_rate, &out),
        Command::Instrument {
            id,
            preset,
            midi,
            input,
            transpose,
            kit,
            tempo,
            tail,
            sample_rate,
            out,
        } => {
            let info = instruments::find(&id);
            // An instrument that plays by itself (the Drummer) gets the transport
            // running for 8 bars instead of a demo pattern.
            let plays_itself = info.is_some_and(|i| i.plays_itself()) && midi.is_none();
            let bpm = tempo.unwrap_or(120.0).clamp(20.0, 400.0);
            let song = if plays_itself {
                Ok(Song::from_pattern(&[], bpm))
            } else {
                load_song(
                    midi.as_deref(),
                    transpose,
                    tempo,
                    info.is_some_and(|i| i.drums),
                )
            };
            song.and_then(|song| {
                let input = match input {
                    Some(path) => load_input(&path, sample_rate)?,
                    None => Vec::new(),
                };
                let kit = match kit {
                    Some(path) => Some(load_kit(&path)?),
                    None => None,
                };
                let opts = RenderOptions {
                    song: &song,
                    input: &input,
                    kit,
                    tail,
                    sample_rate,
                    play: plays_itself.then_some((32.0 * 60.0 / bpm, bpm)),
                };
                render_instrument(&id, preset.as_deref(), &opts, &out)
            })
        }
        Command::Effect {
            id,
            preset,
            midi,
            input,
            transpose,
            tail,
            sample_rate,
            out,
        } => load_song(midi.as_deref(), transpose, None, false).and_then(|song| {
            let input = match input {
                Some(path) => load_input(&path, sample_rate)?,
                None => Vec::new(),
            };
            let src = effect::Source {
                song: &song,
                input: &input,
                tail,
                sample_rate,
            };
            effect::render(&id, preset.as_deref(), &src, &out)
        }),
        Command::Project {
            file,
            scene,
            bars,
            arrangement,
            sample_rate,
            out,
        } => set::export(&file, scene, bars, arrangement, sample_rate, &out),
        Command::DemoProject { out } => set::write_demo(&out),
        Command::DemoKit { out } => kit::write(&out),
        Command::Chords {
            preset,
            key,
            scale,
            rhythm,
            instrument,
            sound,
            center,
            open,
            bass,
            repeats,
            bassline,
            movement,
            take,
            bass_instrument,
            bass_sound,
            melody,
            density,
            leaps,
            melody_center,
            melody_instrument,
            melody_sound,
            tempo,
            sample_rate,
            out,
        } => chords::render(
            &chords::Options {
                preset: &preset,
                key: &key,
                scale: scale.as_deref(),
                rhythm: &rhythm,
                instrument: &instrument,
                sound: sound.as_deref(),
                center: center.clamp(36, 84),
                open,
                bass,
                repeats: repeats.clamp(1, 16),
                tempo: tempo.clamp(20.0, 400.0),
                sample_rate,
                bassline: bassline.as_deref(),
                movement,
                take,
                bass_instrument: &bass_instrument,
                bass_sound: Some(&bass_sound),
                melody: melody.as_deref(),
                density,
                leaps,
                melody_center: melody_center.clamp(48, 96),
                melody_instrument: &melody_instrument,
                melody_sound: Some(&melody_sound),
            },
            &out,
        ),
        Command::DemoMidi {
            tempo,
            transpose,
            out,
        } => write_demo_midi(tempo, transpose, &out),
        Command::Groove {
            density,
            complexity,
            fills,
            humanize,
            swing,
            ride,
            take,
            bars,
            tempo,
            preset,
            grid,
            sample_rate,
            out,
        } => {
            let opts = groove::Options {
                groove: instruments::groove::Groove {
                    density: density.clamp(0.0, 1.0),
                    complexity: complexity.clamp(0.0, 1.0),
                    fills: fills.clamp(0.0, 1.0),
                    humanize: humanize.clamp(0.0, 1.0),
                    swing: swing.clamp(0.0, 1.0),
                    ride,
                    take,
                    ..Default::default()
                },
                bars: bars.clamp(1, 256),
                tempo: tempo.clamp(20.0, 400.0),
                preset: preset.as_deref(),
                sample_rate,
            };
            groove::render(&opts, grid, &out)
        }
        Command::TestVoice { sample_rate, out } => write_test_voice(sample_rate, &out),
        Command::Metronome {
            bpm,
            beats_per_bar,
            bars,
            sample_rate,
            out,
        } => render_metronome(bpm, beats_per_bar, bars, sample_rate, &out),
        Command::Session {
            bpm,
            metronome,
            sample_rate,
            out,
        } => {
            session::render(bpm, metronome, sample_rate, &out).and_then(|()| check_file(&out, true))
        }
        Command::AudioLoop {
            input,
            bpm,
            sample_rate,
            out,
        } => load_input(&input, sample_rate)
            .and_then(|input| audio_loop::render(&input, bpm, sample_rate, &out))
            .and_then(|()| check_file(&out, true)),
        Command::List => {
            list();
            Ok(true)
        }
        Command::Check {
            file,
            expect_silent_end,
        } => check_file(&file, expect_silent_end),
    };
    // `ExitCode` lets scripts and CI tell pass (0) from fail (1).
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Render, write, read back and check. Returns Ok(passed).
fn render_tone(
    freq: f32,
    volume_db: f32,
    seconds: f32,
    sample_rate: u32,
    out: &Path,
) -> Result<bool, String> {
    let params = Arc::new(ToneParams::default());
    params.freq.set(freq);
    params.volume.set(10f32.powf(volume_db / 20.0));
    params.playing.store(true, Ordering::Relaxed);
    let mut tone = TestTone::new(params.clone(), sample_rate as f32);

    let total = (seconds * sample_rate as f32) as usize;
    // Release "Stop" 100 ms before the end so the fade-out is part of the file.
    let stop_at = total.saturating_sub(sample_rate as usize / 10);
    // Allocate the whole output up front; the render loop below must not allocate.
    let mut audio = vec![0.0f32; total];

    let start = Instant::now();
    assert_no_alloc::assert_no_alloc(|| {
        for (i, block) in audio.chunks_mut(BLOCK).enumerate() {
            if i * BLOCK >= stop_at {
                params.playing.store(false, Ordering::Relaxed);
            }
            tone.process(block, 1);
        }
    });
    let elapsed = start.elapsed().as_secs_f64();

    write_wav(out, &audio, 1, sample_rate)?;
    println!(
        "Wrote {} ({seconds} s, {sample_rate} Hz, mono, 32-bit float)",
        out.display()
    );
    println!(
        "CPU: rendered {seconds} s in {:.2} ms = {:.0}x faster than real time{}",
        elapsed * 1000.0,
        seconds as f64 / elapsed.max(1e-9),
        if cfg!(debug_assertions) {
            " (debug build; use --release for real numbers)"
        } else {
            ""
        }
    );
    // Check what's actually on disk, not just what's in memory.
    check_file(out, false)
}

/// Click through `bars` bars via the real `Host` transport, then check the file and the
/// timing of every click.
fn render_metronome(
    bpm: f64,
    beats_per_bar: u32,
    bars: u32,
    sample_rate: u32,
    out: &Path,
) -> Result<bool, String> {
    if !(20.0..=999.0).contains(&bpm) {
        return Err(format!("tempo {bpm} is outside 20-999 BPM"));
    }
    let beats = (bars * beats_per_bar.clamp(1, 16)) as usize;
    let samples_per_beat = 60.0 / bpm * sample_rate as f64;
    let play_len = (beats as f64 * samples_per_beat).round() as usize;
    // Half a second of tail with the transport stopped, so the last click rings out.
    let mut audio = vec![0.0f32; play_len + sample_rate as usize / 2];

    let shared = HostShared::new();
    let mut host = Host::new(None, shared.clone(), sample_rate as f32);
    shared.send(engine::Command::SetTempo(bpm));
    shared.send(engine::Command::SetBeatsPerBar(beats_per_bar));
    shared.send(engine::Command::SetMetronome(true));
    shared.send(engine::Command::Play);
    let start = Instant::now();
    assert_no_alloc::assert_no_alloc(|| {
        // Odd block sizes, so clicks land mid-block and the sample accuracy is tested.
        let mut pos = 0;
        for size in [BLOCK, 333, 64, 1000].into_iter().cycle() {
            if pos >= audio.len() {
                break;
            }
            // Blocks stop at the end of the last bar, where the transport is stopped.
            let limit = if pos < play_len {
                play_len
            } else {
                audio.len()
            };
            let end = (pos + size).min(limit);
            if pos == play_len {
                shared.send(engine::Command::Stop);
            }
            host.process(&mut audio[pos..end], 1);
            pos = end;
        }
    });
    let elapsed = start.elapsed().as_secs_f64();
    write_wav(out, &audio, 1, sample_rate)?;
    println!(
        "Wrote {} ({bars} bars of {beats_per_bar} at {bpm} BPM; {:.0}x real time)",
        out.display(),
        audio.len() as f64 / sample_rate as f64 / elapsed.max(1e-9)
    );

    // Timing: each click should start exactly on its beat's sample.
    let mut worst = 0.0f64;
    let mut missing = 0;
    for n in 0..beats {
        let ideal = n as f64 * samples_per_beat;
        let from = ideal.floor() as usize;
        match audio[from..].iter().position(|&s| s != 0.0) {
            Some(d) if (d as f64) < samples_per_beat / 2.0 => {
                worst = worst.max(((from + d) as f64 - ideal).abs());
            }
            _ => missing += 1,
        }
    }
    // Within half a sample = on the nearest sample to the ideal time.
    let timing_ok = missing == 0 && worst <= 0.5 + 1e-6;
    println!(
        "  click timing: {beats} beats, {missing} missing, worst {:.2} samples off {}",
        worst,
        if timing_ok { "ok" } else { "FAIL" }
    );
    Ok(check_file(out, true)? && timing_ok)
}

/// What to play: the MIDI file if given, otherwise the demo pattern (a beat, for
/// `drums`).
fn load_song(
    midi: Option<&Path>,
    transpose: i32,
    tempo: Option<f64>,
    drums: bool,
) -> Result<Song, String> {
    let Some(path) = midi else {
        let notes = if drums {
            pattern::drum_demo()
        } else {
            pattern::demo(transpose)
        };
        return Ok(Song::from_pattern(&notes, tempo.unwrap_or(120.0)));
    };
    if tempo.is_some() {
        eprintln!("warning: --tempo is ignored with --midi (the file sets its own tempo)");
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let song =
        Song::from_midi(&bytes, transpose).map_err(|e| format!("{}: {e}", path.display()))?;
    for w in &song.warnings {
        eprintln!("warning: {w}");
    }
    println!(
        "Loaded {}: {} notes, {:.1} s",
        path.display(),
        song.notes,
        song.length()
    );
    Ok(song)
}

fn write_test_voice(sample_rate: u32, out: &Path) -> Result<bool, String> {
    let (audio, chords) = voice::generate(sample_rate);
    write_wav(out, &audio, 1, sample_rate)?;
    let midi = out.with_extension("mid");
    // At 60 BPM one beat is one second, so the chords' times (in seconds) carry over.
    std::fs::write(&midi, song::pattern_to_midi(&chords, 60.0))
        .map_err(|e| format!("{}: {e}", midi.display()))?;
    println!(
        "Wrote {} ({} s test voice) and {} (chords to play under it)",
        out.display(),
        voice::SECONDS,
        midi.display()
    );
    check_file(out, true)
}

/// Read a WAV for `--input`: mono, at the render's sample rate.
fn load_input(path: &Path, sample_rate: u32) -> Result<Vec<f32>, String> {
    let input = engine::wav::read_mono(path, sample_rate)?;
    if input.file_rate != sample_rate {
        eprintln!(
            "note: converted {} from {} Hz to {sample_rate} Hz",
            path.display(),
            input.file_rate
        );
    }
    let mono = input.samples;
    let peak = mono.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    println!(
        "Input {}: {:.1} s, {} ch{}, peak {:.1} dBFS",
        path.display(),
        mono.len() as f64 / sample_rate as f64,
        input.channels,
        if input.channels > 1 {
            " mixed to mono"
        } else {
            ""
        },
        analysis::to_dbfs(peak)
    );
    Ok(mono)
}

/// What to render, shared by every preset when rendering `--preset all`.
struct RenderOptions<'a> {
    song: &'a Song,
    /// Mono input audio at `sample_rate`; empty = no input.
    input: &'a [f32],
    /// A sampled kit to play (instruments that can).
    kit: Option<Arc<instruments::kit::SampleKit>>,
    tail: f64,
    sample_rate: u32,
    /// Run the transport for this many seconds at this tempo (BPM), for instruments
    /// that play by themselves; then stop (the tail rings out after).
    play: Option<(f64, f64)>,
}

/// Load a sampled kit and say what's in it.
fn load_kit(path: &Path) -> Result<Arc<instruments::kit::SampleKit>, String> {
    let start = Instant::now();
    let loaded = instruments::kit::SampleKit::load(path)?;
    for w in &loaded.warnings {
        eprintln!("warning: {w}");
    }
    let kit = loaded.kit;
    let notes = kit.covers.iter().filter(|&&c| c).count();
    println!(
        "Kit '{}': {} regions, {} samples ({:.1} MB) on {notes} notes, loaded in {:.0} ms",
        kit.name,
        kit.regions.len(),
        kit.samples.len(),
        kit.megabytes(),
        start.elapsed().as_secs_f64() * 1000.0
    );
    Ok(Arc::new(kit))
}

fn write_demo_midi(tempo: f64, transpose: i32, out: &Path) -> Result<bool, String> {
    if !(tempo > 0.0 && tempo.is_finite()) {
        return Err(format!("invalid tempo {tempo}"));
    }
    let bytes = song::pattern_to_midi(&pattern::demo(transpose), tempo);
    if let Some(dir) = out.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(out, bytes).map_err(|e| format!("{}: {e}", out.display()))?;
    println!("Wrote {} (demo pattern at {tempo} BPM)", out.display());
    Ok(true)
}

fn render_instrument(
    id: &str,
    preset: Option<&str>,
    opts: &RenderOptions,
    out: &Path,
) -> Result<bool, String> {
    let info = instruments::find(id).ok_or_else(|| {
        let ids: Vec<_> = INSTRUMENTS.iter().map(|i| i.id).collect();
        format!("unknown instrument '{id}'. Available: {}", ids.join(", "))
    })?;
    if info.uses_input && opts.input.is_empty() {
        return Err(format!(
            "'{id}' needs audio input: add --input voice.wav \
             (`render test-voice --out voice.wav` makes one, plus voice.mid to play under it)"
        ));
    }

    if preset.is_some_and(|p| p.eq_ignore_ascii_case("all")) {
        let mut all_ok = true;
        for p in info.presets {
            let file = out.join(format!("{}.wav", slug(p.name)));
            println!("\n=== {} / {} ===", info.name, p.name);
            all_ok &= render_one(info, Some(p.name), opts, &file)?;
        }
        return Ok(all_ok);
    }
    render_one(info, preset, opts, out)
}

fn render_one(
    info: &InstrumentInfo,
    preset: Option<&str>,
    opts: &RenderOptions,
    out: &Path,
) -> Result<bool, String> {
    let RenderOptions {
        song,
        tail,
        sample_rate,
        ..
    } = *opts;
    if opts.kit.is_some() && !info.uses_kits() {
        return Err(format!("'{}' can't play sampled kits (--kit)", info.id));
    }
    let mut inst = info.build(sample_rate as f32, opts.kit.as_ref());
    match preset {
        // A saved preset file (e.g. from the app's presets folder).
        Some(path) if path.to_lowercase().ends_with(".json") => {
            let file = PresetFile::load(Path::new(path))?;
            if file.instrument != info.id {
                return Err(format!(
                    "{path} is a '{}' preset, not '{}'",
                    file.instrument, info.id
                ));
            }
            let loaded = file.to_values(inst.params());
            if !loaded.unknown.is_empty() {
                eprintln!("warning: ignoring unknown params {:?}", loaded.unknown);
            }
            for (id, v) in loaded.values.into_iter().enumerate() {
                inst.set_param(id, v);
            }
        }
        Some(name) => {
            let p = info
                .presets
                .iter()
                .find(|p| p.name.eq_ignore_ascii_case(name) || slug(p.name) == slug(name))
                .ok_or_else(|| {
                    let names: Vec<_> = info.presets.iter().map(|p| p.name).collect();
                    format!("unknown preset '{name}'. Available: {}", names.join(", "))
                })?;
            let unknown = apply_preset(inst.as_mut(), p);
            if !unknown.is_empty() {
                return Err(format!(
                    "preset '{}' has unknown params {unknown:?}",
                    p.name
                ));
            }
        }
        None => {}
    }

    // Seconds -> sample positions. Rounding keeps events exactly where the file says.
    let sr = sample_rate as f64;
    let events: Vec<(usize, Event)> = song
        .events
        .iter()
        .map(|&(t, e)| ((t * sr).round() as usize, e))
        .collect();
    let play_until = opts.play.map(|(secs, _)| (secs * sr).round() as usize);
    let last = events
        .last()
        .map_or(0, |e| e.0)
        .max(opts.input.len())
        .max(play_until.unwrap_or(0));
    let total = last + (tail * sr) as usize;
    let mut audio = vec![0.0f32; total];
    // Pad the input with silence to the full length, so the instrument sees input
    // "connected" (non-empty) for the whole render, even after the file ends.
    let mut input = opts.input.to_vec();
    if !input.is_empty() {
        input.resize(total, 0.0);
    }

    // Play through the same `Host` the app's audio callback uses (so the sustain pedal
    // etc. behave identically), splitting blocks exactly at each event: sample-accurate.
    let max_voices = inst.max_voices();
    let shared = HostShared::new();
    let mut host = Host::new(Some(inst), shared.clone(), sample_rate as f32);
    if let Some((_, bpm)) = opts.play {
        shared.send(engine::Command::SetTempo(bpm));
        shared.send(engine::Command::Play);
    }
    let mut voice_samples = 0usize;
    let mut peak_voices = 0;
    let start = Instant::now();
    assert_no_alloc::assert_no_alloc(|| {
        let mut pos = 0;
        let mut next = 0;
        while pos < total {
            while next < events.len() && events[next].0 <= pos {
                shared.send(match events[next].1 {
                    Event::NoteOn { note, velocity } => engine::Command::NoteOn { note, velocity },
                    Event::NoteOff { note } => engine::Command::NoteOff { note },
                    Event::Sustain(down) => engine::Command::Sustain(down),
                });
                next += 1;
            }
            if play_until == Some(pos) {
                shared.send(engine::Command::Stop);
            }
            let mut until = events.get(next).map_or(total, |e| e.0.min(total));
            if let Some(stop) = play_until.filter(|&s| s > pos) {
                until = until.min(stop);
            }
            let end = (pos + BLOCK).min(until).max(pos + 1).min(total);
            let block_in = if input.is_empty() {
                &[][..]
            } else {
                &input[pos..end]
            };
            host.process_with_input(block_in, &mut audio[pos..end], 1);
            let voices = shared.active_voices.load(Ordering::Relaxed) as usize;
            peak_voices = peak_voices.max(voices);
            voice_samples += voices * (end - pos);
            pos = end;
        }
    });
    let elapsed = start.elapsed().as_secs_f64();

    write_wav(out, &audio, 1, sample_rate)?;
    let seconds = total as f64 / sample_rate as f64;
    let voice_seconds = voice_samples as f64 / sample_rate as f64;
    println!(
        "Wrote {} ({seconds:.1} s, {} notes, preset: {})",
        out.display(),
        song.notes,
        preset.unwrap_or("(defaults)")
    );
    println!(
        "CPU: {:.1} ms for {seconds:.1} s = {:.0}x real time; peak {peak_voices}/{} voices; \
         ~{:.3}% of one core per voice{}",
        elapsed * 1000.0,
        seconds / elapsed.max(1e-9),
        max_voices,
        100.0 * elapsed / voice_seconds.max(1e-9),
        if cfg!(debug_assertions) {
            " (debug build)"
        } else {
            ""
        }
    );
    check_file(out, true)
}

fn list() {
    for info in INSTRUMENTS {
        let inst = (info.create)(48_000.0);
        println!(
            "{}  ({}, {} voices{})\n  {}",
            info.id,
            info.name,
            inst.max_voices(),
            if info.uses_input {
                ", needs --input"
            } else {
                ""
            },
            info.description
        );
        print_params(inst.params(), info.presets);
    }
    println!("\nEffects:");
    for info in effects::EFFECTS {
        println!("{}  ({})\n  {}", info.id, info.name, info.description);
        print_params((info.create)(48_000.0).params(), info.presets);
    }
}

fn print_params(params: &[engine::ParamDef], presets: &[engine::Preset]) {
    println!("  Parameters:");
    for p in params {
        let unit = match p.unit {
            Unit::Choice(labels) => labels.join("/"),
            Unit::Hz => "Hz".into(),
            Unit::Ms => "ms".into(),
            Unit::Db => "dB".into(),
            Unit::Percent => "0-1".into(),
            Unit::Cents => "cents".into(),
            Unit::None => String::new(),
        };
        println!(
            "    {:<12} {:<13} {} .. {} (default {}) {unit}",
            p.key, p.name, p.min, p.max, p.default
        );
    }
    println!("  Presets:");
    for p in presets {
        println!("    {}", p.name);
    }
}

/// "Fat Bass" -> "fat-bass", for file names.
fn slug(name: &str) -> String {
    name.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

pub(crate) fn check_file(path: &Path, expect_silent_end: bool) -> Result<bool, String> {
    let (samples, sample_rate, channels) = engine::wav::read(path)?;
    let report = if expect_silent_end {
        Report::analyse_with_tail(&samples, sample_rate * channels as u32)
    } else {
        Report::analyse(&samples)
    }
    .with_clicks(&samples, channels as usize, sample_rate);
    println!(
        "Checks for {} ({:.2} s, {sample_rate} Hz, {channels} ch):",
        path.display(),
        samples.len() as f32 / (sample_rate as f32 * channels as f32)
    );
    print!("{report}");
    let passed = report.passed();
    println!(
        "{}",
        if passed {
            "All checks passed."
        } else {
            "SOME CHECKS FAILED."
        }
    );
    Ok(passed)
}

/// Write a 32-bit float WAV (see [`engine::wav::write`]).
pub(crate) fn write_wav(
    path: &Path,
    samples: &[f32],
    channels: u16,
    sample_rate: u32,
) -> Result<(), String> {
    engine::wav::write(path, samples, channels, sample_rate)
}
