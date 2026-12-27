//! Fits the unsteadiness of a waveguide instrument, `jitter_cents` and `jitter_pressure`, to that of
//! recorded players. `dw-lab fit` leaves both alone: they are meant to be there.
//!
//! `cargo run --release -p digiwinds-core --example drift -- <instrument> <recordings…>`
use digiwinds_core::analysis::note::analyze_notes;
use digiwinds_core::analysis::{analyze_drift, median, read_recordings, Drift};
use digiwinds_core::instrument::{wg_profile_by_id, WaveguideInstrument, WgProfile};

const MAX_HZ: f32 = 10_000.0;

/// Median drift of the model at mf over `notes` (2.3 s notes, rendered in parallel).
fn model_drift(p: &WgProfile, notes: &[u8]) -> Drift {
    let sr = 48_000.0;
    let found: Vec<Drift> = std::thread::scope(|scope| {
        let handles: Vec<_> = notes
            .iter()
            .map(|&note| {
                scope.spawn(move || {
                    let mut inst = WaveguideInstrument::new(sr, &WgProfile { room: 0.0, ..*p });
                    inst.perf.midi(0xb0, 2, 85);
                    let mut buf = vec![0.0; (sr * 0.05) as usize];
                    inst.render(&mut buf);
                    inst.perf.midi(0x90, note, 100);
                    let mut body = vec![0.0; (sr * 2.3) as usize];
                    inst.render(&mut body);
                    buf.extend(body);
                    inst.perf.midi(0x80, note, 0);
                    let mut tail = vec![0.0; (sr * 0.4) as usize];
                    inst.render(&mut tail);
                    buf.extend(tail);
                    let n = analyze_notes(&buf, sr, MAX_HZ).into_iter().max_by_key(|n| n.end - n.start)?;
                    analyze_drift(&buf, sr, &n)
                })
            })
            .collect();
        handles.into_iter().filter_map(|h| h.join().ok().flatten()).collect()
    });
    Drift {
        pitch_cents: median(found.iter().map(|d| d.pitch_cents)),
        level_db: median(found.iter().map(|d| d.level_db)),
    }
}

/// Grid search of the drift amounts against the recordings' median drift.
fn fit_drift(p: &mut WgProfile, rec: Drift, notes: &[u8]) {
    let mut best = (f32::INFINITY, p.jitter_cents, p.jitter_pressure, rec);
    for cents in [0.0, 0.5, 1.0, 1.5, 2.0, 3.0, 4.0] {
        for pressure in [0.0, 0.001, 0.002, 0.004, 0.008] {
            let m = model_drift(&WgProfile { jitter_cents: cents, jitter_pressure: pressure, ..*p }, notes);
            let e = (m.pitch_cents - rec.pitch_cents).powi(2) + ((m.level_db - rec.level_db) / 0.2).powi(2);
            if e < best.0 {
                best = (e, cents, pressure, m);
            }
        }
    }
    (p.jitter_cents, p.jitter_pressure) = (best.1, best.2);
    println!(
        "drift: recording {:.2} cents / {:.2} dB, model {:.2} cents / {:.2} dB",
        rec.pitch_cents, rec.level_db, best.3.pitch_cents, best.3.level_db
    );
    println!("    jitter_cents: {:.1},\n    jitter_pressure: {:.3},", p.jitter_cents, p.jitter_pressure);
}

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let id = args.next().ok_or("usage: drift <instrument> <recordings…>")?;
    let mut p = *wg_profile_by_id(&id).ok_or_else(|| format!("unknown instrument {id}"))?;
    let mut recorded = Vec::new();
    for read in read_recordings(&args.collect::<Vec<_>>(), MAX_HZ) {
        recorded.extend(read?);
    }
    let drifts = || recorded.iter().filter_map(|r| r.drift);
    if drifts().count() == 0 {
        return Err("no recorded note is long enough".into());
    }
    let mut notes: Vec<u8> = recorded.iter().map(|r| r.note.midi()).collect();
    notes.sort_unstable();
    notes.dedup();
    let some: Vec<u8> = notes.iter().copied().step_by((notes.len() / 6).max(1)).collect();
    let drift =
        Drift { pitch_cents: median(drifts().map(|d| d.pitch_cents)), level_db: median(drifts().map(|d| d.level_db)) };
    fit_drift(&mut p, drift, &some);
    Ok(())
}
