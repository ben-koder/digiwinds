//! How a recorded take is timed, and whether the attack reading survives transport timing.
//!
//! ```text
//! cargo run --release -p digiwinds-core --example take_timing -- <take.mid>…
//! ```
//!
//! Per take: the message mix, the spacing of breath (CC 2) messages, groups of messages stamped
//! at the same millisecond, and how long note-on follows the first breath of an attack. Then the
//! articulator reads every attack again with the event times disturbed the ways a transport can
//! disturb them, and reports how much the tonguing strength moves:
//!
//! - `jitter ±N`: every event moved by up to N ms (USB polling, a busy host thread);
//! - `batch N`: events delivered in N ms connection events and timed on arrival (BLE without
//!   usable timestamps: the fallback when a timestamp is unusable);
//! - `spread`: same-millisecond groups spread evenly over the EWI's message period (the other
//!   reading of a group, if the sender stamped a backlog at once).
//!
//! Compare a USB take with a BLE take of the same playing to see what the transport changes.
use digiwinds_core::instrument::Articulator;
use digiwinds_core::smf::{read_smf, TimedEvent};
use digiwinds_core::synth::Triggers;

/// Strength above this reads as a tongued attack.
const TONGUED: f32 = 0.5;

fn is_breath(e: &TimedEvent) -> bool {
    e.status & 0xf0 == 0xb0 && e.d1 == 2
}

fn kind(e: &TimedEvent) -> &'static str {
    match e.status & 0xf0 {
        0xb0 if e.d1 == 2 => "CC2",
        0xb0 => "CC",
        0x90 if e.d2 > 0 => "note-on",
        0x80 | 0x90 => "note-off",
        0xd0 => "aftertouch",
        0xe0 => "pitch bend",
        _ => "other",
    }
}

fn ms(e: &TimedEvent) -> f64 {
    e.seconds * 1000.0
}

fn percentile(values: &mut [f64], q: f64) -> f64 {
    if values.is_empty() {
        return f64::NAN;
    }
    values.sort_by(f64::total_cmp);
    values[((values.len() - 1) as f64 * q).round() as usize]
}

/// Times of note-ons from silence.
fn attack_times(events: &[TimedEvent]) -> Vec<f64> {
    let mut held = 0usize;
    let mut out = Vec::new();
    for e in events {
        match e.status & 0xf0 {
            0x90 if e.d2 > 0 => {
                if held == 0 {
                    out.push(e.seconds);
                }
                held += 1;
            }
            0x80 | 0x90 => held = held.saturating_sub(1),
            _ => {}
        }
    }
    out
}

/// The articulator's tonguing strength up to 40 ms after the note-on at `t_on` (or until the
/// phrase's own note-off, as `Performance` gates it), fed the take's breath in 1 ms steps.
fn strength(events: &[TimedEvent], t_on: f64) -> f32 {
    let step = 0.001f64;
    let mut a = Articulator::new(0);
    let (mut breath, mut idx, mut s, mut started, mut held) = (0.0f32, 0usize, 0.0, false, 0usize);
    let mut t = (t_on - 0.13).max(0.0);
    while idx < events.len() && events[idx].seconds < t - 1e-9 {
        if is_breath(&events[idx]) {
            breath = events[idx].d2 as f32;
        }
        idx += 1;
    }
    while t < t_on + 0.04 {
        let mut rising = false;
        while idx < events.len() && events[idx].seconds <= t + 1e-9 {
            let e = &events[idx];
            if is_breath(e) {
                breath = e.d2 as f32;
            } else if e.status & 0xf0 == 0x90 && e.d2 > 0 && e.seconds >= t_on - 1e-9 {
                if !started {
                    rising = true;
                    started = true;
                }
                held += 1;
            } else if matches!(e.status & 0xf0, 0x80 | 0x90) && started {
                held = held.saturating_sub(1);
                if held == 0 {
                    return s;
                }
            }
            idx += 1;
        }
        s = a.update(Triggers { rising, legato: false }, started && held > 0, 60, breath, step as f32).strength;
        t += step;
    }
    s
}

fn report_transport(events: &[TimedEvent]) -> f64 {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for e in events {
        match counts.iter_mut().find(|(k, _)| *k == kind(e)) {
            Some((_, n)) => *n += 1,
            None => counts.push((kind(e), 1)),
        }
    }
    counts.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
    let mix: Vec<String> = counts.iter().map(|(k, n)| format!("{k} {n}")).collect();
    println!("  messages: {}", mix.join(", "));

    let breath: Vec<f64> = events.iter().filter(|e| is_breath(e)).map(ms).collect();
    let mut gaps: Vec<f64> = breath.windows(2).map(|w| w[1] - w[0]).filter(|g| *g < 100.0).collect();
    let zero = gaps.iter().filter(|g| **g < 0.5).count();
    let mut short: Vec<f64> = gaps.iter().cloned().filter(|g| (3.0..9.5).contains(g)).collect();
    let period = percentile(&mut short, 0.5);
    let mean_short = short.iter().sum::<f64>() / short.len().max(1) as f64;
    println!(
        "  CC2 spacing: p10 {:.0} / p50 {:.0} / p90 {:.0} ms; message period ≈ {mean_short:.2} ms (median {period:.0}); same-ms CC2 pairs {zero} ({:.1} %)",
        percentile(&mut gaps, 0.1),
        percentile(&mut gaps, 0.5),
        percentile(&mut gaps, 0.9),
        100.0 * zero as f64 / gaps.len().max(1) as f64
    );

    // Groups sharing one millisecond, beyond the CC2 + aftertouch pair the EWI always sends.
    let (mut groups, mut largest, mut at_attack) = (0usize, 0usize, 0usize);
    let attacks = attack_times(events);
    let mut i = 0;
    while i < events.len() {
        let j = (i..events.len()).find(|&j| ms(&events[j]) - ms(&events[i]) >= 0.5).unwrap_or(events.len());
        let n_breath = events[i..j].iter().filter(|e| is_breath(e)).count();
        if n_breath >= 2 {
            groups += 1;
            largest = largest.max(j - i);
            if attacks.iter().any(|t| (t - events[i].seconds).abs() < 0.02) {
                at_attack += 1;
            }
        }
        i = j;
    }
    println!("  same-ms groups with ≥ 2 breath values: {groups} (largest {largest} messages; {at_attack} within 20 ms of an attack)");

    let mut delays: Vec<f64> = Vec::new();
    let mut first_level: Vec<f64> = Vec::new();
    for t_on in &attacks {
        let first = events
            .iter()
            .filter(|e| is_breath(e) && e.seconds <= *t_on && e.seconds > t_on - 0.2)
            .scan(0u8, |prev, e| {
                let start = *prev == 0 && e.d2 > 0;
                *prev = e.d2;
                Some((start, e))
            })
            .filter(|(start, _)| *start)
            .last()
            .map(|(_, e)| e);
        if let Some(e) = first {
            delays.push((t_on - e.seconds) * 1000.0);
            first_level.push(e.d2 as f64);
        }
    }
    println!(
        "  attacks: {}; note-on after the first breath: p10 {:.0} / p50 {:.0} / p90 {:.0} ms; first breath value p10 {:.0} / p50 {:.0} / p90 {:.0}",
        attacks.len(),
        percentile(&mut delays, 0.1),
        percentile(&mut delays, 0.5),
        percentile(&mut delays, 0.9),
        percentile(&mut first_level, 0.1),
        percentile(&mut first_level, 0.5),
        percentile(&mut first_level, 0.9),
    );
    if period.is_finite() {
        mean_short
    } else {
        6.0
    }
}

/// Deterministic pseudo-random numbers in -1..1.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
    }
}

/// Events with new times (`retime(index, ms) -> ms`), kept in their original order.
fn retimed(events: &[TimedEvent], mut retime: impl FnMut(usize, f64) -> f64) -> Vec<TimedEvent> {
    let mut last = 0.0f64;
    events
        .iter()
        .enumerate()
        .map(|(i, e)| {
            last = last.max(retime(i, ms(e)));
            TimedEvent { seconds: last / 1000.0, ..*e }
        })
        .collect()
}

/// Same-millisecond groups spread evenly over `period_ms` per breath value, starting at the group's time.
fn spread_groups(events: &[TimedEvent], period_ms: f64) -> Vec<TimedEvent> {
    let mut out = events.to_vec();
    let mut i = 0;
    while i < events.len() {
        let j = (i..events.len()).find(|&j| ms(&events[j]) - ms(&events[i]) >= 0.5).unwrap_or(events.len());
        let mut k = 0usize;
        for e in &mut out[i..j] {
            if is_breath(e) && k > 0 {
                e.seconds += k as f64 * period_ms / 1000.0;
            }
            if is_breath(e) {
                k += 1;
            } else if k > 0 {
                e.seconds += (k - 1) as f64 * period_ms / 1000.0;
            }
        }
        i = j;
    }
    out.sort_by(|a, b| a.seconds.total_cmp(&b.seconds));
    out
}

/// `attacks` are the note-on times of the take as recorded; a retimed copy moves them, so
/// each copy finds its own note-ons (in the same order).
fn robustness(events: &[TimedEvent], period_ms: f64) {
    let attacks = attack_times(events);
    if attacks.is_empty() {
        return;
    }
    let base: Vec<f32> = attacks.iter().map(|t| strength(events, *t)).collect();
    let tongued = base.iter().filter(|s| **s > TONGUED).count();
    println!("  strength: {tongued}/{} attacks read as tongued", base.len());
    let check = |name: &str, moved: Vec<TimedEvent>| {
        let moved_attacks = attack_times(&moved);
        if moved_attacks.len() != attacks.len() {
            println!("  {name:<12} changed the number of attacks ({} → {})", attacks.len(), moved_attacks.len());
            return;
        }
        let strengths: Vec<f32> = moved_attacks.iter().map(|t| strength(&moved, *t)).collect();
        let mut diffs: Vec<f64> = base.iter().zip(&strengths).map(|(a, b)| (a - b).abs() as f64).collect();
        let flips = base.iter().zip(&strengths).filter(|(a, b)| (**a > TONGUED) != (**b > TONGUED)).count();
        println!(
            "  {name:<12} |Δ strength| p50 {:.2} / p95 {:.2} / max {:.2}; tongue/breath flips {flips}/{}",
            percentile(&mut diffs.clone(), 0.5),
            percentile(&mut diffs.clone(), 0.95),
            percentile(&mut diffs, 1.0),
            base.len()
        );
    };
    for amount in [1.0, 3.0, 6.0] {
        let mut rng = Lcg(42);
        check(&format!("jitter ±{amount:.0}"), retimed(events, |_, t| t + amount * rng.next()));
    }
    for interval in [7.5, 15.0] {
        check(&format!("batch {interval}"), retimed(events, |_, t| (t / interval).ceil() * interval));
    }
    check("spread", spread_groups(events, period_ms));
}

fn main() {
    let files: Vec<String> = std::env::args().skip(1).collect();
    if files.is_empty() {
        eprintln!("usage: take_timing <take.mid>…");
        std::process::exit(2);
    }
    for file in files {
        let events = match std::fs::read(&file).map_err(|e| e.to_string()).and_then(|b| read_smf(&b)) {
            Ok(e) => e,
            Err(e) => {
                eprintln!("{file}: {e}");
                continue;
            }
        };
        println!("{file}: {} events, {:.1} s", events.len(), events.last().map_or(0.0, |e| e.seconds));
        let period = report_transport(&events);
        robustness(&events, period);
    }
}
