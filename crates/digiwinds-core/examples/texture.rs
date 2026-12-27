//! What the steady harmonic shape does not tell: energy above 8 kHz, sound between the harmonics by
//! band, how even one period is to the next, and how peaky the wave is. Recordings beside both
//! engines at the breath that fits each note best.
//! `cargo run --release -p digiwinds-core --example texture -- trumpet <recordings…>`
use digiwinds_core::analysis::note::{analyze_notes, measure, steady_range, Note};
use digiwinds_core::analysis::{dynamic_of, load_file, median, shape_distance};
use digiwinds_core::instrument::{profile_by_id, wg_profile_by_id, SpectralInstrument, WaveguideInstrument};
use digiwinds_core::Instrument;
use std::collections::BTreeMap;

const EDGES: [f32; 6] = [0.0, 1000.0, 2000.0, 4000.0, 8000.0, 16_000.0];
const N: usize = 16_384;

fn fft(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (s, c) = (-std::f64::consts::TAU * k as f64 / len as f64).sin_cos();
                let (a, b) = (start + k, start + k + len / 2);
                let (tr, ti) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                (re[b], im[b]) = (re[a] - tr, im[a] - ti);
                (re[a], im[a]) = (re[a] + tr, im[a] + ti);
            }
        }
        len *= 2;
    }
}

/// [tone in each band, rest in each band, high-band flutter dB, crest dB, high-band crest dB]
fn texture(x: &[f32], sr: f32, f0: f32) -> Vec<f32> {
    let mut tone = [1e-20f64; 5];
    let mut rest = [1e-20f64; 5];
    let mut at = 0;
    while at + N <= x.len() {
        let window = |i: usize| 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / N as f64).cos();
        let mut re: Vec<f64> = (0..N).map(|i| f64::from(x[at + i]) * window(i)).collect();
        let mut im = vec![0.0; N];
        fft(&mut re, &mut im);
        for bin in 1..N / 2 {
            let hz = bin as f32 * sr / N as f32;
            let Some(band) = (0..5).find(|&b| hz >= EDGES[b] && hz < EDGES[b + 1]) else { continue };
            let p = re[bin] * re[bin] + im[bin] * im[bin];
            // Within 4 bins, or 0.6 % for unsteady pitch, of a harmonic.
            let off = (hz / f0 - (hz / f0).round()).abs() * f0;
            if off < (4.0 * sr / N as f32).max(0.006 * hz).min(0.25 * f0) {
                tone[band] += p;
            } else {
                rest[band] += p;
            }
        }
        at += N / 2;
    }
    let total: f64 = tone.iter().sum();
    let db = |v: f64| (10.0 * (v / total).log10()) as f32;
    // Second-order high-pass at 2 kHz.
    let mut high = x.to_vec();
    for _ in 0..2 {
        let a = (-std::f32::consts::TAU * 2000.0 / sr).exp();
        let mut low = 0.0;
        for v in &mut high {
            low = (1.0 - a) * *v + a * low;
            *v -= low;
        }
    }
    let rms = |s: &[f32]| (s.iter().map(|v| v * v).sum::<f32>() / s.len() as f32).sqrt().max(1e-9);
    let crest = |s: &[f32]| 20.0 * (s.iter().fold(0.0f32, |m, v| m.max(v.abs())) / rms(s)).log10();
    // Whole periods, so that the pitch itself is no flutter; differences of neighbours, so that a swell is none.
    let period = sr / f0;
    let levels: Vec<f32> = (0..((high.len() as f32 / period) as usize).saturating_sub(1))
        .map(|k| 20.0 * rms(&high[(k as f32 * period) as usize..((k + 1) as f32 * period) as usize]).log10())
        .collect();
    let flutter = (levels.windows(2).map(|w| (w[1] - w[0]).powi(2)).sum::<f32>() / levels.len() as f32).sqrt();
    let mut out: Vec<f32> = tone.iter().map(|&v| db(v)).chain(rest.iter().map(|&v| db(v))).collect();
    out.extend([flutter, crest(&x[..N.min(x.len())]), crest(&high[..N.min(high.len())])]);
    out
}

fn play(inst: &mut dyn Instrument, note: u8, breath: u8) -> Vec<f32> {
    inst.midi(0xb0, 2, breath);
    inst.midi(0x90, note, 100);
    let mut x = vec![0.0; 96_000];
    inst.render(&mut x);
    x[36_000..].to_vec()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(id) = args.first() else {
        eprintln!("usage: texture <instrument> <recordings…>");
        std::process::exit(2);
    };
    let wg = wg_profile_by_id(id).expect("instrument");
    let sp = profile_by_id(id).expect("instrument");
    let mut rows: BTreeMap<(String, &str), Vec<(f32, u8, Vec<f32>)>> = BTreeMap::new();
    let mut todo: Vec<(&'static str, Note, Vec<f32>)> = Vec::new();
    for file in &args[1..] {
        let audio = load_file(file).expect(file);
        for note in analyze_notes(&audio.samples, audio.sample_rate, 8000.0) {
            let (a, b) = steady_range(note.start, note.end, audio.sample_rate);
            if b - a >= N {
                todo.push((
                    dynamic_of(file).0,
                    note.clone(),
                    texture(&audio.samples[a..b], audio.sample_rate, note.spectrum.f0),
                ));
            }
        }
    }
    let results: Vec<_> = std::thread::scope(|s| {
        let chunks: Vec<_> = todo.chunks(todo.len().div_ceil(8)).collect();
        let jobs: Vec<_> = chunks
            .into_iter()
            .map(|chunk| {
                s.spawn(move || {
                    let mut out = Vec::new();
                    for (dynamic, note, recorded) in chunk {
                        let register = if note.midi() < 60 { "low" } else { "high" };
                        out.push(((format!("{dynamic} {register}"), "0 recording"), (0.0, 0, recorded.clone())));
                        for engine in ["1 spectral", "2 waveguide"] {
                            let best = [20u8, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120, 127]
                                .into_iter()
                                .map(|breath| {
                                    let x = if engine == "1 spectral" {
                                        play(&mut SpectralInstrument::new(48_000.0, sp), note.midi(), breath)
                                    } else {
                                        play(&mut WaveguideInstrument::new(48_000.0, wg), note.midi(), breath)
                                    };
                                    let f0 = 440.0 * ((f32::from(note.midi()) - 69.0) / 12.0).exp2();
                                    let d = shape_distance(&note.spectrum, &measure(&x, 48_000.0, f0, 8000.0), 8000.0);
                                    (d, breath, x, f0)
                                })
                                .min_by(|a, b| a.0.total_cmp(&b.0))
                                .unwrap();
                            let t = texture(&best.2, 48_000.0, best.3);
                            out.push(((format!("{dynamic} {register}"), engine), (best.0, best.1, t)));
                        }
                    }
                    out
                })
            })
            .collect();
        jobs.into_iter().flat_map(|j| j.join().unwrap()).collect()
    });
    for (key, row) in results {
        rows.entry(key).or_default().push(row);
    }
    println!("medians, dB re the whole tone     n dist br |  tone 0-1k  1-2k  2-4k  4-8k 8-16k |  rest 0-1k  1-2k  2-4k  4-8k 8-16k | flutter crest hf-crest");
    for ((group, engine), of) in &rows {
        let m = |i: usize| median(of.iter().map(|r| r.2[i]));
        let list = |r: std::ops::Range<usize>| r.map(|i| format!("{:6.1}", m(i))).collect::<Vec<_>>().join("");
        println!(
            "{group:9} {engine:14} {:3} {:4.1} {:3.0} | {} | {} | {}",
            of.len(),
            median(of.iter().map(|r| r.0)),
            median(of.iter().map(|r| f32::from(r.1))),
            list(0..5),
            list(5..10),
            list(10..13)
        );
    }
}
