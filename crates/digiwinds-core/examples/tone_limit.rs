//! How close can a tone come to the recordings, and what is the rest made of? Neighbouring notes of
//! one recording differ from harmonic to harmonic; a model without that note's own irregularities
//! cannot come closer than they do. Then, for both engines, the distance as it is, and what would be
//! left if a fixed filter, or a fixed correction of each harmonic number, were added.
//! `cargo run --release -p digiwinds-core --example tone_limit -- clarinet <recordings…>`
use digiwinds_core::analysis::note::{measure, Spectrum};
use digiwinds_core::analysis::{par, read_recordings, shape_distance, Target};
use digiwinds_core::instrument::{profile_by_id, wg_profile_by_id};
use digiwinds_core::render::Model;
use digiwinds_core::synth::midi_hz;
use digiwinds_core::{Instrument, Rig};
use std::collections::BTreeMap;

const SR: f32 = 48_000.0;
const MAX_HZ: f32 = 8000.0;
const FLOOR_DB: f32 = -50.0;
const BREATHS: [u8; 12] = [20, 30, 38, 45, 52, 60, 68, 75, 82, 90, 105, 124];

fn hear(model: &Model, note: u8, breath: u8) -> Spectrum {
    let mut rig = Rig::new(SR);
    rig.override_model(model.clone());
    rig.midi(0xb0, 2, breath);
    rig.midi(0x90, note, 100);
    let mut x = vec![0.0; (0.9 * SR) as usize];
    rig.render(&mut x);
    measure(&x[(0.6 * SR) as usize..], SR, midi_hz(f32::from(note)), MAX_HZ)
}

/// One harmonic: its number, frequency, weight and recorded minus played level.
struct Error {
    k: usize,
    hz: f32,
    weight: f32,
    db: f32,
}

fn errors(recorded: &Spectrum, played: &Spectrum) -> Vec<Error> {
    let level = |s: &Spectrum, k| s.relative_db(k).max(FLOOR_DB);
    (1..=recorded.harmonics.len().min(played.harmonics.len()))
        .map(|k| Error {
            k,
            hz: k as f32 * recorded.f0,
            weight: 1.0 / k as f32,
            db: level(recorded, k) - level(played, k),
        })
        .take_while(|e| e.hz <= MAX_HZ)
        .collect()
}

/// RMS over the notes of each one's weighted RMS, like the card's tone.
fn size(notes: &[Vec<Error>]) -> f32 {
    let of = |n: &Vec<Error>| {
        let (sum, weight) = n.iter().fold((0.0, 0.0), |(s, w), e| (s + e.weight * e.db * e.db, w + e.weight));
        sum / weight
    };
    (notes.iter().map(of).sum::<f32>() / notes.len() as f32).sqrt()
}

/// Takes the mean of each class out of the errors.
fn without<K: Ord>(notes: &mut [Vec<Error>], class: impl Fn(usize, &Error) -> K) -> BTreeMap<K, f32> {
    let mut sums: BTreeMap<K, (f32, f32)> = BTreeMap::new();
    for (i, e) in notes.iter().enumerate().flat_map(|(i, n)| n.iter().map(move |e| (i, e))) {
        let sum = sums.entry(class(i, e)).or_default();
        *sum = (sum.0 + e.weight * e.db, sum.1 + e.weight);
    }
    let means: BTreeMap<K, f32> = sums.into_iter().map(|(k, (s, w))| (k, s / w)).collect();
    for (i, n) in notes.iter_mut().enumerate() {
        n.iter_mut().for_each(|e| e.db -= means[&class(i, e)]);
    }
    means
}

fn main() {
    let mut args = std::env::args().skip(1);
    let id = args.next().expect("an instrument");
    let files: Vec<String> = args.collect();
    let wg = wg_profile_by_id(&id).expect("a waveguide of that name");
    let sp = profile_by_id(&id).expect("a spectral sound of that name");
    let read = read_recordings(&files, 16_000.0).into_iter().flatten().flatten();
    let targets: Vec<Target> =
        read.map(|r| r.target()).filter(|t| (wg.low_note..=wg.high_note).contains(&t.note)).collect();
    println!("{id}: {} notes", targets.len());

    // Of a note against the mean of its neighbours. The mean of two varies too: 1.5 times the variance.
    let mut own = Vec::new();
    for t in &targets {
        let beside = |note: u8| targets.iter().find(|o| o.dynamic == t.dynamic && o.note == note);
        if let (Some(a), Some(b)) = (beside(t.note - 1), beside(t.note + 1)) {
            let (a, b) = (errors(&t.spectrum, &a.spectrum), errors(&t.spectrum, &b.spectrum));
            let mean = a.into_iter().zip(b).map(|(a, b)| Error { db: 0.5 * (a.db + b.db) / 1.5f32.sqrt(), ..a });
            own.push(mean.collect::<Vec<_>>());
        }
    }
    println!("from note to note in the recordings: {:.1} dB ({} notes)", size(&own), own.len());

    for (engine, model) in [
        ("waveguide", Model::Waveguide(Box::new(digiwinds_core::instrument::WgProfile { room: 0.0, ..*wg }))),
        ("spectral", Model::Spectral(Box::new(digiwinds_core::instrument::Profile { room: 0.0, ..*sp }))),
    ] {
        let played = par::map(&targets, |t| {
            let all = BREATHS.map(|b| hear(&model, t.note, b));
            let distance = |s: &Spectrum| shape_distance(&t.spectrum, s, MAX_HZ);
            let best = all.into_iter().min_by(|a, b| distance(a).total_cmp(&distance(b))).expect("breaths");
            errors(&t.spectrum, &best)
        });
        let errors =
            || -> Vec<Vec<Error>> { played.iter().map(|n| n.iter().map(|e| Error { ..*e }).collect()).collect() };
        let upper = |i: usize| wg.register_break > 0 && targets[i].note >= wg.register_break;
        let band = |e: &Error| (3.0 * (e.hz / 100.0).log2()).floor() as i32;
        let number = |i: usize, e: &Error| (upper(i), e.k.min(16));
        println!("{engine}: {:.1} dB", size(&played));
        let mut filtered = errors();
        let bands = without(&mut filtered, |_, e| band(e));
        println!("  with a fixed filter: {:.1}", size(&filtered));
        let mut numbered = errors();
        let numbers = without(&mut numbered, number);
        println!("  with a fixed level for each harmonic of each register: {:.1}", size(&numbered));
        for _ in 0..4 {
            without(&mut filtered, number);
            without(&mut filtered, |_, e| band(e));
        }
        println!("  with both: {:.1}", size(&filtered));
        let show = bands.iter().map(|(b, db)| format!("{:.0}:{db:+.0}", 100.0 * ((*b as f32 + 0.5) / 3.0).exp2()));
        println!("  recorded minus played by Hz: {}", show.collect::<Vec<_>>().join(" "));
        for register in [false, true] {
            let show = numbers.iter().filter(|(k, _)| k.0 == register).map(|(k, db)| format!("{}:{db:+.0}", k.1));
            let name = if register { "upper" } else { "lower" };
            println!("  by harmonic, {name}: {}", show.collect::<Vec<_>>().join(" "));
        }
    }
}
