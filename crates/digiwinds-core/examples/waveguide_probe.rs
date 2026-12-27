//! Probe the waveguide models: pitch accuracy, level, harmonic balance, and attack time across
//! each instrument's range and dynamics. The tool for tuning `WgProfile`s.
//!
//! `cargo run --release -p digiwinds-core --example waveguide_probe -- [instrument|all] [step]
//!     [--set field=value]… [--calibrate]`
//!
//! `--set` overrides a numeric profile field for experiments (e.g. `--set zeta=0.3`).
//! `--calibrate` measures the pitch at mf on the tuning grid and prints a corrected `tune`
//! table; paste it into the profile and run again until the corrections are small.
//!
//! Columns: note, breath, measured pitch error (cents), RMS (dBFS), H2 and H3 relative to H1
//! (dB), harmonic centroid, and time to half of the steady level (ms). `-` = no stable pitch.
use digiwinds_core::analysis::note::{measure, rms, to_db, yin};
use digiwinds_core::instrument::waveguide::all_wg_profiles;
use digiwinds_core::instrument::{WaveguideInstrument, WgProfile};
use digiwinds_core::synth::midi_hz;

const SR: f32 = 48_000.0;
const BREATHS: [u8; 3] = [40, 80, 120];
const MIN_SOUNDING_DB: f32 = -40.0;

/// Pitch error at mf on the tuning grid, and the table that cancels it.
fn calibrate(p: &WgProfile) {
    let (measured, table) = digiwinds_core::analysis::wgfit::calibrate(p);
    let errors: Vec<String> = measured.iter().map(|m| m.map_or("-".into(), |c| format!("{c:+.1}"))).collect();
    println!("{} errors at mf: [{}]", p.id, errors.join(", "));
    let cells: Vec<String> = table.iter().map(|c| format!("{c:.1}")).collect();
    println!("    tune: [{}],", cells.join(", "));
}

fn steady(p: &WgProfile) -> WgProfile {
    WgProfile { jitter_cents: 0.0, jitter_pressure: 0.0, breath_pitch_cents: 0.0, room: 0.0, ..*p }
}

struct Probe {
    cents: Option<f32>,
    level_db: f32,
    h2_db: f32,
    h3_db: f32,
    centroid: f32,
    half_ms: f32,
    share: f32,
}

fn probe(p: &WgProfile, note: u8, breath: u8) -> Probe {
    let mut inst = WaveguideInstrument::new(SR, &steady(p));
    inst.perf.midi(0xb0, 2, breath);
    let mut out = vec![0.0; (SR * 0.02) as usize];
    inst.render(&mut out);
    inst.perf.midi(0x90, note, 100);
    let mut buf = vec![0.0; (SR * 0.8) as usize];
    inst.render(&mut buf);
    let share = inst.regime_share();
    let tail = &buf[buf.len() - (SR * 0.3) as usize..];
    let level = rms(tail);
    let target = midi_hz(note as f32);
    // Below this the "pitch" is breath noise or a dying transient, not a note.
    let f = yin(tail, SR).filter(|_| to_db(level) > MIN_SOUNDING_DB);
    let cents = f.map(|f| 1200.0 * (f / target).log2());
    let spec = measure(tail, SR, f.unwrap_or(target), 12_000.0);
    let h = |k: usize| spec.harmonics.get(k - 1).copied().unwrap_or(0.0);
    let win = (SR * 0.002) as usize;
    let half_ms =
        buf.chunks(win).position(|c| rms(c) >= 0.5 * level).map_or(f32::INFINITY, |i| (i * win) as f32 / SR * 1000.0);
    Probe {
        cents,
        level_db: to_db(level),
        h2_db: to_db(h(2) / h(1).max(1e-9)),
        h3_db: to_db(h(3) / h(1).max(1e-9)),
        centroid: spec.centroid(),
        half_ms,
        share,
    }
}

fn main() {
    let mut positional = Vec::new();
    let mut overrides = Vec::new();
    let mut calibrating = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--set" => overrides.push(args.next().unwrap_or_default()),
            "--calibrate" => calibrating = true,
            _ => positional.push(arg),
        }
    }
    let which = positional.first().cloned().unwrap_or_else(|| "all".into());
    let step: u8 = positional.get(1).and_then(|s| s.parse().ok()).unwrap_or(3);
    for base in
        all_wg_profiles().filter(|p| which == "all" || (which == "dw" && p.id.starts_with("dw-")) || p.id == which)
    {
        let mut profile = *base;
        for o in &overrides {
            let parsed = o.split_once('=').and_then(|(k, v)| Some((k, v.parse::<f32>().ok()?)));
            if let Err(e) = parsed.ok_or_else(|| format!("bad --set {o}")).and_then(|(k, v)| profile.set_field(k, v)) {
                eprintln!("{e}");
                std::process::exit(2);
            }
        }
        let p = &profile;
        if calibrating {
            calibrate(p);
            continue;
        }
        println!("\n{} ({}–{})", p.name, p.low_note, p.high_note);
        println!("note breath   cents   dBFS    H2    H3  centroid  half-ms  f0-share");
        let mut errors = Vec::new();
        for note in (p.low_note..=p.high_note).step_by(step as usize) {
            for breath in BREATHS {
                let r = probe(p, note, breath);
                let cents = r.cents.map_or("     -".to_string(), |c| format!("{c:+6.1}"));
                if let Some(c) = r.cents {
                    errors.push(c);
                }
                println!(
                    "{note:>4} {breath:>6} {cents}  {:>6.1} {:>5.1} {:>5.1}  {:>7.2}  {:>7.1}  {:>8.2}",
                    r.level_db, r.h2_db, r.h3_db, r.centroid, r.half_ms, r.share
                );
            }
        }
        let n = errors.len().max(1) as f32;
        let mean = errors.iter().sum::<f32>() / n;
        let worst = errors.iter().fold(0.0f32, |w, c| w.max(c.abs()));
        println!(
            "pitch: mean {mean:+.1} cents, worst {worst:.1}, sounding {}/{}",
            errors.len(),
            (p.low_note..=p.high_note).step_by(step as usize).count() * BREATHS.len()
        );
    }
}
