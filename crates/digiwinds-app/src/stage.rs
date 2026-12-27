//! What runs in the audio callback, without the device: the renderer, the MIDI adapter in front of
//! it, and the lock-free queues to the session.
//!
//! Real-time rules: nothing here allocates, frees, locks or waits. Voices arrive prepared and go
//! back to the session to be dropped. Panic is a counter beside the queues, so it works when they
//! are full.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

use digiwinds_core::perform::{gain_of, MidiAdapter, Tuning, Value};
use digiwinds_core::render::{Model, Renderer, Voice};
use digiwinds_core::synth::{ControllerConfig, FxParams, Limiter};
use rtrb::{Consumer, Producer, RingBuffer};

use crate::demo::{Lead, Performance};
use crate::monitor::{Heard, SILENCED};
use crate::player::{Manner, Note, Player, STEP_S};
use crate::takes::Phrase;

const COMMANDS: usize = 256;
const RECEIPTS: usize = 256;
const RETIRED: usize = 16;
/// Room for several seconds of dense playing if the session is slow to collect.
const CAPTURE: usize = 1 << 16;
/// Messages on their way to the monitor. It may miss some if the session is slow.
const HEARD: usize = 1 << 12;
/// Phrases out at a time. The session keeps to it, so the way back always has room.
pub(crate) const PHRASES: usize = 8;
/// The key of the audition, which no MIDI message can produce.
const AUDITION_KEY: u16 = u16::MAX;
const AUDITION_BREATH: f32 = 90.0 / 127.0;
const AUDITION_S: f32 = 0.45;
/// Seconds in which a key that is let go dies away.
const KEY_TAPER_S: f32 = 0.05;
/// While a piece plays, a new sound waits this long for the next note to begin with.
const NOTE_WAIT_S: f32 = 0.25;
/// The gain of the part moves by no more than this in a second.
const FADER_SPEED: f32 = 2.0;

/// The desired sound and settings: what a new stream is built from.
#[derive(Debug, Clone)]
pub struct Plan {
    pub revision: u64,
    pub model: Model,
    /// How the simulated player plays it.
    pub manner: Manner,
    pub controller: ControllerConfig,
    pub fx: FxParams,
    pub tuning: Tuning,
    pub octave: bool,
    /// Output gain, applied by the host.
    pub volume: f32,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            revision: 0,
            model: Model::Ewi { patch: None, ext: digiwinds_core::synth::SynthExt::NONE },
            manner: Manner::default(),
            controller: ControllerConfig::default(),
            fx: FxParams::default(),
            tuning: Tuning::default(),
            octave: false,
            volume: 1.0,
        }
    }
}

#[allow(clippy::large_enum_variant)]
pub enum Command {
    Sound {
        revision: u64,
        voice: Box<Voice>,
        manner: Manner,
        at_rest: bool,
    },
    SwitchNow,
    CancelSwitch,
    Controller(ControllerConfig),
    Fx(FxParams),
    Tuning(Tuning),
    Octave(bool),
    Volume(f32),
    /// Gain of the band beside the lead of a piece.
    Band(f32),
    /// A channel message from a client (the web app's keys), played at once.
    Midi {
        generation: u64,
        msg: u32,
    },
    /// Play a short note, if the player is not playing.
    Audition(u8),
    /// Begin a take; `at_us` is now on the event clock. The voice makes the start exact when
    /// the player is idle.
    Record {
        voice: Box<Voice>,
        at_us: u64,
    },
    StopRecording,
    /// Play a take, unless the player is playing. It comes back through [`Link::played`].
    Play(Box<Phrase>),
    /// Play a piece. It comes back as takes do.
    Perform(Box<Performance>),
    /// Ends the take or the piece that is playing.
    StopPlaying,
    /// A key of a client, played as a player would: a new one while another is down is slurred.
    Press {
        generation: u64,
        note: u8,
        loud: f32,
    },
    /// Louder or softer while the key is down.
    Shape(f32),
    Release(u8),
}

/// What the stage tells the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Receipt {
    Switched { revision: u64, frame: u64 },
    Cancelled { revision: u64 },
    RecordingStarted { exact: bool },
    RecordingStopped { frames: u64 },
}

/// One thing that happened while recording; frames count from the start of the take.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Captured {
    Raw { t: u64, m: [u8; 3] },
    Event { frame: u64, ord: u32, value: Value },
    Switched { frame: u64, revision: u64 },
    Controller { frame: u64, config: ControllerConfig },
    Fx { frame: u64, fx: FxParams, octave: bool },
    Tuning { frame: u64, tuning: Tuning },
    Panic { frame: u64 },
    Gap { frame: u64 },
}

/// The session's ends of the queues.
pub struct Link {
    pub commands: Producer<Command>,
    pub receipts: Consumer<Receipt>,
    pub captured: Consumer<Captured>,
    /// Every message that arrives, for the monitor.
    pub heard: Consumer<Heard>,
    /// Voices and replaced patch carriers, to be dropped off the audio thread.
    pub retired: Consumer<Box<Voice>>,
    /// Takes and pieces that have ended, to be dropped off the audio thread.
    pub played: Consumer<Played>,
    pub shown: Arc<Shown>,
    /// Bumping this silences the stage.
    pub panic: Arc<AtomicU64>,
}

/// What was played and is over.
pub enum Played {
    Take(Box<Phrase>),
    Piece(Box<Performance>),
}

/// What the simulated player does, for clients to show.
#[derive(Debug, Default)]
pub struct Shown {
    /// `1 << 16 | note << 8 | breath` while it sounds a note, else 0.
    hand: AtomicU32,
    /// Tenths of a second into the piece, doubled, plus 1 while the listener has the tune.
    piece: AtomicU32,
}

impl Shown {
    /// The note and the breath (0..=127) of the simulated player.
    pub fn hand(&self) -> Option<(u8, u8)> {
        let all = self.hand.load(Ordering::Relaxed);
        (all != 0).then_some(((all >> 8) as u8, all as u8))
    }

    /// Seconds into the piece, and whether the listener has the tune.
    pub fn piece(&self) -> (f32, bool) {
        let all = self.piece.load(Ordering::Relaxed);
        ((all >> 1) as f32 / 10.0, all & 1 != 0)
    }
}

/// The hand on the fader of a lead whose instrument may change at any time.
#[derive(Debug, Clone, Copy)]
struct Engineer {
    /// Mean square of the instrument over what was expected of it.
    ratio: f32,
    /// Seconds this instrument has been heard.
    heard_s: f32,
    gain: f32,
}

impl Default for Engineer {
    fn default() -> Self {
        Self { ratio: 1.0, heard_s: 0.0, gain: 0.75 }
    }
}

impl Engineer {
    /// Mean square of a lead that plays mezzo forte, and decibels from the softest to the loudest.
    const LEVEL: f32 = 0.008;
    const RANGE_DB: f32 = 22.0;
    /// Remembers this long, so that a single loud note stays loud.
    const MEMORY_S: f32 = 2.5;

    fn listen(&mut self, left: &[f32], right: &[f32], loud: f32, rate: f32) {
        let seconds = left.len() as f32 / rate;
        self.heard_s = (self.heard_s + seconds).min(Self::MEMORY_S);
        let square = left.iter().chain(right).map(|x| x * x).sum::<f32>() / (2 * left.len().max(1)) as f32;
        let expected = Self::LEVEL * 10f32.powf((loud - 0.6) * Self::RANGE_DB / 10.0);
        self.ratio += (square / expected - self.ratio) * seconds / self.heard_s.max(seconds);
        // The first moments of a note say little.
        if self.heard_s > 0.15 {
            self.gain = self.ratio.max(1e-6).sqrt().recip().clamp(0.3, 2.5);
        }
    }
}

/// A take being played: its next value, and the frame it began at.
struct Playing {
    phrase: Box<Phrase>,
    next: usize,
    start: u64,
}

struct Recording {
    start_frame: u64,
    start_us: u64,
    ord: (u64, u32),
    lost: bool,
}

pub struct Stage {
    renderer: Renderer,
    adapter: MidiAdapter,
    commands: Consumer<Command>,
    receipts: Producer<Receipt>,
    captured: Producer<Captured>,
    heard: Producer<Heard>,
    retired: Producer<Box<Voice>>,
    played: Producer<Played>,
    playing: Option<Playing>,
    performance: Option<Box<Performance>>,
    /// The simulated player: the lead of a piece, or the keys of a client.
    hand: Player,
    /// It has the part: what a controller sends must not disturb it.
    hand_on: bool,
    /// The client's keys that are down, the newest last.
    keys: [u8; 8],
    keys_len: usize,
    /// Frames until the simulated player's next step.
    step_in: u32,
    /// How the sound that waits is played, and how long it still waits for a note.
    next_manner: Manner,
    note_wait_s: f32,
    /// Gain of the part, which is 1 unless a piece plays.
    fader: f32,
    engineer: Engineer,
    shown: Arc<Shown>,
    panic: Arc<AtomicU64>,
    panic_seen: u64,
    /// A retired voice that did not fit the queue yet.
    leftover: Option<Box<Voice>>,
    volume: f32,
    /// What a swell pedal leaves of the volume.
    pedal_gain: f32,
    revision: u64,
    switches: u32,
    recording: Option<Recording>,
    live_breath: f32,
    /// Frames until the audition key is released.
    audition: Option<u32>,
}

impl Stage {
    pub fn new(sample_rate: f32, plan: &Plan) -> (Stage, Link) {
        Self::with_capacity(sample_rate, plan, COMMANDS, CAPTURE)
    }

    pub(crate) fn with_capacity(sample_rate: f32, plan: &Plan, commands: usize, capture: usize) -> (Stage, Link) {
        let (command_tx, command_rx) = RingBuffer::new(commands);
        let (receipt_tx, receipt_rx) = RingBuffer::new(RECEIPTS);
        let (captured_tx, captured_rx) = RingBuffer::new(capture);
        let (heard_tx, heard_rx) = RingBuffer::new(HEARD);
        let (retired_tx, retired_rx) = RingBuffer::new(RETIRED);
        let (played_tx, played_rx) = RingBuffer::new(PHRASES);
        let panic = Arc::new(AtomicU64::new(0));
        let mut stage = Stage {
            renderer: Renderer::new(sample_rate, Voice::prepare(&plan.model, sample_rate)),
            adapter: MidiAdapter::default(),
            commands: command_rx,
            receipts: receipt_tx,
            captured: captured_tx,
            heard: heard_tx,
            retired: retired_tx,
            played: played_tx,
            playing: None,
            performance: None,
            hand: Player::new(plan.manner, 1),
            hand_on: false,
            keys: [0; 8],
            keys_len: 0,
            step_in: 0,
            next_manner: plan.manner,
            note_wait_s: 0.0,
            fader: 1.0,
            engineer: Engineer::default(),
            shown: Arc::default(),
            panic: panic.clone(),
            panic_seen: 0,
            leftover: None,
            volume: plan.volume,
            pedal_gain: 1.0,
            revision: plan.revision,
            switches: 0,
            recording: None,
            live_breath: 0.0,
            audition: None,
        };
        stage.apply_plan(plan);
        let link = Link {
            commands: command_tx,
            receipts: receipt_rx,
            captured: captured_rx,
            heard: heard_rx,
            played: played_rx,
            shown: stage.shown.clone(),
            retired: retired_rx,
            panic,
        };
        (stage, link)
    }

    /// Rebuilds for a new sample rate from the desired plan, keeping the queues. Not for the
    /// audio thread: it allocates.
    pub fn rebuild(&mut self, sample_rate: f32, plan: &Plan) {
        self.stop_recording();
        // Queued commands are older than the plan, and their voices are for the old rate.
        while let Ok(command) = self.commands.pop() {
            let _ = match command {
                Command::Play(phrase) => self.played.push(Played::Take(phrase)),
                Command::Perform(piece) => self.played.push(Played::Piece(piece)),
                _ => Ok(()),
            };
        }
        self.give_back();
        self.leftover = None;
        self.renderer = Renderer::new(sample_rate, Voice::prepare(&plan.model, sample_rate));
        self.adapter = MidiAdapter::default();
        self.switches = 0;
        self.revision = plan.revision;
        self.volume = plan.volume;
        self.live_breath = 0.0;
        self.audition = None;
        (self.hand, self.hand_on, self.keys_len) = (Player::new(plan.manner, 1), false, 0);
        self.next_manner = plan.manner;
        self.apply_plan(plan);
        let _ = self.receipts.push(Receipt::Switched { revision: plan.revision, frame: 0 });
    }

    fn apply_plan(&mut self, plan: &Plan) {
        self.renderer.set_fx(plan.fx);
        self.renderer.set_octave(plan.octave);
        self.renderer.set_tuning(plan.tuning);
        let renderer = &mut self.renderer;
        self.adapter.set_config(plan.controller, |v| renderer.apply(v));
    }

    pub fn renderer(&self) -> &Renderer {
        &self.renderer
    }

    /// The stream was restarted: anything recording ends, nothing held carries over and the
    /// control grid starts again.
    pub fn restart_stream(&mut self) {
        self.stop_recording();
        self.panic_now();
        self.renderer.restart_grid();
    }

    pub fn panic_latch(&self) -> Arc<AtomicU64> {
        self.panic.clone()
    }

    pub fn volume(&self) -> f32 {
        self.volume * self.pedal_gain
    }

    /// Handles the panic latch and the session's commands. Returns true on panic: the host must
    /// then discard the input it has queued.
    pub fn begin_callback(&mut self) -> bool {
        let generation = self.panic.load(Ordering::Acquire);
        let panicked = generation != self.panic_seen;
        if panicked {
            self.panic_seen = generation;
            self.panic_now();
        }
        self.retire();
        // With no room to give a voice back, later commands wait.
        while self.leftover.is_none() {
            let Ok(command) = self.commands.pop() else { break };
            self.command(command);
            self.report();
            self.retire();
        }
        panicked
    }

    fn panic_now(&mut self) {
        let frame = self.take_frame(self.renderer.position());
        self.renderer.panic();
        self.audition = None;
        self.give_back();
        self.hand.cut(|_| {});
        (self.hand_on, self.keys_len) = (false, 0);
        self.shown.hand.store(0, Ordering::Relaxed);
        self.live_breath = 0.0;
        self.capture(Captured::Panic { frame });
        let _ = self.heard.push(Heard { msg: SILENCED, value: None });
        let mut values = Values::default();
        self.adapter.reset(|v| values.push(v));
        self.play(&values);
    }

    fn command(&mut self, command: Command) {
        match command {
            Command::Sound { revision, voice, manner, at_rest } => {
                // In a piece it comes with the next note, so that none is cut in two.
                let leads = self.leads();
                self.note_wait_s = NOTE_WAIT_S;
                // Cannot fail: `retire` emptied the renderer's slot and `leftover` is free.
                match self.renderer.stage(voice, at_rest || leads) {
                    Ok(()) => (self.revision, self.next_manner) = (revision, manner),
                    Err(voice) => self.leftover = Some(voice),
                }
                // A sound that need not wait takes over at once when a tick is due.
                self.renderer.apply_due();
            }
            Command::SwitchNow => self.renderer.switch_pending_now(),
            Command::CancelSwitch => {
                if self.renderer.switch_pending() {
                    self.renderer.cancel_switch();
                    let _ = self.receipts.push(Receipt::Cancelled { revision: self.revision });
                }
            }
            Command::Controller(config) => {
                let mut values = Values::default();
                self.adapter.set_config(config, |v| values.push(v));
                let frame = self.take_frame(self.renderer.next_tick());
                self.capture(Captured::Controller { frame, config });
                self.play(&values);
            }
            Command::Fx(fx) => {
                self.renderer.set_fx(fx);
                self.capture_fx();
            }
            Command::Tuning(tuning) => {
                self.renderer.set_tuning(tuning);
                self.capture_tuning();
            }
            Command::Octave(on) => {
                self.renderer.set_octave(on);
                self.capture_fx();
            }
            Command::Volume(volume) => self.volume = volume,
            Command::Band(gain) => {
                if let Some(piece) = &mut self.performance {
                    piece.set_band(gain);
                }
            }
            Command::Midi { generation, msg } => {
                // Keys sent before a panic stay dead.
                if generation == self.panic_seen {
                    self.midi(msg, None);
                }
            }
            Command::Audition(note) => self.start_audition(note),
            Command::Record { voice, at_us } => self.start_recording(voice, at_us),
            Command::StopRecording => self.stop_recording(),
            Command::Play(phrase) => self.start_playing(phrase),
            Command::Perform(piece) => self.start_performance(piece),
            Command::StopPlaying => {
                self.stop_playing();
                self.stop_performance();
            }
            Command::Press { generation, note, loud } => {
                if generation == self.panic_seen {
                    self.press(note, loud);
                }
            }
            Command::Shape(loud) if self.keys_len > 0 => self.hand.shape(loud),
            Command::Shape(_) => {}
            Command::Release(note) => self.release(note),
        }
    }

    fn retire(&mut self) {
        let voice = self.leftover.take().or_else(|| self.renderer.take_retired());
        if let Some(voice) = voice {
            if let Err(rtrb::PushError::Full(voice)) = self.retired.push(voice) {
                self.leftover = Some(voice);
            }
        }
    }

    /// Plays one packed channel message; `at_us` is its time on the event clock.
    pub fn midi(&mut self, msg: u32, at_us: Option<u64>) {
        // A level, not a gesture: it is not part of a take.
        if let Some(gain) = gain_of(msg) {
            self.pedal_gain = gain;
            let _ = self.heard.push(Heard { msg, value: None });
            return;
        }
        let [status, d1, d2] = [msg as u8, (msg >> 8) as u8, (msg >> 16) as u8];
        if let Some(rec) = &self.recording {
            let t = match at_us {
                Some(at) => at.saturating_sub(rec.start_us),
                // It has no time of its own: it is played now.
                None => {
                    let frames = self.renderer.position().saturating_sub(rec.start_frame);
                    (frames as f64 * 1e6 / f64::from(self.renderer.sample_rate())) as u64
                }
            };
            self.capture(Captured::Raw { t, m: [status, d1, d2] });
        }
        let mut values = Values::default();
        self.adapter.decode(status, d1, d2, |v| values.push(v));
        let _ = self.heard.push(Heard { msg, value: values.iter().last() });
        for value in values.iter() {
            match value {
                Value::Breath(b) => self.live_breath = b,
                // A live player preempts the audition.
                Value::KeyDown { .. } if self.audition.is_some() => self.end_audition(),
                Value::KeyDown { .. } => {
                    self.stop_playing();
                    self.take_over();
                }
                _ => {}
            }
            // A take has the part to itself until the player begins.
            if self.playing.is_some() || self.hand_on {
                continue;
            }
            // While auditioning, idle breath must not choke the note.
            if !(self.audition.is_some() && matches!(value, Value::Breath(_))) {
                self.apply(value);
            }
        }
    }

    fn play(&mut self, values: &Values) {
        for value in values.iter() {
            self.apply(value);
        }
    }

    fn apply(&mut self, value: Value) {
        self.renderer.apply(value);
        // Applying can commit a switch that was due, which belongs before this value.
        self.report();
        if self.recording.is_some() {
            let frame = self.take_frame(self.renderer.next_tick());
            if let Some(rec) = &mut self.recording {
                if rec.ord.0 != frame {
                    rec.ord = (frame, 0);
                }
                let ord = rec.ord.1;
                rec.ord.1 += 1;
                self.capture(Captured::Event { frame, ord, value });
            }
        }
    }

    fn start_audition(&mut self, note: u8) {
        if self.renderer.part().gate || self.playing.is_some() || self.performance.is_some() {
            return;
        }
        self.apply(Value::Breath(AUDITION_BREATH));
        self.apply(Value::KeyDown { key: AUDITION_KEY, pitch: f32::from(note), velocity: None });
        self.audition = Some((AUDITION_S * self.renderer.sample_rate()) as u32);
    }

    fn end_audition(&mut self) {
        self.audition = None;
        self.apply(Value::KeyUp { key: AUDITION_KEY });
        self.apply(Value::Breath(self.live_breath));
    }

    fn start_playing(&mut self, phrase: Box<Phrase>) {
        self.stop_playing();
        self.stop_performance();
        if self.audition.is_some() {
            self.end_audition();
        }
        if self.renderer.part().gate && !self.hand_on {
            let _ = self.played.push(Played::Take(phrase));
            return;
        }
        self.rest_hand();
        self.playing = Some(Playing { phrase, next: 0, start: self.renderer.next_tick() });
    }

    /// Applies what the take has for the next tick, and returns the frames until it needs a look.
    fn play_on(&mut self) -> Option<u64> {
        loop {
            let playing = self.playing.as_mut()?;
            let tick = self.renderer.next_tick();
            let due = |frame: u64| playing.start + frame <= tick;
            match playing.phrase.values.get(playing.next) {
                Some(&(frame, value)) if due(frame) => {
                    playing.next += 1;
                    self.apply(value);
                }
                None if due(playing.phrase.end) => {
                    self.stop_playing();
                    return None;
                }
                next => {
                    let frame = playing.start + next.map_or(playing.phrase.end, |v| v.0);
                    return Some(frame.saturating_sub(self.renderer.position()).max(1));
                }
            }
        }
    }

    /// Ends the take that is playing and gives the part back to the player.
    fn stop_playing(&mut self) {
        if self.playing.is_none() {
            return;
        }
        if let Some(playing) = self.playing.take() {
            let _ = self.played.push(Played::Take(playing.phrase));
        }
        self.return_part();
    }

    /// The part belongs to the live player again.
    fn return_part(&mut self) {
        self.apply(Value::AllKeysUp);
        self.apply(Value::BendAdd(0.0));
        let mut values = Values::default();
        self.adapter.emit_state(|v| values.push(v));
        values.push(Value::Breath(self.live_breath));
        self.play(&values);
    }

    fn give_back(&mut self) {
        if let Some(playing) = self.playing.take() {
            let _ = self.played.push(Played::Take(playing.phrase));
        }
        if let Some(piece) = self.performance.take() {
            let _ = self.played.push(Played::Piece(piece));
        }
        self.shown.piece.store(0, Ordering::Relaxed);
    }

    /// The simulated player leads a piece.
    fn leads(&self) -> bool {
        self.performance.as_ref().is_some_and(|p| !p.resting() && !p.stopping())
    }

    fn start_performance(&mut self, mut piece: Box<Performance>) {
        self.stop_playing();
        if self.audition.is_some() {
            self.end_audition();
        }
        // One that still fades ends here.
        if let Some(old) = self.performance.take() {
            let _ = self.played.push(Played::Piece(old));
        }
        if self.renderer.part().gate && !self.hand_on || self.keys_len > 0 {
            piece.yield_lead();
        } else {
            self.rest_hand();
        }
        self.hand.looseness = piece.looseness;
        self.performance = Some(piece);
        self.step_in = 0;
    }

    fn stop_performance(&mut self) {
        let led = self.leads();
        if let Some(piece) = &mut self.performance {
            piece.stop();
        }
        if led {
            self.hand.release(KEY_TAPER_S, 0.0);
        }
    }

    /// Someone plays for themselves: the simulated player lets go at once. In a piece they have
    /// the tune, and the band goes on.
    fn take_over(&mut self) {
        if let Some(piece) = &mut self.performance {
            piece.yield_lead();
        }
        self.keys_len = 0;
        self.rest_hand();
    }

    fn rest_hand(&mut self) {
        if std::mem::take(&mut self.hand_on) {
            let mut values = Values::default();
            self.hand.cut(|v| values.push(v));
            self.play(&values);
            self.return_part();
            self.shown.hand.store(0, Ordering::Relaxed);
        }
    }

    fn press(&mut self, pitch: u8, loud: f32) {
        self.stop_playing();
        if self.audition.is_some() {
            self.end_audition();
        }
        if self.keys_len == 0 {
            if let Some(piece) = &mut self.performance {
                piece.yield_lead();
            }
            if self.renderer.part().gate && !self.hand_on {
                // Someone holds a note on a controller.
                return;
            }
        }
        self.lift(pitch);
        if self.keys_len == self.keys.len() {
            self.keys.copy_within(1.., 0);
            self.keys_len -= 1;
        }
        self.keys[self.keys_len] = pitch;
        self.keys_len += 1;
        self.hand_on = true;
        if self.performance.is_none() {
            // At once; a piece keeps its time.
            self.step_in = 0;
        }
        self.hand.play(Note { pitch, loud, slur: self.keys_len > 1, accent: 0.0, scoop: 0.0, length: 0.0 });
    }

    /// Takes a key from those that are down.
    fn lift(&mut self, pitch: u8) -> bool {
        let Some(i) = self.keys[..self.keys_len].iter().position(|k| *k == pitch) else { return false };
        self.keys.copy_within(i + 1..self.keys_len, i);
        self.keys_len -= 1;
        true
    }

    fn release(&mut self, pitch: u8) {
        let newest = self.keys_len > 0 && self.keys[self.keys_len - 1] == pitch;
        if !self.lift(pitch) || !newest {
            return;
        }
        match (self.keys_len, self.hand.sounding()) {
            (0, _) | (_, None) => self.hand.release(KEY_TAPER_S, 0.0),
            // Back to the key that is still down.
            (n, Some(note)) => self.hand.play(Note { pitch: self.keys[n - 1], slur: true, ..note }),
        }
    }

    /// The simulated player and the band move on by [`STEP_S`].
    fn step(&mut self) {
        if let Some(mut piece) = self.performance.take() {
            // Keys and controllers alike: whoever holds a note plays.
            let listener = self.renderer.part().gate;
            let before = self.hand.sounding().is_some();
            match piece.step(listener) {
                Lead::Rests => {}
                lead => {
                    if lead == Lead::Returns {
                        self.keys_len = 0;
                    }
                    self.hand_on |= !piece.stopping();
                    let due = matches!(lead, Lead::Returns | Lead::Plays { due: true });
                    self.note_wait_s -= STEP_S;
                    if self.renderer.switch_pending() && (due || !before || self.note_wait_s <= 0.0) {
                        self.renderer.switch_pending_now();
                        self.renderer.apply_due();
                        self.report();
                        if let (Some(pitch), Some(note)) = (piece.replace(&self.hand), self.hand.sounding()) {
                            self.hand.play(Note { pitch, slur: false, scoop: 0.0, ..note });
                        }
                    }
                    piece.lead(&mut self.hand);
                }
            }
            let ended = piece.ended();
            let (tenths, resting) = ((piece.time() * 10.0) as u32, piece.resting());
            self.shown.piece.store(tenths << 1 | u32::from(resting), Ordering::Relaxed);
            self.performance = Some(piece);
            if ended {
                if self.leads() {
                    self.rest_hand();
                }
                self.give_back();
            }
        }
        if !self.hand_on {
            return;
        }
        let mut values = Values::default();
        self.hand.step(STEP_S, |v| values.push(v));
        self.play(&values);
        let shown = self
            .hand
            .sounding()
            .map_or(0, |note| 1 << 16 | u32::from(note.pitch) << 8 | (self.hand.breath() * 127.0) as u32);
        self.shown.hand.store(shown, Ordering::Relaxed);
        // Its last note has died away.
        if shown == 0 && self.keys_len == 0 && !self.leads() {
            self.hand_on = false;
            self.return_part();
        }
    }

    /// Keeps the lead of a piece as loud as the band expects, whatever its instrument.
    fn balance(&mut self, left: &mut [f32], right: &mut [f32]) {
        let to = if self.performance.is_some() { self.engineer.gain } else { 1.0 };
        if self.leads() {
            if let Some(note) = self.hand.sounding() {
                self.engineer.listen(left, right, note.loud, self.renderer.sample_rate());
            }
        }
        if self.fader == to && to == 1.0 {
            return;
        }
        let step = FADER_SPEED / self.renderer.sample_rate();
        for (l, r) in left.iter_mut().zip(right) {
            self.fader += (to - self.fader).clamp(-step, step);
            *l *= self.fader;
            *r *= self.fader;
        }
    }

    /// Frames until the simulated player needs a look; steps are due only while it has work.
    fn step_on(&mut self) -> Option<u32> {
        if !self.hand_on && self.performance.is_none() {
            return None;
        }
        if self.step_in == 0 {
            self.step();
            self.step_in = (STEP_S * self.renderer.sample_rate()) as u32;
        }
        Some(self.step_in)
    }

    /// Renders into two slices of the same length.
    pub fn render(&mut self, left: &mut [f32], right: &mut [f32]) {
        let len = left.len().min(right.len());
        let mut pos = 0;
        while pos < len {
            let take = self.play_on().map_or(len - pos, |n| (n as usize).min(len - pos));
            let n = self.audition.map_or(take, |a| (a as usize).clamp(1, take));
            let step = self.step_on();
            let n = step.map_or(n, |s| n.min(s as usize));
            let (l, r) = (&mut left[pos..pos + n], &mut right[pos..pos + n]);
            self.renderer.render(l, r);
            self.balance(l, r);
            if let Some(piece) = &mut self.performance {
                piece.render(l, r);
            }
            if step.is_some() {
                self.step_in -= n as u32;
            }
            pos += n;
            if let Some(remaining) = self.audition {
                self.audition = Some(remaining.saturating_sub(n as u32));
                if remaining as usize <= n {
                    self.end_audition();
                }
            }
        }
        self.report();
    }

    fn take_frame(&self, frame: u64) -> u64 {
        self.recording.as_ref().map_or(0, |r| frame.saturating_sub(r.start_frame))
    }

    fn capture(&mut self, item: Captured) {
        let Some(rec) = &mut self.recording else { return };
        let frame = self.renderer.next_tick().saturating_sub(rec.start_frame);
        if rec.lost {
            if self.captured.push(Captured::Gap { frame }).is_err() {
                return;
            }
            rec.lost = false;
        }
        if self.captured.push(item).is_err() {
            rec.lost = true;
        }
    }

    fn capture_fx(&mut self) {
        let frame = self.take_frame(self.renderer.next_tick());
        let (fx, octave) = (self.renderer.fx(), self.renderer.octave());
        self.capture(Captured::Fx { frame, fx, octave });
    }

    fn capture_tuning(&mut self) {
        let frame = self.take_frame(self.renderer.next_tick());
        let tuning = self.renderer.part().tuning();
        self.capture(Captured::Tuning { frame, tuning });
    }

    /// Tells the session about switches that have happened.
    fn report(&mut self) {
        if self.renderer.switches() == self.switches {
            return;
        }
        self.switches = self.renderer.switches();
        self.hand.manner = self.next_manner;
        self.hand.again();
        self.engineer.heard_s = 0.0;
        if let Some(piece) = &mut self.performance {
            piece.replace(&self.hand);
        }
        let at = self.renderer.switched_at();
        let _ = self.receipts.push(Receipt::Switched { revision: self.revision, frame: at });
        let frame = self.take_frame(at);
        let revision = self.revision;
        self.capture(Captured::Switched { frame, revision });
    }

    fn start_recording(&mut self, voice: Box<Voice>, at_us: u64) {
        self.stop_recording();
        let part = self.renderer.part();
        let exact = !part.gate && !self.renderer.switch_pending() && self.audition.is_none();
        let start_frame = self.renderer.next_tick();
        self.leftover = Some(if exact { self.renderer.restart_with(voice) } else { voice });
        self.recording = Some(Recording { start_frame, start_us: at_us, ord: (0, 0), lost: false });
        let _ = self.receipts.push(Receipt::RecordingStarted { exact });
        let config = self.adapter.config();
        self.capture(Captured::Controller { frame: 0, config });
        self.capture_fx();
        // Takes without it are at 440 Hz and equal, as all were before there was a choice.
        if self.renderer.part().tuning() != Tuning::default() {
            self.capture_tuning();
        }
        self.capture(Captured::Switched { frame: 0, revision: self.revision });
        // What a fresh part must know to agree with this one.
        let mut values = Values::default();
        self.adapter.emit_state(|v| values.push(v));
        values.push(Value::Breath(self.live_breath));
        self.play(&values);
    }

    fn stop_recording(&mut self) {
        if let Some(rec) = self.recording.take() {
            let frames = self.renderer.position().saturating_sub(rec.start_frame);
            if rec.lost {
                let _ = self.captured.push(Captured::Gap { frame: frames });
            }
            let _ = self.receipts.push(Receipt::RecordingStopped { frames });
        }
    }
}

/// Level above which [`output_limiter`] acts.
pub const LIMIT_KNEE: f32 = 0.8;

/// The end of every host's output, after the volume and the sum of the parts: unchanged up to
/// -2 dBFS, gently softer above it, and never beyond full scale.
pub fn output_limiter(sample_rate: f32) -> Limiter {
    Limiter::new(sample_rate, LIMIT_KNEE, 1.0)
}

/// The few values one message or setting can produce, without a heap.
#[derive(Default)]
struct Values {
    list: [Option<Value>; 8],
    len: usize,
}

impl Values {
    fn push(&mut self, value: Value) {
        if self.len < self.list.len() {
            self.list[self.len] = Some(value);
            self.len += 1;
        }
    }

    fn iter(&self) -> impl Iterator<Item = Value> + '_ {
        self.list.iter().take(self.len).filter_map(|v| *v)
    }
}
