//! How close do sounds come to players they were not fitted to? Compares the tone of sounds, and of
//! other recordings of the instrument, with recorded phrases whose notes are marked, as in
//! ChoraleBricks (<https://zenodo.org/records/20849469>, CC BY 4.0).
//!
//! `cargo run --release -p digiwinds-app --example other_players -- <folder of songs> <code>
//!     [--players <folder of single notes>] <sound or document>…`
//!
//! `<code>` is the instrument in the file names: cl, fl, ob, as, tp, fho. Tone error is the
//! difference of the harmonics up to 8 kHz in dB, each octave counting alike, at the breath (or the
//! dynamic) that suits the note best: first as it is, then after one fixed filter for room and
//! microphone. The filter comes from the odd songs for the even ones and the other way round.
//! The single notes are the yardstick: another player, another instrument, the same notes.
use std::path::{Path, PathBuf};

use digiwinds_app::document;
use digiwinds_app::library::{Library, Origin, Sound};
use digiwinds_core::analysis::{analyze_phrase, load_file, measure, median, read_recordings, yin, Spectrum};
use digiwinds_core::render::Model;
use digiwinds_core::synth::midi_hz;
use digiwinds_core::{Instrument, Rig};

const SR: f32 = 48_000.0;
const MAX_HZ: f32 = 8000.0;
const FLOOR_DB: f32 = -60.0;
/// As many as the single notes have dynamics: with more to choose from, a sound would look closer.
const BREATHS: [u8; 3] = [35, 75, 115];
/// Bands of the filter per octave.
const PER_OCTAVE: f32 = 3.0;
const BANDS: usize = 24;
const MIN_NOTE_S: f64 = 0.4;

type Shape = Vec<(usize, f32, f32)>;

/// Band, level and weight of each harmonic; 1/k gives every octave the same say.
fn shape(s: &Spectrum) -> Shape {
    let harmonics = 1..=s.harmonics.len();
    harmonics
        .map(|k| (k as f32, k as f32 * s.f0, s.relative_db(k)))
        .take_while(|&(_, hz, _)| hz < MAX_HZ)
        .map(|(k, hz, db)| (((PER_OCTAVE * (hz / 50.0).log2()) as usize).min(BANDS - 1), db.max(FLOOR_DB), 1.0 / k))
        .collect()
}

/// Difference per harmonic after the filter and one level for all.
fn residual(player: &Shape, other: &Shape, filter: &[f32; BANDS]) -> (f32, Vec<(usize, f32)>) {
    let pairs = || player.iter().zip(other).map(|(a, b)| (a.0, a.1 - b.1 - filter[a.0], a.2));
    let total: f32 = pairs().map(|p| p.2).sum();
    let mean = pairs().map(|p| p.1 * p.2).sum::<f32>() / total;
    let rest: Vec<_> = pairs().map(|(band, d, _)| (band, d - mean)).collect();
    let error = pairs().map(|(_, d, w)| w * (d - mean).powi(2)).sum::<f32>() / total;
    (error.sqrt(), rest)
}

/// One marked note: its song, and what it is.
struct Marked {
    song: usize,
    note: u8,
    shape: Shape,
}

fn best<'a>(
    m: &Marked,
    others: &'a [(u8, Shape)],
    filter: &[f32; BANDS],
) -> Option<(f32, Vec<(usize, f32)>, &'a Shape)> {
    let same = others.iter().filter(|o| o.0 == m.note);
    same.map(|o| (residual(&m.shape, &o.1, filter), &o.1))
        .min_by(|a, b| a.0 .0.total_cmp(&b.0 .0))
        .map(|((error, rest), shape)| (error, rest, shape))
}

/// The room and microphone that explain most of the difference on these notes.
fn filter_for<'a>(notes: impl Iterator<Item = &'a Marked> + Clone, others: &[(u8, Shape)]) -> [f32; BANDS] {
    let mut filter = [0.0; BANDS];
    for _ in 0..6 {
        let mut bands = vec![Vec::new(); BANDS];
        for m in notes.clone() {
            for (band, d) in best(m, others, &filter).map(|b| b.1).unwrap_or_default() {
                bands[band].push(d);
            }
        }
        for (f, band) in filter.iter_mut().zip(&bands) {
            if band.len() >= 5 {
                *f += median(band.iter().copied());
            }
        }
    }
    filter
}

fn report(name: &str, notes: &[Marked], others: &[(u8, Shape)]) {
    let error = |filter: &[[f32; BANDS]; 2]| {
        median(notes.iter().filter_map(|m| best(m, others, &filter[m.song % 2])).map(|b| b.0))
    };
    let found = notes.iter().filter(|m| others.iter().any(|o| o.0 == m.note)).count();
    let filters = [1, 0].map(|half| filter_for(notes.iter().filter(move |m| m.song % 2 == half), others));
    println!("{name:<34} {found:>5} {:>7.1} {:>12.1}", error(&[[0.0; BANDS]; 2]), error(&filters));
}

fn heard(model: &Model, notes: &[u8]) -> Vec<(u8, Shape)> {
    let mut model = model.clone();
    match &mut model {
        Model::Spectral(p) => p.room = 0.0,
        Model::Waveguide(p) => p.room = 0.0,
        Model::Hybrid(p) => (p.room, p.wg.room, p.sp.room) = (0.0, 0.0, 0.0),
        Model::Synth(p) => p.hall_mix = 0.0,
        Model::Ewi { .. } => {}
    }
    let mut found = Vec::new();
    std::thread::scope(|scope| {
        let threads: Vec<_> = notes
            .iter()
            .map(|&note| {
                let model = model.clone();
                scope.spawn(move || {
                    let mut rig = Rig::new(SR);
                    rig.override_model(model);
                    let play = |breath| {
                        rig.reset();
                        rig.midi(0xb0, 2, breath);
                        rig.midi(0x90, note, 100);
                        let mut x = vec![0.0; (0.9 * SR) as usize];
                        rig.render(&mut x);
                        let x = &x[(0.5 * SR) as usize..];
                        let f0 = yin(x, SR).filter(|f| (12.0 * (f / midi_hz(f32::from(note))).log2()).abs() < 1.0)?;
                        Some((note, shape(&measure(x, SR, f0, MAX_HZ))))
                    };
                    BREATHS.into_iter().filter_map(play).collect::<Vec<_>>()
                })
            })
            .collect();
        for t in threads {
            found.extend(t.join().expect("a render"));
        }
    });
    found
}

fn sound(library: &Library, name: &str) -> Result<Sound, String> {
    if name.ends_with(".json") {
        let path = PathBuf::from(name);
        return Ok(document::load(&path).map_err(|e| e.to_string())?.into_sound(Origin::File(path)));
    }
    Ok(library.find(name).ok_or(format!("no sound called {name}"))?.1.clone())
}

fn folder(path: &Path) -> Result<Vec<PathBuf>, String> {
    let read = std::fs::read_dir(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut found: Vec<_> = read.flatten().map(|e| e.path()).collect();
    found.sort();
    Ok(found)
}

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let usage = "usage: other_players <folder of songs> <code> [--players <folder>] <sound>…";
    let (songs, code) = (args.next().ok_or(usage)?, args.next().ok_or(usage)?);
    let (mut players, mut sounds) = (None, Vec::new());
    while let Some(arg) = args.next() {
        if arg == "--players" {
            players = args.next();
        } else {
            sounds.push(arg);
        }
    }
    let (mut marked, mut slurs, mut tracks) = (Vec::new(), Vec::new(), 0);
    let mut cents = Vec::new();
    for (song, dir) in folder(Path::new(&songs))?.into_iter().filter(|d| d.is_dir()).enumerate() {
        for wav in folder(&dir.join("tracks"))? {
            let stem = wav.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            if stem.split_once('_').is_none_or(|(_, of)| of != code) {
                continue;
            }
            let audio = load_file(&wav.to_string_lossy())?;
            let sr = audio.sample_rate;
            let notes = dir.join("annotations").join(format!("{stem}_notes.csv"));
            let text = std::fs::read_to_string(&notes).map_err(|e| format!("{}: {e}", notes.display()))?;
            tracks += 1;
            slurs.extend(analyze_phrase(&audio.samples, sr));
            for line in text.lines().skip(1) {
                let cells: Vec<f64> = line.split(';').take(4).filter_map(|c| c.parse().ok()).collect();
                let &[from, to, length, pitch] = cells.as_slice() else { continue };
                if length < MIN_NOTE_S {
                    continue;
                }
                // Past the attack, before the next note.
                let at = |s: f64| ((s * f64::from(sr)) as usize).min(audio.samples.len());
                let x = &audio.samples[at(from + 0.12)..at(to - 0.06)];
                let off = |f: f32| 1200.0 * (f / midi_hz(pitch as f32)).log2();
                let Some(f0) = yin(x, sr).filter(|&f| off(f).abs() < 100.0) else { continue };
                cents.push(off(f0));
                marked.push(Marked { song, note: pitch as u8, shape: shape(&measure(x, sr, f0, MAX_HZ)) });
            }
        }
    }
    if marked.is_empty() {
        return Err(format!("no notes of {code} in {songs}"));
    }
    let mut notes: Vec<u8> = marked.iter().map(|m| m.note).collect();
    notes.sort_unstable();
    notes.dedup();
    println!(
        "{code}: {} notes of {tracks} tracks, {}–{}, {:+.0} cents from A = 440",
        marked.len(),
        notes[0],
        notes[notes.len() - 1],
        median(cents.iter().copied())
    );
    let tied: Vec<_> = slurs.iter().filter(|t| !t.articulated).collect();
    println!(
        "changes of note: {}, of them slurred or tongued softly {}: glide {:.0} ms, dip {:.1} dB",
        slurs.len(),
        tied.len(),
        median(tied.iter().map(|t| t.glide_ms)),
        median(tied.iter().map(|t| t.dip_db))
    );
    println!("{:<34} {:>5} {:>7} {:>12}", "tone error, dB", "notes", "as it is", "with filter");
    if let Some(dir) = players {
        let files: Vec<String> = folder(Path::new(&dir))?.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        let mut others = Vec::new();
        for read in read_recordings(&files, MAX_HZ) {
            others.extend(read?.iter().map(|r| (r.note.midi(), shape(&r.note.spectrum))));
        }
        report("another player, single notes", &marked, &others);
    }
    let library = Library::factory();
    for name in sounds {
        report(&name, &marked, &heard(&sound(&library, &name)?.model, &notes));
    }
    Ok(())
}
