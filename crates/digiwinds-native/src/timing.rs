//! Sample-accurate MIDI timing.
//!
//! A naive host applies every MIDI event at the start of the next audio buffer. With a 10 ms
//! WASAPI period (or a BLE connection event that delivers several messages at once) events
//! that were played milliseconds apart land on the same sample: the rhythm is quantised.
//!
//! Instead, each event carries the time it *happened* (`at_us`, microseconds on this process's
//! monotonic clock, see [`now_us`]). The audio callback maps host time to the sample clock
//! ([`FrameClock`]) and renders the buffer in pieces, applying each event at the sample where
//! `at_us + delay` falls ([`Scheduler`]). Every event is shifted by the same `delay`, so latency
//! is constant and the spacing between events is preserved to the sample, independent of buffer
//! size and of the transport's batching.
//!
//! The delay is found by the program ([`AUTO`]): when events arrive that would play before the
//! buffer being filled, the delay is raised at once by exactly that much (so the whole batch keeps
//! its spacing); when the recent arrivals needed less, it is lowered slowly. It settles on the
//! smallest delay that still places every event: about one period for a local MIDI port, one
//! period plus the link's jitter for BLE. A fixed margin can be chosen instead.

use std::sync::OnceLock;
use std::time::Instant;

use rtrb::Consumer;

static EPOCH: OnceLock<Instant> = OnceLock::new();

/// Microseconds on the process-wide monotonic clock used for event times.
pub fn now_us() -> u64 {
    EPOCH.get_or_init(Instant::now).elapsed().as_micros() as u64
}

/// `t` on the same clock (0 for instants before the clock started).
pub fn instant_us(t: Instant) -> u64 {
    t.saturating_duration_since(*EPOCH.get_or_init(Instant::now)).as_micros() as u64
}

/// A MIDI message (`status | d1 << 8 | d2 << 16`) and when it happened.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TimedMidi {
    pub at_us: u64,
    pub msg: u32,
}

/// Window over which the lowest `callback time - stamp` is remembered (and the one before it).
const STAMP_WINDOW_US: f64 = 2_000_000.0;
/// The offset rises by at most this per message, so spacing is not disturbed when it does.
const STAMP_SLEW_US: f64 = 20.0;
/// A stamp this much older than its callback is not believed (a backend without stamps).
const STAMP_MAX_AGE_US: f64 = 20_000.0;

/// Maps a MIDI backend's own receive stamps (µs on an unknown clock: ALSA's queue, WinMM's
/// `midiInStart`, CoreMIDI host time) onto [`now_us`].
///
/// The stamp is taken when the event arrives (in the kernel for ALSA); the callback runs after
/// the input thread has woken, which on a busy machine can be milliseconds later and varies
/// from event to event. The offset between the clocks is the lowest `callback - stamp` seen
/// recently (the callbacks that ran at once), so the event time keeps the stamp's spacing.
#[derive(Debug, Default)]
pub struct StampMap {
    started: bool,
    offset: f64,
    window_start: f64,
    cur_min: f64,
    prev_min: f64,
    last: u64,
    fallbacks: u64,
}

impl StampMap {
    pub fn new() -> Self {
        Self::default()
    }

    /// Events timed by their callback because their stamp was unusable.
    pub fn fallbacks(&self) -> u64 {
        self.fallbacks
    }

    /// Event time on the [`now_us`] clock for an event stamped `stamp_us` whose callback ran at
    /// `callback_us`. Never later than the callback, never earlier than the previous result.
    pub fn map(&mut self, callback_us: u64, stamp_us: u64) -> u64 {
        let now = callback_us as f64;
        let raw = now - stamp_us as f64;
        if !self.started {
            self.started = true;
            self.offset = raw;
            self.cur_min = raw;
            self.prev_min = f64::INFINITY;
            self.window_start = now;
        } else if now - self.window_start > 2.0 * STAMP_WINDOW_US {
            // After a rest the windows predate it: keep the offset (lowering it later would
            // compress an interval), raised only if the clocks have drifted far, and start the
            // windows afresh. The callback is a hard bound: no event is stamped after it.
            self.offset = self.offset.max(raw - STAMP_MAX_AGE_US / 2.0).min(raw);
            self.prev_min = self.offset;
            self.cur_min = raw;
            self.window_start = now;
        }
        self.cur_min = self.cur_min.min(raw);
        if now - self.window_start >= STAMP_WINDOW_US {
            self.prev_min = self.cur_min;
            self.cur_min = raw;
            self.window_start = now;
        }
        let target = self.cur_min.min(self.prev_min);
        self.offset = if target < self.offset { target } else { (self.offset + STAMP_SLEW_US).min(target) };
        let mut at = stamp_us as f64 + self.offset;
        if now - at > STAMP_MAX_AGE_US {
            self.fallbacks += 1;
            at = now;
        }
        let at = (at.min(now).max(0.0) as u64).max(self.last);
        self.last = at;
        at
    }
}

/// The first part of a stream is ignored: backends often deliver a burst of callbacks to prime
/// their buffer, which says nothing about the steady-state timing.
const SKIP_US: f64 = 250_000.0;
/// Estimate collection time before events are scheduled by time (they apply at once until then).
const WARMUP_US: f64 = 1_000_000.0;
/// The best-case callback time is the minimum over this window and the one before it.
const BUCKET_US: f64 = 1_000_000.0;
/// How fast the estimate may move (audio and system clocks differ by tens of ppm).
const SLEW: f64 = 1e-3;
/// A difference larger than this is a step (device change, stall), not drift: jump.
const JUMP_US: f64 = 5_000.0;
/// A gap between callbacks longer than this means the stream stalled: estimate again.
const STALL_US: f64 = 100_000.0;

/// `extra_us` value that selects the adaptive delay.
pub const AUTO: u32 = u32::MAX;
/// The adaptive delay starts this far above one period, until arrivals say what is needed.
const AUTO_START_US: f64 = 2_000.0;
/// Added to what arrivals need, for the sample clock's own estimation error.
const AUTO_GUARD_US: f64 = 500.0;
/// The adaptive delay never exceeds one period plus this (a link that bad is not played with).
const AUTO_MAX_EXTRA_US: f64 = 40_000.0;
/// The delay falls by at most this much per second of playing (under 1% of tempo).
const AUTO_RELEASE_US_PER_S: f64 = 8_000.0;
/// What arrivals needed is remembered over this window and the one before it.
const AUTO_WINDOW_US: f64 = 1_000_000.0;

/// Relates host time to the position in the sample stream.
///
/// A callback can only run late, never early, so `callback_time - frames_so_far / rate` is
/// smallest for the callbacks that ran on time. The minimum over a sliding window is the
/// timeline of the sample clock, free of wake-up jitter.
#[derive(Debug, Clone)]
pub struct FrameClock {
    rate: f64,
    /// Frames rendered before the current callback.
    frames: u64,
    started_us: Option<f64>,
    last_us: f64,
    window_start_us: f64,
    cur_min: f64,
    prev_min: f64,
    /// Host time at which frame 0 of the stream plays, once locked.
    base_us: f64,
    locked: bool,
}

impl FrameClock {
    pub fn new(rate: f32) -> Self {
        Self {
            rate: rate as f64,
            frames: 0,
            started_us: None,
            last_us: 0.0,
            window_start_us: 0.0,
            cur_min: f64::INFINITY,
            prev_min: f64::INFINITY,
            base_us: 0.0,
            locked: false,
        }
    }

    /// Forget everything (a new stream, possibly at another rate).
    pub fn reset(&mut self, rate: f32) {
        *self = Self::new(rate);
    }

    pub fn is_locked(&self) -> bool {
        self.locked
    }

    /// Frames rendered before the current callback.
    pub fn position(&self) -> u64 {
        self.frames
    }

    /// Call at the start of every callback, `now_us` being the time it started.
    pub fn begin(&mut self, now_us: u64) {
        let now = now_us as f64;
        let observed = now - self.frames as f64 * 1e6 / self.rate;
        let Some(started) = self.started_us else {
            self.started_us = Some(now);
            self.last_us = now;
            return;
        };
        let elapsed = now - self.last_us;
        self.last_us = now;
        if elapsed > STALL_US {
            let (rate, frames) = (self.rate as f32, self.frames);
            self.reset(rate);
            self.frames = frames;
            self.started_us = Some(now);
            self.last_us = now;
            return;
        }
        if !self.locked {
            if now - started >= SKIP_US {
                self.cur_min = self.cur_min.min(observed);
            }
            if now - started >= WARMUP_US && self.cur_min.is_finite() {
                self.base_us = self.cur_min;
                self.locked = true;
                self.window_start_us = now;
                self.prev_min = f64::INFINITY;
                self.cur_min = observed;
            }
            return;
        }
        self.cur_min = self.cur_min.min(observed);
        if now - self.window_start_us >= BUCKET_US {
            self.prev_min = self.cur_min;
            self.cur_min = observed;
            self.window_start_us = now;
        }
        let target = self.cur_min.min(self.prev_min);
        let diff = target - self.base_us;
        if diff.abs() > JUMP_US {
            self.base_us = target;
        } else {
            let step = elapsed * SLEW;
            self.base_us += diff.clamp(-step, step);
        }
    }

    /// Call after rendering the callback's `frames` frames.
    pub fn end(&mut self, frames: usize) {
        self.frames += frames as u64;
    }

    /// Host time at which the first frame of the current callback plays. `None` until locked.
    pub fn buffer_start_us(&self) -> Option<f64> {
        self.locked.then_some(self.base_us + self.frames as f64 * 1e6 / self.rate)
    }

    /// Position, in frames from the start of the current callback, that plays at host time
    /// `host_us`. `None` until locked.
    pub fn frame_at(&self, host_us: f64) -> Option<f64> {
        self.locked.then_some((host_us - self.base_us) * self.rate / 1e6 - self.frames as f64)
    }
}

/// What one callback did, for the status line.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RunStats {
    pub applied: u32,
    /// Events whose time had passed by more than [`LATE_US`]: the delay is too small for the
    /// transport's jitter, and they were applied at the start of the buffer.
    pub late: u32,
    pub worst_late_us: u32,
}

/// An event this close after a tick belongs to it (frames).
const ON_TICK_FRAMES: f64 = 1e-3;
/// Lateness below this is rounding, not a miss.
pub const LATE_US: f64 = 500.0;
/// Events this far ahead of the buffer are not real (a bad timestamp): apply them now.
const HORIZON_US: f64 = 100_000.0;
/// The peak callback size decays by this factor per callback.
const PEAK_DECAY: f64 = 0.999;

/// Receiver of a callback's pieces.
pub trait Sink {
    fn render(&mut self, from: usize, to: usize);
    fn apply(&mut self, event: TimedMidi);
}

struct FnSink<R, A> {
    render: R,
    apply: A,
}

impl<R: FnMut(usize, usize), A: FnMut(u32)> Sink for FnSink<R, A> {
    fn render(&mut self, from: usize, to: usize) {
        (self.render)(from, to);
    }

    fn apply(&mut self, event: TimedMidi) {
        (self.apply)(event.msg);
    }
}

/// Applies timed events inside audio callbacks.
pub struct Scheduler {
    clock: FrameClock,
    /// Events are placed on a grid of this many frames (the engines update their controls in
    /// blocks of this size, so finer placement would only create tiny blocks).
    grid: u64,
    peak_frames: f64,
    auto: AutoDelay,
    /// Events left in the queue after the previous callback: they have been seen already.
    seen: usize,
}

/// State of the adaptive delay.
#[derive(Debug, Default)]
struct AutoDelay {
    /// Total delay now (µs); `None` before the first callback.
    delay_us: Option<f64>,
    window_start_us: f64,
    cur_peak: f64,
    prev_peak: f64,
    last_us: f64,
}

impl Scheduler {
    pub fn new(rate: f32, grid: usize) -> Self {
        Self {
            clock: FrameClock::new(rate),
            grid: grid.max(1) as u64,
            peak_frames: 0.0,
            auto: AutoDelay::default(),
            seen: 0,
        }
    }

    /// A new stream: forget the timing estimate.
    pub fn reset(&mut self, rate: f32) {
        self.clock.reset(rate);
        self.peak_frames = 0.0;
        self.auto = AutoDelay::default();
        self.seen = 0;
    }

    pub fn locked(&self) -> bool {
        self.clock.is_locked()
    }

    /// The delay added to every event (µs): the adaptive one for [`AUTO`], else one callback
    /// period plus `extra_us`.
    pub fn delay_us(&self, extra_us: u32) -> f64 {
        let period = self.peak_frames * 1e6 / self.clock.rate;
        if extra_us == AUTO {
            return self.auto.delay_us.unwrap_or(period + AUTO_START_US);
        }
        period + extra_us as f64
    }

    /// [`Scheduler::run`] with closures, when `render` and `apply` need no shared state.
    pub fn run_with(
        &mut self,
        events: &mut Consumer<TimedMidi>,
        now_us: u64,
        frames: usize,
        extra_us: u32,
        render: impl FnMut(usize, usize),
        apply: impl FnMut(u32),
    ) -> RunStats {
        self.run(events, now_us, frames, extra_us, &mut FnSink { render, apply })
    }

    /// Renders one callback of `frames` frames: `sink.render(from, to)` must produce frames
    /// `from..to`, and `sink.apply(msg)` delivers an event, always between two `render` calls.
    pub fn run(
        &mut self,
        events: &mut Consumer<TimedMidi>,
        now_us: u64,
        frames: usize,
        extra_us: u32,
        sink: &mut impl Sink,
    ) -> RunStats {
        let mut stats = RunStats::default();
        self.peak_frames = (frames as f64).max(self.peak_frames * PEAK_DECAY);
        self.clock.begin(now_us);
        if extra_us == AUTO {
            self.adapt(events, now_us);
        }
        let delay = self.delay_us(extra_us);
        let rate = self.clock.rate;
        let mut pos = 0usize;
        while pos < frames {
            let mut stop = frames;
            while let Ok(event) = events.peek() {
                let slot = self.slot(event.at_us as f64 + delay, rate);
                if slot.frame <= pos as i64 {
                    let due = *event;
                    let _ = events.pop();
                    stats.applied += 1;
                    if slot.late_us > LATE_US {
                        stats.late += 1;
                        stats.worst_late_us = stats.worst_late_us.max(slot.late_us as u32);
                    }
                    sink.apply(due);
                } else {
                    stop = stop.min(slot.frame as usize);
                    break;
                }
            }
            sink.render(pos, stop);
            pos = stop;
        }
        self.clock.end(frames);
        self.seen = events.slots();
        stats
    }

    /// Updates the adaptive delay from the events that arrived since the last callback.
    ///
    /// An event's *age* when first seen (buffer start minus its time) is the delay it needs to
    /// play at the buffer start. The oldest new event decides: a larger need raises the delay at
    /// once, and what the last one to two seconds needed lets it fall slowly. Events that wait in
    /// the queue for their time are not looked at again (their age grows to the delay by design).
    fn adapt(&mut self, events: &mut Consumer<TimedMidi>, now_us: u64) {
        let period_us = self.peak_frames * 1e6 / self.clock.rate;
        let now = now_us as f64;
        let auto = &mut self.auto;
        let delay = auto.delay_us.get_or_insert(period_us + AUTO_START_US);
        let elapsed_s = ((now - auto.last_us).clamp(0.0, 250_000.0)) / 1e6;
        auto.last_us = now;
        let Some(start_us) = self.clock.buffer_start_us() else { return };

        let queued = events.slots();
        let first_new = self.seen.min(queued);
        let mut need = None;
        if queued > first_new {
            if let Ok(chunk) = events.read_chunk(queued) {
                let (a, b) = chunk.as_slices();
                let oldest = if first_new < a.len() { a[first_new] } else { b[first_new - a.len()] };
                need = Some(start_us - oldest.at_us as f64 + AUTO_GUARD_US);
            }
        }
        if now - auto.window_start_us >= AUTO_WINDOW_US {
            auto.prev_peak = auto.cur_peak;
            auto.cur_peak = 0.0;
            auto.window_start_us = now;
        }
        let cap = period_us + AUTO_MAX_EXTRA_US;
        if let Some(need) = need {
            let need = need.min(cap);
            auto.cur_peak = auto.cur_peak.max(need);
            if need > *delay {
                *delay = need;
            }
        }
        // Nothing arrived in the window (the player rests): no evidence, so no change.
        let wanted = auto.cur_peak.max(auto.prev_peak);
        if wanted > 0.0 && wanted < *delay {
            *delay = wanted.max(*delay - AUTO_RELEASE_US_PER_S * elapsed_s);
        }
    }

    fn slot(&self, host_us: f64, rate: f64) -> Slot {
        let now = Slot { frame: i64::MIN, late_us: 0.0 };
        let Some(f) = self.clock.frame_at(host_us) else { return now };
        if f * 1e6 / rate > HORIZON_US {
            return now;
        }
        let late_us = (-f * 1e6 / rate).max(0.0);
        // Quantise on the stream's own frame grid so block boundaries agree between callbacks.
        let position = self.clock.position() as f64;
        let grid = self.grid as f64;
        // The next tick at or after the event, never an earlier one. The tolerance keeps an event
        // that falls on a tick there despite rounding in the clock arithmetic.
        let on_grid = ((position + f - ON_TICK_FRAMES) / grid).ceil() * grid - position;
        Slot { frame: on_grid as i64, late_us }
    }
}

struct Slot {
    frame: i64,
    late_us: f64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use rtrb::RingBuffer;

    /// Runs one callback at a locked clock and returns the frame each event was applied at.
    fn applied_frames(events_after_start_frames: &[f64]) -> Vec<usize> {
        let rate = 48_000.0;
        let mut sched = Scheduler::new(rate, 16);
        let (mut tx, mut rx) = RingBuffer::<TimedMidi>::new(64);
        let period_us = |k: u64| 1_000_000 + k * 10_000;
        for k in 0..200 {
            sched.run_with(&mut rx, period_us(k), 480, 0, |_, _| {}, |_| {});
        }
        // With no extra margin the delay is one period: aim at frames of the next buffer.
        let start = sched.clock.buffer_start_us().expect("locked") - sched.delay_us(0);
        for &frame in events_after_start_frames {
            tx.push(TimedMidi { at_us: (start + frame * 1e6 / f64::from(rate)).round() as u64, msg: 0 }).unwrap();
        }
        let position = std::cell::Cell::new(0);
        let mut applied = Vec::new();
        sched.run_with(&mut rx, period_us(200), 480, 0, |_, to| position.set(to), |_| applied.push(position.get()));
        applied
    }

    #[test]
    fn events_take_the_next_tick_and_never_an_earlier_one() {
        // 48 000 Hz times are not whole microseconds, so stay clear of the ticks themselves.
        assert_eq!(applied_frames(&[30.0, 31.0, 33.0, 39.0, 47.0, 100.5]), [32, 32, 48, 48, 48, 112]);
    }

    const RATE: f32 = 48_000.0;
    /// The simulated stream's first callback is due at this host time.
    const START_US: f64 = 1_000_000.0;

    /// Deterministic pseudo-random numbers in `0..max`.
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self, max: f64) -> f64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (self.0 >> 33) as f64 / (1u64 << 31) as f64 * max
        }
    }

    struct Scenario {
        period: usize,
        /// Callbacks start up to this late.
        jitter_us: f64,
        extra_us: u32,
        /// Events reach the ring this long after they happened.
        lag_us: f64,
        /// Events are delivered at multiples of this (a BLE connection interval); 0 is at once.
        batch_us: f64,
        /// This event is held up by this much (a radio retransmission); later ones wait behind it.
        spike: Option<(usize, f64)>,
    }

    impl Scenario {
        fn new(period: usize, jitter_us: f64, extra_us: u32) -> Self {
            Self { period, jitter_us, extra_us, lag_us: 0.0, batch_us: 0.0, spike: None }
        }
    }

    /// Plays `offsets_us` (event times after the warm-up) through the scheduler. Returns, for
    /// every event, the delay between when it happened and when it was applied on the stream's
    /// own timeline, and the number of late events.
    fn simulate(s: &Scenario, offsets_us: &[u64]) -> (Vec<f64>, u32) {
        let (mut tx, mut rx) = RingBuffer::<TimedMidi>::new(1024);
        let mut sched = Scheduler::new(RATE, 16);
        let mut rng = Lcg(7);
        let period_us = s.period as f64 * 1e6 / RATE as f64;
        let warm = (WARMUP_US / period_us).ceil() as usize + 50;
        let first_event = START_US + (warm + 5) as f64 * period_us;
        let events: Vec<f64> = offsets_us.iter().map(|o| first_event + *o as f64).collect();
        let mut arrivals = Vec::with_capacity(events.len());
        let mut previous = 0.0f64;
        for (i, t) in events.iter().enumerate() {
            let mut at = t + s.lag_us;
            if let Some((index, extra)) = s.spike {
                if i == index {
                    at += extra;
                }
            }
            if s.batch_us > 0.0 {
                at = (at / s.batch_us).ceil() * s.batch_us;
            }
            previous = previous.max(at);
            arrivals.push(previous);
        }
        let (mut next, mut delays, mut late) = (0usize, vec![f64::NAN; events.len()], 0);
        let last = events.last().copied().unwrap_or(first_event);
        let total = ((last - START_US) / period_us) as usize + 20;
        for k in 0..total {
            let start = START_US + k as f64 * period_us + rng.next(s.jitter_us);
            while next < events.len() && arrivals[next] <= start {
                tx.push(TimedMidi { at_us: events[next] as u64, msg: next as u32 }).unwrap();
                next += 1;
            }
            let position = sched.clock.position();
            let cell = std::cell::Cell::new(0usize);
            let applied = std::cell::RefCell::new(vec![]);
            let stats = sched.run_with(
                &mut rx,
                start as u64,
                s.period,
                s.extra_us,
                |_, to| cell.set(to),
                |msg| applied.borrow_mut().push((msg, position + cell.get() as u64)),
            );
            late += stats.late;
            for (msg, at) in applied.into_inner() {
                // Position 0 of the stream plays at START_US on the nominal timeline.
                let played_us = START_US + at as f64 * 1e6 / RATE as f64;
                delays[msg as usize] = played_us - events[msg as usize];
            }
        }
        (delays, late)
    }

    fn spread(values: &[f64]) -> f64 {
        values.iter().cloned().fold(f64::MIN, f64::max) - values.iter().cloned().fold(f64::MAX, f64::min)
    }

    #[test]
    fn spacing_between_events_survives_a_large_jittery_buffer() {
        // WASAPI shared mode: 10 ms periods and 1 ms wake-up jitter. These events alternate
        // 9.8 ms and 2.4 ms apart, so several land inside one buffer.
        let s = Scenario::new(480, 1_000.0, 2_000);
        let offsets: Vec<u64> = (0..60).map(|i| 6_113 * i + (i % 2) * 3_700).collect();
        let (delays, late) = simulate(&s, &offsets);
        assert_eq!(late, 0);
        assert!(delays.iter().all(|d| d.is_finite()), "every event was applied");
        // The same delay for every event to within the 16-frame grid and the clock's jitter,
        // far below the 10 ms the old host quantised to.
        let sp = spread(&delays);
        assert!(sp < 1_500.0, "delay varied by {sp} µs");
    }

    #[test]
    fn delay_is_one_period_plus_margin() {
        let s = Scenario::new(480, 500.0, 1_000);
        let offsets: Vec<u64> = (0..40).map(|i| 9_137 * i).collect();
        let (delays, late) = simulate(&s, &offsets);
        assert_eq!(late, 0);
        let mean = delays.iter().sum::<f64>() / delays.len() as f64;
        assert!((mean - 11_000.0).abs() < 1_500.0, "mean delay {mean} µs, expected 10 ms period + 1 ms margin");
    }

    #[test]
    fn small_buffers_keep_spacing_too() {
        let s = Scenario::new(64, 150.0, 500);
        let offsets: Vec<u64> = (0..80).map(|i| 2_900 * i + (i % 3) * 400).collect();
        let (delays, late) = simulate(&s, &offsets);
        assert_eq!(late, 0);
        let sp = spread(&delays);
        assert!(sp < 600.0, "delay varied by {sp} µs");
    }

    #[test]
    fn transport_lag_within_the_margin_is_absorbed() {
        // BLE: the link delivers events 6 ms after they happened. A 10 ms margin covers it,
        // and the delay stays constant.
        let s = Scenario { lag_us: 6_000.0, ..Scenario::new(128, 200.0, 10_000) };
        let offsets: Vec<u64> = (0..50).map(|i| 3_300 * i).collect();
        let (delays, late) = simulate(&s, &offsets);
        assert_eq!(late, 0);
        assert!(spread(&delays) < 800.0);
    }

    #[test]
    fn a_too_small_margin_is_reported_not_hidden() {
        // The same lag with no margin cannot be placed in time; the misses are counted.
        let s = Scenario { lag_us: 6_000.0, ..Scenario::new(128, 200.0, 0) };
        let offsets: Vec<u64> = (0..50).map(|i| 3_300 * i).collect();
        let (delays, late) = simulate(&s, &offsets);
        assert!(delays.iter().all(|d| d.is_finite()), "late events are still played");
        assert!(late > 0, "lateness must be counted");
    }

    /// Delays of the events after `settle` seconds of playing (the adaptive delay has found its value).
    fn settled(delays: &[f64], offsets: &[u64], settle_s: f64) -> Vec<f64> {
        delays.iter().zip(offsets).filter(|(_, o)| **o as f64 >= settle_s * 1e6).map(|(d, _)| *d).collect()
    }

    #[test]
    fn auto_finds_about_one_period_for_a_local_port() {
        // 10 ms buffers, 1 ms wake-up jitter, events (like a breath controller) every 3.3 ms for 8 s.
        let s = Scenario::new(480, 1_000.0, AUTO);
        let offsets: Vec<u64> = (0..2_400).map(|i| 3_300 * i).collect();
        let (delays, late) = simulate(&s, &offsets);
        assert!(delays.iter().all(|d| d.is_finite()));
        let steady = settled(&delays, &offsets, 3.0);
        let (min, max) =
            (steady.iter().cloned().fold(f64::MAX, f64::min), steady.iter().cloned().fold(f64::MIN, f64::max));
        // Steady state: constant to within the placement grid and the clock's jitter, and about
        // one period (10 ms) plus the guard, not the 12 ms a fixed 2 ms margin costs.
        assert!(max - min < 1_500.0, "delay varied {} µs", max - min);
        let mean = steady.iter().sum::<f64>() / steady.len() as f64;
        assert!(mean < 11_800.0, "mean delay {mean} µs is not minimal");
        assert!(mean > 9_500.0, "mean delay {mean} µs is below one period");
        assert!(late < 5, "{late} late events");
    }

    #[test]
    fn auto_follows_a_ble_connection_interval_and_keeps_spacing_within_batches() {
        // Events every 2.9 ms reach the host in 15 ms connection events, 128-frame buffers.
        let s = Scenario { lag_us: 1_000.0, batch_us: 15_000.0, ..Scenario::new(128, 150.0, AUTO) };
        let offsets: Vec<u64> = (0..2_400).map(|i| 2_900 * i).collect();
        let (delays, late) = simulate(&s, &offsets);
        let steady = settled(&delays, &offsets, 3.0);
        let (min, max) =
            (steady.iter().cloned().fold(f64::MAX, f64::min), steady.iter().cloned().fold(f64::MIN, f64::max));
        assert!(max - min < 1_500.0, "delay varied {} µs", max - min);
        // A batch of up to 15 ms of events: the delay has to cover that plus the period (2.7 ms).
        let mean = steady.iter().sum::<f64>() / steady.len() as f64;
        assert!((15_000.0..19_500.0).contains(&mean), "mean delay {mean} µs");
        assert!(late < 5, "{late} late events");
    }

    #[test]
    fn auto_raises_at_once_and_keeps_the_batch_spacing() {
        // Events reach the host 20 ms after they happened, 3 ms apart, from the very first one.
        // The delay is raised before the first of them is scheduled, so none is late, and the
        // first events play with the same delay: their 3 ms spacing is exact.
        let s = Scenario { lag_us: 20_000.0, ..Scenario::new(128, 100.0, AUTO) };
        let offsets: Vec<u64> = (0..40).map(|i| 3_000 * i).collect();
        let (delays, late) = simulate(&s, &offsets);
        assert_eq!(late, 0);
        assert!(delays[0] > 20_000.0, "first event played {} µs after it happened", delays[0]);
        assert!(spread(&delays[..5]) <= 400.0, "{:?}", &delays[..5]);
        // Later events (other phases against the buffers) may raise it a little more, never by a period.
        assert!(spread(&delays) <= 128.0 * 1e6 / 48_000.0 + 400.0, "{:?}", delays);
    }

    #[test]
    fn auto_gives_back_delay_after_a_retransmission_spike() {
        // A 30 ms hold-up of one event raises the delay; after the spike has left the window the
        // delay falls back, slowly (8 ms/s), to what the link needs.
        let s = Scenario { spike: Some((600, 30_000.0)), ..Scenario::new(128, 100.0, AUTO) };
        let offsets: Vec<u64> = (0..6_000).map(|i| 3_000 * i).collect();
        let (delays, _) = simulate(&s, &offsets);
        let before = delays[500];
        let at_spike = delays[605..640].iter().cloned().fold(f64::MIN, f64::max);
        let after = delays[5_999];
        assert!(at_spike > before + 20_000.0, "spike raised the delay by {} µs", at_spike - before);
        assert!(after < before + 1_500.0, "delay {after} µs did not come back to {before} µs");
        // No step down larger than the release rate allows: neighbouring events never jump.
        let worst_step = delays.windows(2).skip(700).map(|w| (w[1] - w[0]).abs()).fold(0.0, f64::max);
        // One grid step (16 frames, 0.33 ms) is the placement resolution.
        assert!(worst_step < 700.0, "delay moved {worst_step} µs between neighbouring events");
    }

    #[test]
    fn auto_does_not_drift_when_nothing_is_played() {
        let s = Scenario::new(480, 500.0, AUTO);
        // One event, then a pause of 20 s, then another.
        let offsets = [0u64, 20_000_000];
        let (delays, late) = simulate(&s, &offsets);
        assert!(delays.iter().all(|d| d.is_finite()));
        // The delay may have fallen to what the first event needed; the next one raises it again
        // before it is scheduled, so it is never late and never above the starting delay.
        assert!(delays.iter().all(|d| *d < 12_500.0 && *d > 0.0), "{delays:?}");
        assert_eq!(late, 0);
    }

    #[test]
    fn stamp_map_removes_callback_wakeup_jitter() {
        // USB MIDI: events stamped on arrival every 2-5 ms; the callback runs 0.05-3 ms later.
        let mut map = StampMap::new();
        let mut rng = Lcg(3);
        let clock_offset = 5_000_000.0; // the backend's clock started 5 s after ours
        let (mut stamp, mut previous) = (1_000.0f64, None::<(u64, f64)>);
        for phrase in 0..3 {
            if phrase > 0 {
                stamp += 10_000_000.0; // a 10 s rest between phrases
            }
            for i in 0..2_000 {
                let gap = 2_000.0 + (i % 4) as f64 * 1_000.0;
                stamp += gap;
                let callback = stamp + clock_offset + 50.0 + rng.next(3_000.0);
                let at = map.map(callback as u64, stamp as u64);
                if let (Some((p, sent)), true) = (previous, phrase > 0 || i > 400) {
                    let (spacing, real) = (at as f64 - p as f64, stamp - sent);
                    assert!(
                        (spacing - real).abs() < 60.0,
                        "phrase {phrase} event {i}: spacing {spacing} µs, sent {real}"
                    );
                }
                assert!(at as f64 <= callback);
                previous = Some((at, stamp));
            }
        }
        assert_eq!(map.fallbacks(), 0);
    }

    #[test]
    fn stamp_map_uses_the_callback_time_without_stamps() {
        let mut map = StampMap::new();
        let mut at = 0;
        for i in 0..100u64 {
            at = map.map(1_000_000 + 30_000 * i, 0);
        }
        assert_eq!(at, 1_000_000 + 30_000 * 99);
    }

    #[test]
    fn events_apply_immediately_until_locked() {
        let (mut tx, mut rx) = RingBuffer::<TimedMidi>::new(8);
        let mut sched = Scheduler::new(RATE, 16);
        tx.push(TimedMidi { at_us: 5_000, msg: 1 }).unwrap();
        let mut got = vec![];
        sched.run_with(&mut rx, 1_000_000, 480, 0, |_, _| {}, |m| got.push(m));
        assert_eq!(got, vec![1]);
    }

    #[test]
    fn a_stall_restarts_the_estimate() {
        let mut clock = FrameClock::new(RATE);
        for k in 0..250u64 {
            clock.begin(1_000_000 + k * 10_000);
            clock.end(480);
        }
        assert!(clock.is_locked());
        clock.begin(1_000_000 + 250 * 10_000 + 400_000);
        assert!(!clock.is_locked(), "a 400 ms gap must drop the lock");
    }

    #[test]
    fn far_future_timestamps_are_applied_now() {
        let (mut tx, mut rx) = RingBuffer::<TimedMidi>::new(8);
        let mut sched = Scheduler::new(RATE, 16);
        for k in 0..250u64 {
            sched.run_with(&mut rx, 1_000_000 + k * 10_000, 480, 0, |_, _| {}, |_| {});
        }
        assert!(sched.locked());
        tx.push(TimedMidi { at_us: 1_000_000 + 250 * 10_000 + 60_000_000, msg: 9 }).unwrap();
        let mut got = vec![];
        sched.run_with(&mut rx, 1_000_000 + 250 * 10_000, 480, 0, |_, _| {}, |m| got.push(m));
        assert_eq!(got, vec![9]);
    }

    #[test]
    fn render_pieces_cover_the_buffer_exactly() {
        let (mut tx, mut rx) = RingBuffer::<TimedMidi>::new(8);
        let mut sched = Scheduler::new(RATE, 16);
        for k in 0..250u64 {
            sched.run_with(&mut rx, 1_000_000 + k * 10_000, 480, 0, |_, _| {}, |_| {});
        }
        let now = 1_000_000 + 250 * 10_000;
        for dt in [2_000u64, 3_000, 4_500] {
            tx.push(TimedMidi { at_us: now + dt, msg: 1 }).unwrap();
        }
        let mut pieces = vec![];
        sched.run_with(&mut rx, now, 480, 0, |a, b| pieces.push((a, b)), |_| {});
        assert_eq!(pieces.first().unwrap().0, 0);
        assert_eq!(pieces.last().unwrap().1, 480);
        assert!(pieces.windows(2).all(|w| w[0].1 == w[1].0));
        assert!(pieces.iter().all(|&(a, b)| b > a));
    }
}
