//! Render a recorded EWI take (a MIDI file from `dw-sound`'s console, `r⏎`) through any engines,
//! and describe how it was played.
//!
//! ```text
//! cargo run --release -p digiwinds-core --example replay -- <take.mid> [selection…]
//! ```
//!
//! Default selections: every spectral and waveguide instrument. Writes
//! `target/replay-<take>-<selection>.wav`. The attack report shows, per tongued note, how fast
//! breath reached its plateau: the measure the articulator turns into tonguing strength.
use digiwinds_core::instrument::{parse_selection, Articulator, PROFILES};
use digiwinds_core::smf::{read_smf, TimedEvent};
use digiwinds_core::synth::Triggers;
use digiwinds_core::{Instrument, Rig};

const SR: u32 = 48_000;
const BLOCK: usize = 64;
const TAIL_S: f64 = 1.0;
/// An attack has reached its plateau when breath stops rising this fast (per 5 ms).
const PLATEAU_RISE: u8 = 2;

fn render(events: &[TimedEvent], id: &str, path: &str) -> Result<(), String> {
    let mut rig = Rig::new(SR as f32);
    if !rig.select_id(id) {
        return Err(format!("unknown selection {id}"));
    }
    let end = events.last().map_or(0.0, |e| e.seconds) + TAIL_S;
    let frames = (end * SR as f64) as usize;
    let (mut left, mut right) = (vec![0.0f32; BLOCK], vec![0.0f32; BLOCK]);
    let mut samples = Vec::with_capacity(frames * 2);
    let mut next = 0;
    for start in (0..frames).step_by(BLOCK) {
        let t = start as f64 / SR as f64;
        while next < events.len() && events[next].seconds <= t {
            let e = events[next];
            rig.midi(e.status, e.d1, e.d2);
            next += 1;
        }
        rig.render_stereo(&mut left, &mut right);
        samples.extend(left.iter().zip(&right).flat_map(|(l, r)| [*l, *r]));
    }
    write_wav(path, &samples).map_err(|e| e.to_string())?;
    let peak = samples.iter().fold(0.0f32, |p, s| p.max(s.abs()));
    println!("{id:<22} -> {path} (peak {peak:.2})");
    Ok(())
}

/// Per note-on from silence: breath at note-on, plateau breath, ms to the plateau, and the
/// tonguing strength the articulator reads.
fn attacks(events: &[TimedEvent]) {
    let mut breath = 0u8;
    let mut held = 0usize;
    let mut rows = Vec::new();
    for (i, e) in events.iter().enumerate() {
        match e.status & 0xf0 {
            0xb0 if e.d1 == 2 => breath = e.d2,
            0x90 if e.d2 > 0 => {
                if held == 0 {
                    let (plateau, ms) = plateau(&events[i..], e.seconds, breath);
                    rows.push((e.seconds, e.d1, breath, plateau, ms, strength(events, e.seconds)));
                }
                held += 1;
            }
            0x80 | 0x90 => held = held.saturating_sub(1),
            _ => {}
        }
    }
    if rows.is_empty() {
        println!("no tongued attacks found");
        return;
    }
    println!("tongued attacks: time, note, breath at note-on → plateau, ms to plateau, strength");
    for (t, note, on, top, ms, s) in &rows {
        println!("  {t:7.2}s  {note:>3}  {on:>3} → {top:>3}  {ms:>5.0} ms  {s:.2}");
    }
    let mut ms: Vec<f64> = rows.iter().map(|r| r.4).collect();
    ms.sort_by(f64::total_cmp);
    let mut strength: Vec<f32> = rows.iter().map(|r| r.5).collect();
    strength.sort_by(f32::total_cmp);
    println!(
        "median: {:.0} ms to plateau (quartiles {:.0}–{:.0}), strength {:.2} (quartiles {:.2}–{:.2})",
        ms[ms.len() / 2],
        ms[ms.len() / 4],
        ms[ms.len() * 3 / 4],
        strength[strength.len() / 2],
        strength[strength.len() / 4],
        strength[strength.len() * 3 / 4]
    );
}

/// Breath plateau after note-on: the first 5 ms step whose rise is small, within 300 ms.
fn plateau(after: &[TimedEvent], t0: f64, mut breath: u8) -> (u8, f64) {
    let mut last = (t0, breath);
    for e in after.iter().filter(|e| e.status & 0xf0 == 0xb0 && e.d1 == 2) {
        if e.seconds - t0 > 0.3 {
            break;
        }
        breath = e.d2;
        let dt = (e.seconds - last.0).max(1e-4);
        let rise_per_5ms = (breath as f64 - last.1 as f64) / dt * 0.005;
        if e.seconds > t0 + 0.004 && rise_per_5ms < PLATEAU_RISE as f64 {
            return (last.1.max(breath), (last.0 - t0) * 1000.0);
        }
        last = (e.seconds, breath);
    }
    (last.1, (last.0 - t0) * 1000.0)
}

/// The articulator's tonguing strength 20 ms after this note-on, fed the take's breath.
fn strength(events: &[TimedEvent], t_on: f64) -> f32 {
    let step = 0.001f64;
    let mut a = Articulator::new(0);
    let start = (t_on - 0.05).max(0.0);
    let mut breath = 0.0f32;
    let mut idx = 0;
    let mut t = start;
    let mut s = 0.0;
    let mut on = false;
    while t < t_on + 0.02 {
        while idx < events.len() && events[idx].seconds <= t {
            if events[idx].status & 0xf0 == 0xb0 && events[idx].d1 == 2 {
                breath = events[idx].d2 as f32;
            }
            idx += 1;
        }
        let rising = !on && t >= t_on;
        on |= rising;
        s = a.update(Triggers { rising, legato: false }, on, 60, breath, step as f32).strength;
        t += step;
    }
    s
}

fn write_wav(path: &str, samples: &[f32]) -> std::io::Result<()> {
    let data_len = (samples.len() * 2) as u32;
    let mut bytes = Vec::with_capacity(44 + data_len as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&SR.to_le_bytes());
    bytes.extend_from_slice(&(SR * 4).to_le_bytes());
    bytes.extend_from_slice(&4u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        bytes.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    std::fs::write(path, bytes)
}

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(file) = args.next() else {
        eprintln!("usage: replay <take.mid> [selection…]");
        std::process::exit(2);
    };
    let events = match std::fs::read(&file).map_err(|e| e.to_string()).and_then(|b| read_smf(&b)) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("{file}: {e}");
            std::process::exit(1);
        }
    };
    println!("{file}: {} events, {:.1} s", events.len(), events.last().map_or(0.0, |e| e.seconds));
    attacks(&events);
    let mut ids: Vec<String> = args.collect();
    if ids.is_empty() {
        ids = PROFILES.iter().flat_map(|p| [p.id.to_string(), format!("waveguide:{}", p.id)]).collect();
    }
    let stem = file.rsplit('/').next().unwrap_or(&file).trim_end_matches(".mid");
    for id in ids {
        if parse_selection(&id).is_none() {
            eprintln!("unknown selection {id}");
            continue;
        }
        let path = format!("target/replay-{stem}-{}.wav", id.replace("waveguide:", "wg-"));
        if let Err(e) = render(&events, &id, &path) {
            eprintln!("{e}");
        }
    }
}
