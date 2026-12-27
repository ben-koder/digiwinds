//! BLE-MIDI 1.0 packet decoding, as specified in the MIDI Association's *MIDI over Bluetooth Low
//! Energy (BLE-MIDI) 1.0* specification.
//!
//! Transport-free: hosts feed it notification payloads from any BLE stack
//! (btleplug natively, Web Bluetooth in the browser).

pub const SERVICE_UUID: u128 = 0x03b80e5a_ede8_4b33_a751_6ce34ec4c700;
pub const CHARACTERISTIC_UUID: u128 = 0x7772e5db_3868_4112_a1a9_f2669d106bf3;

/// Timestamps are 13-bit milliseconds in the sender's clock.
pub const TIMESTAMP_MODULUS: u16 = 0x2000;

/// `a - b` as a signed distance on the 13-bit timestamp circle.
pub fn timestamp_delta(a: u16, b: u16) -> i16 {
    let d = a.wrapping_sub(b) & (TIMESTAMP_MODULUS - 1);
    if d >= TIMESTAMP_MODULUS / 2 {
        d as i16 - TIMESTAMP_MODULUS as i16
    } else {
        d as i16
    }
}

/// Decodes packets into MIDI messages. SysEx is tracked (so it cannot desync the
/// stream) but not delivered.
#[derive(Debug, Default)]
pub struct Decoder {
    in_sysex: bool,
}

impl Decoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Calls `on_message(timestamp, bytes)` for each channel/system message in `packet`.
    pub fn decode(&mut self, packet: &[u8], mut on_message: impl FnMut(u16, &[u8])) {
        let Some((&header, mut rest)) = packet.split_first() else { return };
        if header & 0xc0 != 0x80 {
            return;
        }
        let mut high = u16::from(header & 0x3f);
        let mut last_low: Option<u8> = None;
        // Running status never survives a packet boundary.
        let mut running: Option<u8> = None;
        // Timestamp of the most recent message in this packet.
        let mut stamp = 0u16;

        // A continuation packet has no timestamp byte right after the header.
        if self.in_sysex && rest.first().is_some_and(|b| b & 0x80 == 0) {
            let end = rest.iter().position(|b| b & 0x80 != 0).unwrap_or(rest.len());
            rest = &rest[end..];
        }

        while let Some((&first, tail)) = rest.split_first() {
            if first & 0x80 == 0 {
                // Data byte at a message boundary: running status without a timestamp byte.
                rest = self.running_message(running, rest, stamp, &mut on_message);
                continue;
            }
            // A set high bit at a message boundary is always a timestamp byte.
            let low = first & 0x7f;
            if last_low.is_some_and(|prev| low < prev) {
                high = (high + 1) & 0x3f;
            }
            last_low = Some(low);
            stamp = high << 7 | u16::from(low);
            rest = tail;

            let Some(&next) = rest.first() else { break };
            if next & 0x80 == 0 {
                rest = self.running_message(running, rest, stamp, &mut on_message);
                continue;
            }
            rest = &rest[1..];
            match next {
                0xf0 => {
                    self.in_sysex = true;
                    let end = rest.iter().position(|b| b & 0x80 != 0).unwrap_or(rest.len());
                    rest = &rest[end..];
                }
                0xf7 => self.in_sysex = false,
                0xf8..=0xff => on_message(stamp, &[next]),
                _ => {
                    let take = data_len(next);
                    let available = rest.iter().take(take).take_while(|b| **b & 0x80 == 0).count();
                    if available == take {
                        let mut msg = [next, 0, 0];
                        msg[1..=take].copy_from_slice(&rest[..take]);
                        on_message(stamp, &msg[..=take]);
                        // System common messages leave running status alone (spec rule 3).
                        if next < 0xf0 {
                            running = Some(next);
                        }
                    }
                    rest = &rest[available..];
                }
            }
        }
    }

    fn running_message<'a>(
        &mut self,
        running: Option<u8>,
        rest: &'a [u8],
        stamp: u16,
        on_message: &mut impl FnMut(u16, &[u8]),
    ) -> &'a [u8] {
        let Some(status) = running else {
            let skip = rest.iter().position(|b| b & 0x80 != 0).unwrap_or(rest.len());
            return &rest[skip..];
        };
        let take = data_len(status);
        let available = rest.iter().take(take).take_while(|b| **b & 0x80 == 0).count();
        if available == take {
            let mut msg = [status, 0, 0];
            msg[1..=take].copy_from_slice(&rest[..take]);
            on_message(stamp, &msg[..=take]);
        }
        &rest[available..]
    }
}

/// Window over which the best (lowest) transport delay is remembered, in ms. Clock drift
/// between the sender and the host (tens of ppm) stays below 0.5 ms over this span.
const OFFSET_WINDOW_MS: f64 = 5_000.0;
/// The mapped time moves toward a new estimate by at most this per message, so the spacing of
/// events is not disturbed when the estimate changes.
const OFFSET_SLEW_MS: f64 = 0.05;
/// An event older than this when it arrives has an unusable timestamp (some devices send none).
const MAX_AGE_MS: f64 = 40.0;

/// Maps the sender's 13-bit millisecond timestamps onto the host's clock.
///
/// The two clocks are unrelated, so only the *spacing* of events is known exactly. The
/// absolute offset is estimated as the lowest `arrival - timestamp` seen recently: a packet can
/// only be delayed by the link, never delivered early, so the fastest packets show the true
/// offset and everything else is `arrival - mapped` late. Playing all events at
/// `mapped + constant delay` removes the link's jitter (connection-interval batching,
/// retransmissions) while keeping every musical interval exact to the timestamp's 1 ms.
///
/// The timestamp wraps every 8.192 s, and the EWI sends nothing while it rests, so a stamp is
/// unwrapped against the arrival time (where the offset says the sender's clock is now), not
/// against the previous stamp: any rest length is resolved, as long as the link delays a
/// message by less than half the wrap (4 s).
#[derive(Debug, Default)]
pub struct ClockMap {
    unwrapped: i64,
    last_arrival: f64,
    window_start: f64,
    cur_min: f64,
    prev_min: f64,
    offset: f64,
    last_event: f64,
    started: bool,
    fallbacks: u64,
}

impl ClockMap {
    pub fn new() -> Self {
        Self::default()
    }

    /// Messages timed by their arrival instead of their timestamp (too old to be real).
    pub fn fallbacks(&self) -> u64 {
        self.fallbacks
    }

    /// Host time (ms, same clock as `arrival_ms`) at which the message with `stamp` was sent.
    /// Never later than `arrival_ms` and never earlier than the previous result.
    pub fn map(&mut self, arrival_ms: f64, stamp: u16) -> f64 {
        if !self.started {
            self.started = true;
            self.unwrapped = i64::from(stamp);
            let raw = arrival_ms - self.unwrapped as f64;
            self.window_start = arrival_ms;
            self.cur_min = raw;
            self.prev_min = f64::INFINITY;
            self.offset = raw;
        } else {
            // The sender's clock now, by the current estimate; the stamp is at most the link's
            // delay before it.
            let expected = (arrival_ms - self.offset).round() as i64;
            let near = expected.rem_euclid(i64::from(TIMESTAMP_MODULUS)) as u16;
            self.unwrapped = expected + i64::from(timestamp_delta(stamp, near));
            let gap = arrival_ms - self.last_arrival;
            if gap > OFFSET_WINDOW_MS {
                // The remembered minimum predates the rest, and the clocks drift apart by tens of
                // ppm. Keep the old offset (if it is now low, events keep their spacing and it
                // slews up; lowering it later would compress an interval), but raise it as far
                // as needed to keep this phrase clear of the age limit. This arrival is a hard
                // bound: nothing arrives before it was sent. The windows start afresh.
                let raw = arrival_ms - self.unwrapped as f64;
                self.offset = self.offset.max(raw - MAX_AGE_MS / 2.0).min(raw);
                self.prev_min = self.offset;
                self.cur_min = raw;
                self.window_start = arrival_ms;
            }
        }
        self.last_arrival = arrival_ms;
        let raw = arrival_ms - self.unwrapped as f64;
        self.cur_min = self.cur_min.min(raw);
        if arrival_ms - self.window_start >= OFFSET_WINDOW_MS {
            self.prev_min = self.cur_min;
            self.cur_min = raw;
            self.window_start = arrival_ms;
        }
        let target = self.cur_min.min(self.prev_min);
        // Slew only upward (a lower estimate is exact evidence and applies at once).
        self.offset = if target < self.offset { target } else { (self.offset + OFFSET_SLEW_MS).min(target) };
        let mut event = self.unwrapped as f64 + self.offset;
        if arrival_ms - event > MAX_AGE_MS {
            self.fallbacks += 1;
            event = arrival_ms;
        }
        event = event.min(arrival_ms).max(self.last_event);
        self.last_event = event;
        event
    }
}

fn data_len(status: u8) -> usize {
    match status {
        0xc0..=0xdf | 0xf1 | 0xf3 => 1,
        0x80..=0xbf | 0xe0..=0xef | 0xf2 => 2,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_all(decoder: &mut Decoder, packet: &[u8]) -> Vec<(u16, Vec<u8>)> {
        let mut out = Vec::new();
        decoder.decode(packet, |t, m| out.push((t, m.to_vec())));
        out
    }

    #[test]
    fn single_message() {
        // Header high=1, timestamp low=5 -> 133 ms.
        let got = decode_all(&mut Decoder::new(), &[0x81, 0x85, 0x90, 60, 100]);
        assert_eq!(got, vec![(133, vec![0x90, 60, 100])]);
    }

    #[test]
    fn several_messages_with_running_status() {
        // Second message: running status with no timestamp byte; third: with one.
        let got = decode_all(&mut Decoder::new(), &[0x80, 0x90, 0xb0, 2, 50, 2, 60, 0x91, 2, 70]);
        assert_eq!(got, vec![(16, vec![0xb0, 2, 50]), (16, vec![0xb0, 2, 60]), (17, vec![0xb0, 2, 70]),]);
    }

    #[test]
    fn two_messages_different_timestamps() {
        let got = decode_all(&mut Decoder::new(), &[0x80, 0x81, 0x90, 60, 100, 0x84, 0x80, 60, 0]);
        assert_eq!(got, vec![(1, vec![0x90, 60, 100]), (4, vec![0x80, 60, 0])]);
    }

    #[test]
    fn low_timestamp_wrap_increments_high() {
        // 0x7f then 0x02 within one packet: 127 -> 130.
        let got = decode_all(&mut Decoder::new(), &[0x80, 0xff, 0x90, 60, 100, 0x82, 0x80, 60, 0]);
        assert_eq!(got[0].0, 127);
        assert_eq!(got[1].0, 130);
    }

    #[test]
    fn program_change_has_one_data_byte() {
        let got = decode_all(&mut Decoder::new(), &[0x80, 0x80, 0xc0, 5]);
        assert_eq!(got, vec![(0, vec![0xc0, 5])]);
    }

    #[test]
    fn real_time_between_running_status_keeps_it() {
        let got = decode_all(&mut Decoder::new(), &[0x80, 0x81, 0xb0, 2, 10, 0x82, 0xf8, 0x83, 2, 20]);
        assert_eq!(got.len(), 3);
        assert_eq!(got[1].1, vec![0xf8]);
        assert_eq!(got[2], (3, vec![0xb0, 2, 20]));
    }

    #[test]
    fn running_status_does_not_cross_packets() {
        let mut decoder = Decoder::new();
        assert_eq!(decode_all(&mut decoder, &[0x80, 0x80, 0xb0, 2, 1]).len(), 1);
        assert!(decode_all(&mut decoder, &[0x80, 0x81, 2, 9]).is_empty());
    }

    #[test]
    fn sysex_spans_packets_without_leaking_data() {
        let mut decoder = Decoder::new();
        // Start, with a note afterwards in the same stream only after EOX.
        assert!(decode_all(&mut decoder, &[0x80, 0x80, 0xf0, 0x7d, 0x01]).is_empty());
        // Continuation: header followed directly by data, then EOX with a timestamp.
        assert!(decode_all(&mut decoder, &[0x80, 0x02, 0x03, 0x82, 0xf7]).is_empty());
        let got = decode_all(&mut decoder, &[0x80, 0x83, 0x90, 60, 100]);
        assert_eq!(got, vec![(3, vec![0x90, 60, 100])]);
    }

    #[test]
    fn empty_and_malformed_packets_are_ignored() {
        let mut decoder = Decoder::new();
        assert!(decode_all(&mut decoder, &[]).is_empty());
        assert!(decode_all(&mut decoder, &[0x80]).is_empty());
        assert!(decode_all(&mut decoder, &[0x40, 0x80, 0x90, 60, 100]).is_empty());
        // Truncated note-on: missing velocity.
        assert!(decode_all(&mut decoder, &[0x80, 0x80, 0x90, 60]).is_empty());
    }

    #[test]
    fn timestamp_delta_wraps() {
        assert_eq!(timestamp_delta(5, 8190), 7);
        assert_eq!(timestamp_delta(8190, 5), -7);
        assert_eq!(timestamp_delta(100, 100), 0);
    }

    #[test]
    fn clock_map_removes_connection_interval_batching() {
        // Events every 3 ms on the sender's clock; the link delivers them in batches at the
        // end of each 15 ms connection event, with 0-2 ms of extra jitter.
        let mut map = ClockMap::new();
        let skew = 1_234.5; // sender and host clocks are unrelated
        let mut mapped = Vec::new();
        for i in 0..200 {
            let sent = 3.0 * i as f64; // sender ms
            let batch_end = ((sent + 1.0) / 15.0).ceil() * 15.0 + (i % 3) as f64;
            let arrival = batch_end + skew;
            let stamp = (sent as i64 & 0x1fff) as u16;
            mapped.push((sent, arrival, map.map(arrival, stamp)));
        }
        // After the first batch, mapped spacing equals the real spacing, to the millisecond.
        for w in mapped[20..].windows(2) {
            let (a, b) = (w[0], w[1]);
            let spacing = b.2 - a.2;
            assert!((spacing - 3.0).abs() <= 1.0, "mapped spacing {spacing}");
            assert!(b.2 <= b.1 + 1e-9, "never in the future");
        }
    }

    #[test]
    fn clock_map_handles_timestamp_wraparound() {
        let mut map = ClockMap::new();
        let mut last: Option<f64> = None;
        for i in 0..40 {
            let sent = 8_100.0 + 10.0 * i as f64; // crosses 8192
            let stamp = (sent as i64 % 8192) as u16;
            let event = map.map(sent + 500.0, stamp);
            if let Some(prev) = last {
                assert!((event - prev - 10.0_f64).abs() < 1.0, "spacing across the wrap: {}", event - prev);
            }
            last = Some(event);
        }
    }

    #[test]
    fn clock_map_keeps_timing_across_rests_of_any_length() {
        // Phrases of events every 6 ms, separated by rests (the EWI sends nothing while it
        // rests); the link delays each by 3-10 ms. Rests longer than half the 8.192 s wrap used
        // to unwrap 8192 ms short and drop every later event back to its arrival time.
        let mut map = ClockMap::new();
        let skew = 77_777.0;
        let mut sent = 0.0;
        let mut jitter = 0u32;
        for rest in [0.0, 5_000.0, 9_000.0, 4_100.0, 12_500.0, 30_000.0, 8_192.0, 100.0] {
            sent += rest;
            let mut previous: Option<f64> = None;
            for i in 0..300 {
                sent += 6.0;
                jitter = (jitter * 5 + 3) % 8;
                let arrival = sent + skew + 3.0 + jitter as f64;
                let stamp = (sent as i64).rem_euclid(8192) as u16;
                let event = map.map(arrival, stamp);
                // The very first messages show the link's floor only once the fastest has arrived.
                let settled = rest > 0.0 || i > 10;
                if let (Some(p), true) = (previous, settled) {
                    assert!((event - p - 6.0).abs() < 0.2, "after a {rest} ms rest: spacing {}", event - p);
                }
                previous = Some(event);
            }
        }
        assert_eq!(map.fallbacks(), 0);
    }

    #[test]
    fn clock_map_tolerates_drift_across_a_long_rest() {
        // The sender's clock runs 60 ppm off; a 10 minute rest drifts the offset by 36 ms.
        for ppm in [-60.0, 60.0] {
            let mut map = ClockMap::new();
            let mut fallbacks_after_rest = 0;
            for (start, n) in [(0.0, 2_000), (600_000.0, 2_000)] {
                let before = map.fallbacks();
                let mut previous: Option<f64> = None;
                for i in 0..n {
                    let host = start + 5.0 * i as f64;
                    let sender = host * (1.0 + ppm * 1e-6);
                    let arrival = host + 4.0 + (i % 3) as f64;
                    let event = map.map(arrival, (sender as i64).rem_euclid(8192) as u16);
                    if let Some(p) = previous {
                        assert!((event - p - 5.0).abs() < 1.1, "{ppm} ppm: spacing {}", event - p);
                    }
                    previous = Some(event);
                }
                fallbacks_after_rest = map.fallbacks() - before;
            }
            assert_eq!(fallbacks_after_rest, 0, "{ppm} ppm");
        }
    }

    #[test]
    fn clock_map_falls_back_to_arrival_when_timestamps_are_useless() {
        // A sender that stamps everything 0 must not push events into the past.
        let mut map = ClockMap::new();
        let mut last = 0.0;
        for i in 0..100 {
            let arrival = 1_000.0 + 20.0 * i as f64;
            last = map.map(arrival, 0);
            assert!(last <= arrival);
        }
        assert!((last - (1_000.0 + 20.0 * 99.0)).abs() < 1e-9, "uses arrival time, got {last}");
    }
}
