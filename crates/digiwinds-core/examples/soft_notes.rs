//! Which notes speak when blown softly? For each breath, the notes that stay silent or end on another
//! pitch: tongued, and slurred to from a fifth below on the same breath.
//! `cargo run --release -p digiwinds-core --example soft_notes -- [instrument…] [--set field=value]…`
use digiwinds_core::analysis::note::{rms, to_db, yin};
use digiwinds_core::instrument::waveguide::all_wg_profiles;
use digiwinds_core::instrument::{WaveguideInstrument, WgProfile};
use digiwinds_core::synth::midi_hz;

const SR: f32 = 48_000.0;
const BREATHS: [u8; 7] = [8, 14, 20, 27, 35, 45, 60];

/// Level of the note, or what is wrong with it.
fn end_of(p: &WgProfile, note: u8, breath: u8, slurred: bool) -> Result<f32, char> {
    let mut inst = WaveguideInstrument::new(SR, p);
    inst.perf.midi(0xb0, 2, breath);
    let mut x = vec![0.0; (0.8 * SR) as usize];
    if slurred {
        inst.perf.midi(0x90, note - 7, 100);
        inst.render(&mut x);
    }
    inst.perf.midi(0x90, note, 100);
    inst.perf.midi(0x80, note - 7, 0);
    inst.render(&mut x);
    let tail = &x[(0.5 * SR) as usize..];
    let db = to_db(rms(tail));
    let cents = yin(tail, SR).map(|f| 1200.0 * (f / midi_hz(f32::from(note))).log2());
    match cents {
        _ if db < -55.0 => Err('.'),
        Some(c) if c.abs() < 50.0 => Ok(db),
        _ => Err('x'),
    }
}

fn main() -> Result<(), String> {
    let (mut ids, mut sets) = (Vec::new(), Vec::new());
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--set" {
            sets.push(args.next().unwrap_or_default());
        } else {
            ids.push(arg);
        }
    }
    println!("# speaks  . silent  x another pitch; one mark for every note, low to high");
    for base in all_wg_profiles().filter(|p| ids.is_empty() || ids.iter().any(|i| i == p.id)) {
        let mut p = WgProfile { jitter_cents: 0.0, jitter_pressure: 0.0, room: 0.0, ..*base };
        for set in &sets {
            let (key, value) = set.split_once('=').ok_or("expected field=value")?;
            p.set_field(key, value.parse().map_err(|_| "not a number")?)?;
        }
        println!("{} {}-{}", p.id, p.low_note, p.high_note);
        for breath in BREATHS {
            let line = |slurred: bool| -> (String, f32) {
                let found: Vec<_> = std::thread::scope(|s| {
                    let threads: Vec<_> =
                        (p.low_note..=p.high_note).map(|n| s.spawn(move || end_of(&p, n, breath, slurred))).collect();
                    threads.into_iter().map(|t| t.join().expect("a render")).collect()
                });
                let marks = found.iter().map(|f| f.map_or_else(|e| e, |_| '#')).collect();
                let levels: Vec<f32> = found.iter().filter_map(|f| f.ok()).collect();
                (marks, levels.iter().sum::<f32>() / levels.len().max(1) as f32)
            };
            let ((tongued, db), (slurred, _)) = (line(false), line(true));
            println!("{breath:>4} {tongued}  {slurred}  {db:>6.1} dB");
        }
    }
    Ok(())
}
