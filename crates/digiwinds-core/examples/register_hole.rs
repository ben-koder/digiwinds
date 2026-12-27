//! Does the register hole do its work? Holds a low note of the clarinet, slurs up a twelfth on the
//! same breath and back, and says what is heard: cents from the note, level, time to settle.
//! Without a hole (`vent=0`) the model plays every note as the lowest of its own tube.
//!
//! `cargo run --release -p digiwinds-core --example register_hole -- [--rate hz] [--set field=value]…`
use digiwinds_core::analysis::note::{rms, to_db, yin};
use digiwinds_core::instrument::waveguide::WG_CLARINET;
use digiwinds_core::instrument::{WaveguideInstrument, WgProfile};
use digiwinds_core::synth::midi_hz;

const HOLD_S: f32 = 0.7;

/// Cents off and level at the end of the note, and ms until the pitch stays within 50 cents.
fn heard(x: &[f32], sr: f32, note: u8) -> (Option<f32>, f32, f32) {
    let cents = |x: &[f32]| yin(x, sr).map(|f| 1200.0 * (f / midi_hz(f32::from(note))).log2());
    let tail = &x[x.len() - (0.25 * sr) as usize..];
    let (win, hop) = ((0.03 * sr) as usize, (0.005 * sr) as usize);
    let off =
        (0..(x.len() - win) / hop).rev().find(|i| cents(&x[i * hop..i * hop + win]).is_none_or(|c| c.abs() > 50.0));
    (cents(tail), to_db(rms(tail)), off.map_or(0.0, |i| (i + 1) as f32 * 5.0))
}

fn main() {
    let mut p = WgProfile { vent: 0.2, jitter_cents: 0.0, jitter_pressure: 0.0, room: 0.0, ..WG_CLARINET };
    let mut sr = 48_000.0;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let value = args.next().unwrap_or_default();
        let done = match arg.as_str() {
            "--rate" => value.parse::<f32>().map(|v| sr = v).map_err(|e| e.to_string()),
            "--set" => value
                .split_once('=')
                .and_then(|(k, v)| Some((k, v.parse::<f32>().ok()?)))
                .ok_or_else(|| "expected field=value".to_string())
                .and_then(|(k, v)| p.set_field(k, v)),
            _ => Err("unknown option".into()),
        };
        if let Err(e) = done {
            eprintln!("{arg} {value}: {e}");
            std::process::exit(2);
        }
    }
    println!("breath  note   cents   dBFS  settled ms");
    let mut wrong = 0;
    for breath in [20u8, 30, 40, 60, 90, 120] {
        for low in (50..=68).step_by(3) {
            let mut inst = WaveguideInstrument::new(sr, &p);
            inst.perf.midi(0xb0, 2, breath);
            for (note, last) in [(low, None), (low + 19, Some(low)), (low, Some(low + 19))] {
                inst.perf.midi(0x90, note, 100);
                if let Some(last) = last {
                    inst.perf.midi(0x80, last, 0);
                }
                let mut x = vec![0.0; (HOLD_S * sr) as usize];
                inst.render(&mut x);
                let (cents, db, ms) = heard(&x, sr, note);
                let ok = cents.is_some_and(|c| c.abs() < 50.0) && db > -40.0;
                wrong += usize::from(!ok);
                let cents = cents.map_or("-".into(), |c| format!("{c:+.0}"));
                println!("{breath:>6} {note:>5} {cents:>7} {db:>6.1} {ms:>11.0}{}", if ok { "" } else { "  WRONG" });
            }
        }
    }
    println!("{wrong} of 126 notes wrong");
}
