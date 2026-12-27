//! Standard MIDI Files: write a take (timestamped channel messages) and read one back.
//!
//! Takes are type 0, one track, 1 ms per tick (1000 ticks per quarter at 60 bpm), so EWI
//! breath timing survives exactly and DAWs can open them too. The reader accepts type 0 and 1,
//! merges tracks, follows tempo changes, and returns events in seconds.

/// One channel message at `seconds` from the start.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimedEvent {
    pub seconds: f64,
    pub status: u8,
    pub d1: u8,
    pub d2: u8,
}

const TICKS_PER_QUARTER: u16 = 1000;
const MICROS_PER_QUARTER: u32 = 1_000_000;

fn data_bytes(status: u8) -> usize {
    match status & 0xf0 {
        0xc0 | 0xd0 => 1,
        _ => 2,
    }
}

fn push_varlen(out: &mut Vec<u8>, mut value: u32) {
    let mut bytes = [0u8; 4];
    let mut n = 0;
    loop {
        bytes[n] = (value & 0x7f) as u8;
        n += 1;
        value >>= 7;
        if value == 0 {
            break;
        }
    }
    for i in (0..n).rev() {
        out.push(bytes[i] | if i > 0 { 0x80 } else { 0 });
    }
}

/// Encode channel messages (sorted or not) as a type-0 file with 1 ms ticks.
pub fn write_smf(events: &[TimedEvent]) -> Vec<u8> {
    let mut sorted: Vec<&TimedEvent> = events.iter().filter(|e| (0x80..0xf0).contains(&e.status)).collect();
    sorted.sort_by(|a, b| a.seconds.total_cmp(&b.seconds));
    let mut track = Vec::new();
    // Tempo: 60 bpm, so one tick is one millisecond.
    track.extend_from_slice(&[0x00, 0xff, 0x51, 0x03]);
    track.extend_from_slice(&MICROS_PER_QUARTER.to_be_bytes()[1..]);
    let mut last = 0u32;
    for e in sorted {
        let tick = (e.seconds.max(0.0) * 1000.0).round() as u32;
        push_varlen(&mut track, tick.saturating_sub(last));
        last = tick.max(last);
        track.push(e.status);
        track.push(e.d1 & 0x7f);
        if data_bytes(e.status) == 2 {
            track.push(e.d2 & 0x7f);
        }
    }
    track.extend_from_slice(&[0x00, 0xff, 0x2f, 0x00]);

    let mut out = Vec::with_capacity(track.len() + 22);
    out.extend_from_slice(b"MThd");
    out.extend_from_slice(&6u32.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&TICKS_PER_QUARTER.to_be_bytes());
    out.extend_from_slice(b"MTrk");
    out.extend_from_slice(&(track.len() as u32).to_be_bytes());
    out.extend_from_slice(&track);
    out
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl Reader<'_> {
    fn byte(&mut self) -> Result<u8, String> {
        let b = *self.data.get(self.pos).ok_or("unexpected end of track")?;
        self.pos += 1;
        Ok(b)
    }

    fn varlen(&mut self) -> Result<u32, String> {
        let mut value = 0u32;
        for _ in 0..4 {
            let b = self.byte()?;
            value = value << 7 | (b & 0x7f) as u32;
            if b & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err("variable-length number too long".into())
    }
}

/// Decode a type 0 or 1 file into channel messages in time order.
pub fn read_smf(bytes: &[u8]) -> Result<Vec<TimedEvent>, String> {
    let u16_at = |i: usize| bytes.get(i..i + 2).map(|b| u16::from_be_bytes([b[0], b[1]])).ok_or("truncated header");
    let u32_at =
        |i: usize| bytes.get(i..i + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]])).ok_or("truncated header");
    if bytes.get(0..4) != Some(b"MThd") {
        return Err("not a MIDI file".into());
    }
    let header_len = u32_at(4)? as usize;
    let tracks = u16_at(10)? as usize;
    let division = u16_at(12)?;
    if division & 0x8000 != 0 {
        return Err("SMPTE time division is not supported".into());
    }
    let ppq = division.max(1) as f64;

    // (tick, micros per quarter) tempo map, and raw (tick, message) events from every track.
    let mut tempos: Vec<(u64, u32)> = vec![(0, 500_000)];
    let mut raw: Vec<(u64, u8, u8, u8)> = Vec::new();
    let mut pos = 8 + header_len;
    for _ in 0..tracks {
        if bytes.get(pos..pos + 4) != Some(b"MTrk") {
            return Err("missing track".into());
        }
        let len = u32_at(pos + 4)? as usize;
        let data = bytes.get(pos + 8..pos + 8 + len).ok_or("truncated track")?;
        pos += 8 + len;
        let mut r = Reader { data, pos: 0 };
        let (mut tick, mut running) = (0u64, 0u8);
        while r.pos < data.len() {
            tick += r.varlen()? as u64;
            let mut status = r.byte()?;
            match status {
                0xff => {
                    let kind = r.byte()?;
                    let len = r.varlen()? as usize;
                    let body = data.get(r.pos..r.pos + len).ok_or("truncated meta event")?;
                    r.pos += len;
                    if kind == 0x51 && len == 3 {
                        tempos.push((tick, u32::from_be_bytes([0, body[0], body[1], body[2]])));
                    }
                    if kind == 0x2f {
                        break;
                    }
                }
                0xf0 | 0xf7 => {
                    let len = r.varlen()? as usize;
                    r.pos += len;
                }
                _ => {
                    let first = if status < 0x80 {
                        let d = status;
                        status = running;
                        if status < 0x80 {
                            return Err("data byte without status".into());
                        }
                        Some(d)
                    } else {
                        running = status;
                        None
                    };
                    let d1 = match first {
                        Some(d) => d,
                        None => r.byte()?,
                    };
                    let d2 = if data_bytes(status) == 2 { r.byte()? } else { 0 };
                    raw.push((tick, status, d1, d2));
                }
            }
        }
    }
    tempos.sort_by_key(|t| t.0);
    raw.sort_by_key(|e| e.0);
    let seconds_at = |tick: u64| {
        let mut seconds = 0.0;
        for (i, &(start, micros)) in tempos.iter().enumerate() {
            let end = tempos.get(i + 1).map_or(u64::MAX, |t| t.0);
            if tick <= start {
                break;
            }
            seconds += (tick.min(end) - start) as f64 / ppq * micros as f64 * 1e-6;
        }
        seconds
    };
    Ok(raw.into_iter().map(|(tick, status, d1, d2)| TimedEvent { seconds: seconds_at(tick), status, d1, d2 }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_take_round_trips_with_millisecond_timing() {
        let events = vec![
            TimedEvent { seconds: 0.0, status: 0xb0, d1: 2, d2: 10 },
            TimedEvent { seconds: 0.004, status: 0x90, d1: 60, d2: 100 },
            TimedEvent { seconds: 0.0051, status: 0xb0, d1: 2, d2: 80 },
            TimedEvent { seconds: 0.250, status: 0xe0, d1: 0, d2: 0x48 },
            TimedEvent { seconds: 1.5, status: 0x80, d1: 60, d2: 0 },
        ];
        let back = read_smf(&write_smf(&events)).unwrap();
        assert_eq!(back.len(), events.len());
        for (a, b) in events.iter().zip(&back) {
            assert_eq!((a.status, a.d1, a.d2), (b.status, b.d1, b.d2));
            assert!((a.seconds - b.seconds).abs() < 0.0006, "{a:?} vs {b:?}");
        }
    }

    #[test]
    fn reads_running_status_and_tempo_changes() {
        // 96 ppq; 120 bpm, then 60 bpm from tick 96.
        let track: Vec<u8> = vec![
            0x00, 0xff, 0x51, 0x03, 0x07, 0xa1, 0x20, // 500 000 µs
            0x00, 0x90, 60, 100, // note on at 0 s
            0x60, 62, 100, // running status, tick 96 = 0.5 s
            0x00, 0xff, 0x51, 0x03, 0x0f, 0x42, 0x40, // 1 000 000 µs from tick 96
            0x60, 0x80, 60, 0, // tick 192 = 0.5 + 1.0 s
            0x00, 0xff, 0x2f, 0x00,
        ];
        let mut file = b"MThd\0\0\0\x06\0\0\0\x01\0\x60MTrk".to_vec();
        file.extend_from_slice(&(track.len() as u32).to_be_bytes());
        file.extend_from_slice(&track);
        let e = read_smf(&file).unwrap();
        assert_eq!(e.len(), 3);
        assert_eq!((e[1].status, e[1].d1), (0x90, 62));
        assert!((e[1].seconds - 0.5).abs() < 1e-9 && (e[2].seconds - 1.5).abs() < 1e-9, "{e:?}");
    }
}
