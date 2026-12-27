//! The sound engine: audio stream, MIDI input, and the stage, restartable with new device settings.
//!
//! One supervisor thread owns the audio stream and the MIDI input (their handles are not `Send`
//! on every platform and ASIO/COM want the thread that opened them). The rest of the program
//! talks to it through [`Engine`] (atomics for status, [`Engine::apply`] to reconfigure without
//! restarting the process) and through the session, whose queues end in the [`Stage`].
//!
//! Real-time rules: the audio callback owns its [`AudioState`] exclusively (zero `Mutex` / `try_lock`
//! on the audio path; MIDI input hot-swaps arrive via a 2-slot lock-free SPSC ring), flushes
//! denormals in hardware (`FTZ`/`DAZ`), never allocates, and never makes blocking syscalls or D-Bus
//! calls inside any audio or MIDI callback. Its priority is a matter of [`crate::rt`], and what it
//! has to report is counted there and written to the log by the supervisor.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, FromSample, SizedSample};
use digiwinds_app::devices::{DeviceCatalog, DeviceSettings, HostEntry, AUTO_BUFFER, BLE, BUFFERS};
use digiwinds_app::stage::{output_limiter, Plan, Stage};
use digiwinds_core::perform::{bend_add_message, gain_message};
use digiwinds_core::synth::Limiter;
use midir::{Ignore, MidiInput, MidiInputConnection};
use rtrb::{Consumer, Producer, RingBuffer};

use crate::rt::{self, Role};
use crate::timing::{self, Scheduler, Sink, TimedMidi};
use crate::{outputs, say};

pub const MIDI_RING: usize = 4096;
const SWAP_RING: usize = 4;
const MAX_FRAMES: usize = 8192;
const WATCHDOG_EVERY: Duration = Duration::from_millis(250);
const MIDI_RECHECK: Duration = Duration::from_secs(2);
const PREFERRED_RATE: u32 = 48_000;
/// The engines update their controls every 16 frames; events are placed on that grid.
const EVENT_GRID: usize = 16;
/// No stall is reported before the stream has had this long to start (ASIO drivers can take a while).
const STALL_GRACE: Duration = Duration::from_secs(3);
/// A stream is restarted no more often than this: re-initialising a driver is slow, and doing it
/// in a loop makes things worse.
const RESTART_MIN: Duration = Duration::from_secs(3);
/// Longest wait between attempts to open a device that is not there. Looking for one again costs
/// little on Linux; a Windows driver may take seconds each time.
const RETRY_MAX: Duration = Duration::from_secs(if cfg!(target_os = "linux") { 3 } else { 30 });
/// A sound card that was plugged in can be opened a moment after the system lists it.
const SETTLE: Duration = Duration::from_millis(700);
/// So many xruns between two looks of the watchdog mean that the device cannot do with this buffer,
/// not that something came in between.
const XRUNS_TOO_SMALL: u64 = 10;
/// Chosen by the program, the buffer starts at the first and grows no larger than the second: longer
/// ones are felt when playing.
const BUFFER_START: u32 = if cfg!(target_os = "linux") { 48 } else { 64 };
const BUFFER_MAX: u32 = 256;
const XRUN_LOG_EVERY: Duration = Duration::from_secs(5);

#[derive(Default)]
pub struct Stats {
    pub callbacks: AtomicU64,
    pub callback_frames: AtomicU32,
    /// Worst callback work time since the last web status report.
    pub work_ns_max: AtomicU64,
    /// Smoothed callback work time (EMA in ns) for accurate steady CPU load display.
    pub work_ns_avg: AtomicU64,
    /// Predicted time from callback to DAC, as reported by the audio backend.
    pub output_latency_us: AtomicU32,
    pub midi_events: AtomicU64,
    pub dropped: AtomicU64,
    /// Control ticks muted because a model produced a value that was not finite.
    pub faults: AtomicU32,
    /// Silences the stage; also used when input is lost, so that no note hangs.
    pub panic: OnceLock<Arc<AtomicU64>>,
    pub xruns: AtomicU64,
    /// Those from before the stream had settled, which say nothing about its buffer.
    pub xruns_before: AtomicU64,
    pub stream_failed: AtomicBool,
    pub restarts: AtomicU32,
    /// BLE notifications as they arrived while recording, for timing analysis.
    pub packets: Mutex<Option<Packets>>,
    /// Extra delay added to MIDI events on top of one audio period (µs), or `timing::AUTO`.
    pub midi_extra_us: AtomicU32,
    /// Total delay events are given: one period plus the extra (µs).
    pub delay_us: AtomicU32,
    /// MIDI events that arrived too late for their delay and were applied at the start of the buffer.
    pub late_events: AtomicU64,
    pub late_worst_us: AtomicU32,
    /// The timing estimate is locked, so events are placed by their time (else applied at once).
    pub timing_locked: AtomicBool,
    /// The audio driver asked to be reset (ASIO `kAsioResetRequest`): its settings changed.
    pub driver_reset: AtomicBool,
}

impl Stats {
    /// Gaps in the sound since the stream in use has settled.
    pub fn dropouts(&self) -> u64 {
        let before = self.xruns_before.load(Ordering::Relaxed);
        self.xruns.load(Ordering::Relaxed).saturating_sub(before)
    }
}

pub struct Packets {
    /// Event time (µs, [`timing::now_us`]) of the recording's start.
    pub start_us: u64,
    /// Arrival (µs after `start_us`) and payload.
    pub list: Vec<(u64, Vec<u8>)>,
}

/// What the engine is running now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EngineInfo {
    pub host: String,
    pub device: String,
    pub sample_rate: u32,
    pub requested_frames: u32,
    pub midi_port: String,
}

/// What [`Engine::apply`] did.
#[derive(Debug, Default)]
pub struct Applied {
    /// There is no audio output yet; the engine goes on looking (only unattended).
    pub audio_error: Option<String>,
    /// MIDI could not be opened (audio is running).
    pub midi_error: Option<String>,
}

/// One more part: its own stage, input queue and event timing, mixed with the first. What happens
/// to one part's queue or sound cannot reach another.
pub struct Lane {
    stage: Stage,
    plan: Arc<Mutex<Plan>>,
    midi_rx: Consumer<TimedMidi>,
    sched: Scheduler,
}

impl Lane {
    pub fn new(stage: Stage, plan: Arc<Mutex<Plan>>, midi_rx: Consumer<TimedMidi>) -> Self {
        let sched = Scheduler::new(stage.renderer().sample_rate(), EVENT_GRID);
        Self { stage, plan, midi_rx, sched }
    }

    /// Called with the stream stopped.
    fn restart(&mut self, rate: u32) {
        self.stage.restart_stream();
        if self.stage.renderer().sample_rate() != rate as f32 {
            let plan = self.plan.lock().unwrap_or_else(PoisonError::into_inner);
            self.stage.rebuild(rate as f32, &plan);
        }
        discard(&mut self.midi_rx, &mut self.stage);
        self.sched.reset(rate as f32);
    }

    /// Adds one callback's audio into `mix`, which starts silent and is as long as the callback.
    fn add(&mut self, now_us: u64, extra_us: u32, mix: &mut [Vec<f32>; 2], scratch: &mut [Vec<f32>; 2]) {
        if self.stage.begin_callback() {
            discard(&mut self.midi_rx, &mut self.stage);
        }
        let frames = mix[0].len();
        let mut piece = LanePiece { stage: &mut self.stage, mix, scratch };
        self.sched.run(&mut self.midi_rx, now_us, frames, extra_us, &mut piece);
    }
}

/// Drops the input that waits, except where the routing's pedals stand: they may not move again.
fn discard(midi_rx: &mut Consumer<TimedMidi>, stage: &mut Stage) {
    while let Ok(event) = midi_rx.pop() {
        if event.msg as u8 >= 0xf0 {
            stage.midi(event.msg, None);
        }
    }
}

struct LanePiece<'a> {
    stage: &'a mut Stage,
    mix: &'a mut [Vec<f32>; 2],
    scratch: &'a mut [Vec<f32>; 2],
}

impl Sink for LanePiece<'_> {
    fn render(&mut self, from: usize, to: usize) {
        let [left, right] = self.scratch;
        for start in (from..to).step_by(MAX_FRAMES) {
            let n = (to - start).min(MAX_FRAMES);
            self.stage.render(&mut left[..n], &mut right[..n]);
            let volume = self.stage.volume();
            for (channel, part) in self.mix.iter_mut().zip([&left[..n], &right[..n]]) {
                channel[start..start + n].iter_mut().zip(part).for_each(|(m, s)| *m += s * volume);
            }
        }
    }

    fn apply(&mut self, event: TimedMidi) {
        self.stage.midi(event.msg, Some(event.at_us));
    }
}

/// Longest callback the further parts are mixed into.
const MIX_FRAMES: usize = 1 << 15;

enum Msg {
    Route(Option<Consumer<TimedMidi>>, Vec<Lane>, mpsc::Sender<Result<(), String>>),
    Unroute(mpsc::Sender<Result<(), String>>),
    Apply(DeviceSettings, mpsc::Sender<Result<Applied, String>>),
    Catalog(mpsc::Sender<DeviceCatalog>),
}

/// How the engine is to run, beside the devices.
#[derive(Debug, Clone, Copy, Default)]
pub struct Mode {
    /// A router feeds the parts: the MIDI input of the settings is not opened, and
    /// [`Engine::route`] follows.
    pub routed: bool,
    /// Nobody is there to choose devices, as in a box without a screen. The engine then starts
    /// without an output if there is none yet, plays on the best one there is when none was chosen
    /// or the chosen one is away, and changes to a better one when it is plugged in.
    pub unattended: bool,
}

pub struct Engine {
    tx: mpsc::Sender<Msg>,
    pub stats: Arc<Stats>,
    info: Arc<Mutex<EngineInfo>>,
}

impl Engine {
    /// Opens the audio device and MIDI input; blocks until they are up (or failed).
    ///
    /// `stage` is rebuilt from `plan` whenever the device's sample rate differs from its own.
    /// On failure the stage comes back, for another attempt.
    #[allow(clippy::result_large_err)]
    pub fn start(
        settings: DeviceSettings,
        stage: Stage,
        plan: Arc<Mutex<Plan>>,
        mode: Mode,
    ) -> Result<(Engine, Applied), (String, Option<Stage>)> {
        rt::start_helper();
        let stats = Arc::new(Stats::default());
        let _ = stats.panic.set(stage.panic_latch());
        let (stage_tx, stage_rx) = mpsc::channel();
        let info = Arc::new(Mutex::new(EngineInfo::default()));
        let (tx, rx) = mpsc::channel();
        let (thread_stats, thread_info) = (stats.clone(), info.clone());
        // Built on its own thread: the stream and MIDI handles are not `Send` everywhere.
        std::thread::Builder::new()
            .name("engine".into())
            .spawn(move || {
                let mut supervisor = Supervisor {
                    settings: DeviceSettings::default(),
                    plan,
                    waiting: Some(stage),
                    give_back: stage_tx,
                    stats: thread_stats,
                    info: thread_info,
                    parked: None,
                    state_return_rx: None,
                    midi_swap_tx: None,
                    pending_midi_rx: None,
                    routed: mode.routed,
                    unattended: mode.unattended,
                    cards: sound_cards(),
                    cards_changed: None,
                    xruns_logged: (0, Instant::now()),
                    xruns_seen: 0,
                    needed_buffer: 0,
                    stream: None,
                    midi: MidiSource::None,
                    midi_ok: false,
                    last_callbacks: 0,
                    started: Instant::now(),
                    asio: false,
                    stall_reported: false,
                    last_restart: Instant::now(),
                    midi_checked: Instant::now(),
                    retry_at: Instant::now(),
                    retry_delay: RESTART_MIN,
                    last_error: String::new(),
                };
                supervisor.run(rx)
            })
            .map_err(|e| (e.to_string(), None))?;
        let engine = Engine { tx, stats, info };
        match engine.apply(settings) {
            Ok(applied) => Ok((engine, applied)),
            Err(e) => {
                drop(engine);
                Err((e, stage_rx.recv_timeout(Duration::from_secs(2)).ok()))
            }
        }
    }

    /// Reconfigures: rebuilds the audio stream and/or the MIDI input when their settings
    /// changed. On failure the previous audio settings are restored.
    pub fn apply(&self, settings: DeviceSettings) -> Result<Applied, String> {
        let (reply, answer) = mpsc::channel();
        self.tx.send(Msg::Apply(settings, reply)).map_err(|_| "engine stopped".to_string())?;
        answer.recv().map_err(|_| "engine stopped".to_string())?
    }

    /// A router feeds the parts from now on: `first` is what plays the first part (`None`: as
    /// before), `added` are further parts, which stay. The engine closes its own MIDI input. Adding
    /// parts restarts the stream; else the sound goes on.
    pub fn route(&self, first: Option<Consumer<TimedMidi>>, added: Vec<Lane>) -> Result<(), String> {
        self.ask(|reply| Msg::Route(first, added, reply))
    }

    /// The MIDI input of the settings plays the first part again. An error means it could not be
    /// opened.
    pub fn unroute(&self) -> Result<(), String> {
        self.ask(Msg::Unroute)
    }

    fn ask(&self, msg: impl FnOnce(mpsc::Sender<Result<(), String>>) -> Msg) -> Result<(), String> {
        let (reply, answer) = mpsc::channel();
        self.tx.send(msg(reply)).map_err(|_| "engine stopped".to_string())?;
        answer.recv().map_err(|_| "engine stopped".to_string())?
    }

    /// The devices the machine offers. Asked of the engine thread: ASIO drivers (COM) must only be
    /// touched from the thread that runs them, and listing must not disturb the running driver.
    pub fn catalog(&self) -> DeviceCatalog {
        let (reply, answer) = mpsc::channel();
        if self.tx.send(Msg::Catalog(reply)).is_err() {
            return DeviceCatalog::default();
        }
        answer.recv().unwrap_or_default()
    }

    pub fn info(&self) -> EngineInfo {
        self.info.lock().map(|i| i.clone()).unwrap_or_default()
    }
}

enum MidiSource {
    None,
    Port(#[allow(dead_code)] MidiInputConnection<()>),
    #[cfg(feature = "ble")]
    Ble(#[allow(dead_code)] crate::ble::BleHandle),
}

type MidiSwapPair = (Producer<Consumer<TimedMidi>>, Consumer<Consumer<TimedMidi>>);

struct Supervisor {
    /// The settings in effect (audio fields: the last stream that opened).
    settings: DeviceSettings,
    plan: Arc<Mutex<Plan>>,
    /// The stage before the first stream exists.
    waiting: Option<Stage>,
    /// Returns the stage if the engine never got a stream.
    give_back: mpsc::Sender<Stage>,
    stats: Arc<Stats>,
    info: Arc<Mutex<EngineInfo>>,
    /// Owned directly by the audio callback closure while a stream runs; reclaimed via
    /// `state_return_rx` when the stream is dropped, so the callback needs zero `Mutex`.
    parked: Option<AudioState>,
    state_return_rx: Option<mpsc::Receiver<AudioState>>,
    /// Lock-free SPSC ring to hand a newly opened MIDI `Consumer` to the running audio callback,
    /// plus a return ring so the old `Consumer` is dropped on the supervisor thread (never freeing
    /// heap memory on the audio thread!).
    midi_swap_tx: Option<MidiSwapPair>,
    pending_midi_rx: Option<Consumer<TimedMidi>>,
    /// Input comes from a router: the MIDI choice of the settings is not used.
    routed: bool,
    unattended: bool,
    /// The machine's sound cards as last seen, and when they became others.
    cards: String,
    cards_changed: Option<Instant>,
    /// How many xruns the log knows of, and since when.
    xruns_logged: (u64, Instant),
    xruns_seen: u64,
    /// The buffer the output turned out to need, if the program is to choose it.
    needed_buffer: u32,
    stream: Option<cpal::Stream>,
    midi: MidiSource,
    midi_ok: bool,
    last_callbacks: u64,
    /// When the current stream started, and whether it is on ASIO.
    started: Instant,
    asio: bool,
    stall_reported: bool,
    last_restart: Instant,
    /// When automatic MIDI input last compared the running link with the hardware ports.
    midi_checked: Instant,
    retry_at: Instant,
    retry_delay: Duration,
    last_error: String,
}

impl Supervisor {
    fn reclaim_state(&mut self) {
        // Drop the stream first: cpal joins the worker thread and drops the callback closure,
        // whose `Drop` guard sends `AudioState` back through `state_return_rx`.
        drop(self.stream.take());
        if let Some(rx) = self.state_return_rx.take() {
            if let Ok(state) = rx.recv_timeout(Duration::from_secs(2)) {
                self.parked = Some(state);
            }
        }
        if let Some((_, mut retired)) = self.midi_swap_tx.take() {
            while retired.pop().is_ok() {}
        }
    }

    fn drain_retired_midi(&mut self) {
        if let Some((_, retired)) = &mut self.midi_swap_tx {
            while retired.pop().is_ok() {}
        }
    }

    /// What plays the first part from now on.
    fn feed(&mut self, rx: Consumer<TimedMidi>) {
        self.drain_retired_midi();
        if let Some((swap_tx, _)) = &mut self.midi_swap_tx {
            let _ = swap_tx.push(rx);
        } else if let Some(st) = &mut self.parked {
            st.midi_rx = rx;
        } else {
            self.pending_midi_rx = Some(rx);
        }
    }

    fn route(&mut self, first: Option<Consumer<TimedMidi>>, added: Vec<Lane>) -> Result<(), String> {
        let restart = !added.is_empty();
        if restart {
            self.reclaim_state();
            let state = self.parked.as_mut().ok_or("the audio stream is not running")?;
            state.output.others.extend(added);
            state.output.mix = [Vec::with_capacity(MIX_FRAMES), Vec::with_capacity(MIX_FRAMES)];
        }
        self.routed = true;
        self.midi = MidiSource::None;
        self.midi_ok = false;
        if let Some(rx) = first {
            self.feed(rx);
        }
        if let Ok(mut info) = self.info.lock() {
            info.midi_port = "routed".into();
        }
        if restart {
            let settings = self.settings.clone();
            // The parts are in place; the watchdog goes on trying.
            if let Err(e) = self.start_audio(&settings) {
                say!("audio: {e}");
            }
        }
        Ok(())
    }

    fn unroute(&mut self) -> Result<(), String> {
        self.routed = false;
        let choice = self.settings.midi.clone();
        self.start_midi(&choice)
    }

    fn run(&mut self, rx: mpsc::Receiver<Msg>) {
        loop {
            self.drain_retired_midi();
            // A panic in a driver or backend must not end this thread: the engine could never be
            // reconfigured again. It becomes an error message instead.
            match rx.recv_timeout(WATCHDOG_EVERY) {
                Ok(Msg::Route(first, added, reply)) => {
                    let result = catch_unwind(AssertUnwindSafe(|| self.route(first, added)))
                        .unwrap_or_else(|p| Err(format!("the audio backend failed: {}", panic_text(&p))));
                    let _ = reply.send(result);
                }
                Ok(Msg::Unroute(reply)) => {
                    let result = catch_unwind(AssertUnwindSafe(|| self.unroute()))
                        .unwrap_or_else(|p| Err(format!("the MIDI backend failed: {}", panic_text(&p))));
                    let _ = reply.send(result);
                }
                Ok(Msg::Apply(settings, reply)) => {
                    let result = catch_unwind(AssertUnwindSafe(|| self.apply(settings)))
                        .unwrap_or_else(|p| Err(format!("the audio backend failed: {}", panic_text(&p))));
                    let _ = reply.send(result);
                }
                Ok(Msg::Catalog(reply)) => {
                    let _ = reply.send(catch_unwind(catalog).unwrap_or_default());
                }
                Err(RecvTimeoutError::Timeout) => {
                    if let Err(p) = catch_unwind(AssertUnwindSafe(|| self.watchdog())) {
                        say!("audio: the audio backend failed: {}", panic_text(&p));
                    }
                }
                Err(RecvTimeoutError::Disconnected) => {
                    let unused = self.waiting.take().or_else(|| self.parked.take().map(|p| p.output.stage));
                    if let Some(stage) = unused {
                        let _ = self.give_back.send(stage);
                    }
                    return;
                }
            }
        }
    }

    fn apply(&mut self, new: DeviceSettings) -> Result<Applied, String> {
        let first = self.parked.is_none() && self.stream.is_none();
        let audio_differs = self.settings.audio_differs(&new);
        let midi_differs = self.settings.midi_differs(&new);
        // When the user explicitly applies with no setting changes, treat it as a full reset
        // (re-opening both the audio stream and the MIDI / BLE-MIDI connection, and silencing stuck notes).
        let full_reset = !first && !audio_differs && !midi_differs && self.settings.midi_delay_us == new.midi_delay_us;
        let mut applied = Applied::default();
        if first || full_reset || self.stream.is_none() || audio_differs {
            let previous = self.settings.clone();
            self.needed_buffer = 0;
            match self.start_audio(&new) {
                Ok(()) => {}
                Err(e) if first && self.unattended => {
                    self.last_error.clone_from(&e);
                    self.park_waiting();
                    applied.audio_error = Some(e);
                }
                Err(e) => {
                    if !first {
                        // Put the old device back rather than leave the instrument silent.
                        if let Err(again) = self.start_audio(&previous) {
                            say!("audio: could not restore the previous device: {again}");
                        }
                    }
                    return Err(e);
                }
            }
            (self.settings.host, self.settings.output, self.settings.buffer, self.settings.rate) =
                (new.host.clone(), new.output.clone(), new.buffer, new.rate);
        }
        self.settings.midi = new.midi.clone();
        if !self.routed && (first || full_reset || !self.midi_ok || midi_differs) {
            if let Err(e) = self.start_midi(&new.midi) {
                applied.midi_error = Some(e);
            }
        }
        self.settings.midi_delay_us = new.midi_delay_us;
        self.set_midi_delay();
        Ok(applied)
    }

    fn set_midi_delay(&self) {
        self.stats.midi_extra_us.store(self.settings.midi_delay_us.unwrap_or(timing::AUTO), Ordering::Relaxed);
    }

    /// Makes the stage ready for a stream, which may come later.
    fn park_waiting(&mut self) {
        let Some(stage) = self.waiting.take() else { return };
        let rate = stage.renderer().sample_rate();
        self.parked = Some(AudioState {
            output: Output {
                stage,
                scratch: vec![0.0; MAX_FRAMES],
                scratch_right: vec![0.0; MAX_FRAMES],
                channels: 2,
                limiter: output_limiter(rate),
                stats: self.stats.clone(),
                others: Vec::new(),
                mix: Default::default(),
                mixed: 0,
            },
            midi_rx: self.pending_midi_rx.take().unwrap_or_else(|| RingBuffer::<TimedMidi>::new(1).1),
            midi_swap_rx: None,
            midi_retire_tx: None,
            sched: Scheduler::new(rate, EVENT_GRID),
            rate: rate as u32,
        });
    }

    fn start_audio(&mut self, s: &DeviceSettings) -> Result<(), String> {
        crate::log::install_audio_diagnostics();
        self.reclaim_state();
        self.stats.driver_reset.store(false, Ordering::Relaxed);
        let buffer = if s.buffer == AUTO_BUFFER { BUFFER_START.max(self.needed_buffer) } else { s.buffer };
        let s = DeviceSettings { buffer, ..s.clone() };
        let mut choice = choose_device(&s, self.unattended)?;
        let rate = choice.config.sample_rate;
        let (swap_tx, swap_rx) = RingBuffer::<Consumer<TimedMidi>>::new(SWAP_RING);
        let (retire_tx, retire_rx) = RingBuffer::<Consumer<TimedMidi>>::new(SWAP_RING);

        self.park_waiting();
        let mut state = self.parked.take().ok_or("engine already started")?;
        // Nothing held before the restart comes back.
        state.output.stage.restart_stream();
        if state.rate != rate {
            let plan = self.plan.lock().unwrap_or_else(PoisonError::into_inner);
            state.output.stage.rebuild(rate as f32, &plan);
            state.rate = rate;
        }
        if let Some(rx) = self.pending_midi_rx.take() {
            state.midi_rx = rx;
        }
        state.midi_swap_rx = Some(swap_rx);
        state.midi_retire_tx = Some(retire_tx);
        state.output.channels = choice.config.channels as usize;
        state.sched.reset(rate as f32);
        state.output.limiter.set_rate(rate as f32);
        state.output.others.iter_mut().for_each(|lane| lane.restart(rate));

        self.stats.timing_locked.store(false, Ordering::Relaxed);
        self.stats.work_ns_avg.store(0, Ordering::Relaxed);

        // The error hands the whole audio state back, so it is large. This is not the audio path.
        #[allow(clippy::result_large_err)]
        let try_build = |choice: &DeviceChoice,
                         st: AudioState|
         -> Result<(cpal::Stream, mpsc::Receiver<AudioState>), (String, AudioState)> {
            let (ret_tx, ret_rx) = mpsc::channel();
            let guard = OwnedCallbackState { state: Some(st), return_tx: ret_tx };
            let res = match choice.format {
                cpal::SampleFormat::F32 => build_stream::<f32>(choice, guard, &self.stats),
                cpal::SampleFormat::I16 => build_stream::<i16>(choice, guard, &self.stats),
                cpal::SampleFormat::I32 => build_stream::<i32>(choice, guard, &self.stats),
                cpal::SampleFormat::F64 => build_stream::<f64>(choice, guard, &self.stats),
                cpal::SampleFormat::I24 => build_stream::<cpal::I24>(choice, guard, &self.stats),
                other => Err(format!("unsupported sample format {other:?}")),
            };
            match res {
                Ok(stream) => Ok((stream, ret_rx)),
                Err(e) => {
                    let recovered = ret_rx.try_recv().expect("callback guard dropped on error");
                    Err((e, recovered))
                }
            }
        };

        let (stream, ret_rx) = match try_build(&choice, state) {
            Ok(ok) => ok,
            // Some backends (WASAPI shared mode, some ALSA plugins) refuse a very small fixed buffer.
            Err((e, recovered)) if matches!(choice.config.buffer_size, cpal::BufferSize::Fixed(_)) => {
                say!("audio: {e}; retrying with the device's default buffer size");
                choice.config.buffer_size = cpal::BufferSize::Default;
                choice.requested = 0;
                state = recovered;
                match try_build(&choice, state) {
                    Ok(ok) => ok,
                    Err((e2, recovered2)) => {
                        self.parked = Some(recovered2);
                        return Err(e2);
                    }
                }
            }
            Err((e, recovered)) => {
                self.parked = Some(recovered);
                return Err(e);
            }
        };

        if let Err(e) = stream.play() {
            drop(stream);
            if let Ok(recovered) = ret_rx.recv_timeout(Duration::from_secs(1)) {
                self.parked = Some(recovered);
            }
            return Err(e.to_string());
        }

        self.stream = Some(stream);
        self.state_return_rx = Some(ret_rx);
        self.midi_swap_tx = Some((swap_tx, retire_rx));
        self.asio = is_asio(&choice.host_name);
        self.started = Instant::now();
        self.stall_reported = false;
        self.retry_delay = RESTART_MIN;
        self.last_error.clear();
        self.stats.stream_failed.store(false, Ordering::Relaxed);
        self.last_callbacks = self.stats.callbacks.load(Ordering::Relaxed);
        say!(
            "audio: {} / {}, {rate} Hz, {} ch {:?}, requested {} frames ({:.2} ms)",
            choice.host_name,
            choice.name,
            choice.config.channels,
            choice.format,
            choice.requested,
            choice.requested as f32 * 1000.0 / rate as f32
        );
        if let Ok(mut info) = self.info.lock() {
            info.host = choice.host_name.clone();
            info.device = choice.name.clone();
            info.sample_rate = rate;
            info.requested_frames = choice.requested;
        }
        Ok(())
    }

    fn start_midi(&mut self, choice: &str) -> Result<(), String> {
        // Close the old input first; its ring is replaced cleanly via the lock-free swap ring.
        self.midi = MidiSource::None;
        self.midi_ok = false;
        let (mut tx, rx) = RingBuffer::<TimedMidi>::new(MIDI_RING);
        // Switching links must not leave a note sounding that the old link never released.
        for controller in [2u32, 123, 120] {
            let _ = tx.push(TimedMidi { at_us: timing::now_us(), msg: 0xb0 | controller << 8 });
        }
        // Nor may a routing's pedals, which are out of use now.
        for msg in [bend_add_message(0.0), gain_message(127)] {
            let _ = tx.push(TimedMidi { at_us: timing::now_us(), msg });
        }
        self.feed(rx);
        if let Ok(mut info) = self.info.lock() {
            info.midi_port.clear();
        }
        let (source, name) = open_midi(choice, tx, &self.stats, &self.info)?;
        self.midi = source;
        self.midi_ok = true;
        say!("midi: {name}");
        if let Ok(mut info) = self.info.lock() {
            // A Bluetooth link may have told how it fares already.
            if info.midi_port.is_empty() {
                info.midi_port = name;
            }
        }
        Ok(())
    }

    /// Keeps the MIDI input following the hardware while running. A port that vanishes (cable
    /// pulled) releases its notes; automatic input then falls back to BLE-MIDI, and prefers a
    /// hardware port again when one appears. A port chosen by name is reopened when it returns.
    fn follow_midi_hardware(&mut self) {
        // A routed engine has its inputs followed by the router.
        if self.routed || self.midi_checked.elapsed() < MIDI_RECHECK {
            return;
        }
        self.midi_checked = Instant::now();
        let choice = self.settings.midi.clone();
        let named = !choice.is_empty() && ble_choice(&choice).is_none();
        if !self.midi_ok && !named {
            return;
        }
        let names = midi_ports();
        let switch = match &self.midi {
            MidiSource::None => {
                let lower = choice.to_lowercase();
                named && names.iter().any(|n| n.to_lowercase().contains(&lower))
            }
            MidiSource::Port(_) => {
                let current = self.info.lock().map(|i| i.midi_port.clone()).unwrap_or_default();
                !names.contains(&current)
            }
            #[cfg(feature = "ble")]
            MidiSource::Ble(_) => choice.is_empty() && hardware_port(&names).is_some(),
        };
        if !switch {
            return;
        }
        // Opening an input first releases what the old one held.
        if let Err(e) = self.start_midi(&choice) {
            say!("midi: {e}");
            if choice.is_empty() {
                if let Err(e) = self.start_midi(BLE) {
                    say!("midi: {e}");
                }
            }
        }
    }

    fn log_xruns(&mut self) {
        let (logged, at) = self.xruns_logged;
        let now = self.stats.xruns.load(Ordering::Relaxed);
        if now != logged && at.elapsed() >= XRUN_LOG_EVERY {
            say!("audio: {} xruns, {now} in all (recovered in place)", now - logged);
            self.xruns_logged = (now, Instant::now());
        }
    }

    /// Whether the buffer is to grow, and to what: the smallest that a device can do with differs, for
    /// USB with how the device takes its data. A buffer the player chose stays as it is: they may want
    /// to know where the limit is. Nor does it grow when computing takes the time: a larger buffer
    /// gives no more of it.
    fn buffer_too_small(&mut self) -> bool {
        let xruns = self.stats.xruns.load(Ordering::Relaxed);
        let new = xruns - std::mem::replace(&mut self.xruns_seen, xruns);
        if self.settings.buffer != AUTO_BUFFER || new < XRUNS_TOO_SMALL || self.stream.is_none() {
            return false;
        }
        let now = self.info.lock().map(|i| (i.requested_frames, i.sample_rate)).unwrap_or_default();
        let budget_ns = u64::from(now.0) * 1_000_000_000 / u64::from(now.1.max(1));
        let busy = self.stats.work_ns_avg.load(Ordering::Relaxed) > budget_ns / 2;
        let next = BUFFERS.into_iter().find(|&b| b > now.0).filter(|&b| b <= BUFFER_MAX);
        match next {
            Some(frames) if !busy => {
                self.needed_buffer = frames;
                true
            }
            _ => false,
        }
    }

    /// True once after a sound card was plugged in or out, when it has had time to settle.
    fn sound_cards_changed(&mut self) -> bool {
        let now = sound_cards();
        if now != self.cards {
            self.cards = now;
            self.cards_changed = Some(Instant::now());
        }
        let settled = self.cards_changed.is_some_and(|at| at.elapsed() >= SETTLE);
        if settled {
            self.cards_changed = None;
        }
        settled
    }

    /// Whether the machine has an output now that goes before the one in use.
    #[cfg(target_os = "linux")]
    fn a_better_output(&self) -> bool {
        let info = self.info.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if !info.host.eq_ignore_ascii_case("alsa") {
            return false;
        }
        let card = |address: &str| {
            let (_, rest) = address.split_once(":CARD=")?;
            rest.split([',', ')']).next().map(String::from)
        };
        let current = card(&info.device);
        let wanted = &self.settings.output;
        let all = output_names(&self.settings.host);
        let best = match outputs::find(wanted, &all).filter(|_| !wanted.is_empty()) {
            Some(i) => all[i].as_deref().and_then(card),
            None => outputs::preferred().first().and_then(|address| card(address)),
        };
        best.is_some() && best != current
    }

    #[cfg(not(target_os = "linux"))]
    fn a_better_output(&self) -> bool {
        false
    }

    /// Restarts a stream that failed, stalled, or whose driver asked for a reset (ALSA on PipeWire
    /// can drop a small-buffer stream with POLLERR; ASIO drivers ask for a reset when their
    /// settings change). A restart re-initialises the device, so it is never done more than once
    /// every few seconds, and a stream that is merely slow to start is left alone.
    fn watchdog(&mut self) {
        self.follow_midi_hardware();
        if self.started.elapsed() < SETTLE {
            self.stats.xruns_before.store(self.stats.xruns.load(Ordering::Relaxed), Ordering::Relaxed);
        }
        self.log_xruns();
        let plugged = self.sound_cards_changed();
        let other = plugged && self.stream.is_some() && self.unattended && self.a_better_output();
        let callbacks = self.stats.callbacks.load(Ordering::Relaxed);
        let moving = callbacks != self.last_callbacks;
        self.last_callbacks = callbacks;
        if moving {
            self.stall_reported = false;
        }
        let mut stalled = self.stream.is_some() && !moving && self.started.elapsed() >= STALL_GRACE;
        if stalled && self.asio {
            // Restarting would re-initialise the driver, which cannot fix a driver that is not
            // calling back (another program holds it, or its panel has the device switched off).
            if !self.stall_reported {
                say!("audio: the ASIO driver is not calling back; is another program using it, or the device off in its panel?");
                self.stall_reported = true;
            }
            stalled = false;
        }
        let small = self.buffer_too_small();
        let failed = self.stats.stream_failed.load(Ordering::Relaxed);
        let reset = self.stats.driver_reset.load(Ordering::Relaxed);
        let down = self.stream.is_none() && self.parked.is_some() && (plugged || Instant::now() >= self.retry_at);
        // A device that has just been plugged in is not kept waiting.
        let soon = small || other || down && plugged;
        if !(stalled || failed || reset || down || other || small) || !soon && self.last_restart.elapsed() < RESTART_MIN
        {
            return;
        }
        self.last_restart = Instant::now();
        self.stats.stream_failed.store(false, Ordering::Relaxed);
        self.stats.driver_reset.store(false, Ordering::Relaxed);
        // Looking for a device that is away is no news each time.
        let news = !down || self.last_error.is_empty();
        let why = if small {
            "needs a larger buffer"
        } else if other {
            // Which may do with less.
            self.needed_buffer = 0;
            "prefers another output"
        } else if reset {
            "driver asked for a reset"
        } else if failed {
            "failed"
        } else if stalled {
            "stalled"
        } else {
            "down"
        };
        if news {
            let n = self.stats.restarts.fetch_add(1, Ordering::Relaxed) + 1;
            say!("audio: stream {why}; restarting (#{n})");
        }
        let settings = self.settings.clone();
        match self.start_audio(&settings) {
            Ok(()) => {}
            Err(e) => {
                if e != self.last_error {
                    say!("audio: restart failed: {e}");
                    self.last_error = e;
                }
                // Back off, so a missing device is not re-opened in a loop.
                self.retry_at = Instant::now() + self.retry_delay;
                self.retry_delay = (self.retry_delay * 2).min(RETRY_MAX);
            }
        }
    }
}

fn panic_text(p: &Box<dyn std::any::Any + Send>) -> String {
    p.downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown error".into())
}

// ---- audio ----

/// Everything the audio callback owns exclusively (no `Mutex` anywhere on the render path).
pub struct AudioState {
    output: Output,
    midi_rx: Consumer<TimedMidi>,
    midi_swap_rx: Option<Consumer<Consumer<TimedMidi>>>,
    midi_retire_tx: Option<Producer<Consumer<TimedMidi>>>,
    sched: Scheduler,
    rate: u32,
}

struct OwnedCallbackState {
    state: Option<AudioState>,
    return_tx: mpsc::Sender<AudioState>,
}

impl Drop for OwnedCallbackState {
    fn drop(&mut self) {
        if let Some(st) = self.state.take() {
            let _ = self.return_tx.send(st);
        }
    }
}

struct Output {
    stage: Stage,
    scratch: Vec<f32>,
    scratch_right: Vec<f32>,
    channels: usize,
    limiter: Limiter,
    stats: Arc<Stats>,
    /// Further parts, their sum for this callback, and how much of it has gone out.
    others: Vec<Lane>,
    mix: [Vec<f32>; 2],
    mixed: usize,
}

impl Output {
    fn render_into<T: SizedSample + FromSample<f32>>(&mut self, data: &mut [T]) {
        let channels = self.channels.max(1);
        for chunk in data.chunks_mut(MAX_FRAMES * channels) {
            let n = chunk.len() / channels;
            let (left, right) = (&mut self.scratch[..n], &mut self.scratch_right[..n]);
            self.stage.render(left, right);
            let volume = self.stage.volume();
            if volume != 1.0 {
                left.iter_mut().chain(right.iter_mut()).for_each(|s| *s *= volume);
            }
            if !self.others.is_empty() {
                for (part, mix) in [&mut *left, &mut *right].into_iter().zip(&self.mix) {
                    let rest = mix.get(self.mixed..).unwrap_or_default();
                    part.iter_mut().zip(rest).for_each(|(s, m)| *s += m);
                }
                self.mixed += n;
            }
            self.limiter.process(left, right);
            for ((frame, l), r) in chunk.chunks_mut(channels).zip(left.iter()).zip(right.iter()) {
                match frame {
                    [mono] => *mono = T::from_sample(0.5 * (l + r)),
                    [a, b, rest @ ..] => {
                        *a = T::from_sample(*l);
                        *b = T::from_sample(*r);
                        rest.fill(T::from_sample(0.5 * (l + r)));
                    }
                    [] => {}
                }
            }
        }
    }
}

struct Piece<'a, T> {
    output: &'a mut Output,
    data: &'a mut [T],
}

impl<T: SizedSample + FromSample<f32>> Sink for Piece<'_, T> {
    fn render(&mut self, from: usize, to: usize) {
        let channels = self.output.channels.max(1);
        self.output.render_into(&mut self.data[from * channels..to * channels]);
    }

    fn apply(&mut self, event: TimedMidi) {
        self.output.stage.midi(event.msg, Some(event.at_us));
    }
}

impl AudioState {
    fn render<T: SizedSample + FromSample<f32>>(&mut self, data: &mut [T], now_us: u64, latency_us: Option<u32>) {
        let started = Instant::now();
        if let Some(swap_rx) = &mut self.midi_swap_rx {
            while let Ok(new_rx) = swap_rx.pop() {
                let old = std::mem::replace(&mut self.midi_rx, new_rx);
                if let Some(retire_tx) = &mut self.midi_retire_tx {
                    let _ = retire_tx.push(old);
                }
            }
        }
        if self.output.stage.begin_callback() {
            discard(&mut self.midi_rx, &mut self.output.stage);
        }
        let frames = data.len() / self.output.channels.max(1);
        let extra = self.output.stats.midi_extra_us.load(Ordering::Relaxed);
        let Output { others, mix, scratch, scratch_right, mixed, .. } = &mut self.output;
        if !others.is_empty() {
            // Within the reserved capacity: no allocation here.
            for channel in mix.iter_mut() {
                channel.clear();
                channel.resize(frames.min(MIX_FRAMES), 0.0);
            }
            *mixed = 0;
            // The first part's buffers serve as scratch before it renders.
            let mut buffers = [std::mem::take(scratch), std::mem::take(scratch_right)];
            others.iter_mut().for_each(|lane| lane.add(now_us, extra, mix, &mut buffers));
            let [left, right] = buffers;
            (*scratch, *scratch_right) = (left, right);
        }
        let run =
            self.sched.run(&mut self.midi_rx, now_us, frames, extra, &mut Piece { output: &mut self.output, data });
        let stats = &self.output.stats;
        stats.faults.store(self.output.stage.renderer().faults(), Ordering::Relaxed);
        if let Some(latency) = latency_us {
            stats.output_latency_us.store(latency, Ordering::Relaxed);
        }
        if run.late > 0 {
            stats.late_events.fetch_add(run.late as u64, Ordering::Relaxed);
            stats.late_worst_us.fetch_max(run.worst_late_us, Ordering::Relaxed);
        }
        stats.delay_us.store(self.sched.delay_us(extra) as u32, Ordering::Relaxed);
        stats.timing_locked.store(self.sched.locked(), Ordering::Relaxed);
        stats.callbacks.fetch_add(1, Ordering::Relaxed);
        stats.callback_frames.store(frames as u32, Ordering::Relaxed);
        let work_ns = started.elapsed().as_nanos() as u64;
        stats.work_ns_max.fetch_max(work_ns, Ordering::Relaxed);
        let prev_avg = stats.work_ns_avg.load(Ordering::Relaxed);
        let next_avg = if prev_avg == 0 { work_ns } else { (prev_avg * 15 + work_ns) / 16 };
        stats.work_ns_avg.store(next_avg, Ordering::Relaxed);
    }
}

struct DeviceChoice {
    device: cpal::Device,
    name: String,
    host_name: String,
    config: cpal::StreamConfig,
    format: cpal::SampleFormat,
    requested: u32,
    /// The device said that it takes this rate and format.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    known: bool,
}

fn is_asio(name: &str) -> bool {
    name.eq_ignore_ascii_case("asio")
}

/// The host used when none is named: the platform's own API (PipeWire on Linux when running, else
/// ALSA; WASAPI on Windows), never ASIO (which has no default device and takes the interface exclusively).
fn default_host_id() -> cpal::HostId {
    let default = cpal::default_host().id();
    if !is_asio(default.name()) {
        return default;
    }
    cpal::available_hosts().into_iter().find(|id| !is_asio(id.name())).unwrap_or(default)
}

fn host_named(name: &str) -> Result<cpal::Host, String> {
    let id = if name.is_empty() {
        default_host_id()
    } else {
        let all = cpal::available_hosts();
        all.iter().copied().find(|id| id.name().eq_ignore_ascii_case(name)).ok_or_else(|| {
            let names: Vec<_> = all.iter().map(|id| id.name()).collect();
            format!("audio API \"{name}\" is not available; choose one of: {}", names.join(", "))
        })?
    };
    cpal::host_from_id(id).map_err(|e| format!("audio API {}: {e}", id.name()))
}

/// What the system says about its sound cards; empty where it is not asked.
fn sound_cards() -> String {
    #[cfg(target_os = "linux")]
    return outputs::cards();
    #[cfg(not(target_os = "linux"))]
    String::new()
}

#[cfg(target_os = "linux")]
fn output_names(host: &str) -> Vec<Option<String>> {
    let devices = host_named(host).and_then(|h| h.output_devices().map_err(|e| e.to_string()));
    devices.map(|all| all.map(|d| outputs::name(&d)).collect()).unwrap_or_default()
}

fn choose_device(s: &DeviceSettings, unattended: bool) -> Result<DeviceChoice, String> {
    let host = host_named(&s.host)?;
    let host_name = host.id().name().to_string();
    if is_asio(&host_name) && s.output.is_empty() {
        let names = asio_driver_names();
        return Err(format!(
            "ASIO has no default device; choose one (F4 or --device). Installed drivers: {}",
            names.join(", ")
        ));
    }
    let mut missing = None;
    if !s.output.is_empty() {
        let mut all: Vec<_> = host.output_devices().map_err(|e| e.to_string())?.collect();
        let names: Vec<_> = all.iter().map(outputs::name).collect();
        if let Some(i) = outputs::find(&s.output, &names) {
            return configure(all.swap_remove(i), host_name, s);
        }
        let names: Vec<_> = names.into_iter().flatten().collect();
        let error = format!("no {host_name} output \"{}\"; available: {}", s.output, names.join(", "));
        if !unattended {
            return Err(error);
        }
        missing = Some(error);
    }
    #[cfg(target_os = "linux")]
    if unattended && host.id() == cpal::HostId::Alsa {
        return best_output(&host, s);
    }
    let device = host.default_output_device().ok_or("no audio output device")?;
    configure(device, host_name, s).map_err(|e| missing.unwrap_or(e))
}

/// The best output that can play as wanted.
#[cfg(target_os = "linux")]
fn best_output(host: &cpal::Host, s: &DeviceSettings) -> Result<DeviceChoice, String> {
    let all: Vec<_> = host.output_devices().map_err(|e| e.to_string())?.collect();
    let names: Vec<_> = all.iter().map(outputs::name).collect();
    let mut problem = "no sound card with an output; waiting for one".to_string();
    for address in outputs::preferred() {
        let Some(i) = outputs::find(&address, &names) else { continue };
        match configure(all[i].clone(), host.id().name().to_string(), s) {
            // Only a format that is known to work: the default would be a guess.
            Ok(choice) if choice.known => return Ok(choice),
            Ok(choice) => problem = format!("{} plays no format that DigiWinds has", choice.name),
            Err(e) => problem = e,
        }
    }
    Err(problem)
}

/// How to play on a device with these settings.
fn configure(device: cpal::Device, host_name: String, s: &DeviceSettings) -> Result<DeviceChoice, String> {
    let asio = is_asio(&host_name);
    let name = outputs::name(&device).unwrap_or_else(|| "default".into());
    let default = device.default_output_config().map_err(|e| e.to_string())?;
    let picked = if asio {
        // The driver's own rate unless one was asked for: changing it makes drivers such as
        // ASIO4ALL ask for a reset.
        if s.rate == 0 || s.rate == default.sample_rate() {
            Some(default)
        } else {
            device.supported_output_configs().ok().and_then(|mut all| {
                all.find(|c| {
                    c.sample_format() == default.sample_format()
                        && (c.min_sample_rate()..=c.max_sample_rate()).contains(&s.rate)
                })
                .map(|c| c.with_sample_rate(s.rate))
            })
        }
    } else {
        // Match the system's rate so nothing resamples (resampling adds latency).
        let rate = if s.rate > 0 { s.rate } else { PREFERRED_RATE };
        let score = |c: &cpal::SupportedStreamConfigRange| -> Option<u32> {
            if !(c.min_sample_rate()..=c.max_sample_rate()).contains(&rate) {
                return None;
            }
            let format = match c.sample_format() {
                cpal::SampleFormat::F32 => 3,
                cpal::SampleFormat::I32 | cpal::SampleFormat::I24 => 2,
                cpal::SampleFormat::I16 | cpal::SampleFormat::F64 => 1,
                _ => return None,
            };
            Some(u32::from(c.channels() == 2) * 8 + format)
        };
        device
            .supported_output_configs()
            .ok()
            .and_then(|all| all.filter_map(|c| score(&c).map(|sc| (sc, c))).max_by_key(|(sc, _)| *sc).map(|(_, c)| c))
            .map(|c| c.with_sample_rate(rate))
    };
    // A rate that was asked for must be honoured or fail; the default only stands in for "auto".
    let known = picked.is_some();
    let supported = match picked {
        Some(c) => c,
        None if s.rate > 0 => return Err(format!("{name} does not support {} Hz", s.rate)),
        None => default,
    };
    let want = if asio { s.buffer.next_power_of_two() } else { s.buffer };
    let buffer = match supported.buffer_size() {
        cpal::SupportedBufferSize::Range { min, max } => want.clamp(*min, *max),
        cpal::SupportedBufferSize::Unknown => want,
    };
    // ASIO exposes every output of the interface; the first two are opened.
    let channels = if asio { 2.min(supported.channels()) } else { supported.channels() };
    Ok(DeviceChoice {
        device,
        name,
        host_name,
        format: supported.sample_format(),
        config: cpal::StreamConfig {
            channels,
            sample_rate: supported.sample_rate(),
            buffer_size: cpal::BufferSize::Fixed(buffer),
        },
        requested: buffer,
        known,
    })
}

fn build_stream<T: SizedSample + FromSample<f32> + Send + 'static>(
    choice: &DeviceChoice,
    mut guard: OwnedCallbackState,
    stats: &Arc<Stats>,
) -> Result<cpal::Stream, String> {
    let error_stats = stats.clone();
    #[cfg(target_os = "linux")]
    let realtime = outputs::computes_here(&choice.device);
    // Elsewhere cpal sees to the priority.
    #[cfg(not(target_os = "linux"))]
    let realtime = false;
    choice
        .device
        .build_output_stream(
            choice.config,
            move |data: &mut [T], info: &cpal::OutputCallbackInfo| {
                rt::enable_denormal_flush_once();
                if realtime {
                    rt::keep_realtime(Role::Audio);
                }
                let now = timing::now_us();
                let ts = info.timestamp();
                let latency = Some(ts.playback.duration_since(ts.callback).as_micros() as u32);
                if let Some(st) = &mut guard.state {
                    st.render(data, now, latency);
                } else {
                    data.fill(T::EQUILIBRIUM);
                }
            },
            move |e| match e.kind() {
                // Recoverable xruns, route switches, and non-fatal RT warnings must NOT tear down
                // and restart the audio stream! cpal 0.18 recovers ALSA/PipeWire xruns in place.
                ErrorKind::Xrun => {
                    error_stats.xruns.fetch_add(1, Ordering::Relaxed);
                }
                ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied => {
                    say!("audio: {e}");
                }
                ErrorKind::StreamInvalidated => {
                    error_stats.driver_reset.store(true, Ordering::Relaxed);
                    say!("audio: {e}");
                }
                _ => {
                    if !error_stats.stream_failed.swap(true, Ordering::Relaxed) {
                        say!("audio: {e}");
                    }
                }
            },
            None,
        )
        .map_err(|e| format!("open audio stream: {e}"))
}

// ---- MIDI ----

fn open_midi(
    choice: &str,
    tx: Producer<TimedMidi>,
    stats: &Arc<Stats>,
    info: &Arc<Mutex<EngineInfo>>,
) -> Result<(MidiSource, String), String> {
    if let Some(filter) = ble_choice(choice) {
        return start_ble(filter, tx, stats, info);
    }
    let mut midi_in = MidiInput::new("digiwinds-sound").map_err(|e| e.to_string())?;
    midi_in.ignore(Ignore::All);
    let ports = midi_in.ports();
    let names: Vec<String> = ports.iter().map(|p| midi_in.port_name(p).unwrap_or_default()).collect();
    let index = if choice.is_empty() {
        match hardware_port(&names) {
            Some(i) => i,
            None => return start_ble(None, tx, stats, info),
        }
    } else {
        // Port names carry ALSA client numbers that change; fall back to a substring match.
        let lower = choice.to_lowercase();
        names
            .iter()
            .position(|n| n == choice)
            .or_else(|| names.iter().position(|n| n.to_lowercase().contains(&lower)))
            .ok_or_else(|| format!("MIDI input \"{choice}\" not found; see --help"))?
    };
    connect_port(midi_in, &ports[index], &names[index], tx, stats)
}

/// `Some(name filter)` for a BLE choice (`ble`, `ble:<name>`), `None` for a port.
fn ble_choice(choice: &str) -> Option<Option<String>> {
    if choice == BLE {
        return Some(None);
    }
    choice.strip_prefix("ble:").map(|name| Some(name.to_string()))
}

fn connect_port(
    midi_in: MidiInput,
    port: &midir::MidiInputPort,
    name: &str,
    mut tx: Producer<TimedMidi>,
    stats: &Arc<Stats>,
) -> Result<(MidiSource, String), String> {
    let stats = stats.clone();
    let mut stamps = timing::StampMap::new();
    let connection = midi_in
        .connect(
            port,
            "dw-sound-in",
            move |stamp, message, _| {
                // The backend's receive stamp (ALSA: taken in the kernel as the USB packet
                // arrives), placed on the event clock: free of this thread's wake-up jitter.
                let at = stamps.map(timing::now_us(), stamp);
                rt::keep_realtime(Role::Midi);
                forward_midi(&mut tx, &stats, at, message);
            },
            (),
        )
        .map_err(|e| e.to_string())?;
    Ok((MidiSource::Port(connection), name.to_string()))
}

#[cfg(feature = "ble")]
fn start_ble(
    filter: Option<String>,
    mut tx: Producer<TimedMidi>,
    stats: &Arc<Stats>,
    info: &Arc<Mutex<EngineInfo>>,
) -> Result<(MidiSource, String), String> {
    let name = filter.clone().unwrap_or_else(|| "any device".into());
    let (stats, packet_stats, info) = (stats.clone(), stats.clone(), info.clone());
    let handle = crate::ble::spawn(
        crate::ble::BleOptions { name: filter, verbose: false },
        move |at_us, message| forward_midi(&mut tx, &stats, at_us, message),
        move |arrival_us, payload| {
            rt::keep_realtime(Role::Bluetooth);
            if let Some(packets) = packet_stats.packets.lock().ok().as_mut().and_then(|p| p.as_mut()) {
                packets.list.push((arrival_us.saturating_sub(packets.start_us), payload.to_vec()));
            }
        },
        move |link| {
            let text = match link {
                Ok(name) => format!("{name} (Bluetooth)"),
                Err(why) => format!("Bluetooth: {why}"),
            };
            info.lock().unwrap_or_else(PoisonError::into_inner).midi_port = text;
        },
    );
    Ok((MidiSource::Ble(handle), format!("Bluetooth: looking for {name}")))
}

#[cfg(not(feature = "ble"))]
fn start_ble(
    _: Option<String>,
    _: Producer<TimedMidi>,
    _: &Arc<Stats>,
    _: &Arc<Mutex<EngineInfo>>,
) -> Result<(MidiSource, String), String> {
    Err("no MIDI input found; connect the EWI interface (built without BLE)".into())
}

/// First port that is not the ALSA "Midi Through" loopback.
fn hardware_port(names: &[String]) -> Option<usize> {
    names.iter().position(|n| !n.to_lowercase().contains("through"))
}

fn forward_midi(midi_tx: &mut Producer<TimedMidi>, stats: &Stats, at_us: u64, message: &[u8]) {
    let Some(&status) = message.first() else { return };
    if !(0x80..0xf0).contains(&status) {
        return;
    }
    let d1 = message.get(1).copied().unwrap_or(0) as u32;
    let d2 = message.get(2).copied().unwrap_or(0) as u32;
    stats.midi_events.fetch_add(1, Ordering::Relaxed);
    if midi_tx.push(TimedMidi { at_us, msg: status as u32 | d1 << 8 | d2 << 16 }).is_err() {
        stats.dropped.fetch_add(1, Ordering::Relaxed);
        // A lost key-up would leave a note hanging: silence everything instead.
        if let Some(latch) = stats.panic.get() {
            latch.fetch_add(1, Ordering::Release);
        }
    }
}

// ---- what exists ----

/// The audio APIs with their output devices, and the MIDI input ports. Runs on the engine
/// thread while it is running ([`Engine::catalog`]); ASIO drivers are listed by name only.
pub fn catalog() -> DeviceCatalog {
    let hosts = cpal::available_hosts()
        .into_iter()
        .filter_map(|id| {
            if is_asio(id.name()) {
                return Some(HostEntry { name: id.name().to_string(), outputs: asio_driver_names() });
            }
            let host = cpal::host_from_id(id).ok()?;
            let outputs =
                host.output_devices().map(|d| outputs::listed(d.filter_map(|d| outputs::name(&d)))).unwrap_or_default();
            Some(HostEntry { name: id.name().to_string(), outputs })
        })
        .collect();
    DeviceCatalog {
        hosts,
        default_host: default_host_id().name().to_string(),
        midi_inputs: midi_ports(),
        ble: cfg!(feature = "ble"),
    }
}

#[cfg(all(windows, feature = "asio"))]
fn asio_driver_names() -> Vec<String> {
    asio_sys::Asio::new().driver_names()
}

#[cfg(not(all(windows, feature = "asio")))]
fn asio_driver_names() -> Vec<String> {
    Vec::new()
}

pub fn midi_ports() -> Vec<String> {
    MidiInput::new("digiwinds-sound")
        .map(|m| m.ports().iter().map(|p| m.port_name(p).unwrap_or_default()).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;
    const PERIOD: usize = 480;
    const START_US: u64 = 1_000_000;

    /// The audio callback with a second part: each hears only its own input, and the second is
    /// there in the output although the first is silent.
    #[test]
    fn the_callback_mixes_a_second_part() {
        let (_first, rx) = RingBuffer::new(64);
        let mut audio = state(rx);
        let (mut second, rx) = RingBuffer::new(64);
        let (stage, _) = Stage::new(
            RATE as f32,
            &Plan {
                model: digiwinds_core::render::Model::Spectral(Box::new(digiwinds_core::instrument::CLARINET)),
                ..Plan::default()
            },
        );
        audio.output.others.push(Lane::new(stage, Arc::default(), rx));
        audio.output.mix = [Vec::with_capacity(MIX_FRAMES), Vec::with_capacity(MIX_FRAMES)];
        for msg in [0xb0 | 2 << 8 | 100 << 16, 0x90 | 62 << 8 | 100 << 16] {
            second.push(TimedMidi { at_us: START_US, msg }).unwrap();
        }
        let mut peak = 0.0f32;
        for i in 0..100u64 {
            let mut data = vec![0.0f32; PERIOD * 2];
            audio.render(&mut data, START_US + i * PERIOD as u64 * 1_000_000 / u64::from(RATE), None);
            peak = data.iter().fold(peak, |m, s| m.max(s.abs()));
        }
        assert!(peak > 0.01 && peak <= 1.0, "{peak}");
    }

    #[test]
    fn a_panic_drops_notes_but_not_where_the_pedals_stand() {
        let (mut tx, rx) = RingBuffer::new(64);
        let mut audio = state(rx);
        let latch = audio.output.stage.panic_latch();
        for msg in [0xb0 | 2 << 8 | 100 << 16, 0x90 | 62 << 8 | 100 << 16, bend_add_message(2.0), gain_message(0)] {
            tx.push(TimedMidi { at_us: START_US, msg }).unwrap();
        }
        latch.fetch_add(1, Ordering::Release);
        audio.render(&mut [0.0f32; PERIOD * 2], START_US, None);
        assert_eq!((audio.output.stage.volume(), audio.output.stage.renderer().part().bend_add), (0.0, 2.0));
        assert!(tx.slots() == 64);
    }

    fn state(rx: Consumer<TimedMidi>) -> AudioState {
        let profile = digiwinds_core::instrument::TENOR_SAX;
        let plan = Plan { model: digiwinds_core::render::Model::Spectral(Box::new(profile)), ..Plan::default() };
        // The link's queues may go: the stage plays on without a session.
        let (stage, _) = Stage::new(RATE as f32, &plan);
        AudioState {
            output: Output {
                stage,
                scratch: vec![0.0; MAX_FRAMES],
                scratch_right: vec![0.0; MAX_FRAMES],
                channels: 2,
                limiter: output_limiter(RATE as f32),
                stats: Arc::new(Stats::default()),
                others: Vec::new(),
                mix: Default::default(),
                mixed: 0,
            },
            midi_rx: rx,
            midi_swap_rx: None,
            midi_retire_tx: None,
            sched: Scheduler::new(RATE as f32, EVENT_GRID),
            rate: RATE,
        }
    }

    /// Plays breath + a note-on at each of `times_us` (host time) through the real callback
    /// path with 10 ms buffers and returns the stream position of the first audible frame.
    fn first_sound(note_at_us: u64, extra_us: u32) -> Option<u64> {
        let (mut tx, rx) = RingBuffer::<TimedMidi>::new(64);
        let mut st = state(rx);
        st.output.stats.midi_extra_us.store(extra_us, Ordering::Relaxed);
        let mut sent = false;
        for k in 0..300u64 {
            let now = START_US + k * (PERIOD as u64 * 1_000_000 / RATE as u64);
            // The event reaches the ring right after it happened (a local MIDI port).
            if !sent && note_at_us <= now {
                tx.push(TimedMidi { at_us: note_at_us, msg: 0xb0 | 2 << 8 | 100 << 16 }).unwrap();
                tx.push(TimedMidi { at_us: note_at_us, msg: 0x90 | 62 << 8 | 100 << 16 }).unwrap();
                sent = true;
            }
            let mut buf = vec![0.0f32; PERIOD * 2];
            st.render(&mut buf, now, None);
            if let Some(i) = buf.iter().position(|s| s.abs() > 1e-3) {
                return Some(k * PERIOD as u64 + (i / 2) as u64);
            }
        }
        None
    }

    #[test]
    fn a_note_starts_where_its_time_says_not_at_the_buffer_start() {
        note_spacing(0);
    }

    #[test]
    fn the_adaptive_delay_keeps_the_same_spacing() {
        note_spacing(timing::AUTO);
    }

    fn note_spacing(extra_us: u32) {
        // The same note played at 7 different instants inside one 10 ms buffer. A host that applies
        // events at the start of the next buffer would start all of them on one frame.
        let base = START_US + 2_000_000;
        let offsets_us = [0u64, 1_300, 2_900, 4_100, 5_600, 7_000, 8_800];
        let starts: Vec<u64> = offsets_us.iter().map(|o| first_sound(base + o, extra_us).expect("sound")).collect();
        for (o, s) in offsets_us.iter().zip(&starts).skip(1) {
            let expected = *o as f64 * RATE as f64 / 1e6; // frames after the first
            let got = (*s - starts[0]) as f64;
            // 16-frame placement grid plus the engine's own block alignment.
            assert!(
                (got - expected).abs() <= 40.0,
                "offset {o} µs: started {got} frames after the first, expected {expected}"
            );
        }
        // And they really are spread: not collapsed onto the buffer boundary.
        assert!(starts[6] - starts[0] > 300, "starts {starts:?}");
    }
}

#[cfg(test)]
mod lane_tests {
    use super::*;

    #[test]
    fn a_lane_renders_its_own_input_into_the_mix() {
        let plan = Plan {
            model: digiwinds_core::render::Model::Spectral(Box::new(digiwinds_core::instrument::CLARINET)),
            ..Plan::default()
        };
        let (stage, _link) = Stage::new(48_000.0, &plan);
        let (mut tx, rx) = RingBuffer::new(64);
        let mut lane = Lane::new(stage, Arc::new(Mutex::new(plan)), rx);
        let mut scratch = [vec![0.0; MAX_FRAMES], vec![0.0; MAX_FRAMES]];
        let mut peak = |lane: &mut Lane, now_us| {
            let mut mix = [vec![0.0; 256], vec![0.0; 256]];
            lane.add(now_us, 0, &mut mix, &mut scratch);
            mix[0].iter().fold(0.0f32, |m, s| m.max(s.abs()))
        };
        assert_eq!(peak(&mut lane, 1_000_000), 0.0);
        for msg in [0xb0 | 2 << 8 | 100 << 16, 0x90 | 62 << 8 | 100 << 16] {
            tx.push(TimedMidi { at_us: 1_000_000, msg }).unwrap();
        }
        let loudest = (1..200u64).map(|i| peak(&mut lane, 1_000_000 + i * 5_333)).fold(0.0, f32::max);
        assert!(loudest > 0.01, "{loudest}");
    }
}
