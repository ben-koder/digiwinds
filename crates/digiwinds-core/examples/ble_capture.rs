//! Replay a raw BLE-MIDI capture (`take-….ble.txt`, written beside a take recorded over BLE)
//! through the decoder and the clock map, and describe the link and the sender's timestamps.
//!
//! ```text
//! cargo run --release -p digiwinds-core --example ble_capture -- <take.ble.txt> [out.mid]
//! ```
//!
//! Reports:
//! - packets: messages per notification, and the spacing of notifications (connection events);
//! - the link: each message's arrival minus its mapped time (delay above the best case), and
//!   messages timed by arrival because their stamp was too old;
//! - the sender: groups of messages sharing one timestamp, how large, and whether they span
//!   notifications. The EWI's DIN output needs ~0.3 ms per byte, so a group of several breath
//!   messages at one millisecond was stamped together by the sender (a backlog), not played so.
//!
//! With `out.mid`, writes the messages at their mapped times (as `dw-sound` records them), to
//! compare clock-map changes against the recorded take.
use digiwinds_core::ble_midi::{ClockMap, Decoder};
use digiwinds_core::smf::{write_smf, TimedEvent};

struct Message {
    packet: usize,
    arrival_ms: f64,
    stamp: u16,
    mapped_ms: f64,
    bytes: Vec<u8>,
}

fn percentile(values: &mut [f64], q: f64) -> f64 {
    if values.is_empty() {
        return f64::NAN;
    }
    values.sort_by(f64::total_cmp);
    values[((values.len() - 1) as f64 * q).round() as usize]
}

fn quartiles(name: &str, values: &mut [f64], unit: &str) {
    println!(
        "  {name}: p10 {:.1} / p50 {:.1} / p90 {:.1} / p99 {:.1} / max {:.1} {unit}",
        percentile(values, 0.1),
        percentile(values, 0.5),
        percentile(values, 0.9),
        percentile(values, 0.99),
        percentile(values, 1.0)
    );
}

fn parse(text: &str) -> Result<Vec<(u64, Vec<u8>)>, String> {
    let mut packets = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split_whitespace();
        let arrival =
            fields.next().and_then(|f| f.parse::<u64>().ok()).ok_or(format!("line {}: no arrival time", n + 1))?;
        let bytes = fields
            .map(|f| u8::from_str_radix(f, 16))
            .collect::<Result<Vec<u8>, _>>()
            .map_err(|e| format!("line {}: {e}", n + 1))?;
        packets.push((arrival, bytes));
    }
    Ok(packets)
}

fn is_breath(m: &Message) -> bool {
    m.bytes.len() == 3 && m.bytes[0] & 0xf0 == 0xb0 && m.bytes[1] == 2
}

fn is_note_on(m: &Message) -> bool {
    m.bytes.len() == 3 && m.bytes[0] & 0xf0 == 0x90 && m.bytes[2] > 0
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(file) = args.first() else {
        eprintln!("usage: ble_capture <take.ble.txt> [out.mid]");
        std::process::exit(2);
    };
    let packets = match std::fs::read_to_string(file).map_err(|e| e.to_string()).and_then(|t| parse(&t)) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{file}: {e}");
            std::process::exit(1);
        }
    };

    let mut decoder = Decoder::new();
    let mut clock = ClockMap::new();
    let mut messages: Vec<Message> = Vec::new();
    for (index, (arrival_us, payload)) in packets.iter().enumerate() {
        let arrival_ms = *arrival_us as f64 / 1000.0;
        decoder.decode(payload, |stamp, bytes| {
            let mapped_ms = clock.map(arrival_ms, stamp);
            messages.push(Message { packet: index, arrival_ms, stamp, mapped_ms, bytes: bytes.to_vec() });
        });
    }
    let duration = packets.last().map_or(0.0, |p| p.0 as f64 / 1e6);
    println!("{file}: {} notifications, {} messages, {duration:.1} s", packets.len(), messages.len());

    let mut per_packet: Vec<f64> =
        (0..packets.len()).map(|i| messages.iter().filter(|m| m.packet == i).count() as f64).collect();
    quartiles("messages per notification", &mut per_packet, "");
    // Notifications closer than 2 ms came in the same connection event.
    let mut gaps: Vec<f64> =
        packets.windows(2).map(|w| (w[1].0 - w[0].0) as f64 / 1000.0).filter(|g| (2.0..100.0).contains(g)).collect();
    quartiles("notification spacing (≥ 2 ms, < 100 ms)", &mut gaps, "ms");

    let mut delay: Vec<f64> = messages.iter().map(|m| m.arrival_ms - m.mapped_ms).collect();
    quartiles("arrival after mapped time (link delay above its best)", &mut delay, "ms");
    println!("  timed by arrival (stamp too old): {} of {}", clock.fallbacks(), messages.len());

    // Groups: consecutive messages with one stamp, holding at least two breath values.
    let (mut groups, mut spanning, mut near_on, mut largest) = (0usize, 0usize, 0usize, 0usize);
    let mut sizes: Vec<f64> = Vec::new();
    let mut i = 0;
    while i < messages.len() {
        let j = (i..messages.len()).find(|&j| messages[j].stamp != messages[i].stamp).unwrap_or(messages.len());
        let group = &messages[i..j];
        if group.iter().filter(|m| is_breath(m)).count() >= 2 {
            groups += 1;
            sizes.push(group.len() as f64);
            largest = largest.max(group.len());
            if group.first().map(|m| m.packet) != group.last().map(|m| m.packet) {
                spanning += 1;
            }
            let t = group[0].mapped_ms;
            if messages.iter().any(|m| is_note_on(m) && (m.mapped_ms - t).abs() < 20.0) {
                near_on += 1;
            }
        }
        i = j;
    }
    println!("  same-stamp groups with ≥ 2 breath values: {groups} (largest {largest} messages; {spanning} span notifications; {near_on} within 20 ms of a note-on)");
    if !sizes.is_empty() {
        quartiles("group size", &mut sizes, "messages");
    }

    if let Some(out) = args.get(1) {
        let events: Vec<TimedEvent> = messages
            .iter()
            .filter(|m| m.bytes.len() >= 2 && (0x80..0xf0).contains(&m.bytes[0]))
            .map(|m| TimedEvent {
                seconds: m.mapped_ms / 1000.0,
                status: m.bytes[0],
                d1: m.bytes[1],
                d2: m.bytes.get(2).copied().unwrap_or(0),
            })
            .collect();
        match std::fs::write(out, write_smf(&events)) {
            Ok(()) => println!("  wrote {} events to {out}", events.len()),
            Err(e) => eprintln!("{out}: {e}"),
        }
    }
}
