//! What sounds between the harmonics of a held note? In a recording it is breath and room. In a model
//! it can also be tones that the sample rate folds back: valves that shut abruptly, shock waves.
//!
//! `cargo run --release -p digiwinds-app --example between_harmonics -- <sound> [recordings…]
//!     [--set field=value]… [--breath n]… [--notes]`
//!
//! For each band: the power halfway between the harmonics against the harmonics of that band, dB, and
//! how far the strongest line there stands out of the rest ("+": a tone, not noise, from about 15 dB).
//! The model plays as it is and without its noises and wavering, each also at four times the rate:
//! what sounds only at the lower rate was folded back. `--notes` shows every note, not only the median.
use digiwinds_app::document;
use digiwinds_app::library::Library;
use digiwinds_core::analysis::audio::read_audio;
use digiwinds_core::analysis::median;
use digiwinds_core::analysis::note::analyze_notes;
use digiwinds_core::instrument::{WaveguideInstrument, WgProfile};
use digiwinds_core::render::Model;
use digiwinds_core::synth::midi_hz;

const SR: f32 = 48_000.0;
const BANDS: [(f32, f32); 4] = [(100.0, 2000.0), (2000.0, 5000.0), (5000.0, 10_000.0), (10_000.0, 16_000.0)];
/// Seconds analysed at once.
const WINDOW_S: f32 = 0.35;

/// In-place FFT, power-of-two length.
fn fft(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    let bits = n.trailing_zeros();
    for i in 0..n {
        let j = i.reverse_bits() >> (usize::BITS - bits);
        if j > i {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let step = -std::f64::consts::TAU / len as f64;
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (s, c) = (step * k as f64).sin_cos();
                let (a, b) = (start + k, start + k + len / 2);
                let (r, i) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                (re[b], im[b]) = (re[a] - r, im[a] - i);
                (re[a], im[a]) = (re[a] + r, im[a] + i);
            }
        }
        len *= 2;
    }
}

/// Per band: level between the harmonics and how far its strongest line stands out, dB.
fn between(x: &[f32], sr: f32, f0: f32) -> Option<[(f32, f32); 4]> {
    let n = ((WINDOW_S * sr) as usize).next_power_of_two();
    let from = x.len().checked_sub(n)? / 2;
    let mut im = vec![0.0; n];
    // Blackman–Harris: 92 dB down beside a line.
    let mut re: Vec<f64> = (0..n)
        .map(|i| {
            let t = std::f64::consts::TAU * i as f64 / n as f64;
            let w = 0.35875 - 0.48829 * t.cos() + 0.14128 * (2.0 * t).cos() - 0.01168 * (3.0 * t).cos();
            w * f64::from(x[from + i])
        })
        .collect();
    fft(&mut re, &mut im);
    let power: Vec<f64> = (0..n / 2).map(|i| re[i] * re[i] + im[i] * im[i]).collect();
    let hz = f64::from(sr) / n as f64;
    // The pitch: where the first harmonics hold the most.
    let comb = |f: f64| (1..=8).map(|k| power[((k as f64 * f / hz).round() as usize).min(n / 2 - 1)]).sum::<f64>();
    let f0 = (-60..=60)
        .map(|c| f64::from(f0) * (f64::from(c) / 1200.0).exp2())
        .max_by(|a, b| comb(*a).total_cmp(&comb(*b)))?;
    Some(BANDS.map(|(lo, hi)| {
        let (mut tone, mut gaps) = (0.0, Vec::new());
        for (i, &p) in power.iter().enumerate().take((f64::from(hi) / hz) as usize).skip((f64::from(lo) / hz) as usize)
        {
            let place = (i as f64 * hz / f0).fract();
            // A wavering pitch smears high harmonics, so only the middle of a gap counts.
            if (0.3..0.7).contains(&place) && i as f64 * hz > f0 {
                gaps.push(p);
            } else if !(0.25..0.75).contains(&place) {
                tone += p;
            }
        }
        let sum: f64 = gaps.iter().sum::<f64>() / 0.4;
        gaps.sort_by(f64::total_cmp);
        let peak = gaps.last().copied().unwrap_or(1e-30);
        // Noise has peaks of its own, about 10 dB over its mean.
        let floor = gaps.iter().take(gaps.len() * 9 / 10).sum::<f64>() / (gaps.len() * 9 / 10).max(1) as f64;
        let db = |a: f64, b: f64| (10.0 * ((a + 1e-30) / (b + 1e-30)).log10()) as f32;
        (db(sum, tone), db(peak, floor))
    }))
}

fn row(name: &str, found: &[[(f32, f32); 4]]) {
    print!("{name:<26} {:>4}", found.len());
    for b in 0..4 {
        let level = median(found.iter().map(|f| f[b].0));
        let stands = median(found.iter().map(|f| f[b].1));
        print!("  {level:>6.1} {stands:>4.0}{}", if stands > 15.0 { "+" } else { " " });
    }
    println!();
}

fn main() -> Result<(), String> {
    let (mut files, mut sets, mut breaths) = (Vec::new(), Vec::new(), Vec::new());
    let mut notes = false;
    let mut args = std::env::args().skip(1);
    let id = args.next().ok_or("usage: between_harmonics <sound> [recordings…] [--set field=value]…")?;
    while let Some(arg) = args.next() {
        if arg == "--set" {
            sets.push(args.next().unwrap_or_default());
        } else if arg == "--breath" {
            breaths.push(args.next().and_then(|b| b.parse::<u8>().ok()).ok_or("--breath: 1 to 127")?);
        } else if arg == "--notes" {
            notes = true;
        } else {
            files.push(arg);
        }
    }
    let library = Library::factory();
    let model = match library.find(&id) {
        Some((_, sound)) => sound.model.clone(),
        None => document::load(std::path::Path::new(&id)).map_err(|e| format!("{id}: {e}"))?.model,
    };
    let Model::Waveguide(p) = model else { return Err(format!("{id} is not a waveguide")) };
    let mut p = *p;
    for set in &sets {
        let (key, value) = set.split_once('=').ok_or("expected field=value")?;
        p.set_field(key, value.parse().map_err(|_| "not a number")?)?;
    }
    println!("dB between the harmonics, and dB its strongest line stands out, by band (kHz)");
    println!("{:<26} {:>4}  {:>12}  {:>12}  {:>12}  {:>12}", "", "", "0.1–2", "2–5", "5–10", "10–16");
    for file in &files {
        let audio = read_audio(&std::fs::read(file).map_err(|e| format!("{file}: {e}"))?)?;
        let sr = audio.sample_rate;
        let found: Vec<_> = analyze_notes(&audio.samples, sr, 8000.0)
            .iter()
            .filter_map(|n| between(&audio.samples[n.start..n.end], sr, midi_hz(n.pitch)))
            .collect();
        let name = std::path::Path::new(file).file_stem().map(|s| s.to_string_lossy().into_owned());
        row(&name.unwrap_or_default(), &found);
    }
    let clean = WgProfile {
        jitter_cents: 0.0,
        jitter_pressure: 0.0,
        turbulence: 0.0,
        air: 0.0,
        room: 0.0,
        tongue_noise: 0.0,
        ..p
    };
    if breaths.is_empty() {
        breaths = vec![40, 80, 120];
    }
    for breath in breaths {
        for (name, p, sr) in [
            ("as it plays", &p, SR),
            ("as it plays, 2x rate", &p, 2.0 * SR),
            ("as it plays, 4x rate", &p, 4.0 * SR),
            ("no noise", &clean, SR),
            ("no noise, 2x rate", &clean, 2.0 * SR),
            ("no noise, 4x rate", &clean, 4.0 * SR),
        ] {
            let found: Vec<_> = (p.low_note..=p.high_note)
                .step_by(3)
                .filter_map(|note| {
                    let mut inst = WaveguideInstrument::new(sr, p);
                    inst.perf.midi(0xb0, 2, breath);
                    inst.perf.midi(0x90, note, 100);
                    let mut x = vec![0.0; (1.6 * sr) as usize];
                    inst.render(&mut x);
                    Some((note, between(&x[(0.6 * sr) as usize..], sr, midi_hz(f32::from(note)))?))
                })
                .collect();
            if notes {
                for (note, found) in &found {
                    row(&format!("  note {note}, {name}"), &[*found]);
                }
            }
            let found: Vec<_> = found.into_iter().map(|(_, found)| found).collect();
            row(&format!("breath {breath}, {name}"), &found);
        }
    }
    Ok(())
}
