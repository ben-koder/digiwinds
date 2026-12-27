//! What do a waveguide's even harmonics lack, and does it go by register or by frequency?
//!
//! `cargo run --release -p digiwinds-app --example even_harmonics -- <sound> <recordings…>`
//!
//! The sound plays with its own correction (`even_low_db`, `even_high_db`) off, each recorded note at
//! the breath whose tone is closest. One line per harmonic of each: note, dynamic, breath, number,
//! level in the recording and in the sound (dB against the whole note).
use digiwinds_app::document;
use digiwinds_app::library::Library;
use digiwinds_core::analysis::{measure, read_recordings, yin, Spectrum};
use digiwinds_core::instrument::{WaveguideInstrument, WgProfile};
use digiwinds_core::render::Model;
use digiwinds_core::synth::midi_hz;

const SR: f32 = 48_000.0;
const MAX_HZ: f32 = 6000.0;
const BREATHS: [u8; 10] = [20, 30, 40, 50, 62, 75, 88, 100, 113, 127];

fn play(p: &WgProfile, note: u8, breath: u8) -> Option<Spectrum> {
    let mut inst = WaveguideInstrument::new(SR, p);
    inst.perf.midi(0xb0, 2, breath);
    inst.perf.midi(0x90, note, 100);
    let mut x = vec![0.0; (0.9 * SR) as usize];
    inst.render(&mut x);
    let x = &x[(0.5 * SR) as usize..];
    let f0 = yin(x, SR).filter(|f| (12.0 * (f / midi_hz(f32::from(note))).log2()).abs() < 1.0)?;
    Some(measure(x, SR, f0, MAX_HZ))
}

/// How unlike two tones are, each octave counting alike, whatever their levels.
fn unlike(a: &Spectrum, b: &Spectrum) -> f32 {
    let pairs = || {
        (1..=a.harmonics.len().min(b.harmonics.len()))
            .map(|k| (a.relative_db(k).max(-60.0) - b.relative_db(k).max(-60.0), 1.0 / k as f32))
    };
    let total: f32 = pairs().map(|p| p.1).sum();
    let mean = pairs().map(|(d, w)| d * w).sum::<f32>() / total;
    pairs().map(|(d, w)| w * (d - mean).powi(2)).sum::<f32>() / total
}

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let id = args.next().ok_or("usage: even_harmonics <sound> <recordings…>")?;
    let files: Vec<String> = args.collect();
    let library = Library::factory();
    let model = match library.find(&id) {
        Some((_, sound)) => sound.model.clone(),
        None => document::load(std::path::Path::new(&id)).map_err(|e| format!("{id}: {e}"))?.model,
    };
    let Model::Waveguide(p) = model else { return Err(format!("{id} is not a waveguide")) };
    let p = WgProfile { even_low_db: 0.0, even_high_db: 0.0, room: 0.0, ..*p };
    let mut recorded = Vec::new();
    for read in read_recordings(&files, MAX_HZ) {
        recorded.extend(read?);
    }
    let mut notes: Vec<u8> = recorded.iter().map(|r| r.note.midi()).collect();
    notes.sort_unstable();
    notes.dedup();
    let heard: Vec<(u8, Vec<(u8, Spectrum)>)> = std::thread::scope(|scope| {
        let threads: Vec<_> = notes
            .iter()
            .map(|&note| {
                let p = &p;
                scope.spawn(move || {
                    (note, BREATHS.iter().filter_map(|&b| Some((b, play(p, note, b)?))).collect::<Vec<_>>())
                })
            })
            .collect();
        threads.into_iter().map(|t| t.join().expect("a render")).collect()
    });
    for r in &recorded {
        let note = r.note.midi();
        let played = heard.iter().find(|h| h.0 == note).map_or(&[][..], |h| &h.1);
        let closest =
            played.iter().min_by(|a, b| unlike(&r.note.spectrum, &a.1).total_cmp(&unlike(&r.note.spectrum, &b.1)));
        let Some((breath, model)) = closest else { continue };
        for k in 1..=r.note.spectrum.harmonics.len().min(model.harmonics.len()) {
            let (rec, mine) = (r.note.spectrum.relative_db(k), model.relative_db(k));
            println!("{note} {} {breath} {k} {rec:.2} {mine:.2}", r.dynamic);
        }
    }
    Ok(())
}
